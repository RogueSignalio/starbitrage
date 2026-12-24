#!/usr/bin/env bash
# TC-PATH-010: rc file does not exist → create it and add the export
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Precondition: .bashrc must NOT exist
[ ! -f "$FAKE_HOME/.bashrc" ] \
    || { echo "FAIL: precondition: .bashrc should not exist in fresh FAKE_HOME"; exit 1; }

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# .bashrc must now exist
[ -f "$FAKE_HOME/.bashrc" ] \
    || { echo "FAIL: .bashrc was not created by installer"; exit 1; }

# Must contain the export line
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line not found in newly created .bashrc"; cat "$FAKE_HOME/.bashrc"; exit 1; }

echo "PASS: TC-PATH-010"
