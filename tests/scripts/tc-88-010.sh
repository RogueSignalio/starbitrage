#!/usr/bin/env bash
# TC-88-010: Implicit default /etc/starbitrage/keystore.pass is detected via test override.
# Derivation: AC§88 existing-source detection matrix; real /etc path is outside any sandbox.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

ETC_PASS="$FAKE_HOME/etc-starbitrage-keystore.pass"
mkdir -p "$FAKE_HOME/etc-starbitrage"
printf 'existing-etc-pass\n' > "$ETC_PASS"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

STARBITRAGE_ETC_KEYSTORE_PASS="$ETC_PASS" \
    PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

[ ! -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: created keystore.pass despite /etc source"; exit 1; }

echo "PASS: TC-88-010"
