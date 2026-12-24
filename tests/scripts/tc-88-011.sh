#!/usr/bin/env bash
# TC-88-011: Existing ~/.config/starbitrage/keystore.pass is reused and only the drop-in is written.
# Derivation: AC§88 existing-source detection matrix.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

mkdir -p "$FAKE_HOME/.config/starbitrage"
printf 'reused-pass-content\n' > "$FAKE_HOME/.config/starbitrage/keystore.pass"
chmod 600 "$FAKE_HOME/.config/starbitrage/keystore.pass"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# File content must be unchanged.
[ "$(cat "$FAKE_HOME/.config/starbitrage/keystore.pass")" = "reused-pass-content" ] || { echo "FAIL: existing keystore.pass was overwritten"; exit 1; }

# Drop-in must now exist and point at the existing file.
DROPIN="$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"
[ -f "$DROPIN" ] || { echo "FAIL: drop-in was not created for existing pass file"; exit 1; }
grep -qF "Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=$FAKE_HOME/.config/starbitrage/keystore.pass" "$DROPIN" || { echo "FAIL: drop-in does not point at existing file"; exit 1; }

echo "PASS: TC-88-011"
