#!/bin/sh
# Builds KoukeDrop's two programs that are not Rust of the workspace into the folder given, as
# install.sh and CI both build them: OWL, the AWDL link AirDrop runs over, from third_party/owl,
# as nekoland-owl, and the Quick Share engine, quickshare/ on rquickshare's library, as
# nekoland-koukedrop-quickshare.
set -e
out=$(cd "$1" && pwd)
src=$(cd "$(dirname "$0")/.." && pwd)
cargo=${CARGO:-cargo}
[ -x "$HOME/.cargo/bin/cargo" ] && [ -z "${CARGO:-}" ] && cargo=$HOME/.cargo/bin/cargo

build=$out/owl-build
cmake -S "$src/third_party/owl" -B "$build" -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build "$build" --target owl --parallel >/dev/null
cp "$build/daemon/owl" "$out/nekoland-owl"

"$cargo" build --release --locked --manifest-path "$src/quickshare/Cargo.toml" --target-dir "$out/quickshare"
cp "$out/quickshare/release/koukedrop-quickshare" "$out/nekoland-koukedrop-quickshare"
