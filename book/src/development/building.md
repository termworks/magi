# Building, Testing & Gates

The unified 26-crate workspace is driven by **Cargo**, **`oslo make`** (`.make.lua`), and **Nix** (`flake.nix`).

## Building

```sh
cargo build                # debug build of all 4 binaries -> target/debug/
cargo build -p casper      # build a single head
oslo make debug            # unoptimized workspace build
oslo make build            # release build (fat LTO, static where toolchain permits) -> target/release/
oslo make install          # install all 4 binaries to ~/.local/bin and configs to ~/.config/
oslo make run              # launch magi with freshly built target/{release,debug} siblings on PATH
oslo make demo             # launch TUI against a recorded session (no model, daemon, or tools)
```

Release profiles in root `Cargo.toml`:
- `[profile.release]` — `lto = "fat"`, `codegen-units = 1`, `overflow-checks = true`, `strip = "symbols"` (shipped binaries).
- `[profile.release-fast]` — inherits `release` with `lto = "thin"`, `codegen-units = 16` (faster local release iteration).

## Nix Packages

`flake.nix` exposes static builds for each head plus the combined family package:

```sh
nix build .#default        # all four binaries + configs
nix build .#magi           # magi only
nix build .#casper         # casper only
nix build .#melchior       # melchior only
nix build .#balthasar      # balthasar only
nix flake show             # inspect all outputs
```

Binary cache configuration:

```ini
extra-substituters = https://cache.bresilla.com/bresilla
extra-trusted-public-keys = bresilla:zsecaZYIrjCJQS4AuGPmEVU5PRkiMmB/Mds3KaCzTvE=
```

## Testing & Full Verification

```sh
cargo test --workspace     # run the full test suite across all 26 crates
oslo make test             # workspace test suite
oslo make fmt-check        # rustfmt verification
oslo make clippy           # clippy --all-targets -- -Dwarnings
oslo make machete          # fail on unused dependencies in Cargo.toml
oslo make verify           # full local gate (fmt, check, test, clippy, gates, hermetic, family, machete, rustdoc)
```

Run `oslo make` with no arguments to list all targeted test recipes (provider matrices, ACP, events, workflows, containment, writer ownership, resume, and config install fixtures).

## Architectural, Family & Role Gates

The repository enforces structural invariants mechanically through shell scripts run by `oslo make gates` and `oslo make gate-family`:

- **`oslo make gates`** runs every `gate-*.sh` in `scripts/` and `heads/*/scripts/`, including:
  - `gate-isolation` — verifies zero Rust crate dependency edges across the four heads via `cargo metadata`.
  - `gate-independent` — ensures no head imports or links another head's crates.
  - `gate-wire` — enforces the 16 MiB frame cap from [The Family Contract](../architecture/family.md#frames), private `0700` runtime directories, and allowed serde tag discriminators.
  - `gate-twins` — verifies byte-identical shared wire types do not drift.
  - `gate-sandbox` — verifies Lua VMs cannot escape their sandboxes.
  - `gate-one-store` — verifies `magi` keeps no durable store of its own.
  - `gate-proto-size` / `gate-file-size` — enforces module and protocol size ceilings.
- **`oslo make gate-family`** runs `scripts/gate-family.sh` against all four built binaries and `scripts/gate-role.sh` against `casper` (`tools`), `melchior` (`model`), and `balthasar` (`memory`).
- **`oslo make gate-hermetic`** re-runs the suite under a private `TMPDIR` and asserts zero leaked files.

## Building This Book

This documentation is built with [`mdbook`](https://rust-lang.github.io/mdBook/) from `book/book.toml` and `book/src/SUMMARY.md`:

```sh
oslo make book             # build static HTML into book/book/
oslo make book-serve       # serve locally with live reload (mdbook serve book)
```
