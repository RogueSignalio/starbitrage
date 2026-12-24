#!/usr/bin/env bash
# TC-104-001 [ANTI-REGR]: a mock systemctl whose `--user show-environment`
# fails (no user D-Bus) must NOT abort the default-scope install: binaries
# land in $HOME/starbitrage/bin, ~/.config/starbitrage/keystore.pass is
# created (0600), manual STARBITRAGE_KEYSTORE_PASSPHRASE_FILE + sbd start
# instructions print, and the installer exits 0.
# Derivation: issue #104 / TC-104-001 (headless hosts: "Failed to connect to
# user scope bus via local transport").
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Make the mock systemctl's user bus unusable (the #104 fixture).
touch "$FAKE_HOME/bus-unusable"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install must exit 0 despite unusable user bus, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Binaries at the #109 user default prefix.
for BIN in sb sbd sbadmin; do
    [ -x "$FAKE_HOME/starbitrage/bin/$BIN" ] || { echo "FAIL: $BIN not installed to ~/starbitrage/bin"; cat "$FAKE_HOME/install.out"; exit 1; }
done

# keystore.pass created 0600 (dir 0700).
PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
[ -f "$PASS_FILE" ] || { echo "FAIL: keystore.pass not created"; cat "$FAKE_HOME/install.out"; exit 1; }
[ "$(stat -c %a "$PASS_FILE")" = "600" ] || { echo "FAIL: keystore.pass mode != 600"; exit 1; }
[ "$(stat -c %a "$FAKE_HOME/.config/starbitrage")" = "700" ] || { echo "FAIL: .config/starbitrage mode != 700"; exit 1; }

# Derivation (TC-104-001): the warning names the unavailable user bus.
grep -qi "user systemd bus is unavailable\|user bus.*unavailable" "$FAKE_HOME/install.out" \
    || { echo "FAIL: warning must explain the user bus is unavailable"; cat "$FAKE_HOME/install.out"; exit 1; }
grep -q "STARBITRAGE_KEYSTORE_PASSPHRASE_FILE" "$FAKE_HOME/install.out" \
    || { echo "FAIL: manual passphrase export hint missing"; exit 1; }
# The daemon start guidance names the sbd binary path.
grep -q "starbitrage/bin/sbd" "$FAKE_HOME/install.out" \
    || { echo "FAIL: manual sbd start instructions missing"; cat "$FAKE_HOME/install.out"; exit 1; }

echo "PASS: TC-104-001"
