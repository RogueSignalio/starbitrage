#!/usr/bin/env bash
# TC-88-006: Existing drop-in with LoadCredential=keystore-passphrase is detected and untouched.
# Derivation: AC§88 existing-source detection matrix.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

mkdir -p "$FAKE_HOME/.config/systemd/user/sbd.service.d"
printf '%s\n' '[Service]' 'LoadCredential=keystore-passphrase:/run/secrets/pass' \
    > "$FAKE_HOME/.config/systemd/user/sbd.service.d/credential.conf"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# Existing credential drop-in must survive.
grep -qF 'LoadCredential=keystore-passphrase:/run/secrets/pass' \
    "$FAKE_HOME/.config/systemd/user/sbd.service.d/credential.conf" || { echo "FAIL: credential drop-in was overwritten"; exit 1; }
[ ! -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: created keystore.pass despite credential source"; exit 1; }

echo "PASS: TC-88-006"
