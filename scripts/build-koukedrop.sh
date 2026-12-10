#!/bin/sh
# Builds KoukeDrop's programs that are not Rust of the workspace into the folder given, as
# install.sh and CI both build them: owly, what AirDrop runs on, from third_party/owly, as
# nekoland-owly (its CLI, which the AirDrop engine runs) and nekoland-owlyd (its radio
# service), and the Quick Share engine, crates/quickshare on rquickshare's library, as
# nekoland-koukedrop-quickshare.
set -e
out=$(cd "$1" && pwd)
src=$(cd "$(dirname "$0")/.." && pwd)
cargo=${CARGO:-cargo}
[ -x "$HOME/.cargo/bin/cargo" ] && [ -z "${CARGO:-}" ] && cargo=$HOME/.cargo/bin/cargo

"$cargo" build --release --locked --manifest-path "$src/third_party/owly/Cargo.toml" -p owlyd -p owly-cli \
    --target-dir "$out/owly"
cp "$out/owly/release/owly" "$out/nekoland-owly"
cp "$out/owly/release/owlyd" "$out/nekoland-owlyd"

"$cargo" build --release --locked --manifest-path "$src/crates/quickshare/Cargo.toml" --target-dir "$out/quickshare"
cp "$out/quickshare/release/koukedrop-quickshare" "$out/nekoland-koukedrop-quickshare"
