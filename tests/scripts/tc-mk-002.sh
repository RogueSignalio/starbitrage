#!/usr/bin/env bash
# TC-MK-002: make install — default PREFIX, happy path
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ]                                         || { echo "FAIL: binary missing";        exit 1; }
[ -d "$T/usr/games/rogue_signal/" ]                            || { echo "FAIL: games dir missing";     exit 1; }
[ -d "$T/usr/share/rogue_signal/starbitrage/" ]              || { echo "FAIL: share dir missing";     exit 1; }
echo "PASS: TC-MK-002"
