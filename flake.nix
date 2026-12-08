{
  description = "magi, and its Rust development shell";

  nixConfig = {
    extra-substituters = [ "https://cache.bresilla.com/bresilla" ];
    extra-trusted-public-keys = [
      "bresilla:zsecaZYIrjCJQS4AuGPmEVU5PRkiMmB/Mds3KaCzTvE="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs?rev=4c1018dae018162ec878d42fec712642d214fdfa";
    flake-utils.url = "github:numtide/flake-utils";
    nixgl.url = "github:nix-community/nixGL";
    # A toolchain with targets we can choose. nixpkgs' `rustc` ships the host target and
    # nothing else, so `--target x86_64-unknown-linux-musl` fails on a missing `core` — which
    # made `make build` fall back to glibc and quietly stop producing the static binary it
    # exists to produce.
    rust-overlay.url = "github:oxalica/rust-overlay";
    rust-overlay.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    { nixpkgs, flake-utils, nixgl, rust-overlay, ... }:
    let
      manifest = builtins.fromTOML (builtins.readFile ./Cargo.toml);

      # Static (musl) binaries built from the unified workspace, with shipped configs.
      packaged = flake-utils.lib.eachSystem [ "x86_64-linux" "aarch64-linux" ] (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          lib = pkgs.lib;
          toolchain =
            (rust-overlay.lib.mkRustBin { } pkgs.pkgsStatic.buildPackages).stable."1.96.0".minimal;
          rustPlatform = pkgs.pkgsStatic.makeRustPlatform {
            cargo = toolchain;
            rustc = toolchain;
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
          mkHead = { pname, cargoBuildFlags, postInstall, installCheckPhase, description, mainProgram ? pname }:
            rustPlatform.buildRustPackage {
              inherit pname cargoBuildFlags postInstall installCheckPhase;
              inherit (manifest.workspace.package) version;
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
                homepage = "https://github.com/ai-nerv/magi";
                license = lib.licenses.mit;
                platforms = [ "x86_64-linux" "aarch64-linux" ];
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
            cargoBuildFlags = [ "-p" "magi-cli" "--bin" "magi" ];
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
            cargoBuildFlags = [ "-p" "casper" "--bin" "casper" ];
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
            cargoBuildFlags = [ "-p" "melchior" "--bin" "melchior" ];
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
            cargoBuildFlags = [ "-p" "balthasar" "--bin" "balthasar" ];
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
          app = {
            type = "app";
            program = "${nerv}/bin/magi";
            meta.description = "Run magi";
          };
        in
        {
          packages = {
            default = nerv;
            inherit magi casper melchior balthasar nerv;
          };
          apps = {
            default = app;
            magi = app;
          };
          checks = {
            inherit nerv;
          };
        }
      );
    in
    nixpkgs.lib.recursiveUpdate packaged
    (flake-utils.lib.eachDefaultSystem (
      system:
      let
        overlays = [
          (import rust-overlay)
          (final: prev: {
            xorg = prev.xorg // {
              libX11 = final.libx11;
              libxcb = final.libxcb;
              libxshmfence = final.libxshmfence;
            };
          })
        ];

        pkgs = import nixpkgs {
          inherit system overlays;
          config = {
            allowUnfree = true;
            nvidia.acceptLicense = true;
          };
        };

        # Pinned to the version the shell already had, so this change adds a target and
        # nothing else: a newer rustc brings newer clippy lints, and `make verify` denies
        # warnings. Raise it deliberately, not as a side effect of wanting musl.
        rustToolchain = pkgs.rust-bin.stable."1.96.0".default.override {
          extensions = [ "rust-src" "rust-analyzer" "clippy" "rustfmt" ];
          targets = [ "x86_64-unknown-linux-musl" ];
        };

        nvidiaVersion = builtins.getEnv "NVIDIA_VERSION";
        hasNvidia = nvidiaVersion != "";

        nixglPkgs = import "${nixgl}/default.nix" ({
          inherit pkgs;
        } // pkgs.lib.optionalAttrs hasNvidia {
          inherit nvidiaVersion;
          nvidiaHash = null;
        });

        nixGLTarget =
          if hasNvidia
          then "${nixglPkgs.nixGLNvidia}/bin/nixGLNvidia-${nvidiaVersion}"
          else "${nixglPkgs.nixGLIntel}/bin/nixGLIntel";
        nixVulkanTarget =
          if hasNvidia
          then "${nixglPkgs.nixVulkanNvidia}/bin/nixVulkanNvidia-${nvidiaVersion}"
          else "${nixglPkgs.nixVulkanIntel}/bin/nixVulkanIntel";

        nixGLAlias = pkgs.runCommand "nixGL" { } ''
          mkdir -p $out/bin
          ln -s ${nixGLTarget} $out/bin/nixGL
        '';
        nixVulkanAlias = pkgs.runCommand "nixVulkan" { } ''
          mkdir -p $out/bin
          ln -s ${nixVulkanTarget} $out/bin/nixVulkan
        '';

        guiLibs = with pkgs; [
          alsa-lib
          udev
          vulkan-loader
          libxkbcommon
          wayland
          libx11
          libxcursor
          libxi
          libxrandr
        ];
      in
      {
        devShells.default = pkgs.mkShell {
          packages = [
            rustToolchain
            pkgs.git-cliff
            # Reads every manifest against its own sources, so a dependency nothing uses is a
            # failure rather than a line somebody eventually notices. See the note in
            # `Cargo.toml` for why this and not `unused_crate_dependencies`.
            pkgs.cargo-machete
            # The dependency policy in `deny.toml`, and the advisory database against the lockfile.
            pkgs.cargo-deny
            pkgs.cargo-audit
            pkgs.clang
            pkgs.mold
            pkgs.pkg-config
            pkgs.bubblewrap

          # Graphics wrappers and the libraries a windowed program needs, on x86_64 only.
          #
          # nixGL pulls `pkgsi686Linux` for its 32-bit loaders, which does not exist on aarch64 —
          # so a shell that asked for it unconditionally could not be *evaluated* there at all,
          # let alone entered. That made `nix develop` fail on the arm64 release runner with
          # "i686 Linux package set can only be used with the x86 family", which took the amd64
          # leg down with it and produced no binary for either.
          #
          # None of it is needed to build: this is for running something that draws, on a
          # machine whose driver needs wrapping.
          ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isx86_64 ([
            nixGLAlias
            nixVulkanAlias
            nixglPkgs.nixGLIntel
            nixglPkgs.nixVulkanIntel
          ] ++ pkgs.lib.optionals hasNvidia [
            nixglPkgs.nixGLNvidia
            nixglPkgs.nixVulkanNvidia
          ] ++ guiLibs);

          # A musl toolchain for the static build, handed over as a path rather than a package.
          # As a package its headers land on the default search path, and an ordinary build then
          # compiles against musl while linking against glibc -- which succeeds without a word and
          # crashes at startup. Only the static build is given it: .make.lua reads MUSL_CC.
          # gcc targeting musl, which is the only one of the two that has a C++ standard library.
          MUSL_CC = pkgs.pkgsMusl.stdenv.cc;
          # musl-clang: the host clang, pointed at musl's headers and libs. C only -- it has no
          # libstdc++, so a C++ build against it fails on the first #include <string>.
          MUSL_CLANG = pkgs.musl.dev;

          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath guiLibs;
          WGPU_VALIDATION = "0";
          WGPU_DEBUG = "0";

          # On NixOS with auto-optimise-store, /nix/store/.../bin/bwrap has nlink=2 via
          # /nix/store/.links. Stage a read-only nlink=1 copy so older casper binaries still
          # accept the devShell launcher without disabling the jail.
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
    ));
}
