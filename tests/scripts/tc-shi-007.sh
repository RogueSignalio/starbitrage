#!/usr/bin/env bash
# TC-SHI-007: Interactive mode invoked with non-TTY stdin (piped)
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

# Pipe empty string to stdin — no TTY, no -y flag
OUTPUT=$(echo "" | ./install.sh --prefix="$T/usr" 2>&1) && { echo "FAIL: expected non-zero exit for non-TTY stdin"; exit 1; } || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: exit code $RC (expected 2) for non-TTY stdin"; exit 1; }

# Must not hang (test framework timeout handles that; we just assert RC=2 here)
# Must direct user to -y
echo "$OUTPUT" | grep -qi "\-y\|non-interactive\|TTY\|tty" || { echo "FAIL: output should mention -y or non-interactive"; exit 1; }

echo "PASS: TC-SHI-007"
