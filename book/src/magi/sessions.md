# Sessions, Detach & Gateway

Every `magi` session runs as an independent, detached host process bound to a private Unix socket (`$XDG_RUNTIME_DIR/magi/<session>.host`). There is **no architectural split** between TUI sessions, `--headless` sessions, and subagents: all of them run the exact same host loop and protocol (`PROTOCOL_VERSION = 3`).

## Detach, Attach & Multi-UI

Up to **64 concurrent clients** can attach to the same live session socket simultaneously — for example, a terminal TUI alongside a Web UI and a Quickshell status widget:

```sh
magi                           # spawns a detached host (`setsid`, SIGHUP ignored) and attaches TUI
magi --headless                # spawns the exact same host without attaching a TUI
magi sessions                  # list live sessions (`magi ls`)
magi attach [id]               # attach a TUI to any running session
magi attach <id> --view-only   # mirror-only client: sends no commands, never counts as an approver
magi stop <id>                 # gracefully terminate a running session
```

Inside the TUI:
- `:detach` / `:d` (or closing the terminal / receiving `SIGHUP`) disconnects the TUI while the session keeps executing turns in the background.
- `:quit` / `:q` detaches when another UI is attached (or when attached `--view-only`); stops the session when you are the sole client.
- `:stop` / `:kill` / `:qa` stops the session for every attached client.

## Unattended Approval Policies

When a tool requires approval and no interactive approving UI is attached (`--view-only` clients do not count as approvers), the session applies `--on-unattended`:

| Policy | Behavior |
|---|---|
| `judge` *(default)* | Consults the configured `safety` helper model; if no judge is configured or the judge cannot decide, parks `PermissionAsked` in `Pending` until any UI attaches and answers. |
| `park` | Always parks pending approvals until a UI attaches and answers. |
| `deny` | Refuses immediately without waiting for a UI. |

## Headless Gateway (`magi serve`)

`magi serve` exposes all live sessions on the machine over two local transports simultaneously, allowing Web UIs, Wayland/QML panels (such as Quickshell), or scripts to inspect, spawn, stream, and drive sessions.

```sh
magi serve \
  --bind 127.0.0.1:7780 \
  --unix "$XDG_RUNTIME_DIR/magi/gateway.sock" \
  --allow-origin "http://localhost:5173"
```

Flags:
- `--bind <ADDR>` — TCP address for HTTP/WebSocket API (default `127.0.0.1:7780`; `--no-http` disables it).
- `--unix <PATH>` — Unix domain socket path for NDJSON (default `$XDG_RUNTIME_DIR/magi/gateway.sock`; `--no-unix` disables it).
- `--token-file <PATH>` — path to the `0600` bearer token file (auto-generated 32-byte hex token if absent; default `$XDG_RUNTIME_DIR/magi/gateway.token`).
- `--allow-origin <ORIGIN>` — repeatable extra allowed CORS/WebSocket `Origin` values (localhost origins are allowed by default).

### HTTP/1.1 + WebSocket JSON API

All endpoints except `/v1/health` require `Authorization: Bearer <token>` (or `?token=<token>` on WebSocket upgrades). Requests are bounded to 16 KiB headers and 4 MiB body.

| Endpoint | Purpose |
|---|---|
| `GET /v1/health` | Unauthenticated liveness check (`ok`, `version`, `protocol_version`). |
| `GET /v1/sessions` | List all live sessions and metadata. |
| `POST /v1/sessions` | Spawn a new headless session (`cwd`, `profile`, `role`, `prompt`, etc.). |
| `GET /v1/sessions/:id` | Inspect a single live session. |
| `DELETE /v1/sessions/:id` | Gracefully stop a live session. |
| `POST /v1/sessions/:id/command` | Submit a `UiCommand` JSON payload to a session. |
| `GET /v1/sessions/:id/files?q=...` | Query session workspace files. |
| `GET /v1/sessions/:id/history` | Read session transcript history. |
| `WS /v1/sessions/:id/stream?from_cursor=0&watch=false&draws=false` | Bidirectional 1:1 `UiCommand` ↔ `HarnessEvent` JSON stream with cursor replay. |
| `WS /v1/events?deltas=false` | Global multiplexed event feed across every live session on the machine. |

### Unix Socket NDJSON API

Authenticated via kernel `SO_PEERCRED` (same UID only; no bearer token required). Each line is a JSON envelope `{"req": <id>, "command": "<name>", ...}` supporting:

- `ping`
- `list_sessions`
- `inspect`
- `spawn_session`
- `stop_session`
- `send` (`body: <UiCommand>`)
- `subscribe_all` (global event feed)
- `attach` (bidirectional stream to one session)

## Decentralized Subagents

Subagents are **full `magi` sessions**, not special in-process worker loops. Any subagent can be inspected via `magi sessions`, attached to with `magi attach <id>` to watch or take over directly, or steered via `melchior` peer messaging:

```sh
magi fork \
  --role builder \
  --profile executor \
  --cwd /path/to/dir \
  --worktree \
  "Implement feature X and run tests"
```

- **Isolation**: `--worktree` creates an isolated git worktree at `HEAD` for the child session.
- **Profiles & roles**: Subagent roles defined in `magi.agents` apply prompts, tool filters, permission overlays, and delegation limits (`delegate = false`). Matching profile names activate automatically.
- **Coordination**: Parent wakeups are barrier-coalesced; permission prompts from unattended children forward to the parent labeled `role/id: tool`, or prompt locally whenever a UI is attached directly to that child.
- **Reachability**: Controlled by `magi.agent_talk` (`"mains"` default, `"instance"`, or `"project"`), enforced by `melchior`. Cross-project messaging is never permitted.
