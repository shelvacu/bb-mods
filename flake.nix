{
  inputs.beatblock-dissection.url = "git+https://git.uninsane.org/shelvacu/beatblock-dissection";

  outputs = { self, beatblock-dissection }:
  let
    system = "x86_64-linux";
    dissection = beatblock-dissection.legacyPackages.${system};
    pkgs = dissection.pkgs;
    native = pkgs.callPackage ./native.nix { };
    shelly-mod = pkgs.runCommand "shelly-mod" { } ''
      cp -r ${./shelly-mod} $out
      chmod u+w $out
      cp -r ${native} $out/native
    '';
  in
  {
    packages.${system} = {
      default = self.packages.${system}.beatblock;
      inherit native shelly-mod;
      beatblock = dissection.beatblock.modded.override { bbpMods = { inherit shelly-mod; }; };
      chart-editor = pkgs.callPackage ./chart-editor { };
    };
    devShells.${system}.chart-editor = pkgs.mkShell {
      inputsFrom = [ self.packages.${system}.chart-editor ];
      packages = [ pkgs.rust-analyzer pkgs.clippy pkgs.rustfmt ];
    };
  };
}
