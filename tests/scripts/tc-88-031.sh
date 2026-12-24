#!/usr/bin/env bash
# TC-88-031: The mock's absence is caught: an installer test without the helper fails loudly.
# Derivation: TC-88-030 regression guard.
set -euo pipefail
cd "$(dirname "$0")/../.."

# Any install.sh-invoking test must source the common helper.
if grep -L 'installer-test-common.sh' tests/scripts/tc-*.sh scripts/test-readme-install.sh 2>/dev/null | xargs grep -l './install\.sh' 2>/dev/null | grep -q .; then
    echo "FAIL: install.sh-invoking scripts missing installer-test-common.sh:"
    grep -L 'installer-test-common.sh' tests/scripts/tc-*.sh scripts/test-readme-install.sh 2>/dev/null | xargs grep -l './install\.sh' 2>/dev/null
    exit 1
fi

echo "PASS: TC-88-031"
