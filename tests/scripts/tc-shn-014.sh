#!/usr/bin/env bash
# TC-SHN-014: install.sh --uninstall on a never-installed prefix exits 0 with a
#             clear "nothing to uninstall" message; does not create PREFIX as a
#             side effect.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

# Action: uninstall against a prefix that was never installed to
OUTPUT=$(./install.sh -y --uninstall --prefix="$T/usr" 2>&1)
RC=$?

# Assert exit code 0
[ "$RC" -eq 0 ] || { echo "FAIL: --uninstall returned exit $RC (expected 0)"; exit 1; }

# Assert stdout contains a "nothing to uninstall" or "no install detected" message
if ! echo "$OUTPUT" | grep -qi "nothing to uninstall\|no install detected"; then
    echo "FAIL: expected a 'nothing to uninstall' message, got:"
    echo "$OUTPUT"
    exit 1
fi

# Assert no "upgrad" substring in output (case-insensitive)
if echo "$OUTPUT" | grep -qi "upgrad"; then
    echo "FAIL: output contains misleading upgrade messaging:"
    echo "$OUTPUT"
    exit 1
fi

# Assert $T/usr was NOT created as a side effect
if [ -d "$T/usr" ]; then
    echo "FAIL: \$PREFIX ($T/usr) was created during a no-op uninstall"
    exit 1
fi

echo "PASS: TC-SHN-014"
