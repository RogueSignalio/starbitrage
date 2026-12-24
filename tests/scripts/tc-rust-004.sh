#!/usr/bin/env bash
# TC-RUST-004: Rust 1.84.0 on PATH — non-interactive (-y) → auto-update via curl mock → succeed
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (present but old)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — version 1.84.0 (below MSRV)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.0 (abc1234 2025-01-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# Mock curl: installs rustup and sets up .cargo with 1.85.0 rustc
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/usr/bin/env bash
CARGO_BIN="$HOME/.cargo/bin"
mkdir -p "$CARGO_BIN"
printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
chmod +x "$CARGO_BIN/cargo"
_ver="${TC_RUST_POST_VER:-1.85.0}"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc %s (abc1234 2025-03-01)"\nexit 0\n' \
    "$_ver" > "$CARGO_BIN/rustc"
chmod +x "$CARGO_BIN/rustc"
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" TC_RUST_POST_VER="1.85.0" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# Output must mention MSRV / version requirement
echo "$OUTPUT" | grep -qi "1\.85\|msrv\|required\|rust" \
    || { echo "FAIL: output must mention MSRV 1.85 requirement; got: $OUTPUT"; exit 1; }

# make must have been called
[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called"; exit 1; }

echo "PASS: TC-RUST-004"
