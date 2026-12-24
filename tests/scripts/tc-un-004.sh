#!/usr/bin/env bash
# TC-UN-004: make uninstall on a clean tree (nothing ever installed at this PREFIX)
set -euo pipefail
cd "$(dirname "$0")/../.."
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
# Assert nothing is installed at this fresh temp dir
[ ! -e "$T/usr/bin/sb" ] || { echo "FAIL: precondition violated — binary exists"; exit 1; }
make uninstall PREFIX="$T/usr" >/dev/null 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: uninstall of never-installed prefix returned exit $RC"; exit 1; }
echo "PASS: TC-UN-004"
