#!/usr/bin/env bash
# TC-104-003 [ADV]: `systemctl --user show-environment` succeeds (bus usable)
# but `systemctl --user daemon-reload` unexpectedly fails mid-setup: the
# fallback catches the failure with no raw set -e crash, emits the warning +
# non-systemd passphrase/manual-start guidance, and the installer exits 0.
# Derivation: issue #104 / TC-104-003.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Bus probe succeeds (no bus-unusable file) — but daemon-reload fails.
touch "$FAKE_HOME/daemon-reload-fails"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: daemon-reload failure must not abort the install, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-104-003): the warning names daemon-reload / the bus.
grep -q "daemon-reload failed" "$FAKE_HOME/install.out" \
    || { echo "FAIL: daemon-reload failure must be reported"; cat "$FAKE_HOME/install.out"; exit 1; }
grep -q "STARBITRAGE_KEYSTORE_PASSPHRASE_FILE" "$FAKE_HOME/install.out" \
    || { echo "FAIL: non-systemd passphrase guidance missing"; exit 1; }
# The half-written unit must not linger as a broken leftover.
[ ! -f "$FAKE_HOME/.config/systemd/user/sbd.service" ] || { echo "FAIL: unit left behind after failed reload"; exit 1; }
# keystore.pass was still ensured.
[ -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: keystore.pass not ensured"; exit 1; }

echo "PASS: TC-104-003"
