#!/usr/bin/env bash
# TC-MK-003: make install with PREFIX override
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/custom" >/dev/null 2>&1
[ -x "$T/custom/bin/sb" ] || { echo "FAIL: binary not at custom prefix"; exit 1; }
[ ! -e "$T/usr/bin/sb" ]  || { echo "FAIL: binary found at default prefix"; exit 1; }
echo "PASS: TC-MK-003"
