#!/usr/bin/env bash
# TC-88-016: pre-upgrade systemctl stop happens strictly before daemon-reload and
# start (the permanent #120 3A pre-upgrade stop).
# Derivation: AC§88 consistency requirement (data dir quiescent for the swap).
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Simulate active sbd.
touch "$FAKE_HOME/sbd-active"

mkdir -p "$FAKE_HOME/.starbitrage"
printf '{"peer_id":"old"}\n' > "$FAKE_HOME/.starbitrage/node_keyfile.json"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# systemctl log order: the pre-upgrade stop must appear strictly before
# daemon-reload / start.
STOP_LINE=$(grep -n '^systemctl --user stop' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
RELOAD_LINE=$(grep -n '^systemctl --user daemon-reload' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
START_LINE=$(grep -n '^systemctl --user start' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)

[ -n "$STOP_LINE" ] || { echo "FAIL: stop was not called"; exit 1; }
[ -n "$RELOAD_LINE" ] || { echo "FAIL: daemon-reload was not called"; exit 1; }
[ -n "$START_LINE" ] || { echo "FAIL: start was not called"; exit 1; }
[ "$STOP_LINE" -lt "$RELOAD_LINE" ] || { echo "FAIL: stop not before daemon-reload"; exit 1; }
[ "$STOP_LINE" -lt "$START_LINE" ] || { echo "FAIL: stop not before start"; exit 1; }

echo "PASS: TC-88-016"
