#!/usr/bin/env bash
# TC-MK-001: make build — happy path, binary produced
set -euo pipefail
cd "$(dirname "$0")/../.."
make build >/dev/null 2>&1
[ -x target/release/sb ] || { echo "FAIL: binary not executable"; exit 1; }
echo "PASS: TC-MK-001"
