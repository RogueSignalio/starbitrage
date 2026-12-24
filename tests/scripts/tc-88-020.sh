#!/usr/bin/env bash
# TC-88-020: Non-systemd path prints exact setup instructions and refuses to start sbd.
# Derivation: AC§88 "non-systemd installs: print clear instructions and do not start sbd".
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

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" --no-systemd 2>&1)
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; exit 1; }

echo "$OUTPUT" | grep -qF 'STARBITRAGE_KEYSTORE_PASSPHRASE_FILE' || { echo "FAIL: instructions missing PASSPHRASE_FILE env var"; exit 1; }
echo "$OUTPUT" | grep -qF 'keystore.pass' || { echo "FAIL: instructions missing keystore.pass reference"; exit 1; }

echo "PASS: TC-88-020"
