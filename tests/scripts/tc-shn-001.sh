#!/usr/bin/env bash
# TC-SHN-001: install.sh --non-interactive — end-to-end with defaults, no TTY prompts
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT
./install.sh --non-interactive --prefix="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: binary not installed"; exit 1; }
echo "PASS: TC-SHN-001"
