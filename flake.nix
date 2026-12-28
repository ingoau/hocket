{
  description = "Hocket: a Navidrome client with multi-device playback";

  inputs = {
    nixpkgs.url = "https://channels.nixos.org/nixpkgs-unstable/nixexprs.tar.zst";
  };

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      version = (lib.importTOML ./Cargo.toml).workspace.package.version;

      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./crates
        ];
      };
      desktopSrc = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./crates
          ./desktop
        ];
      };

      mkCrate =
        pkgs:
        {
          pname,
          description,
          doCheck ? false,
          extra ? { },
        }:
        pkgs.rustPlatform.buildRustPackage (
          {
            inherit
              pname
              version
              src
              doCheck
              ;
            cargoLock.lockFile = ./Cargo.lock;
            nativeBuildInputs = [ pkgs.pkg-config ];
            cargoBuildFlags = [
              "-p"
              pname
            ];
            cargoTestFlags = [
              "-p"
              pname
            ];
            meta = {
              inherit description;
              homepage = "https://github.com/ingoau/hocket";
              license = lib.licenses.agpl3Only;
              mainProgram = pname;
            };
          }
          // extra
        );
    in
    {
      packages = forAllSystems (
        pkgs:
        {
          hocket-coordinator = mkCrate pkgs {
            pname = "hocket-coordinator";
            description = "Headless Hocket coordinator: relay and replica for Connect sessions";
            extra.postInstall = ''
              install -Dm644 crates/hocket-core/src/automix/analysis/NOTICE \
                $out/share/doc/hocket-coordinator/NOTICE
            '';
          };
          hocket-mixlab = mkCrate pkgs {
            pname = "hocket-mixlab";
            description = "AutoMix lab: analyse files, plan and render transitions";
          };
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux (rec {
          hocket = pkgs.callPackage ./nix/hocket-desktop.nix {
            inherit version;
            src = desktopSrc;
          };
          default = hocket;
        })
      );

      overlays.default =
        final: _prev: removeAttrs (self.packages.${final.stdenv.hostPlatform.system} or { }) [ "default" ];

      nixosModules.default = import ./nix/module.nix self [
        "environment"
        "systemPackages"
      ];
      homeModules.default = import ./nix/module.nix self [
        "home"
        "packages"
      ];

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.hocket-coordinator ];
          packages =
            with pkgs;
            [
              cargo
              rustc
              rustfmt
              clippy
              rust-analyzer
              pkg-config
              typeshare
              nodejs_22
              pnpm_10
            ]
            ++ lib.optional stdenv.hostPlatform.isLinux alsa-lib;
          RUST_SRC_PATH = pkgs.rustPlatform.rustLibSrc;
          env = lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            ELECTRON_SKIP_BINARY_DOWNLOAD = "1";
            ELECTRON_OVERRIDE_DIST_PATH = "${pkgs.electron_45}/bin";
            ALSA_PLUGIN_DIR = "${self.packages.${pkgs.stdenv.hostPlatform.system}.hocket.alsaPluginDir}";
          };
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
