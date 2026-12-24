#!/usr/bin/env bash
# TC-88-003: Fresh install creates the systemd drop-in pointing at keystore.pass.
# Derivation: AC§88 "drop-in ... Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=<path>".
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
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

DROPIN="$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"
[ -f "$DROPIN" ] || { echo "FAIL: drop-in not created"; exit 1; }
grep -q '^\[Service\]' "$DROPIN" || { echo "FAIL: drop-in missing [Service] section"; exit 1; }
grep -qE '^Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=' "$DROPIN" || { echo "FAIL: drop-in missing PASSPHRASE_FILE line"; exit 1; }

# Path must be absolute and point at the created file.
DROPIN_PATH=$(grep '^Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=' "$DROPIN" | sed 's/^Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=//')
[ -f "$DROPIN_PATH" ] || { echo "FAIL: drop-in points at missing file $DROPIN_PATH"; exit 1; }

echo "PASS: TC-88-003"
