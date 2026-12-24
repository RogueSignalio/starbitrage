#!/usr/bin/env bash
# TC-SHN-012: install.sh install to a read-only PREFIX — clean error
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"
T=$(mktemp -d)
trap 'chmod 755 "$T/readonly" 2>/dev/null; rm -rf "$T"; rm -rf "$FAKE_HOME"' EXIT

mkdir "$T/readonly" && chmod 555 "$T/readonly"
OUTPUT=$(./install.sh -y --prefix="$T/readonly" 2>&1) && { echo "FAIL: expected non-zero exit for read-only PREFIX"; exit 1; } || RC=$?
[ "$RC" -ne 0 ] || { echo "FAIL: expected non-zero exit; got 0"; exit 1; }
echo "$OUTPUT" | grep -qiE "writable|permission|not writable|write" || { echo "FAIL: no permission error in output"; exit 1; }
[ ! -e "$T/readonly/bin/sb" ] || { echo "FAIL: partial install artefact found"; exit 1; }

echo "PASS: TC-SHN-012"
