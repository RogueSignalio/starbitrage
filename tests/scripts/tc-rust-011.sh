#!/usr/bin/env bash
# TC-RUST-011: $HOME/.cargo/env does not exist after rustup install → exit 2 with clear message
# curl "succeeds" but does not create .cargo/env; rustc cannot be found in re-check → exit 2.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# No cargo/rustc in MOCK_BIN — Rust absent, triggering rustup install
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

# curl mock: "installs" successfully but does NOT create .cargo/env or any binaries.
# This simulates a broken rustup installer that exits 0 without setting up the toolchain.
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/bin/sh
# Simulate a rustup installer that exits successfully but creates nothing
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected non-zero exit when .cargo/env not created after install"; exit 1; } \
    || RC=$?

[ "$RC" -eq 2 ] || { echo "FAIL: exit $RC (expected 2)"; echo "$OUTPUT"; exit 1; }

# .cargo/env must NOT exist (confirms mock behaved correctly)
[ ! -f "$FAKE_HOME/.cargo/env" ] \
    || { echo "FAIL: precondition failed — .cargo/env was created unexpectedly"; exit 1; }

# Error must indicate a post-install failure (missing env/unverifiable version, or version still
# below MSRV if a system rustc was found on PATH instead of .cargo/bin)
echo "$OUTPUT" | grep -qi "could not verify\|does not meet.*msrv\|still.*does not meet\|\.cargo.*env\|re-run" \
    || { echo "FAIL: error must reference post-install Rust failure; got: $OUTPUT"; exit 1; }

echo "PASS: TC-RUST-011"
