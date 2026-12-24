#!/usr/bin/env bash
# TC-120-015 (#120 3A) [SEAM]: a fresh systemd install provisions the full
# passphrase surface in order — 0700 ~/.config/starbitrage, 0600 32-byte
# CSPRNG keystore.pass, 0755 sbd.service.d with 0600 passphrase.conf —
# writes sbd.service, then daemon-reload -> enable -> start -> verify active.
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

# WHY umask 022 (Step 6 QA F3): pin the caller umask so the sbd.service
# mode assertion below is deterministic.  With the F3 subshell fix in
# sb_generate_passphrase_file, the unit keeps the caller-default 644; a
# leaked `umask 077` would clamp it to 600.
umask 022
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

CONF_DIR="$FAKE_HOME/.config/starbitrage"
PASS_FILE="$CONF_DIR/keystore.pass"
DROPIN_DIR="$FAKE_HOME/.config/systemd/user/sbd.service.d"
DROPIN="$DROPIN_DIR/passphrase.conf"
UNIT="$FAKE_HOME/.config/systemd/user/sbd.service"

[ -d "$CONF_DIR" ] || { echo "FAIL: missing $CONF_DIR"; exit 1; }
[ "$(stat -c '%a' "$CONF_DIR")" = "700" ] || { echo "FAIL: $CONF_DIR mode != 700"; exit 1; }
[ -f "$PASS_FILE" ] || { echo "FAIL: missing $PASS_FILE"; exit 1; }
[ "$(stat -c '%a' "$PASS_FILE")" = "600" ] || { echo "FAIL: $PASS_FILE mode != 600"; exit 1; }
DECODED=$(base64 -d < "$PASS_FILE" | wc -c | tr -d ' ')
[ "$DECODED" -eq 32 ] || { echo "FAIL: keystore.pass decodes to $DECODED bytes != 32"; exit 1; }

[ -f "$UNIT" ] || { echo "FAIL: sbd.service not written"; exit 1; }
# Step 6 QA F3 (NEW assertion): sbd.service must NOT be 0600-clamped by a
# umask leak from sb_generate_passphrase_file (which runs earlier in the
# same install to provision keystore.pass).
[ "$(stat -c '%a' "$UNIT")" = "644" ] \
    || { echo "FAIL: sbd.service mode $(stat -c '%a' "$UNIT") != 644 (umask leak from sb_generate_passphrase_file?)"; exit 1; }
[ -d "$DROPIN_DIR" ] || { echo "FAIL: drop-in dir missing"; exit 1; }
[ "$(stat -c '%a' "$DROPIN_DIR")" = "755" ] || { echo "FAIL: drop-in dir mode != 755"; exit 1; }
[ -f "$DROPIN" ] || { echo "FAIL: passphrase.conf missing"; exit 1; }
[ "$(stat -c '%a' "$DROPIN")" = "600" ] || { echo "FAIL: passphrase.conf mode != 600"; exit 1; }
grep -q '^\[Service\]$' "$DROPIN" || { echo "FAIL: drop-in missing [Service]"; exit 1; }
grep -qE '^Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=.*/keystore\.pass$' "$DROPIN" \
    || { echo "FAIL: drop-in missing PASSPHRASE_FILE line"; cat "$DROPIN"; exit 1; }

# systemctl order: daemon-reload strictly before enable, enable before start.
RELOAD_LINE=$(grep -n '^systemctl --user daemon-reload' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
ENABLE_LINE=$(grep -n '^systemctl --user enable sbd.service' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
START_LINE=$(grep -n '^systemctl --user start sbd.service' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
[ -n "$RELOAD_LINE" ] || { echo "FAIL: daemon-reload not called"; exit 1; }
[ -n "$ENABLE_LINE" ] || { echo "FAIL: enable not called"; exit 1; }
[ -n "$START_LINE" ] || { echo "FAIL: start not called"; exit 1; }
[ "$RELOAD_LINE" -lt "$ENABLE_LINE" ] || { echo "FAIL: daemon-reload not before enable"; exit 1; }
[ "$RELOAD_LINE" -lt "$START_LINE" ] || { echo "FAIL: daemon-reload not before start"; exit 1; }
[ "$ENABLE_LINE" -lt "$START_LINE" ] || { echo "FAIL: enable not before start"; exit 1; }

echo "PASS: TC-120-015"