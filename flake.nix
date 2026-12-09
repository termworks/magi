{
  description = "magi, and its Rust development environment";

  nixConfig = {
    extra-substituters = [ "https://cache.bresilla.com/bresilla" ];
    extra-trusted-public-keys = [
      "bresilla:zsecaZYIrjCJQS4AuGPmEVU5PRkiMmB/Mds3KaCzTvE="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs?rev=4c1018dae018162ec878d42fec712642d214fdfa";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    { nixpkgs, flake-utils, rust-overlay, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      version = manifest.workspace.package.version;
      rustChannel = "1.96.0";
    in
    flake-utils.lib.eachSystem systems (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
        lib = pkgs.lib;
        rustTarget =
          {
            x86_64-linux = "x86_64-unknown-linux-musl";
            aarch64-linux = "aarch64-unknown-linux-musl";
          }
          .${system};
        devToolchain = pkgs.rust-bin.stable.${rustChannel}.default.override {
          targets = [ rustTarget ];
          extensions = [
            "rust-src"
            "rust-analyzer"
            "clippy"
            "rustfmt"
          ];
        };
        staticToolchain =
          (rust-overlay.lib.mkRustBin { } pkgs.pkgsStatic.buildPackages).stable.${rustChannel}.minimal;
        rustPlatform = pkgs.pkgsStatic.makeRustPlatform {
          cargo = staticToolchain;
          rustc = staticToolchain;
        };
        workspaceSrc = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./config
            ./heads/casper/Cargo.toml
            ./heads/casper/build.rs
            ./heads/casper/grammars.lock
            ./heads/casper/src
            ./heads/casper/config
            ./heads/casper/tests/event_tools.rs
            ./heads/casper/tests/event_servers.rs
            ./heads/melchior/Cargo.toml
            ./heads/melchior/src
            ./heads/melchior/lua
            ./heads/melchior/config
            ./heads/melchior/catalog
            ./heads/balthasar/crates
            ./heads/balthasar/config
            ./heads/balthasar/vendor
          ];
        };
        workspaceLock = {
          lockFile = ./Cargo.lock;
          outputHashes = {
            "luna-0.5.0" = "sha256-YJsEKm7UykhqNQjhLPBgpmCHQZQhDLFVAENSD43SyAw=";
            "rune-0.1.5" = "sha256-03yaB4bv+iXYGVStpGDCNdJQzYh/oiB8hRFrIKuMfvU=";
            "monty-1.0.1" = "sha256-4cw5pGA0b2NO0CQPsFHN/ZiqoYmYWFGEAzfiLqUD9dM=";
          };
        };
        mkHead =
          {
            pname,
            cargoBuildFlags,
            postInstall,
            installCheckPhase,
            description,
            mainProgram ? pname,
          }:
          rustPlatform.buildRustPackage {
            inherit
              pname
              version
              cargoBuildFlags
              postInstall
              installCheckPhase
              ;
            src = workspaceSrc;
            cargoLock = workspaceLock;
            stripAllList = [ "bin" ];
            doCheck = false;
            preBuild = ''
              export RUSTFLAGS="''${RUSTFLAGS:-} --remap-path-prefix=$NIX_BUILD_TOP=/build"
              export NIX_CFLAGS_COMPILE="''${NIX_CFLAGS_COMPILE:-} -ffile-prefix-map=$NIX_BUILD_TOP=/build"
            '';
            doInstallCheck = true;
            nativeInstallCheckInputs = [ pkgs.binutils ];
            meta = {
              inherit description mainProgram;
              homepage = "https://github.com/termworks/magi";
              license = lib.licenses.mit;
              platforms = systems;
            };
          };
        checkStatic = bin: ''
          if readelf -l "$out/bin/${bin}" | grep -q 'program interpreter'; then
            echo "error: ${bin} requests a dynamic loader" >&2
            exit 1
          fi
          if readelf -d "$out/bin/${bin}" 2>/dev/null | grep -q NEEDED; then
            echo "error: ${bin} has dynamic dependencies" >&2
            exit 1
          fi
        '';
        magi = mkHead {
          pname = "magi";
          description = "A coding agent for Linux";
          cargoBuildFlags = [
            "-p"
            "magi-cli"
            "--bin"
            "magi"
          ];
          postInstall = ''
            mkdir -p "$out/share/magi"
            cp -r config "$out/share/magi/"
          '';
          installCheckPhase = ''
            runHook preInstallCheck
            binary="$out/bin/magi"
            home="$TMPDIR/home"
            mkdir -p "$home/run" "$home/config"
            chmod 700 "$home/run"
            isolated() {
              env -i PATH="$PATH" HOME="$home" \
                XDG_CONFIG_HOME="$home/config" XDG_DATA_HOME="$home/data" \
                XDG_CACHE_HOME="$home/cache" XDG_STATE_HOME="$home/state" \
                XDG_RUNTIME_DIR="$home/run" "$@"
            }
            (cd "$home" && isolated "$binary" verbs --json) > "$TMPDIR/verbs.json"
            grep -q '^{"ok":true,"family":1,' "$TMPDIR/verbs.json"
            grep -q '"verb":"verbs"' "$TMPDIR/verbs.json"
            (cd "$home" && isolated "$binary" client) > "$TMPDIR/client.lua"
            grep -q "magi's client library" "$TMPDIR/client.lua"
            ln -s "$out/share/magi/config" "$home/config/magi"
            (cd "$home" && isolated "$binary" doctor) > "$TMPDIR/doctor.txt"
            grep -q 'agent *config' "$TMPDIR/doctor.txt"
            grep -q 'spawn *builtin' "$TMPDIR/doctor.txt"
            test "$(ls "$out/bin")" = magi
            ${checkStatic "magi"}
            runHook postInstallCheck
          '';
        };
        casper = mkHead {
          pname = "casper";
          description = "The tooling interface: what a tool is, what it says, and what it shows";
          cargoBuildFlags = [
            "-p"
            "casper"
            "--bin"
            "casper"
          ];
          postInstall = ''
            mkdir -p "$out/share/casper"
            cp -r heads/casper/config "$out/share/casper/"
          '';
          installCheckPhase = ''
            runHook preInstallCheck
            binary="$out/bin/casper"
            home="$TMPDIR/home"
            mkdir -p "$home/run" "$home/config"
            chmod 700 "$home/run"
            cp -r "$out/share/casper/config" "$home/config/casper"
            chmod -R u+w "$home/config"
            env -i PATH="$PATH" HOME="$home" \
              XDG_CONFIG_HOME="$home/config" XDG_DATA_HOME="$home/data" \
              XDG_CACHE_HOME="$home/cache" XDG_STATE_HOME="$home/state" \
              XDG_RUNTIME_DIR="$home/run" \
              "$binary" verbs --json > "$TMPDIR/verbs.json"
            grep -q '^{"ok":true,"family":1,' "$TMPDIR/verbs.json"
            test "$(ls "$out/bin")" = casper
            ${checkStatic "casper"}
            runHook postInstallCheck
          '';
        };
        melchior = mkHead {
          pname = "melchior";
          description = "One agent talking to another: naming, finding, reaching and refusing";
          cargoBuildFlags = [
            "-p"
            "melchior"
            "--bin"
            "melchior"
          ];
          postInstall = ''
            mkdir -p "$out/share/melchior"
            cp -r heads/melchior/config heads/melchior/lua "$out/share/melchior/"
          '';
          installCheckPhase = ''
            runHook preInstallCheck
            binary="$out/bin/melchior"
            home="$TMPDIR/home"
            mkdir -p "$home/run"
            chmod 700 "$home/run"
            env -i PATH="$PATH" HOME="$home" \
              XDG_CONFIG_HOME="$home/config" XDG_DATA_HOME="$home/data" \
              XDG_CACHE_HOME="$home/cache" XDG_STATE_HOME="$home/state" \
              XDG_RUNTIME_DIR="$home/run" \
              "$binary" verbs --json > "$TMPDIR/verbs.json"
            grep -q '^{"ok":true,"family":1,' "$TMPDIR/verbs.json"
            test "$(ls "$out/bin")" = melchior
            ${checkStatic "melchior"}
            runHook postInstallCheck
          '';
        };
        balthasar = mkHead {
          pname = "balthasar";
          description = "Memory for agents";
          cargoBuildFlags = [
            "-p"
            "balthasar"
            "--bin"
            "balthasar"
          ];
          postInstall = ''
            mkdir -p "$out/share/balthasar"
            cp -r heads/balthasar/config "$out/share/balthasar/"
          '';
          installCheckPhase = ''
            runHook preInstallCheck
            binary="$out/bin/balthasar"
            home="$TMPDIR/home"
            mkdir -p "$home/run" "$home/tmp"
            chmod 700 "$home/run"
            env -i PATH="$PATH" HOME="$home" TMPDIR="$home/tmp" \
              XDG_CONFIG_HOME="$home/config" XDG_DATA_HOME="$home/data" \
              XDG_CACHE_HOME="$home/cache" XDG_STATE_HOME="$home/state" \
              XDG_RUNTIME_DIR="$home/run" \
              "$binary" verbs --json > "$TMPDIR/verbs.json"
            grep -q '^{"ok":true,"family":1,' "$TMPDIR/verbs.json"
            test "$(ls "$out/bin")" = balthasar
            ${checkStatic "balthasar"}
            runHook postInstallCheck
          '';
        };
        nerv = mkHead {
          pname = "magi-family";
          description = "A coding agent for Linux (magi, casper, melchior, balthasar)";
          mainProgram = "magi";
          cargoBuildFlags = [ "--bins" ];
          postInstall = ''
            mkdir -p "$out/share/magi" "$out/share/casper" "$out/share/melchior" "$out/share/balthasar"
            cp -r config "$out/share/magi/"
            cp -r heads/casper/config "$out/share/casper/"
            cp -r heads/melchior/config heads/melchior/lua "$out/share/melchior/"
            cp -r heads/balthasar/config "$out/share/balthasar/"
          '';
          installCheckPhase = ''
            runHook preInstallCheck
            for bin in magi casper melchior balthasar; do
              test -x "$out/bin/$bin"
            done
            ${checkStatic "magi"}
            ${checkStatic "casper"}
            ${checkStatic "melchior"}
            ${checkStatic "balthasar"}
            runHook postInstallCheck
          '';
        };
        mkApp = package: binaryName: {
          type = "app";
          program = "${package}/bin/${binaryName}";
          meta.description = "Run ${binaryName}";
        };
      in
      {
        packages = {
          default = nerv;
          inherit
            magi
            casper
            melchior
            balthasar
            nerv
            ;
        };

        apps = {
          default = mkApp nerv "magi";
          magi = mkApp magi "magi";
          casper = mkApp casper "casper";
          melchior = mkApp melchior "melchior";
          balthasar = mkApp balthasar "balthasar";
        };

        checks = {
          inherit
            magi
            casper
            melchior
            balthasar
            ;
        };

        devShells.default = pkgs.mkShell {
          packages = [
            devToolchain
            pkgs.bashInteractive
            pkgs.binutils
            pkgs.bubblewrap
            pkgs.cargo-machete
            pkgs.clang
            pkgs.git
            pkgs.git-cliff
            pkgs.mdbook
            pkgs.mold
            pkgs.pkg-config
          ];

          MUSL_CC = pkgs.pkgsMusl.stdenv.cc;
          MUSL_CLANG = pkgs.musl.dev;

          shellHook = ''
            if bwrap_bin=$(command -v bwrap 2>/dev/null); then
              if [ "$(stat -c %h "$bwrap_bin" 2>/dev/null || echo 1)" != "1" ]; then
                _magi_bwrap_dir="''${XDG_RUNTIME_DIR:-/tmp}/magi-dev-bwrap"
                mkdir -p "$_magi_bwrap_dir"
                if [ ! -f "$_magi_bwrap_dir/bwrap" ] || ! cmp -s "$bwrap_bin" "$_magi_bwrap_dir/bwrap"; then
                  rm -f "$_magi_bwrap_dir/bwrap"
                  cp "$bwrap_bin" "$_magi_bwrap_dir/bwrap"
                  chmod 555 "$_magi_bwrap_dir/bwrap"
                fi
                export PATH="$_magi_bwrap_dir:$PATH"
              fi
            fi
          '';
        };
      }
    );
}
