#!/usr/bin/env bash
# TC-RUST-018: `rustup update stable` returns non-zero → exit 2 with error message
# rustup is on PATH; old toolchain (1.84.0); rustup mock exits 1 on "update stable".
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (present but old toolchain)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — below MSRV (1.84.0)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.0 (abc1234 2025-01-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock rustup: exits 1 on "update stable" (simulates update failure)
cat > "$MOCK_BIN/rustup" <<'RUSTUPEOF'
#!/bin/sh
if [ "$1" = "update" ] && [ "$2" = "stable" ]; then
    echo "error: toolchain 'stable-x86_64-unknown-linux-gnu' could not be updated" >&2
    exit 1
fi
echo "error: unexpected rustup invocation: $*" >&2
exit 1
RUSTUPEOF
chmod +x "$MOCK_BIN/rustup"

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected non-zero exit when rustup update stable fails"; exit 1; } \
    || RC=$?

[ "$RC" -eq 2 ] || { echo "FAIL: exit $RC (expected 2)"; echo "$OUTPUT"; exit 1; }

# Must print a clear error about the update failure
echo "$OUTPUT" | grep -qi "rustup.*failed\|update.*failed\|failed.*update\|'rustup update" \
    || { echo "FAIL: error must mention rustup update failure; got: $OUTPUT"; exit 1; }

# Install must NOT silently continue (make should not have been called)
# (No make sentinel needed — if exit was 2, make didn't run)

echo "PASS: TC-RUST-018"
