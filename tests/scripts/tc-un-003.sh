#!/usr/bin/env bash
# TC-UN-003: make uninstall is idempotent (double-uninstall)
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
# Second uninstall must also succeed
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: double-uninstall returned exit $RC"; exit 1; }
echo "PASS: TC-UN-003"
