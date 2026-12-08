# Workspace & Four Heads

Magi is organized as a single Cargo workspace (`resolver = "3"`, Rust 2024) containing **26 crates** that compile into **four independent binaries**: `magi`, `casper`, `melchior`, and `balthasar`.

```text
magi/
├── Cargo.toml                  # 26-crate workspace, unified lints & dependencies
├── Cargo.lock                  # Single lockfile
├── flake.nix                   # Nix packages & pinned Rust toolchain devShell
├── .muros.lua                  # Release build & binary cache pinning
├── .env.lua                    # oslo direnv environment
├── .make.lua                   # oslo make recipes for build, install, test, gates, verify, book
├── config/                     # Default magi Lua configuration (init.lua, tools.lua)
├── scripts/                    # Architectural, wire, family, role, and isolation gates
├── book/                       # Centralized mdBook documentation (this book)
├── crates/                     # magi-* (12 crates -> `magi`)
└── heads/
    ├── casper/                 # `casper` + config/, scripts/, tests/, target/grammars/
    ├── melchior/               # `melchior` + config/, lua/, catalog/, scripts/, tests/
    └── balthasar/              # 12 balthasar-* crates (-> `balthasar`) + config/, vendor/candle-core/, scripts/
```

## Strict Head Isolation

Sharing a Cargo workspace makes building and testing atomic (`cargo build` builds all four binaries; `cargo test --workspace` tests all 26 crates), while **preserving complete runtime and crate isolation**:

- **Zero cross-head Rust dependencies**: No `magi-*` crate may depend on `casper`, `melchior`, or `balthasar-*`, and none of the three heads may depend on `magi-*` or each other.
- **Mechanical enforcement**: `scripts/gate-isolation.sh` inspects `cargo metadata` to assert zero dependency edges between the four head groups. Each head also retains its own `gate-independent.sh` and `gate-wire.sh`.
- **Byte-identical wire contracts**: Shared wire shapes (for example, tool surfaces and streamed answers) are held in sync by `scripts/gate-twins.sh` and wire corpora rather than a shared Rust crate.
- **Uniform lint discipline**: Workspace lints deny `unsafe_code`, `unused`, `dbg_macro`, `todo`, `unwrap_used`, `expect_used`, and `indexing_slicing`.

## Process Topology & IPC

Each head runs in its own OS process and communicates only over POSIX primitives (pipes, `argv`, and Unix domain sockets with `SO_PEERCRED` peer checks):

```text
  Terminal TUI (`magi` / `magi attach`)     Web UI / Quickshell (`magi serve`)
                │                                         │
                │  Framed CBOR (.host Unix socket)        │  HTTP+WS JSON / Unix NDJSON
                └────────────────────┬────────────────────┘
                                     ▼
                          ┌────────────────────┐
                          │   magi host proc   │  (detached per session)
                          └─┬────────┬───────┬─┘
                            │        │       │
          spawn per call    │        │       │   Unix socket (framed JSON/CBOR)
         (JSON stdin/stdout)│        │       ├────────────────────────────┐
                            ▼        ▼       ▼                            ▼
                    ┌──────────┐  ┌────────────┐                 ┌──────────────┐
                    │  casper  │  │  melchior  │                 │  balthasar   │
                    │  (tools) │  │  (models & │                 │  (memory &   │
                    │  bwrap + │  │   agents)  │                 │   context)   │
                    │ Landlock │  └────────────┘                 └──────────────┘
                    └──────────┘
```

### Runtime Directories & Sockets

All private runtime state follows the [Family Contract](family.md#where-sockets-live) private-directory rule (`$XDG_RUNTIME_DIR/<program>/` if absolute, owned by the caller, and mode `0700`; otherwise a private fallback under `/tmp/<program>-<uid>/`):

| Path | Owner | Purpose |
|---|---|---|
| `$XDG_RUNTIME_DIR/magi/*.host` | `magi` | Per-session framed CBOR host socket (`PROTOCOL_VERSION = 3`) |
| `$XDG_RUNTIME_DIR/magi/gateway.sock` | `magi serve` | Local NDJSON gateway socket (`SO_PEERCRED` auth) |
| `$XDG_RUNTIME_DIR/magi/gateway.token` | `magi serve` | Mode `0600` bearer token for HTTP/WebSocket API |
| `$XDG_RUNTIME_DIR/melchior/<project>/<id>` | `melchior` | Agent peer socket & lockfile |
| `$XDG_RUNTIME_DIR/balthasar/` | `balthasar` | Memory & transcript server sockets |

## End-to-End Turn Lifecycle

1. **Prompt submission**: A client (TUI, `magi -p`, `magi serve`, or ACP) sends `UiCommand::Submit` over the session's `.host` socket.
2. **Context layout**: `magi-host` observes the turn into the `memory` role (`balthasar`) and requests a budgeted context layout (`layout` → pin, mask, drop, summarize).
3. **Model streaming**: `magi-host` sends a provider-neutral `Ask` to the `model` role (`melchior`), which resolves credentials, adapts to the provider dialect, and streams neutral `Said` deltas (`Text`, `Thinking`, `Signature`, `ToolCallStart`, `ToolCallArgs`, `Usage`, `Stop`).
4. **State machine folding**: `magi-core::Turn` folds deltas into the next `Step` (continue streaming, run tool calls, or settle).
5. **Permission & tool execution**: Each tool call passes through `magi-tools` (including `rune`-based shell command parsing) and the permission ledger (`allow`, `ask`, `deny`, active profile overlay, or second-model judge). Approved calls are dispatched to the `tools` role (`casper`), which executes inside `bwrap`/Landlock containment and returns plain `said` output for the model plus semantic `shown` output for the UI.
6. **Settlement & distillation**: Completed turns are persisted in the transcript, surfaced to all attached UIs, and distilled by `balthasar` in the background.
