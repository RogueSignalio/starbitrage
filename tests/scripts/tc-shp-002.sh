#!/usr/bin/env bash
# TC-SHP-002: System-wide install as non-root — sudo missing → exit code 3
#
# Uses a mock directory as the first PATH entry with a "sudo" script that
# exits 127 (simulating command-not-found to install.sh's 'command -v sudo').
# The real /usr/bin/sudo is shadowed by a wrapper that exits non-zero to
# simulate unavailability.
#
# Note: install.sh uses 'command -v sudo' to check availability.  We shadow
# sudo with a non-executable stub so 'command -v' still finds it but
# 'exec sudo' fails — this simulates a broken/absent sudo.
# A cleaner approach uses a stub that install.sh's die3 path is reached via
# a missing-executable error at exec time.  Since bash 'command -v' checks
# PATH and finds the stub, we make the stub itself exit 127 so that when
# install.sh calls 'command -v sudo', it still finds it...
#
# REVISED APPROACH: patch install.sh to use a fake sudo-less PATH by
# creating a mock dir with a "sudo" stub that is NOT executable (so
# 'command -v sudo' returns non-zero):
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

# Create a mock PATH overlay where sudo is absent
MOCKDIR=$(mktemp -d)
trap 'rm -rf "$MOCKDIR"; rm -rf "$FAKE_HOME"' EXIT

# Create all needed executables as symlinks EXCEPT sudo
for BIN in bash env cargo make install stat rm mkdir chmod; do
    SRC=$(command -v "$BIN" 2>/dev/null || true)
    [ -n "$SRC" ] && ln -sf "$SRC" "$MOCKDIR/$BIN"
done

# Verify sudo is genuinely not in mockdir
if [ -e "$MOCKDIR/sudo" ]; then
    echo "SKIP: TC-SHP-002 — could not shadow sudo"
    exit 0
fi

# Verify command -v sudo fails with our mock PATH (using just mockdir + cargo dir)
CARGO_DIR=$(dirname "$(command -v cargo)")
TEST_PATH="$MOCKDIR:$CARGO_DIR"

if PATH="$TEST_PATH" command -v sudo >/dev/null 2>&1; then
    echo "SKIP: TC-SHP-002 — sudo still visible in test PATH ($TEST_PATH)"
    exit 0
fi

# Run install.sh with the mock PATH (system scope, no sudo)
OUTPUT=$(PATH="$TEST_PATH" ./install.sh -y --system 2>&1) \
    && { echo "FAIL: expected exit 3 when sudo absent for system install"; exit 1; } || RC=$?
[ "$RC" -eq 3 ] || { echo "FAIL: exit code $RC (expected 3) for sudo-missing system install"; exit 1; }
echo "$OUTPUT" | grep -qi "sudo\|escalat\|root\|privilege" \
    || { echo "FAIL: output should mention sudo/escalation/root"; exit 1; }

echo "PASS: TC-SHP-002"
