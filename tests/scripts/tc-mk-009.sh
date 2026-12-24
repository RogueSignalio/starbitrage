#!/usr/bin/env bash
# TC-MK-009: make clean is idempotent (double-clean)
set -euo pipefail
cd "$(dirname "$0")/../.."
make clean >/dev/null 2>&1
OUTPUT=$(make clean 2>&1)
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: double-clean returned exit $RC"; exit 1; }
echo "PASS: TC-MK-009"
