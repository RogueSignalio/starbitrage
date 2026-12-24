#!/usr/bin/env bash
# TC-SHN-013: install.sh --uninstall does NOT emit "upgrading in place"
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

# Step 1: perform an initial install so an existing install is detectable
./install.sh -y --prefix="$T/usr" >/dev/null 2>&1
[ -x "$T/usr/bin/sb" ] || { echo "FAIL: initial install did not produce binary"; exit 1; }

# Step 2: run --uninstall, capturing combined stdout+stderr
OUTPUT=$(./install.sh -y --uninstall --prefix="$T/usr" 2>&1)
RC=$?

# Assert exit code 0
[ "$RC" -eq 0 ] || { echo "FAIL: --uninstall returned exit $RC (expected 0)"; exit 1; }

# Assert "upgrading in place" (case-insensitive) is NOT present
if echo "$OUTPUT" | grep -qi "upgrad"; then
    echo "FAIL: output contains misleading upgrade messaging during uninstall:"
    echo "$OUTPUT"
    exit 1
fi

# Assert an appropriate uninstall message IS present
echo "$OUTPUT" | grep -qi "uninstall" || { echo "FAIL: no uninstall-related message in output"; exit 1; }

# Assert binary was actually removed
[ ! -f "$T/usr/bin/sb" ] || { echo "FAIL: binary still present after uninstall"; exit 1; }

echo "PASS: TC-SHN-013"
