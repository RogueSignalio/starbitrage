#!/usr/bin/env bash
# TC-VER-003: tw --version / -V channel separation — version string on stdout,
#             empty stderr, exit code 0 for both flag forms.
set -euo pipefail
cd "$(dirname "$0")/../.."

BINARY="./target/release/sb"

if [ ! -x "$BINARY" ]; then
    echo "SKIP: binary not found at $BINARY — run 'cargo build --release' first"
    exit 0
fi

# ---------------------------------------------------------------------------
# --version
# ---------------------------------------------------------------------------
OUT=$(     "$BINARY" --version 2>/dev/null)
ERR=$( "$BINARY" --version 2>&1 >/dev/null )
RC_OUT=0; "$BINARY" --version >/dev/null 2>&1 || RC_OUT=$?

[ "$RC_OUT" -eq 0 ] \
    || { echo "FAIL: --version returned exit $RC_OUT (expected 0)"; exit 1; }
[ -n "$OUT" ] \
    || { echo "FAIL: --version produced no stdout"; exit 1; }
echo "$OUT" | grep -qE "[0-9]+\.[0-9]+" \
    || { echo "FAIL: --version stdout does not look like a version string: $OUT"; exit 1; }
[ -z "$ERR" ] \
    || { echo "FAIL: --version wrote to stderr: $ERR"; exit 1; }

# ---------------------------------------------------------------------------
# -V (short form)
# ---------------------------------------------------------------------------
OUT_V=$(    "$BINARY" -V 2>/dev/null)
ERR_V=$( "$BINARY" -V 2>&1 >/dev/null )
RC_V=0; "$BINARY" -V >/dev/null 2>&1 || RC_V=$?

[ "$RC_V" -eq 0 ] \
    || { echo "FAIL: -V returned exit $RC_V (expected 0)"; exit 1; }
[ -n "$OUT_V" ] \
    || { echo "FAIL: -V produced no stdout"; exit 1; }
echo "$OUT_V" | grep -qE "[0-9]+\.[0-9]+" \
    || { echo "FAIL: -V stdout does not look like a version string: $OUT_V"; exit 1; }
[ -z "$ERR_V" ] \
    || { echo "FAIL: -V wrote to stderr: $ERR_V"; exit 1; }

echo "PASS: TC-VER-003"
