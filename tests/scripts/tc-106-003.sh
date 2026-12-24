#!/usr/bin/env bash
# TC-106-003: no systemctl on PATH and no --no-systemd flag: accurate
# "systemd not available" skip reason, keystore.pass created 0600, and only
# the path + export usage instructions (never a recreate instruction for the
# file just written).
# Derivation: issue #106 / TC-106-003.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$NO_SYSCTL_BIN" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# PATH WITHOUT systemctl: a proxy bin dir with the coreutils the installer
# needs (make/cargo/rustc mocks + symlinks) but NO systemctl — proving the
# no-systemctl branch (the real /usr/bin/systemctl is unreachable).
NO_SYSCTL_BIN=$(mktemp -d)
# Symlink EVERY /usr/bin tool EXCEPT systemctl (and the rust tools we mock).
for _tool in /usr/bin/*; do
    _name=$(basename "$_tool")
    case "$_name" in
        systemctl|rustc|rustup|cargo) continue ;;
    esac
    ln -sf "$_tool" "$NO_SYSCTL_BIN/$_name"
done
PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$NO_SYSCTL_BIN" \
    ./install.sh -y > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: no-systemctl install must exit 0, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-106-003): the accurate skip reason.
grep -q "systemd not available" "$FAKE_HOME/install.out" \
    || { echo "FAIL: must print the systemd-not-available skip reason"; cat "$FAKE_HOME/install.out"; exit 1; }

PASS_FILE="$FAKE_HOME/.config/starbitrage/keystore.pass"
[ -f "$PASS_FILE" ] || { echo "FAIL: keystore.pass not created"; exit 1; }
[ "$(stat -c %a "$PASS_FILE")" = "600" ] || { echo "FAIL: mode != 600"; exit 1; }

grep -q 'export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE' "$FAKE_HOME/install.out" \
    || { echo "FAIL: export usage line missing"; exit 1; }
grep -qi "create a passphrase file\|head -c 32 /dev/urandom" "$FAKE_HOME/install.out" \
    && { echo "FAIL: must never tell the operator to recreate the file just written"; cat "$FAKE_HOME/install.out"; exit 1; }

echo "PASS: TC-106-003"
