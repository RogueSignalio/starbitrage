#!/usr/bin/env bash
# TC-MK-008: make clean — removes build artifacts
set -euo pipefail
cd "$(dirname "$0")/../.."
make build >/dev/null 2>&1
[ -e target/release/sb ] || { echo "FAIL: binary not present before clean"; exit 1; }
make clean >/dev/null 2>&1
[ ! -e target/release/sb ] || { echo "FAIL: binary still present after clean"; exit 1; }
echo "PASS: TC-MK-008"
