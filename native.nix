# yyjson for every platform the game ships on, cross-compiled with zig (which
# needs no Apple SDK for macOS)
{ runCommand, zig, yyjson }:
runCommand "shelly-mods-native" { nativeBuildInputs = [ zig ]; } ''
  export ZIG_GLOBAL_CACHE_DIR=$TMPDIR/zig-global ZIG_LOCAL_CACHE_DIR=$TMPDIR/zig-local
  build() {
    mkdir -p $out/$1
    zig cc -target $2 -O2 -shared -fPIC -o $out/$1/$3 \
      -DYYJSON_DISABLE_WRITER=1 -DYYJSON_DISABLE_INCR_READER=1 -DYYJSON_DISABLE_UTILS=1 \
      -DYYJSON_EXPORTS=1 \
      ${yyjson.src}/src/yyjson.c
    # import libs and debug info that zig puts next to a dll
    find $out/$1 -type f ! -name $3 -delete
  }
  # glibc 2.17 so it loads on anything
  build linux-x86_64 x86_64-linux-gnu.2.17 libyyjson.so
  build windows-x86_64 x86_64-windows-gnu yyjson.dll
  build macos-x86_64 x86_64-macos libyyjson.dylib
  build macos-aarch64 aarch64-macos libyyjson.dylib
  cp ${yyjson.src}/LICENSE $out/LICENSE.yyjson
''
