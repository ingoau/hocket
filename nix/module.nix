self: packagesAttr:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hocket;
in
{
  options.programs.hocket = {
    enable = lib.mkEnableOption "Hocket, a Navidrome client with multi-device playback";
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hocket;
      defaultText = lib.literalExpression "hocket.packages.\${pkgs.stdenv.hostPlatform.system}.hocket";
      description = "The Hocket package to install.";
    };
  };

  config = lib.mkIf cfg.enable (lib.setAttrByPath packagesAttr [ cfg.package ]);
}
