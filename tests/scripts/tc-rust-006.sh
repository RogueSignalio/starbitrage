#!/usr/bin/env bash
# TC-RUST-006: After rustup mock install, $HOME/.cargo/env is sourced, re-check passes, install proceeds
# Rust absent initially; curl mock creates .cargo/env + rustc 1.85.0 in .cargo/bin only;
# install.sh must source .cargo/env for the re-check to find rustc.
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

# curl mock: creates .cargo/env and places cargo/rustc in .cargo/bin ONLY.
# IMPORTANT: cargo/rustc are NOT in MOCK_BIN, so the re-check only passes if
# install.sh sources .cargo/env (which prepends .cargo/bin to PATH).
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/usr/bin/env bash
CARGO_BIN="$HOME/.cargo/bin"
mkdir -p "$CARGO_BIN"
# Write .cargo/env — install.sh must source this for the re-check to succeed
printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
# Mock cargo
printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
chmod +x "$CARGO_BIN/cargo"
# Mock rustc 1.85.0 (at MSRV)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' \
    > "$CARGO_BIN/rustc"
chmod +x "$CARGO_BIN/rustc"
# Output a no-op shell script for "sh -s -- -y --default-toolchain stable"
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

# No cargo/rustc in MOCK_BIN — Rust is absent until .cargo/env is sourced
SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# .cargo/env must have been created by the curl mock
[ -f "$FAKE_HOME/.cargo/env" ] \
    || { echo "FAIL: \$HOME/.cargo/env was not created; env sourcing could not have occurred"; exit 1; }

# make must have been called — confirms rustup → source .cargo/env → re-check passed → install ran
[ -f "$MAKE_SENTINEL" ] \
    || { echo "FAIL: make was not called — env sourcing or re-check may have failed"; exit 1; }

# No error output about Rust version after install
echo "$OUTPUT" | grep -qi "could not verify\|error.*rust" \
    && { echo "FAIL: unexpected error output: $OUTPUT"; exit 1; } || true

echo "PASS: TC-RUST-006"
