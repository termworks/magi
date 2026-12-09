# Magi

*A coding agent for Linux, built as four independent Rust binaries in one workspace.*

<!-- demo:begin -->
<p align="center">
  <a href="https://asciinema.org/a/1275961">
    <img src="demo.gif" alt="magi demo">
  </a>
</p>
<!-- demo:end -->

Three computers had to agree before NERV moved. **Magi** is the harness you talk to: a constellation of POSIX processes speaking over Unix domain sockets and pipes, with differential terminal rendering into native scrollback, an editor-grade prompt, detachable sessions, and an HTTP/WebSocket gateway for external UIs. Close the terminal and the turn keeps running.

## The Four Heads

All four binaries live in one 26-crate Cargo workspace and share **zero Rust code** across heads. Each head can be swapped independently for any other binary that speaks the [Family Contract](architecture/family.md) and its [Role Contract](architecture/roles.md):

| Binary | Location | Role |
|---|---|---|
| **magi** | `crates/` | Harness — TUI, detached session host, HTTP/WS gateway, ACP adapter |
| **casper** | `heads/casper/` | Jailed machine tools (`bwrap`/Landlock), MCP client/server, terminal surfaces |
| **melchior** | `heads/melchior/` | Model providers, OAuth/keys, spending caps, multi-agent coordination |
| **balthasar** | `heads/balthasar/` | SQLite transcripts, witness-based memory, context-window layout |

## Quickstart

```sh
cargo build                # debug binaries in target/debug/{magi,casper,melchior,balthasar}
oslo make build            # release binaries in target/release/
oslo make install          # install all four binaries + configs into ~/.local/bin and ~/.config/
oslo make run              # run magi with freshly built sibling binaries
magi doctor                # inspect resolved roles, credentials, and configuration
```

With Nix:

```sh
nix profile install github:termworks/magi
```

## Reading This Book

- **[Architecture & Contracts](architecture/overview.md)** — workspace layout, zero-shared-code isolation, wire framing, role contracts, and operational events.
- **[Magi — The Harness](magi/overview.md)** — CLI, unified detached/headless sessions, `magi serve` gateway, Lua configuration, profiles, workflow skills, provider logins, and ACP.
- **[Extending & Lua API](extending/overview.md)** — shared plugin discovery, sandboxing, registrars, and Melchior's provider/dialect specification.
- **[Casper](casper/overview.md)** · **[Melchior](melchior/overview.md)** · **[Balthasar](balthasar/overview.md)** — deep dives into each sibling head.
- **[Development & Verification](development/building.md)** — `oslo make` recipes, Nix outputs, and the architectural/family gates.
