#!/usr/bin/env bash
# TC-INS-105: make install installs sb, sbd, sbadmin (combined gate)
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
for BIN in sb sbd sbadmin; do
    [ -x "$T/usr/bin/$BIN" ] || { echo "FAIL: $BIN not installed at $T/usr/bin/"; exit 1; }
done
echo "PASS: TC-INS-105"
