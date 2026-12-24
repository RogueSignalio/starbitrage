#!/usr/bin/env bash
# TC-SHN-004: --game-dir-name overrides GAME_DIR_NAME in non-interactive mode
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT
./install.sh -y --prefix="$T/usr" --game-dir-name="custom_game" >/dev/null 2>&1
[ -d "$T/usr/games/rogue_signal/custom_game/" ] || { echo "FAIL: custom games dir missing"; exit 1; }
[ -d "$T/usr/share/rogue_signal/custom_game/" ] || { echo "FAIL: custom share dir missing"; exit 1; }
echo "PASS: TC-SHN-004"
