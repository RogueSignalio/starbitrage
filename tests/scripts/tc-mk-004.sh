#!/usr/bin/env bash
# TC-MK-004: make install with GAME_DIR_NAME override
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" GAME_DIR_NAME="rogue_signal_custom" >/dev/null 2>&1
[ -d "$T/usr/games/rogue_signal/rogue_signal_custom/" ] || { echo "FAIL: custom games dir missing"; exit 1; }
[ -d "$T/usr/share/rogue_signal/rogue_signal_custom/" ] || { echo "FAIL: custom share dir missing"; exit 1; }
[ ! -d "$T/usr/games/rogue_signal/starbitrage/" ]     || { echo "FAIL: default games dir should be absent"; exit 1; }
echo "PASS: TC-MK-004"
