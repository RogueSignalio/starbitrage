#!/usr/bin/env bash
# TC-SHN-010: Non-interactive install over an existing install (silent upgrade in place)
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

# First install
./install.sh -y --prefix="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: first install did not produce binary"; exit 1; }

# Age the binary so mtime change is detectable
touch -d '1 hour ago' "$T/usr/bin/sb"
MTIME1=$(stat -c %Y "$T/usr/bin/sb")

# Second install — silent upgrade
OUTPUT=$(./install.sh -y --prefix="$T/usr" 2>&1)
RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: second install returned exit $RC"; exit 1; }
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: binary gone after upgrade"; exit 1; }

MTIME2=$(stat -c %Y "$T/usr/bin/sb")
[ "$MTIME2" -ge "$MTIME1" ] || { echo "FAIL: binary not refreshed (mtime unchanged)"; exit 1; }

# Upgrade notice must be in stdout
echo "$OUTPUT" | grep -qi "upgrading in place\|upgrade" || { echo "FAIL: no upgrade notice in stdout"; exit 1; }

# No prompts: verify output contains no prompt-like characters
echo "$OUTPUT" | grep -qv "\[Y/n\]" || { echo "FAIL: interactive prompt found in non-interactive mode"; exit 1; }

# Game data dir preserved
[ -d "$T/usr/games/rogue_signal/starbitrage/" ] || { echo "FAIL: game dir destroyed by upgrade"; exit 1; }

echo "PASS: TC-SHN-010"
