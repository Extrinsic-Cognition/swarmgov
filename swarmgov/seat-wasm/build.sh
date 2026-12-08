#!/bin/sh
# build.sh [out] · THE FLASK TAKES ITS SEAT: the seat's law as one WASM, no bindgen (src/doors.rs), the SwarmGov it speaks the one the client it is built
# against names (its PROGRAM_ID, baked in). By default the tree's own, into the mint door's folder (harmony-app/ui/intro/dyson-society/worker/
# swarmgov-seat.wasm, committed: the door's tests and seat-vector.json stand on it); `press build` builds a sitting's from the sitting's copy into the
# path it gives, and records its sha256. Its own target folder, offline and locked, nice 19; nothing runs after it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
house=$(cd "$here/../.." && pwd)
out=${1:-"$here/../../harmony-app/ui/intro/dyson-society/worker/swarmgov-seat.wasm"}
cd "$here"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=home --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$house=house" \
  CARGO_TARGET_DIR=./target CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" nice -n 19 cargo build --quiet --release --offline --locked --target wasm32-unknown-unknown
mkdir -p "$(dirname "$out")"
cp target/wasm32-unknown-unknown/release/swarmgov_seat.wasm "$out"
printf '%s bytes  sha256 %s  %s\n' "$(wc -c < "$out" | tr -d ' ')" "$(shasum -a 256 "$out" | cut -d' ' -f1)" "$out"
