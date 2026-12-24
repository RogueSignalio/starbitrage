#!/usr/bin/env bash
# TC-RUST-002: Rust not on PATH — non-interactive (-y) → auto-install via curl mock → succeed
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# Mock curl: side-effects $HOME with .cargo environment and mock binaries, then
# outputs "exit 0" for the piped "sh -s -- -y" invocation.
# TC_RUST_POST_VER controls the post-install rustc version (default 1.85.0).
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/usr/bin/env bash
CARGO_BIN="$HOME/.cargo/bin"
mkdir -p "$CARGO_BIN"
# Write .cargo/env — $PATH is a literal; expands when sourced by install.sh
printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
# Create mock cargo
printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
chmod +x "$CARGO_BIN/cargo"
# Create mock rustc with configurable version
_ver="${TC_RUST_POST_VER:-1.85.0}"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc %s (abc1234 2025-01-01)"\nexit 0\n' \
    "$_ver" > "$CARGO_BIN/rustc"
chmod +x "$CARGO_BIN/rustc"
# Output no-op shell code for "sh -s -- -y" to execute successfully
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

# No cargo/rustc in MOCK_BIN — Rust absent
SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" TC_RUST_POST_VER="1.85.0" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# .cargo/env must have been created by the curl mock
[ -f "$FAKE_HOME/.cargo/env" ] \
    || { echo "FAIL: \$HOME/.cargo/env was not created by rustup mock"; exit 1; }

# make must have been called (install proceeded past Rust check)
[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called; Rust check may not have completed"; exit 1; }

# Output must mention MSRV and the install action
echo "$OUTPUT" | grep -qi "rust\|1\.85\|rustup\|install" \
    || { echo "FAIL: output should mention Rust installation"; exit 1; }

echo "PASS: TC-RUST-002"
