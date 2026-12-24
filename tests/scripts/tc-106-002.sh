#!/usr/bin/env bash
# TC-106-002 [ANTI-REGR]: re-run on a HOME where keystore.pass already
# exists (plus an /etc variant): SHA-256 and 0600 mode are unchanged, the
# output states the existing file was kept untouched, and prints ONLY the
# export usage line — never a recreate instruction.
# Derivation: issue #106 / TC-106-002.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
export PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH"

# First run creates the file; record its hash.
./install.sh -y --no-systemd > "$FAKE_HOME/first.out" 2>&1 || { echo "FAIL: first install"; cat "$FAKE_HOME/first.out"; exit 1; }
PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
BEFORE_SHA=$(sha256sum "$PASS_FILE" | awk '{print $1}')

# Second run: same HOME, file exists.
./install.sh -y --no-systemd > "$FAKE_HOME/second.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: re-run must exit 0, got $RC"; cat "$FAKE_HOME/second.out"; exit 1; }
AFTER_SHA=$(sha256sum "$PASS_FILE" | awk '{print $1}')
[ "$BEFORE_SHA" = "$AFTER_SHA" ] || { echo "FAIL: keystore.pass SHA-256 changed on re-run"; exit 1; }
[ "$(stat -c %a "$PASS_FILE")" = "600" ] || { echo "FAIL: mode changed"; exit 1; }

# Derivation (TC-106-002): kept-untouched message + export usage line only.
grep -q "kept untouched" "$FAKE_HOME/second.out" \
    || { echo "FAIL: output must state the existing file was kept untouched"; cat "$FAKE_HOME/second.out"; exit 1; }
grep -q 'export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE' "$FAKE_HOME/second.out" \
    || { echo "FAIL: export usage line missing"; exit 1; }
grep -qi "create a passphrase file\|head -c 32 /dev/urandom" "$FAKE_HOME/second.out" \
    && { echo "FAIL: must never tell the operator to recreate the existing file"; cat "$FAKE_HOME/second.out"; exit 1; }

# Third variant: /etc/starbitrage/keystore.pass exists (test override via
# STARBITRAGE_ETC_KEYSTORE_PASS) — the system file is used and reported.
FAKE_HOME2=$(mktemp -d)
export HOME="$FAKE_HOME2"
ETC_PASS="$FAKE_HOME2/etc-starbitrage-pass"
printf 'etc-passphrase\n' > "$ETC_PASS"
chmod 600 "$ETC_PASS"
STARBITRAGE_ETC_KEYSTORE_PASS="$ETC_PASS" \
    ./install.sh -y --no-systemd > "$FAKE_HOME2/etc.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: /etc variant must exit 0, got $RC"; cat "$FAKE_HOME2/etc.out"; exit 1; }
grep -q "system passphrase file" "$FAKE_HOME2/etc.out" \
    || { echo "FAIL: /etc variant must report using the system file"; cat "$FAKE_HOME2/etc.out"; exit 1; }
[ ! -f "$FAKE_HOME2/.config/starbitrage/keystore.pass" ] \
    || { echo "FAIL: /etc variant must not create a user file when /etc exists"; exit 1; }
grep -qi "create a passphrase file\|head -c 32 /dev/urandom" "$FAKE_HOME2/etc.out" \
    && { echo "FAIL: /etc variant must not print creation instructions"; exit 1; }
rm -rf "$FAKE_HOME2"

echo "PASS: TC-106-002"
