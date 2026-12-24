#!/usr/bin/env bash
# TC-SHN-009: --help / -h — prints usage and exits 0 with exit codes documented
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
trap 'rm -rf "$FAKE_HOME"' EXIT
for FLAG in --help -h; do
    OUTPUT=$(./install.sh "$FLAG" 2>&1)
    RC=$?
    [ "$RC" -eq 0 ]                              || { echo "FAIL: $FLAG returned exit $RC"; exit 1; }
    echo "$OUTPUT" | grep -q -- "--non-interactive"  || { echo "FAIL: --non-interactive not in help"; exit 1; }
    echo "$OUTPUT" | grep -q -- "--prefix"           || { echo "FAIL: --prefix not in help"; exit 1; }
    echo "$OUTPUT" | grep -q -- "--game-dir-name"    || { echo "FAIL: --game-dir-name not in help"; exit 1; }
    echo "$OUTPUT" | grep -q -- "--dry-run"          || { echo "FAIL: --dry-run not in help"; exit 1; }
    echo "$OUTPUT" | grep -q "EXIT CODES"            || { echo "FAIL: EXIT CODES section missing"; exit 1; }
    echo "$OUTPUT" | grep -q "^  0 "                 || { echo "FAIL: exit code 0 not documented"; exit 1; }
    echo "$OUTPUT" | grep -q "^  1 "                 || { echo "FAIL: exit code 1 not documented"; exit 1; }
    echo "$OUTPUT" | grep -q "^  2 "                 || { echo "FAIL: exit code 2 not documented"; exit 1; }
    echo "$OUTPUT" | grep -q "^  3 "                 || { echo "FAIL: exit code 3 not documented"; exit 1; }
done
echo "PASS: TC-SHN-009"
