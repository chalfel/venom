#!/bin/bash
# Builds the framework and examples/hello with rustc, over coil's libc shim
# and shim/signals.rs. This is for testing the logic on Linux; the real build
# is Rattle's. It needs a checkout of https://github.com/chalfel/coil, which
# is ../coil unless COIL says otherwise.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-build/shim}
coil=${COIL:-../coil}
"$coil/shim/build.sh" > /dev/null
rm -rf "$out" && mkdir -p "$out/src"
cp src/*.rs "$out/src/"
cp shim/signals.rs "$out/src/signals.rs"
cp "$coil/build/shim/libcoil.rlib" "$out/"
rustc --edition 2024 -C opt-level=3 -C target-cpu=native --crate-type rlib --crate-name venom \
    --extern coil="$out/libcoil.rlib" "$out/src/lib.rs" -o "$out/libvenom.rlib"
rustc --edition 2024 -C opt-level=3 -C target-cpu=native --extern venom="$out/libvenom.rlib" \
    -L "$out" examples/hello/src/main.rs -o "$out/hello"
echo "$out/hello"
