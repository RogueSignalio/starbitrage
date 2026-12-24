#!/usr/bin/env bash
# TC-120-018 (#120 3A) [SEAM]: --uninstall stops/disables and REMOVES
# sbd.service AND sbd.service.d/ permanently (no override hook), calls
# daemon-reload, removes the install prefix, and PRESERVES the user data
# (~/.starbitrage/*) and the keystore.pass.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# First: a full install so an installed state exists.
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# User data written after install (simulating a live node).
mkdir -p "$FAKE_HOME/.starbitrage"
printf 'data\n' > "$FAKE_HOME/.starbitrage/config.toml"
printf 'keyfile\n' > "$FAKE_HOME/.starbitrage/node_keyfile.json"
printf 'db\n' > "$FAKE_HOME/.starbitrage/starbitrage.db"
PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
PASS_BEFORE=$(cat "$PASS_FILE")

: > "$SYSTEMCTL_LOG"
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --uninstall --prefix="$T/usr" >"$FAKE_HOME/uninstall.out" 2>&1

UNIT="$FAKE_HOME/.config/systemd/user/sbd.service"
DROPIN_DIR="$FAKE_HOME/.config/systemd/user/sbd.service.d"
[ ! -e "$UNIT" ] || { echo "FAIL: sbd.service still present"; exit 1; }
[ ! -e "$DROPIN_DIR" ] || { echo "FAIL: sbd.service.d/ still present (permanent cleanup)"; exit 1; }
grep -q '^systemctl --user stop sbd.service' "$SYSTEMCTL_LOG" || { echo "FAIL: service not stopped"; exit 1; }
grep -q '^systemctl --user disable sbd.service' "$SYSTEMCTL_LOG" || { echo "FAIL: service not disabled"; exit 1; }
grep -q '^systemctl --user daemon-reload' "$SYSTEMCTL_LOG" || { echo "FAIL: daemon-reload missing"; exit 1; }
[ ! -e "$T/usr/bin/sb" ] || { echo "FAIL: prefix binary not removed"; exit 1; }

# Data preserved.
[ -f "$FAKE_HOME/.starbitrage/config.toml" ] || { echo "FAIL: config.toml removed"; exit 1; }
[ -f "$FAKE_HOME/.starbitrage/node_keyfile.json" ] || { echo "FAIL: keyfile removed"; exit 1; }
[ -f "$FAKE_HOME/.starbitrage/starbitrage.db" ] || { echo "FAIL: db removed"; exit 1; }
[ "$(cat "$PASS_FILE")" = "$PASS_BEFORE" ] || { echo "FAIL: keystore.pass changed"; exit 1; }

echo "PASS: TC-120-018"