<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="misc/magi_alt-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="misc/magi_alt.svg">
    <img src="misc/magi_alt.svg" alt="magi" width="520">
  </picture>
</p>

<p align="center"><em>A coding agent for Linux.</em></p>

<!-- demo:begin -->
<p align="center">
  <a href="https://asciinema.org/a/1275961">
    <img src="misc/demo.gif" alt="magi demo">
  </a>
</p>
<!-- demo:end -->

Four independent Rust binaries built from one workspace, sharing no Rust code and talking over POSIX sockets and pipes:

| Binary | Location | Role |
|---|---|---|
| **magi** | `crates/` | Harness — TUI, detached host daemon, HTTP/WS gateway, ACP adapter |
| **casper** | `heads/casper/` | Jailed machine tools, MCP client/server, terminal surfaces |
| **melchior** | `heads/melchior/` | Model providers, OAuth/keys, spend caps, multi-agent coordination |
| **balthasar** | `heads/balthasar/` | SQLite transcripts, witness-based memory, context-window layout |

## Build & Run

```sh
cargo build                # build all four binaries into target/debug/
oslo make build            # release binaries into target/release/
oslo make install          # install all four binaries + configs
oslo make run              # run magi with freshly built siblings
oslo make verify           # fmt, check, test, clippy, gates, machete, rustdoc
```

With Nix:

```sh
nix profile install github:termworks/magi
```

## Book & Documentation

All documentation lives in [book/](book/src/SUMMARY.md) (mdBook):

```sh
oslo make book             # build HTML book into book/book/
oslo make book-serve       # serve locally with live reload
```

[Overview](book/src/architecture/overview.md) · [Family Contract](book/src/architecture/family.md) · [Roles](book/src/architecture/roles.md) · [Sessions & Gateway](book/src/magi/sessions.md) · [Configuration](book/src/magi/configuration.md) · [Extending](book/src/extending/overview.md) · [Workflows](book/src/magi/workflows.md) · [Events](book/src/architecture/events.md) · [ACP](book/src/magi/acp.md)
