#!/usr/bin/env bash
# TC-PATH-009: Idempotency — run installer twice — rc file gets exactly one export line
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

touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

# First run
OUTPUT1=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC1=0 || RC1=$?
[ "$RC1" -eq 0 ] || { echo "FAIL: first run: exit $RC1 (expected 0)"; echo "$OUTPUT1"; exit 1; }

# Second run
OUTPUT2=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC2=0 || RC2=$?
[ "$RC2" -eq 0 ] || { echo "FAIL: second run: exit $RC2 (expected 0)"; echo "$OUTPUT2"; exit 1; }

# Must have exactly one export line after both runs
COUNT=$(grep -c "$T/usr/bin" "$FAKE_HOME/.bashrc" || true)
[ "$COUNT" -eq 1 ] \
    || { echo "FAIL: expected 1 export line after 2 runs, found $COUNT"; cat "$FAKE_HOME/.bashrc"; exit 1; }

echo "PASS: TC-PATH-009"
