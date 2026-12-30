{
  lib,
  stdenv,
  src,
  version,
  rustPlatform,
  cargo,
  rustc,
  nodejs_22,
  pnpm_10,
  fetchPnpmDeps,
  buildNpmPackage,
  importNpmLock,
  pnpmConfigHook,
  typeshare,
  pkg-config,
  alsa-lib,
  alsa-plugins,
  pipewire,
  symlinkJoin,
  electron_45,
  makeWrapper,
  copyDesktopItems,
  makeDesktopItem,
}:

let
  # pnpm's offline install skips git dependency prepare scripts. Build the
  # same SDK revision separately from its own locked npm dependencies.
  errataRev = lib.removePrefix "github:ingoau/errata#" (lib.importJSON ../desktop/package.json).dependencies.errata-sdk;
  errataSrc = builtins.fetchTarball {
    url = "https://codeload.github.com/ingoau/errata/tar.gz/${errataRev}";
    sha256 = "sha256-SRwCCEba+P9UjUCbyniz0m0dp5X346px8p2edM+NAKM=";
  };
  errata = buildNpmPackage {
    pname = "errata-sdk";
    version = errataRev;
    src = errataSrc;
    npmDeps = importNpmLock { npmRoot = errataSrc; };
    npmConfigHook = importNpmLock.npmConfigHook;
    installPhase = ''
      mkdir -p "$out"
      cp -r dist package.json "$out/"
    '';
  };

  # ALSA searches a single directory, even when the host supplies the PCM config.
  alsaPluginDir = symlinkJoin {
    name = "hocket-alsa-plugins";
    paths = [
      "${pipewire}/lib/alsa-lib"
      "${alsa-plugins}/lib/alsa-lib"
    ];
  };
in
stdenv.mkDerivation (finalAttrs: {
  pname = "hocket";
  inherit version src;

  cargoDeps = rustPlatform.importCargoLock { lockFile = ../Cargo.lock; };

  pnpmRoot = "desktop";
  pnpmDeps = fetchPnpmDeps {
    inherit (finalAttrs) pname version;
    src = "${src}/desktop";
    pnpm = pnpm_10;
    fetcherVersion = 5;
    hash = "sha256-8jmzOjgoPO9GJm8PveCI6RmEaJDK7jlrtzYECiWSQ5I=";
  };

  nativeBuildInputs = [
    rustPlatform.cargoSetupHook
    cargo
    rustc
    nodejs_22
    pnpm_10
    pnpmConfigHook
    typeshare
    pkg-config
    makeWrapper
    copyDesktopItems
  ];
  buildInputs = [ alsa-lib ];

  env.ELECTRON_SKIP_BINARY_DOWNLOAD = "1";

  buildPhase = ''
    runHook preBuild
    cd desktop
    ln -sfnT ${errata} node_modules/errata-sdk
    node scripts/gen.mjs
    pnpm build
    cd ..
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall

    app=$out/share/hocket
    mkdir -p $app/native
    cp -r desktop/out desktop/package.json desktop/LICENSE $app/
    find "$app/out" -type f -name '*.map' -delete
    cp desktop/native/index.js desktop/native/*.node $app/native/
    install -Dm644 crates/hocket-core/src/automix/analysis/NOTICE \
      $out/share/doc/hocket/NOTICE

    # The executable is still named electron. Require the native core as in other releases.
    makeWrapper ${lib.getExe electron_45} $out/bin/hocket \
      --set ELECTRON_FORCE_IS_PACKAGED 1 \
      --set-default ALSA_PLUGIN_DIR ${alsaPluginDir} \
      --add-flags $app \
      --add-flags "\''${NIXOS_OZONE_WL:+\''${WAYLAND_DISPLAY:+--ozone-platform-hint=auto --enable-features=WaylandWindowDecorations --enable-wayland-ime=true}}" \
      --inherit-argv0

    for size in 16 24 32 48 64 128 256 512; do
      install -Dm644 desktop/build/icons/''${size}x''${size}.png \
        $out/share/icons/hicolor/''${size}x''${size}/apps/hocket.png
    done
    install -Dm644 desktop/build/icon.svg $out/share/icons/hicolor/scalable/apps/hocket.svg

    runHook postInstall
  '';

  passthru = { inherit alsaPluginDir; };

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    test -f ${alsaPluginDir}/libasound_module_pcm_pipewire.so
    test -f ${alsaPluginDir}/libasound_module_pcm_pulse.so
    node -e 'console.log(require(process.argv[1]).apiSchemaVersion())' "$out/share/hocket/native/index.js"
    runHook postInstallCheck
  '';

  desktopItems = [
    (makeDesktopItem {
      name = "hocket";
      desktopName = "Hocket";
      comment = "Navidrome client with multi-device playback";
      exec = "hocket %U";
      icon = "hocket";
      startupWMClass = "hocket";
      categories = [
        "AudioVideo"
        "Audio"
        "Player"
      ];
      mimeTypes = [ "x-scheme-handler/hocket" ];
    })
  ];

  meta = {
    description = "Navidrome client with multi-device playback";
    homepage = "https://github.com/ingoau/hocket";
    license = lib.licenses.agpl3Only;
    mainProgram = "hocket";
    platforms = lib.platforms.linux;
  };
})
