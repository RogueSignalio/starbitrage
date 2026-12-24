#!/usr/bin/env bash
# TC-SHN-008: --dry-run prints resolved make command without executing
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
trap 'rm -rf "$FAKE_HOME"' EXIT
OUTPUT=$(./install.sh -y --dry-run --prefix="/usr/local" --game-dir-name="mygame" 2>&1)
RC=$?
[ "$RC" -eq 0 ]                                   || { echo "FAIL: exit code $RC (expected 0)"; exit 1; }
echo "$OUTPUT" | grep -q "make install"           || { echo "FAIL: no 'make install' in output"; exit 1; }
echo "$OUTPUT" | grep -q "PREFIX=/usr/local"      || { echo "FAIL: PREFIX not in output"; exit 1; }
echo "$OUTPUT" | grep -q "GAME_DIR_NAME=mygame" || { echo "FAIL: GAME_DIR_NAME not in output"; exit 1; }
[ ! -e "/usr/local/bin/sb" ]                       || { echo "FAIL: binary was installed during dry-run"; exit 1; }
echo "PASS: TC-SHN-008"
