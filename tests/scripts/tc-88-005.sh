#!/usr/bin/env bash
# TC-88-005: Existing drop-in with Environment=...PASSPHRASE_FILE= is detected and not overwritten.
# Derivation: AC§88 existing-source detection matrix.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

mkdir -p "$FAKE_HOME/.config/systemd/user/sbd.service.d"
printf '%s\n' '[Service]' 'Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=/existing/pass' \
    > "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"
printf 'existing-pass\n' > "$FAKE_HOME/existing-pass"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# The pre-existing drop-in must be unchanged.
[ -f "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf" ] || { echo "FAIL: drop-in missing"; exit 1; }
grep -qF 'Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=/existing/pass' \
    "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf" || { echo "FAIL: drop-in was overwritten"; exit 1; }

# No new keystore.pass should be created in ~/.config/starbitrage.
[ ! -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: created a new keystore.pass despite existing source"; exit 1; }

echo "PASS: TC-88-005"
