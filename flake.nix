{
  inputs.beatblock-dissection.url = "git+https://git.uninsane.org/shelvacu/beatblock-dissection";

  outputs = { self, beatblock-dissection }:
  let
    system = "x86_64-linux";
    dissection = beatblock-dissection.legacyPackages.${system};
    pkgs = dissection.pkgs;
    native = pkgs.callPackage ./native.nix { };
    shelly-mods = pkgs.runCommand "shelly-mods" { } ''
      cp -r ${./shelly-mods} $out
      chmod u+w $out
      cp -r ${native} $out/native
    '';
  in
  {
    packages.${system} = {
      default = self.packages.${system}.beatblock;
      inherit native shelly-mods;
      beatblock = dissection.beatblock.modded.override { bbpMods = { inherit shelly-mods; }; };
    };
  };
}
