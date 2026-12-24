#!/usr/bin/env bash
# TC-MK-010: make install without make build first — auto-builds via dependency
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'make build >/dev/null 2>&1; rm -rf "$T"' EXIT   # restore build artifacts
make clean >/dev/null 2>&1
[ ! -e target/release/sb ] || { echo "FAIL: binary present before test"; exit 1; }
make install PREFIX="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: binary not installed (auto-build did not fire)"; exit 1; }
echo "PASS: TC-MK-010"
