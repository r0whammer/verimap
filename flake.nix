{
  description = "VeriMap: Rust domain + Charon/Aeneas/Lean proofs + WASM/React/Cesium web client";

  # Applied with `nix develop --accept-flake-config` when the user is trusted
  # (single-user Nix, or the user listed in trusted-users). On a multi-user
  # daemon, restricted settings such as http2 are ignored unless they are in
  # the daemon's nix.conf; see docs/adr/0001-toolchain.md.
  nixConfig = {
    extra-substituters = [ "https://hacl.cachix.org" ];
    extra-trusted-public-keys = [
      "hacl.cachix.org-1:FzsZ2xsByOwKwIWNPII7yMOelJNDZ12mDAj3d1eGX0c="
    ];
    # cache.nixos.org is Fastly in front of S3. Parallel HTTP/2 downloads
    # often die with curl error 55 ("Failed sending data to the peer").
    # Nix then resumes at the byte offset it reached. If that offset equals
    # Content-Length, the CDN answers 416 and, without fallback, the whole
    # shell fails even though the object is intact. HTTP/1.1 avoids the
    # reset; fallback builds the path if a substitute still fails.
    http2 = false;
    fallback = true;
  };

  inputs = {
    # Proof toolchain: Aeneas, the Charon it locks, and Charon's Rust nightly.
    # proofs/lakefile.toml must require the same Aeneas rev (just init-proofs).
    aeneas.url = "github:AeneasVerif/aeneas";
    # General and web tooling (Node, pnpm, Playwright, wasm-bindgen-cli). Kept
    # separate from aeneas/nixpkgs so a proof-toolchain upgrade does not force
    # web tool changes; see docs/adr/0001-toolchain.md.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    {
      self,
      nixpkgs,
      aeneas,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system);
    in
    {
      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixfmt);

      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
          aeneasTools = aeneas.packages.${system};
          # The nightly Charon pins, from Charon's own rust-overlay: one
          # compiler for native code, WASM, and extraction. Charon's package
          # also carries rustc's internals for eight platforms (6 GB), which
          # only Charon needs, so take just the components used here.
          # `just toolchain-check` compares the two compilers.
          charon = aeneas.inputs.charon;
          rustBin =
            (import nixpkgs {
              inherit system;
              overlays = [ (import charon.inputs.rust-overlay) ];
            }).rust-bin;
          rustDate = pkgs.lib.removePrefix "nightly-" (pkgs.lib.importTOML "${charon}/rust-toolchain")
          .toolchain.channel;
          rustToolchain =
            extensions:
            rustBin.nightly.${rustDate}.minimal.override {
              extensions = [
                "clippy"
                "rustfmt"
                # llvm-profdata and llvm-cov for `just coverage`.
                "llvm-tools"
              ]
              ++ extensions;
              targets = [ "wasm32-unknown-unknown" ];
            };
          # Must equal the `wasm-bindgen` crate version in Cargo.lock
          # (checked by `just toolchain-check`).
          wasmBindgenCli = pkgs.wasm-bindgen-cli_0_2_126;
          # Must equal the `@playwright/test` version in web/package.json.
          playwrightBrowsers = pkgs.playwright-driver.browsers.override {
            withFirefox = true;
            withWebkit = true;
          };

          # What each shell adds. CI jobs enter the smallest one that has
          # their tools; `default` has everything `just verify` needs.
          common = [
            pkgs.git
            pkgs.just
            pkgs.jq
            # Gate scripts (standard library only).
            pkgs.python3
          ];
          code = common ++ [
            wasmBindgenCli
            pkgs.nodejs_24
            pkgs.pnpm_10
            pkgs.mdbook
            pkgs.nixfmt
            pkgs.pkg-config
          ];
          codeEnv = {
            VERIMAP_WASM_BINDGEN_VERSION = wasmBindgenCli.version;
            VERIMAP_PLAYWRIGHT_VERSION = pkgs.playwright-driver.version;
            PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1";
            PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS = "true";
          };
          browser = [
            # Keep the software GL stack scoped to the browser tests.
            (pkgs.writeShellScriptBin "verimap-xvfb" ''
              export LIBGL_ALWAYS_SOFTWARE=1
              export LIBGL_DRIVERS_PATH=${pkgs.mesa}/lib/dri
              export __EGL_VENDOR_LIBRARY_FILENAMES=${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json
              export LD_LIBRARY_PATH=${
                pkgs.lib.makeLibraryPath [
                  pkgs.libglvnd
                  pkgs.mesa
                ]
              }
              exec ${pkgs.xvfb-run}/bin/xvfb-run -a "$@"
            '')
          ];
          browserEnv = {
            PLAYWRIGHT_BROWSERS_PATH = playwrightBrowsers;
          };
          # The aeneas program alone. Its package also refers to every OCaml
          # library it was built with (3 GB).
          aeneasProgram = pkgs.runCommand "aeneas-program" { } ''
            install -D ${aeneasTools.aeneas}/bin/aeneas $out/bin/aeneas
          '';
          proofs = common ++ [
            aeneasProgram
            aeneasTools.charon
            pkgs.elan
          ];
          proofsEnv = {
            AENEAS_SOURCE = aeneas.outPath;
            # Locked Git revision of Aeneas; proofs/lakefile.toml must pin the same rev.
            AENEAS_REV = aeneas.rev;
          };
        in
        {
          # CI: Rust and web checks without a browser.
          code = pkgs.mkShell (codeEnv // { packages = code ++ [ (rustToolchain [ ]) ]; });

          # CI: browser tests.
          browser = pkgs.mkShell (
            codeEnv // browserEnv // { packages = code ++ browser ++ [ (rustToolchain [ ]) ]; }
          );

          # CI: model extraction and Lean proofs. Charon runs its own copy of
          # Rust; the other is here so the two can be compared.
          proofs = pkgs.mkShell (proofsEnv // { packages = proofs ++ [ (rustToolchain [ ]) ]; });

          default = pkgs.mkShell (
            codeEnv
            // browserEnv
            // proofsEnv
            // {
              packages =
                code
                ++ browser
                ++ proofs
                ++ [
                  (rustToolchain [
                    "rust-analyzer"
                    "rust-src"
                  ])
                  pkgs.watchexec
                ];
              # On stderr, so `nix develop --command ...` output stays clean.
              shellHook = ''
                echo "VeriMap dev shell: Rust $(rustc --version | cut -d' ' -f2-) / Charon / Aeneas / Node $(node --version) / pnpm $(pnpm --version)" >&2
                echo "Aeneas rev: $AENEAS_REV (Lean version pinned in proofs/lean-toolchain)" >&2
              '';
            }
          );
        }
      );
    };
}
