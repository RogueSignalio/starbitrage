#!/usr/bin/env bash
# TC-SHN-011: install.sh argument-validation negatives — empty --prefix and unknown flag
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
trap 'rm -rf "$FAKE_HOME"' EXIT

# Empty --prefix=
OUTPUT=$(./install.sh -y --prefix= 2>&1) && { echo "FAIL: expected exit 2 for empty --prefix="; exit 1; } || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: exit code $RC (expected 2) for empty --prefix="; exit 1; }
echo "$OUTPUT" | grep -qi "prefix" || { echo "FAIL: error should mention --prefix"; exit 1; }

# Unknown flag
OUTPUT=$(./install.sh -y --unknown-flag 2>&1) && { echo "FAIL: expected exit 2 for unknown flag"; exit 1; } || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: exit code $RC (expected 2) for unknown flag"; exit 1; }
echo "$OUTPUT" | grep -qi "help\|unrecognized" || { echo "FAIL: error should mention help or be descriptive"; exit 1; }

echo "PASS: TC-SHN-011"
