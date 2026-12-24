#!/usr/bin/env bash
# TC-PATH-007: Install dir already on PATH → skip rc modification entirely, no output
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

# Record the state of FAKE_HOME before install
BASHRC_BEFORE=""
[ -f "$FAKE_HOME/.bashrc" ] && BASHRC_BEFORE=$(cat "$FAKE_HOME/.bashrc")

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $T/usr/bin IS in PATH → PATH section should be skipped.
# Mock systemctl must stay first so install.sh never calls the real one.
EXTENDED_PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$T/usr/bin:$SAFE_PATH"

OUTPUT=$(PATH="$EXTENDED_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# No rc file should have been created or modified
[ ! -f "$FAKE_HOME/.bashrc" ] \
    || { echo "FAIL: .bashrc should not have been created when dir already on PATH"; exit 1; }

# Output must not mention PATH modification
echo "$OUTPUT" | grep -qi "added.*PATH\|bashrc\|zshrc\|profile\|export PATH" \
    && { echo "FAIL: unexpected PATH modification output: $OUTPUT"; exit 1; } || true

echo "PASS: TC-PATH-007"
