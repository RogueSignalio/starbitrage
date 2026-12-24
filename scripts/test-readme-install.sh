#!/usr/bin/env bash
# =============================================================================
# scripts/test-readme-install.sh — TC-DOC-001
#
# Extracts all fenced code blocks from the README install section
# (delimited by <!-- install-start --> ... <!-- install-end -->) and
# executes them sequentially in a sandbox environment.
#
# The script:
#   1. Creates an isolated temp HOME and temp PREFIX
#   2. Extracts each ```bash ... ``` block from the install section
#   3. Skips blocks that are obviously documentation-only (git clone,
#      cd, env-var export, sudo-based) or are contextually doc-only
#   4. Runs the remaining blocks in order
#   5. Asserts `sb --help` works via the installed binary
#
# Usage:
#   scripts/test-readme-install.sh
#
# Exits 0 on success, 1 on failure.
# =============================================================================

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
README="$REPO_ROOT/README.md"

# Source shared installer-test sandbox + mock systemctl (Issue #88).
source "$REPO_ROOT/tests/scripts/installer-test-common.sh"

if [[ ! -f "$README" ]]; then
    echo "FAIL: README.md not found at $REPO_ROOT" >&2
    exit 1
fi

# ---------------------------------------------------------------------------
# Create sandbox environment
# ---------------------------------------------------------------------------
SANDBOX_HOME="$FAKE_HOME"
SANDBOX_PREFIX=$(mktemp -d)
trap 'rm -rf "$SANDBOX_HOME" "$SANDBOX_PREFIX"' EXIT

echo "==> Sandbox HOME   : $SANDBOX_HOME"
echo "==> Sandbox PREFIX : $SANDBOX_PREFIX"

# ---------------------------------------------------------------------------
# Extract fenced bash blocks from the install section
# ---------------------------------------------------------------------------
TMPBLOCKS=$(mktemp)
trap 'rm -f "$TMPBLOCKS"; rm -rf "$SANDBOX_HOME" "$SANDBOX_PREFIX"' EXIT

awk '
    /<!-- install-start -->/ { in_section=1; next }
    /<!-- install-end -->/   { in_section=0; next }
    in_section && /^```bash/ { in_block=1; next }
    in_block && /^```/       { in_block=0; print "---BLOCK_END---"; next }
    in_block                 { print }
' "$README" > "$TMPBLOCKS"

if [[ ! -s "$TMPBLOCKS" ]]; then
    echo "FAIL: No code blocks found between install markers in README.md" >&2
    exit 1
fi

echo "==> Extracted code blocks:"
cat "$TMPBLOCKS"
echo ""

# ---------------------------------------------------------------------------
# Execute each block, skipping doc-only / destructive ones
# ---------------------------------------------------------------------------
BLOCK=""
BLOCK_NUM=0
PASS=0
SKIP=0
FAIL=0

run_block() {
    local block="$1"
    local num="$2"

    # Skip blocks that are doc-only, require git clone, require sudo, use
    # placeholder paths that can't be created (e.g. /path/to/...), or uninstall
    # the binary we need for the final verification.
    if echo "$block" | grep -qE '^git clone|^cd starbitrage|export STARBITRAGE_DATA_DIR|sudo|--system|--uninstall|/path/to/'; then
        echo "  [block $num] SKIP (doc-only / env-specific / destructive)"
        SKIP=$((SKIP+1))
        return
    fi

    # Substitute PREFIX placeholder and force non-interactive + custom prefix
    # for install.sh invocations in the sandbox.  Be robust: README blocks may
    # use -y, --no-systemd, --uninstall, or --help, and may have inline
    # comments.  Insert flags before any '#' so they are not swallowed by the
    # comment.
    local adapted_block
    adapted_block=$(echo "$block" | \
        sed -E "s|^(\./install\.sh)( [^#]*)?(#.*)?$|\1 -y\2 --prefix=${SANDBOX_PREFIX} \3|g" | \
        sed -E "s|-y -y|-y|g" | \
        sed "s|\$HOME/starbitrage|${SANDBOX_PREFIX}|g" | \
        sed "s|sb --help|${SANDBOX_PREFIX}/bin/sb --help|g" | \
        sed "s|make install PREFIX=\$HOME/starbitrage|make install PREFIX=${SANDBOX_PREFIX}|g"
    )

    echo "  [block $num] Running:"
    echo "$adapted_block" | sed 's/^/    /'
    echo ""

    if (
        cd "$REPO_ROOT"
        # Preserve CARGO_HOME / RUSTUP_HOME so the Rust toolchain stays
        # reachable even though we redirect HOME to the sandbox.
        export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
        export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
        export HOME="$SANDBOX_HOME"
        export PREFIX="$SANDBOX_PREFIX"
        # Mock systemctl must shadow any real systemctl inside the block.
        export PATH="$MOCK_SYSTEMCTL_DIR:$PATH"
        bash -c "$adapted_block"
    ); then
        echo "  [block $num] PASS"
        PASS=$((PASS+1))
    else
        echo "  [block $num] FAIL" >&2
        FAIL=$((FAIL+1))
    fi
}

while IFS= read -r line; do
    if [[ "$line" = "---BLOCK_END---" ]]; then
        if [[ -n "$BLOCK" ]]; then
            BLOCK_NUM=$((BLOCK_NUM+1))
            run_block "$BLOCK" "$BLOCK_NUM"
        fi
        BLOCK=""
    else
        BLOCK+="${line}"$'\n'
    fi
done < "$TMPBLOCKS"

# Flush last block if file didn't end with marker
if [[ -n "$BLOCK" ]]; then
    BLOCK_NUM=$((BLOCK_NUM+1))
    run_block "$BLOCK" "$BLOCK_NUM"
fi

# ---------------------------------------------------------------------------
# Final assertion: sb --help must work
# ---------------------------------------------------------------------------
echo ""
echo "==> Asserting 'sb --help' is reachable after install..."
if "$SANDBOX_PREFIX/bin/sb" --help >/dev/null 2>&1; then
    echo "    sb --help: PASS"
    PASS=$((PASS+1))
else
    echo "    sb --help: FAIL (binary not usable or not found)" >&2
    FAIL=$((FAIL+1))
fi

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------
echo ""
echo "==> TC-DOC-001 results: $PASS passed, $FAIL failed, $SKIP skipped"

if [[ "$FAIL" -gt 0 ]]; then
    exit 1
fi
exit 0
