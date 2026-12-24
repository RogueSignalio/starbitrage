#!/usr/bin/env bash
# TC-PATH-001: Install dir not on PATH — non-interactive, SHELL=bash → auto-add export to ~/.bashrc
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo + rustc (Rust ok — version check passes)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Create empty ~/.bashrc in FAKE_HOME
touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $T/usr/bin is NOT in PATH — PATH section should trigger

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# ~/.bashrc must contain the export line for the install dir
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line not found in .bashrc"; cat "$FAKE_HOME/.bashrc"; exit 1; }

# Must be exactly one export line (no duplicates)
COUNT=$(grep -c "$T/usr/bin" "$FAKE_HOME/.bashrc" || true)
[ "$COUNT" -eq 1 ] \
    || { echo "FAIL: expected 1 export line, found $COUNT"; cat "$FAKE_HOME/.bashrc"; exit 1; }

# Must NOT have modified .zshrc or .profile
[ ! -f "$FAKE_HOME/.zshrc" ] \
    || { echo "FAIL: .zshrc should not have been created"; exit 1; }

echo "PASS: TC-PATH-001"
