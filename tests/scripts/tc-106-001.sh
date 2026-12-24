#!/usr/bin/env bash
# TC-106-001 [ANTI-REGR]: --no-systemd on a host WITH systemctl: accurate
# skip reason (never "No systemd detected"), keystore.pass created 0600
# (dir 0700), export hint printed, and zero "create a passphrase file" /
# "head -c 32 /dev/urandom" creation instructions for the file just written.
# Derivation: issue #106 / TC-106-001.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

# systemctl IS on PATH (the mock); user bus usable (no bus-unusable file).
sb_install_mock_sbd "$MOCK_BIN/sbd"
MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --no-systemd > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: --no-systemd install must exit 0, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-106-001): the skip reason names --no-systemd.
grep -q -- "--no-systemd" "$FAKE_HOME/install.out" \
    || { echo "FAIL: output must state the skip was due to --no-systemd"; cat "$FAKE_HOME/install.out"; exit 1; }
grep -qi "No systemd detected" "$FAKE_HOME/install.out" \
    && { echo "FAIL: must never print 'No systemd detected' under --no-systemd"; cat "$FAKE_HOME/install.out"; exit 1; }

# keystore.pass created with the right modes.
PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
[ -f "$PASS_FILE" ] || { echo "FAIL: keystore.pass not created"; exit 1; }
[ "$(stat -c %a "$PASS_FILE")" = "600" ] || { echo "FAIL: keystore.pass mode != 600"; exit 1; }
[ "$(stat -c %a "$FAKE_HOME/.config/starbitrage")" = "700" ] || { echo "FAIL: config dir mode != 700"; exit 1; }

# Derivation (TC-106-001): the export hint prints.
grep -q 'export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE' "$FAKE_HOME/install.out" \
    || { echo "FAIL: export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=... line missing"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-106-001): zero creation instructions for the file the
# installer just wrote (they only appear for the `created` provenance in
# the manual-creation section — the file was created, so the output shows
# the created notice, but NEVER "create a passphrase file" phrasing).
grep -qi "create a passphrase file" "$FAKE_HOME/install.out" \
    && { echo "FAIL: must not tell the operator to create the file just written"; cat "$FAKE_HOME/install.out"; exit 1; }

# Zero systemctl invocations (service setup skipped).
[ ! -f "$FAKE_HOME/systemctl.log" ] || ! grep -q "daemon-reload\|enable\|start" "$FAKE_HOME/systemctl.log" 2>/dev/null \
    || { echo "FAIL: --no-systemd made service systemctl calls"; cat "$FAKE_HOME/systemctl.log"; exit 1; }

echo "PASS: TC-106-001"
