#!/usr/bin/env bash
# TC-88-007: EnvironmentFile= reference whose target names the passphrase variable is detected.
# Derivation: AC§88 existing-source detection matrix.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

mkdir -p "$FAKE_HOME/.config/systemd/user/sbd.service.d"
printf '%s\n' 'STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=/existing/env-pass' > "$FAKE_HOME/envfile"
printf '%s\n' '[Service]' "EnvironmentFile=$FAKE_HOME/envfile" \
    > "$FAKE_HOME/.config/systemd/user/sbd.service.d/envfile.conf"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

[ ! -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: created keystore.pass despite EnvironmentFile source"; exit 1; }

echo "PASS: TC-88-007"
