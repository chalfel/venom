#!/bin/bash
# Runs the unit tests and the socket tests with rustc. See shim/build.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
out=build/shim
./shim/build.sh "$out" > /dev/null
rustc --edition 2024 -C opt-level=1 --test --crate-name venom --extern coil="$out/libcoil.rlib" \
    "$out/src/lib.rs" -o "$out/unit"
"$out/unit" --quiet
python3 tests/integration.py "$out/hello"
