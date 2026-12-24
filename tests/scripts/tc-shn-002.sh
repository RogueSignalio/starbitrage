#!/usr/bin/env bash
# TC-SHN-002: -y short form is equivalent to --non-interactive
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT
./install.sh -y --prefix="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: binary not installed with -y"; exit 1; }
echo "PASS: TC-SHN-002"
