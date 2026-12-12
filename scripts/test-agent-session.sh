#!/bin/sh
# Run the two integration fixtures without connecting to the user's display or accessibility bus.
set -eu
cd "$(dirname "$0")/.."
runtime=$(mktemp -d)
trap 'rm -rf "$runtime"' EXIT
cargo test --locked -p nekoland --no-run --message-format=json > "$runtime/build.jsonl"
binary=$(python3 - "$runtime/build.jsonl" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    item = json.loads(line)
    if item.get("executable") and item["target"]["name"] == "nekoland" and item["profile"]["test"]:
        print(item["executable"])
        break
else:
    sys.exit("Missing nekoland test binary")
PY
)
unset WAYLAND_DISPLAY AT_SPI_BUS_ADDRESS NEKOLAND_SOCKET NEKOLAND_AGENT_SOCKET
export HOME="$runtime" XDG_RUNTIME_DIR="$runtime" GDK_BACKEND=x11 GTK_A11Y=atspi GSK_RENDERER=cairo
dbus-run-session -- xvfb-run -a sh -eu -c '
    export AT_SPI_BUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS"
    /usr/libexec/at-spi2-registryd &
    registry=$!
    trap "kill $registry 2>/dev/null || true" EXIT
    "$1" protocols::agent --ignored --test-threads=1
' sh "$binary"
