#!/usr/bin/env bash
# TC-VER-002: tw -V — prints version string and exits 0
set -euo pipefail
cd "$(dirname "$0")/../.."

OUTPUT=$(./target/release/sb -V 2>&1)
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: -V returned exit $RC (expected 0)"; exit 1; }
[ -n "$OUTPUT" ] || { echo "FAIL: -V produced no output"; exit 1; }
echo "$OUTPUT" | grep -qE "[0-9]+\.[0-9]+" || { echo "FAIL: output does not look like a version string: $OUTPUT"; exit 1; }
echo "PASS: TC-VER-002"
