#!/usr/bin/env bash
# TC-INS-107: make uninstall is idempotent across all three binaries
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
# Second uninstall must also exit 0
make uninstall PREFIX="$T/usr" >/dev/null 2>&1 || { echo "FAIL: double-uninstall failed (exit non-zero)"; exit 1; }
echo "PASS: TC-INS-107"
