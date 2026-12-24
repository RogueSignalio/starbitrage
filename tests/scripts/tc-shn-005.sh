#!/usr/bin/env bash
# TC-SHN-005: --data-dir flag; runtime env var resolution for STARBITRAGE_DATA_DIR
#
# Verifies:
#   1. install.sh -y --data-dir=DIR creates DIR mode 0700 at install time
#   2. install.sh stdout includes export guidance for STARBITRAGE_DATA_DIR
#   3. tw honours STARBITRAGE_DATA_DIR at runtime (writes DB to custom dir)
#   4. Without the env var, tw falls back to $HOME/.starbitrage/ and does NOT
#      touch the custom dir (negative confirmation)
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
DATA_DIR="$T/data"
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

# ---------------------------------------------------------------------------
# Steps 3-4: Install with --data-dir; capture stdout; assert exit 0
# ---------------------------------------------------------------------------
OUTPUT=$(./install.sh -y --prefix="$T/usr" --data-dir="$DATA_DIR" 2>&1)
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install.sh exited $RC"; exit 1; }

# ---------------------------------------------------------------------------
# Step 5: DATA_DIR exists, is a directory, mode 0700
# ---------------------------------------------------------------------------
[ -d "$DATA_DIR" ] || { echo "FAIL: DATA_DIR '$DATA_DIR' was not created by install.sh"; exit 1; }
MODE=$(stat -c "%a" "$DATA_DIR")
[ "$MODE" = "700" ] || { echo "FAIL: DATA_DIR mode is $MODE, expected 700"; exit 1; }

# ---------------------------------------------------------------------------
# Step 6: stdout contains export guidance line
# ---------------------------------------------------------------------------
echo "$OUTPUT" | grep -q "export STARBITRAGE_DATA_DIR" \
    || { echo "FAIL: install.sh stdout does not contain export guidance for STARBITRAGE_DATA_DIR"; exit 1; }

# ---------------------------------------------------------------------------
# Steps 7-8: Run tw init WITH env var set; assert exit 0
# ---------------------------------------------------------------------------
STARBITRAGE_DATA_DIR="$DATA_DIR" "$T/usr/bin/sb" init >/dev/null 2>&1 \
    || { echo "FAIL: tw init with STARBITRAGE_DATA_DIR=\"$DATA_DIR\" failed"; exit 1; }

# ---------------------------------------------------------------------------
# Step 9: starbitrage.db exists in DATA_DIR and is a valid SQLite file
# ---------------------------------------------------------------------------
[ -f "$DATA_DIR/starbitrage.db" ] \
    || { echo "FAIL: $DATA_DIR/starbitrage.db not created"; exit 1; }
file "$DATA_DIR/starbitrage.db" | grep -qi "sqlite" \
    || { echo "FAIL: $DATA_DIR/starbitrage.db is not identified as a SQLite file"; exit 1; }

# Record DB mtime before negative-confirmation run
DB_MTIME=$(stat -c %Y "$DATA_DIR/starbitrage.db")

# ---------------------------------------------------------------------------
# Step 10: Negative confirmation — run tw init WITHOUT env var.
#   Override HOME so the fallback path ($HOME/.starbitrage/) stays in a sandbox
#   and does not pollute the real home directory.  DATA_DIR must be untouched.
# ---------------------------------------------------------------------------
HOME="$FAKE_HOME" "$T/usr/bin/sb" init >/dev/null 2>&1 || true

DB_MTIME2=$(stat -c %Y "$DATA_DIR/starbitrage.db")
[ "$DB_MTIME2" -eq "$DB_MTIME" ] \
    || { echo "FAIL: $DATA_DIR/starbitrage.db was modified when tw ran without STARBITRAGE_DATA_DIR (mtime changed from $DB_MTIME to $DB_MTIME2)"; exit 1; }

echo "PASS: TC-SHN-005"
