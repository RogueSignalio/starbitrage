#!/usr/bin/env bash
# TC-MK-006: make uninstall — happy path removes installed files
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: install did not produce binary"; exit 1; }
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
[ ! -e "$T/usr/bin/sb" ]                           || { echo "FAIL: binary still present after uninstall"; exit 1; }
[ ! -d "$T/usr/games/rogue_signal/starbitrage/" ] || { echo "FAIL: games dir still present"; exit 1; }
[ ! -d "$T/usr/share/rogue_signal/starbitrage/" ] || { echo "FAIL: share dir still present"; exit 1; }
echo "PASS: TC-MK-006"
