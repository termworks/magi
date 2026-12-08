<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="misc/magi_alt-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="misc/magi_alt.svg">
    <img src="misc/magi_alt.svg" alt="magi" width="520">
  </picture>
</p>

<p align="center"><em>A coding agent for Linux.</em></p>

Four independent Rust binaries built from one workspace, sharing no Rust code and talking over POSIX sockets and pipes:

| Binary | Location | Role |
|---|---|---|
| **magi** | `crates/` | Harness — TUI, detached host daemon, HTTP/WS gateway, ACP adapter |
| **casper** | [heads/casper](heads/casper/README.md) | Jailed machine tools, MCP client/server, terminal surfaces |
| **melchior** | [heads/melchior](heads/melchior/README.md) | Model providers, OAuth/keys, spend caps, multi-agent coordination |
| **balthasar** | [heads/balthasar](heads/balthasar/README.md) | SQLite transcripts, witness-based memory, context-window layout |

## Build & Run

```sh
cargo build                # build all four binaries into target/debug/
oslo make build            # release binaries into target/release/
oslo make install          # install all four binaries + configs
oslo make run              # run magi with freshly built siblings
oslo make verify           # fmt, check, test, clippy, gates, audit, deny
```

With Nix:

```sh
nix profile install github:termworks/magi
```

## Docs

[FAMILY.md](FAMILY.md) · [ROLES.md](ROLES.md) · [EVENTS.md](EVENTS.md) · [WORKFLOWS.md](WORKFLOWS.md) · [LOGIN.md](LOGIN.md) · [ACP.md](ACP.md) · [EXTENDING.md](EXTENDING.md)
