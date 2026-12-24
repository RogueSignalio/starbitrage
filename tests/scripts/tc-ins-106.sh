#!/usr/bin/env bash
# TC-INS-106: make uninstall removes sb, sbd, sbadmin
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
for BIN in sb sbd sbadmin; do
    [ ! -e "$T/usr/bin/$BIN" ] || { echo "FAIL: $BIN still present after uninstall"; exit 1; }
done
echo "PASS: TC-INS-106"
