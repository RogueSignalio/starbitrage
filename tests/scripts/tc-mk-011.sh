#!/usr/bin/env bash
# TC-MK-011: make install over an existing install — upgrade-in-place semantics
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
make install PREFIX="$T/usr" >/dev/null 2>&1
touch -d '1 hour ago' "$T/usr/bin/sb"       # artificially age the binary
MTIME1=$(stat -c %Y "$T/usr/bin/sb")
make install PREFIX="$T/usr" >/dev/null 2>&1
RC=$?
[ "$RC" -eq 0 ]                             || { echo "FAIL: make install returned $RC on existing install"; exit 1; }
[ -x "$T/usr/bin/sb" ]                      || { echo "FAIL: binary gone after second install"; exit 1; }
MTIME2=$(stat -c %Y "$T/usr/bin/sb")
[ "$MTIME2" -ge "$MTIME1" ]                 || { echo "FAIL: binary not updated (mtime2=$MTIME2 < mtime1=$MTIME1)"; exit 1; }
[ -d "$T/usr/games/rogue_signal/starbitrage/" ] || { echo "FAIL: games dir gone after reinstall"; exit 1; }
echo "PASS: TC-MK-011"
