#!/usr/bin/env bash
# TC-REPO-049: Repo hygiene regression guard for issue #49
# Guards against galactic-center-seed.db being re-added to the repo.
#
# Tests: TC-REPO-001, TC-REPO-002, TC-REPO-005
# Run: ./tests/scripts/tc-repo-049.sh  (from repo root)
set -euo pipefail

PASS=0
FAIL=0

pass() { echo "PASS: $*"; PASS=$((PASS + 1)); }
fail() { echo "FAIL: $*"; FAIL=$((FAIL + 1)); }

# TC-REPO-001: galactic-center-seed.db not tracked by git
COUNT=$(git ls-files galactic-center-seed.db | wc -l)
if [ "$COUNT" -eq 0 ]; then
    pass "TC-REPO-001: galactic-center-seed.db not tracked by git"
else
    fail "TC-REPO-001: galactic-center-seed.db is still tracked by git"
fi

# TC-REPO-002: galactic-center-seed.db in .gitignore
if grep -qF "galactic-center-seed.db" .gitignore; then
    pass "TC-REPO-002: galactic-center-seed.db in .gitignore"
else
    fail "TC-REPO-002: galactic-center-seed.db missing from .gitignore"
fi

# TC-REPO-005: no hardcoded references in source files
# Exclude: .gitignore (expected), qa/ test-case docs (expected), this script itself
REFS=$(grep -rl "galactic-center-seed" \
    --include="*.rs" \
    --include="*.toml" \
    --include="Makefile" \
    . 2>/dev/null || true)
if [ -z "$REFS" ]; then
    pass "TC-REPO-005: no hardcoded references in source/config/scripts"
else
    fail "TC-REPO-005: references found in: $REFS"
fi

echo ""
echo "Results: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
