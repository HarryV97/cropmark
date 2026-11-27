#!/bin/sh
# Builds the Wine-only shim next to the debug and release binaries.
set -e
here=$(dirname "$0")
for profile in debug release; do
    out="$here/../../target/x86_64-pc-windows-gnu/$profile"
    [ -d "$out" ] || continue
    x86_64-w64-mingw32-gcc -shared -O1 -o "$out/bcryptprimitives.dll" "$here/bcryptprimitives.c" -Wl,--kill-at
    echo "built $out/bcryptprimitives.dll"
done
