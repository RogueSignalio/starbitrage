#!/usr/bin/env bash
# TC-120-017 (#120 3A) [SEAM][ANTI-REGR]: an UPGRADE against an active
# sbd.service stops it strictly BEFORE daemon-reload/start, and existing
# passphrase material is preserved byte-for-byte — no backup tars.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Simulate an active service (the mock's is-active honours this sentinel).
touch "$FAKE_HOME/sbd-active"

# Existing passphrase material that must survive the upgrade untouched.
mkdir -p "$FAKE_HOME/.config/starbitrage" "$FAKE_HOME/.config/systemd/user/sbd.service.d"
printf 'keep-me-exact-v092\n' > "$FAKE_HOME/.config/starbitrage/keystore.pass"
chmod 600 "$FAKE_HOME/.config/starbitrage/keystore.pass"
printf '[Service]\nEnvironment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=%s/.config/starbitrage/keystore.pass\n' "$FAKE_HOME" \
    > "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"
chmod 600 "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf"
PASS_BEFORE=$(cat "$FAKE_HOME/.config/starbitrage/keystore.pass")
DROPIN_BEFORE=$(cat "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf")

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

: > "$SYSTEMCTL_LOG"
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/upgrade.out" 2>&1

# The pre-upgrade stop lands strictly BEFORE daemon-reload and start.
STOP_LINE=$(grep -n '^systemctl --user stop sbd.service' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
RELOAD_LINE=$(grep -n '^systemctl --user daemon-reload' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
START_LINE=$(grep -n '^systemctl --user start sbd.service' "$SYSTEMCTL_LOG" | head -n1 | cut -d: -f1)
[ -n "$STOP_LINE" ] || { echo "FAIL: pre-upgrade stop was not called"; exit 1; }
[ -n "$RELOAD_LINE" ] || { echo "FAIL: daemon-reload was not called"; exit 1; }
[ -n "$START_LINE" ] || { echo "FAIL: start was not called"; exit 1; }
[ "$STOP_LINE" -lt "$RELOAD_LINE" ] || { echo "FAIL: stop not before daemon-reload"; exit 1; }
[ "$STOP_LINE" -lt "$START_LINE" ] || { echo "FAIL: stop not before start"; exit 1; }

# Existing passphrase material byte-for-byte identical.
[ "$(cat "$FAKE_HOME/.config/starbitrage/keystore.pass")" = "$PASS_BEFORE" ] \
    || { echo "FAIL: existing keystore.pass was overwritten"; exit 1; }
[ "$(cat "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf")" = "$DROPIN_BEFORE" ] \
    || { echo "FAIL: existing drop-in was overwritten"; exit 1; }

# Zero backup tars.
if compgen -G "$FAKE_HOME/.starbitrage-backup-pre-encrypted-*.tar" > /dev/null; then
    echo "FAIL: pre-encrypted backup tar created"
    exit 1
fi

echo "PASS: TC-120-017"