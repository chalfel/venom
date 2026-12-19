#!/bin/bash
# Builds the framework and examples/hello with rustc, over shim/linux.rs.
# This is for testing the logic on Linux; the real build is Rattle's.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-build/shim}
rm -rf "$out" && mkdir -p "$out/src"
cp src/*.rs shim/linux.rs "$out/src/"
sed -i 's/use std::os::linux;/use crate::linux;/' "$out/src/sys.rs"
echo 'mod linux;' >> "$out/src/lib.rs"
rustc --edition 2024 -C opt-level=3 -C target-cpu=native --crate-type rlib --crate-name venom \
    "$out/src/lib.rs" -o "$out/libvenom.rlib"
rustc --edition 2024 -C opt-level=3 -C target-cpu=native --extern venom="$out/libvenom.rlib" \
    examples/hello/src/main.rs -o "$out/hello"
echo "$out/hello"
