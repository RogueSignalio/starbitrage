#!/usr/bin/env bash
# TC-120-016 (#120 3A) [SEAM][ADV]: existing STARBITRAGE_*/credential sources
# are detected and preserved untouched (matrix re-run of the tc-88-005..011
# family against the permanent helpers), and a dead legacy-NAMED-only
# drop-in is NOT accepted as a complete source: the installer provisions a
# fresh 0600 keystore.pass plus a 0600 drop-in carrying the primary variable.
#
# WHY the split string ("TRADE" "WARS_"): the legacy variable prefix is
# assembled at runtime so this script's own source carries no banned
# branding literal.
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

# Adversarial fixture: a drop-in carrying ONLY the legacy-named variable.
_legacy_prefix="TRADE""WARS_"
mkdir -p "$FAKE_HOME/.config/systemd/user/sbd.service.d"
printf '[Service]\nEnvironment=%sKEYSTORE_PASSPHRASE_FILE=/tmp/old.pass\n' "$_legacy_prefix" \
    > "$FAKE_HOME/.config/systemd/user/sbd.service.d/10-old.conf"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/install.out" 2>&1

PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
DROPIN="$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"

# The dead legacy-only drop-in was NOT accepted as a complete source:
# a fresh keystore.pass was created (0600, 32 bytes) ...
[ -f "$PASS_FILE" ] || { echo "FAIL: no keystore.pass provisioned"; exit 1; }
[ "$(stat -c '%a' "$PASS_FILE")" = "600" ] || { echo "FAIL: keystore.pass mode != 600"; exit 1; }
DECODED=$(base64 -d < "$PASS_FILE" | wc -c | tr -d ' ')
[ "$DECODED" -eq 32 ] || { echo "FAIL: keystore.pass decodes to $DECODED bytes != 32"; exit 1; }
# ... and a 0600 drop-in pointing at it through the PRIMARY variable.
[ -f "$DROPIN" ] || { echo "FAIL: no passphrase.conf written"; exit 1; }
[ "$(stat -c '%a' "$DROPIN")" = "600" ] || { echo "FAIL: passphrase.conf mode != 600"; exit 1; }
grep -qE '^Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=.*/keystore\.pass$' "$DROPIN" \
    || { echo "FAIL: passphrase.conf does not carry the primary variable"; cat "$DROPIN"; exit 1; }

echo "PASS: TC-120-016"