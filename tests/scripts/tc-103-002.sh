#!/usr/bin/env bash
# TC-103-002 [BVA]: ordering matrix for the #103 make prerequisite check.
#   (a) --system without sudo still exits 3 (TC-SHP-002 privilege check runs
#       BEFORE the make check);
#   (b) --dry-run exits 0 without make on PATH.
# Derivation: issue #103 / TC-103-002.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
RESTRICTED_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$RESTRICTED_BIN" "$FAKE_HOME"' EXIT

# Genuinely make-less AND sudo-less PATH (the real /usr/bin binaries are
# unreachable; coreutils are symlinked).
for _tool in /usr/bin/*; do
    _name=$(basename "$_tool")
    case "$_name" in
        make|systemctl|sudo|rustc|rustup|cargo) continue ;;
    esac
    ln -sf "$_tool" "$RESTRICTED_BIN/$_name"
done

# (a) No make AND no sudo on PATH, non-root: --system must exit 3.
PATH="$MOCK_BIN:$RESTRICTED_BIN" ./install.sh --system -y > "$FAKE_HOME/sys.out" 2>&1 \
    && RC=0 || RC=$?
[ "$RC" -eq 3 ] || { echo "FAIL: --system without sudo must exit 3, got $RC"; cat "$FAKE_HOME/sys.out"; exit 1; }

# (b) --dry-run with no make: exit 0, preview only.
PATH="$MOCK_BIN:$RESTRICTED_BIN" ./install.sh --dry-run -y > "$FAKE_HOME/dry.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: --dry-run must exit 0 without make, got $RC"; cat "$FAKE_HOME/dry.out"; exit 1; }
grep -q "dry-run" "$FAKE_HOME/dry.out" \
    || { echo "FAIL: dry-run output must show the plan"; cat "$FAKE_HOME/dry.out"; exit 1; }

echo "PASS: TC-103-002"
