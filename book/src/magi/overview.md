# Magi — Overview & CLI

`magi` is the harness binary built from the 12 crates under `crates/`. It coordinates turns, renders the TUI, manages detached session hosts, serves the HTTP/WebSocket/Unix gateway, and exposes the experimental ACP adapter.

## Crate Map

| Crate | Responsibility |
|---|---|
| `magi-model` | Provider-neutral messages, content blocks, opaque signatures, capabilities, input limits, and usage/cost types (pure data). |
| `magi-proto` | Process-boundary types for revisioned family JSON and framed local CBOR (`UiCommand`, `HarnessEvent`, `Ask`/`Said`, `ModelChoice`). |
| `magi-core` | Pure turn state machine (`Turn`, `TurnState`, `Step`) folding provider deltas without I/O, sockets, or terminal dependencies. |
| `magi-ipc` | Length-prefixed CBOR transport over Unix domain sockets, private runtime directories, and `SO_PEERCRED` peer checks. |
| `magi-journal` | Session transcript projection held in memory by the harness (durable ownership belongs to the `memory` role). |
| `magi-lua` | Sandboxed `luna` Lua VM for `init.lua`, `.magi.lua`, plugins, profiles, inline `/commands`, watchers, and lifecycle hooks. |
| `magi-tools` | Tool registry, permission matching, `rune`-based shell command analysis, and spawn/broker transport to the `tools` role (`casper`). |
| `magi-host` | Session runtime: turn driver, broker to `melchior`, scribe to `balthasar`, skills/workflows, image normalization, and multi-client fan-out. |
| `magi-tui` | Pure rendering from `magi-proto` state to styled terminal lines (vim/insert/command editor, markdown, diffs, overlays, footer beacon). |
| `magi-gateway` | Pure-Rust multi-transport headless gateway (`magi serve`): HTTP/1.1 + WebSocket JSON and Unix socket NDJSON. |
| `magi-testkit` | Recorded event stream served over a real Unix socket for UI development (`magi fake-host` / `oslo make demo`). |
| `magi-cli` | Multi-call CLI entry point wiring TUI, detached host spawning, session commands, `magi serve`, ACP, and diagnostics. |

## CLI Reference

### Running Sessions

```sh
magi [PROMPT]                  # start a detached session host and attach the TUI
magi --resume                  # continue the most recent session in this directory
magi --resume-run <RUN>        # continue a specific run by id
magi -p "PROMPT"               # print mode: run one prompt, print the answer, exit
magi --headless [PROMPT]       # start a session host with no terminal attached
magi --profile <NAME>          # start with a configured session profile active
magi --role <NAME>             # assign a session role (default: main)
magi --on-unattended <POLICY>  # approval policy without an attached UI: judge | park | deny
magi --attach <ID> [--view-only]  # attach the TUI to a running session
```

### Subcommands

| Subcommand | Description |
|---|---|
| `magi attach [ID] [--view-only]` | Attach the TUI to a live session (or the sole session in `cwd`). |
| `magi sessions` (`magi ls`) | List all live sessions on this machine. |
| `magi stop <ID>` | Gracefully stop a live session by id, name, or socket path. |
| `magi serve [FLAGS]` | Start the HTTP/WebSocket + Unix NDJSON headless gateway. |
| `magi fork [FLAGS] [PROMPT]` | Spawn a child subagent session (`--role`, `--profile`, `--cwd`, `--worktree`). |
| `magi doctor` | Report resolved roles, binaries, credentials, and config composition without starting a session. |
| `magi models [--all]` | List known providers and models (`--all` includes unconfigured credentials). |
| `magi tools` | List every registered tool and its transport. |
| `magi rules [--apply \| --clear \| --lua]` | Compile rules from `AGENTS.md` / `CLAUDE.md` into enforced `magi.deny` / `magi.ask` grants. |
| `magi acknowledge` | Record SHA-256 digests of installed `site/pack/` packages so they are permitted to load. |
| `magi verbs` | Print the family-contract verb listing on each door (`--json` / `--cbor`). |
| `magi client` (`magi lua-api`) | Print the plain-Lua client library for magi's surface. |
| `magi fake-host --replay <FILE>` | Serve a recorded JSONL session over a real host socket for UI testing. |

### Diagnostics & Logging

Pass `--logs [FILE]` (or `-v` / `--verbose`) to record steps taken by the session and every sibling it starts into one log file (defaulting to `$XDG_STATE_HOME/nerv/logs/`).

## TUI Controls & Keybindings

- **Modal editor**: Supports Normal, Insert, and Command (`:`) modes, plus external editor invocation.
- **Permissions**: `Shift+Tab` cycles approval modes (`ask` → `edits` → `auto`).
- **Profiles**: `Alt+P` (in Normal mode) or `:profile [name]` switches session profiles live.
- **Agents**: `Alt+.` or the agents panel steps between sessions in the project.
- **Session lifecycle**: `:detach` / `:d` disconnects the TUI while keeping the session alive; `:quit` / `:q` detaches if another UI is connected or stops the session when last; `:stop` / `:kill` / `:qa` stops the session for all UIs.
