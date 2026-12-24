#!/usr/bin/env bash
# TC-88-004: The generated passphrase value is never printed.
# Derivation: AC§88 "never printed".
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

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/install.out" 2>&1

PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
PASS_CONTENT=$(cat "$PASS_FILE")
[ -n "$PASS_CONTENT" ] || { echo "FAIL: keystore.pass is empty"; exit 1; }

if grep -qF "$PASS_CONTENT" "$FAKE_HOME/install.out"; then
    echo "FAIL: passphrase was printed to installer output"
    exit 1
fi

echo "PASS: TC-88-004"
