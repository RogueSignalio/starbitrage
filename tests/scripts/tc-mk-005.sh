#!/usr/bin/env bash
# TC-MK-005: make install with DESTDIR (packaging/staging)
set -euo pipefail
cd "$(dirname "$0")/../.."
S=$(mktemp -d)
trap 'rm -rf "$S"' EXIT
make install PREFIX="/usr/local" DESTDIR="$S" >/dev/null 2>&1
[ -x "$S/usr/local/bin/sb" ]                                       || { echo "FAIL: binary missing in DESTDIR"; exit 1; }
[ -d "$S/usr/local/games/rogue_signal/starbitrage/" ]            || { echo "FAIL: games dir missing in DESTDIR"; exit 1; }
[ -d "$S/usr/local/share/rogue_signal/starbitrage/" ]            || { echo "FAIL: share dir missing in DESTDIR"; exit 1; }
[ ! -e "/usr/local/bin/sb" ]                                       || { echo "FAIL: binary written to host prefix"; exit 1; }
echo "PASS: TC-MK-005"
