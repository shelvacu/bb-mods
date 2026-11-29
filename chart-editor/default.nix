{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  libglvnd,
  alsa-lib,
}:
rustPlatform.buildRustPackage {
  pname = "bb-chart-editor";
  version = "0.1.0";
  # the remote-editor.lua is for a test that checks both sides' PROTO
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./src
      ../shelly-mod/features/remote-editor.lua
    ];
  };
  sourceRoot = "source/chart-editor";
  cargoLock.lockFile = ./Cargo.lock;
  nativeBuildInputs = [ pkg-config wrapGAppsHook4 ];
  buildInputs = [ gtk4 libglvnd alsa-lib ];
  # loaded with dlopen for GL function pointers
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath [ libglvnd ]} $out/bin/.bb-chart-editor-wrapped
  '';
  meta.mainProgram = "bb-chart-editor";
}
