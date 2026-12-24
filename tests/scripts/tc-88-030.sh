#!/usr/bin/env bash
# TC-88-030: Every installer test places a mocked systemctl ahead of any real one on PATH.
# Derivation: finding C9 (direct fix).
set -euo pipefail
cd "$(dirname "$0")/../.."

FAIL=0
for script in tests/scripts/tc-*.sh scripts/test-readme-install.sh; do
    [ -f "$script" ] || continue
    # Only scripts that invoke install.sh need the mock.
    if grep -q './install\.sh' "$script"; then
        if grep -qF 'installer-test-common.sh' "$script"; then
            echo "PASS: $script"
        else
            echo "FAIL: $script runs install.sh but does not source installer-test-common.sh"
            FAIL=$((FAIL+1))
        fi
    fi
done

[ "$FAIL" -eq 0 ] || exit 1
echo "PASS: TC-88-030"
