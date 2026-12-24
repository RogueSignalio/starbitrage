#!/usr/bin/env bash
# TC-104-002 [ANTI-REGR]: repeat upgrade run on the TC-104-001 HOME (bus
# still unusable): binaries upgrade cleanly, the existing keystore.pass is
# preserved byte-for-byte, the accurate existing-passphrase export hint
# prints, and the installer exits 0.
# Derivation: issue #104 / TC-104-002.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

touch "$FAKE_HOME/bus-unusable"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

export PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH"

# First run: creates keystore.pass + ~/starbitrage/bin.
./install.sh -y > "$FAKE_HOME/first.out" 2>&1 || { echo "FAIL: first install"; cat "$FAKE_HOME/first.out"; exit 1; }
PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
[ -f "$PASS_FILE" ] || { echo "FAIL: first install did not create keystore.pass"; exit 1; }
BEFORE_SHA=$(sha256sum "$PASS_FILE" | awk '{print $1}')

# A pre-existing sbd.service from the first run's attempt (if any) plus the
# still-failing bus: the upgrade must warn and exit 0.
./install.sh -y > "$FAKE_HOME/second.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: upgrade must exit 0, got $RC"; cat "$FAKE_HOME/second.out"; exit 1; }

# keystore.pass preserved byte-for-byte.
AFTER_SHA=$(sha256sum "$PASS_FILE" | awk '{print $1}')
[ "$BEFORE_SHA" = "$AFTER_SHA" ] || { echo "FAIL: existing keystore.pass was modified"; exit 1; }

# Derivation (TC-104-002): the output states the bus is unavailable and
# prints the existing-file export hint (never a recreate instruction).
grep -qi "user systemd bus is unavailable\|user bus.*unavailable" "$FAKE_HOME/second.out" \
    || { echo "FAIL: upgrade must warn about the user bus"; cat "$FAKE_HOME/second.out"; exit 1; }
grep -q "kept untouched\|leaving it untouched\|Existing passphrase file" "$FAKE_HOME/second.out" \
    || { echo "FAIL: existing passphrase must be reported as kept"; cat "$FAKE_HOME/second.out"; exit 1; }
grep -q "STARBITRAGE_KEYSTORE_PASSPHRASE_FILE" "$FAKE_HOME/second.out" \
    || { echo "FAIL: export hint missing on upgrade"; exit 1; }

echo "PASS: TC-104-002"
