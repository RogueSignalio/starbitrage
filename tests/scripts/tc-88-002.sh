#!/usr/bin/env bash
# TC-88-002: Fresh install creates keystore.pass mode 600 with exactly 32
# random bytes (base64) via the unified fail-closed CSPRNG helper.
# Derivation (#120 3A): AC§88 + sb_generate_passphrase_file byte-count gate.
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

PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
[ -f "$PASS_FILE" ] || { echo "FAIL: keystore.pass not created"; exit 1; }
MODE=$(stat -c "%a" "$PASS_FILE")
[ "$MODE" = "600" ] || { echo "FAIL: keystore.pass mode is $MODE, expected 600"; exit 1; }

# Derivation (#120 3A / TC-120-020): the unified sb_generate_passphrase_file
# helper writes base64 of EXACTLY 32 decoded bytes (256-bit) — 44 chars
# plus the trailing newline => 45 bytes on disk.
LEN=$(wc -c < "$PASS_FILE" | tr -d ' ')
[ "$LEN" -ge 44 ] || { echo "FAIL: keystore.pass too short ($LEN bytes)"; exit 1; }
DECODED=$(base64 -d < "$PASS_FILE" | wc -c | tr -d ' ')
[ "$DECODED" -eq 32 ] || { echo "FAIL: keystore.pass decodes to $DECODED bytes, expected 32 (256-bit)"; exit 1; }

# Content must be base64 (alphanumeric + / + = + newline).
# Derivation: RFC 4648 base64 alphabet = A-Z a-z 0-9 + / = plus padding.
if grep -qE '[^A-Za-z0-9+/=[:space:]]' "$PASS_FILE"; then
    echo "FAIL: keystore.pass contains non-base64 characters"
    exit 1
fi

echo "PASS: TC-88-002"
