# Hocket with Nix

The desktop package supports x86_64 and aarch64 Linux. From a checkout with
flakes enabled, run `nix run .#hocket` to launch it or `nix build` to build
`result/bin/hocket`. The coordinator and MixLab also support Apple Silicon
macOS. Build those with `nix build .#hocket-coordinator` or
`nix build .#hocket-mixlab`.

## NixOS and Home Manager

Add Hocket to your configuration flake and include `hocket` in the arguments
to `outputs`.

```nix
inputs.hocket.url = "github:ingoau/hocket";
```

For NixOS, add these entries to the `modules` list in `nixpkgs.lib.nixosSystem`.

```nix
modules = [
  hocket.nixosModules.default
  { programs.hocket.enable = true; }
];
```

For Home Manager on Linux, use the following in the Home Manager module list
instead. This also works in a user's `imports` list when `hocket` is in scope.

```nix
modules = [
  hocket.homeModules.default
  { programs.hocket.enable = true; }
];
```

## Development

Run `nix develop` at the repository root, then follow the
[desktop build instructions](../desktop/README.md#build-run-test). On Linux
the shell uses Nix's Electron and includes ALSA plugins for PipeWire and
PulseAudio. Without flakes, use `nix-shell` for the shell and `nix-build` for
the Linux desktop package.

When changing desktop dependencies, check the pnpm store hash with
`nix build --no-link .#hocket.pnpmDeps`. If you already have the old store
cached, temporarily set the `fetchPnpmDeps` hash in
[`nix/hocket-desktop.nix`](../nix/hocket-desktop.nix) to `lib.fakeHash` first.
Copy the reported `got:` hash into that field and run `nix build .#hocket`.
Commit any hash change alongside the lockfile.
