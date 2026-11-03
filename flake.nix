{
  inputs.beatblock-dissection.url = "git+https://git.uninsane.org/shelvacu/beatblock-dissection";

  outputs = { self, beatblock-dissection }:
  let
    system = "x86_64-linux";
    dissection = beatblock-dissection.legacyPackages.${system};
    inherit (dissection.pkgs) lib;
    mods = lib.pipe (builtins.readDir ./.) [
      (lib.filterAttrs (name: type: type == "directory" && builtins.pathExists ./${name}/mod.json))
      (builtins.mapAttrs (name: _: builtins.path {
        path = ./${name};
        name = "beatblock-mod-${name}";
      }))
    ];
  in
  {
    packages.${system} = {
      default = self.packages.${system}.beatblock;
      beatblock = dissection.beatblock.modded.override { bbpMods = mods; };
    };
  };
}
