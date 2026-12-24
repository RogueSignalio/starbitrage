#!/usr/bin/env bash
# TC-DOC: README structure regression guard for issue #48
# Guards against phase roadmap/architecture content being re-added to README.md,
# and verifies DEVELOPMENT.md exists and is non-trivial.
#
# Tests: TC-DOC-001 (partial), TC-DOC-007
# Run: ./tests/scripts/tc-doc-readme-check.sh  (from repo root)
set -euo pipefail

PASS=0
FAIL=0

pass() { echo "PASS: $*"; PASS=$((PASS + 1)); }
fail() { echo "FAIL: $*"; FAIL=$((FAIL + 1)); }

# TC-DOC-001: README.md must not contain Phase roadmap headers
if grep -qiE "^## Phase [0-9]|^### Phase [0-9]|^## Development Roadmap|^## Phase Roadmap" README.md; then
    fail "TC-DOC-001: Phase roadmap headers found in README.md (belongs in DEVELOPMENT.md)"
else
    pass "TC-DOC-001: No phase roadmap headers in README.md"
fi

# TC-DOC-001b: README.md must not contain deep architecture sections
if grep -qE "^## P2P Daemon Implementation|^## Core Components|^## Network Protocols" README.md; then
    fail "TC-DOC-001b: Developer architecture sections found in README.md (belongs in DEVELOPMENT.md)"
else
    pass "TC-DOC-001b: No developer architecture sections in README.md"
fi

# TC-DOC-007: DEVELOPMENT.md must exist and be non-trivial (>10 lines)
if [ -f DEVELOPMENT.md ]; then
    LINE_COUNT=$(wc -l < DEVELOPMENT.md)
    if [ "$LINE_COUNT" -gt 10 ]; then
        pass "TC-DOC-007: DEVELOPMENT.md exists ($LINE_COUNT lines)"
    else
        fail "TC-DOC-007: DEVELOPMENT.md exists but is too short ($LINE_COUNT lines; expected >10)"
    fi
else
    fail "TC-DOC-007: DEVELOPMENT.md does not exist"
fi

echo ""
echo "Results: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
