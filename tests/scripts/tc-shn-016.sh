#!/usr/bin/env bash
# TC-SHN-016: install.sh --uninstall removes the binary AND game/share directories,
#             while leaving the user data directory (~/.starbitrage/) untouched.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
H=$(mktemp -d)
trap 'rm -rf "$T" "$H"; rm -rf "$FAKE_HOME"' EXIT

# Preserve real toolchain dirs before overriding HOME
REAL_CARGO="${CARGO_HOME:-$HOME/.cargo}"
REAL_RUSTUP="${RUSTUP_HOME:-$HOME/.rustup}"

# Pre-condition: perform a fresh install into isolated HOME + PREFIX
HOME="$H" CARGO_HOME="$REAL_CARGO" RUSTUP_HOME="$REAL_RUSTUP" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

# Pre-assertions: binary, game dir, and share dir must all exist
[ -x "$T/usr/bin/sb" ] \
    || { echo "FAIL: binary not installed (pre-condition)"; exit 1; }
[ -d "$T/usr/games/rogue_signal/starbitrage" ] \
    || { echo "FAIL: game dir not installed (pre-condition)"; exit 1; }
[ -d "$T/usr/share/rogue_signal/starbitrage" ] \
    || { echo "FAIL: share dir not installed (pre-condition)"; exit 1; }

# Plant a sentinel file in the user data dir to verify it survives uninstall
mkdir -p "$H/.starbitrage"
printf 'sentinel' > "$H/.starbitrage/sentinel.txt"

# Action: uninstall
OUTPUT=$(HOME="$H" CARGO_HOME="$REAL_CARGO" RUSTUP_HOME="$REAL_RUSTUP" \
    ./install.sh -y --uninstall --prefix="$T/usr" 2>&1)
RC=$?

# Assert exit code 0
[ "$RC" -eq 0 ] \
    || { echo "FAIL: --uninstall returned exit $RC (expected 0); output:"; echo "$OUTPUT"; exit 1; }

# Assert binary is removed
if [ -f "$T/usr/bin/sb" ]; then
    echo "FAIL: binary still present after uninstall"
    exit 1
fi

# Assert game directory is removed
if [ -d "$T/usr/games/rogue_signal/starbitrage" ]; then
    echo "FAIL: game dir still present after uninstall: $T/usr/games/rogue_signal/starbitrage"
    exit 1
fi

# Assert share directory is removed
if [ -d "$T/usr/share/rogue_signal/starbitrage" ]; then
    echo "FAIL: share dir still present after uninstall: $T/usr/share/rogue_signal/starbitrage"
    exit 1
fi

# Assert user data directory is NOT touched
[ -f "$H/.starbitrage/sentinel.txt" ] \
    || { echo "FAIL: sentinel file removed by uninstall (user data dir was touched)"; exit 1; }
CONTENT=$(cat "$H/.starbitrage/sentinel.txt")
[ "$CONTENT" = "sentinel" ] \
    || { echo "FAIL: sentinel file was modified by uninstall"; exit 1; }

echo "PASS: TC-SHN-016"
