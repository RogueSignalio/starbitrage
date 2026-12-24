#!/usr/bin/env bash
# TC-RUST-009: rustup already on PATH with old toolchain → calls `rustup update stable`
# (not a fresh curl install); re-check after update passes; install proceeds.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
RUSTUP_UPDATE_SENTINEL="$T/rustup_update_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (present but paired with old toolchain)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — old version (1.84.0, below MSRV)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.0 (abc1234 2025-01-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# Mock rustup: when 'update stable' is called, creates .cargo/env + updated rustc 1.85.0.
# TC_RUST_SENTINEL is passed via environment so the single-quoted heredoc can stay clean.
export TC_RUST_SENTINEL="$RUSTUP_UPDATE_SENTINEL"
cat > "$MOCK_BIN/rustup" <<'RUSTUPEOF'
#!/usr/bin/env bash
if [ "$1" = "update" ] && [ "$2" = "stable" ]; then
    touch "$TC_RUST_SENTINEL"
    CARGO_BIN="$HOME/.cargo/bin"
    mkdir -p "$CARGO_BIN"
    printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
    printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
    chmod +x "$CARGO_BIN/cargo"
    printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' \
        > "$CARGO_BIN/rustc"
    chmod +x "$CARGO_BIN/rustc"
    echo "info: syncing channel updates for 'stable-x86_64-unknown-linux-gnu'"
    exit 0
fi
echo "error: unexpected rustup invocation: $*" >&2
exit 1
RUSTUPEOF
chmod +x "$MOCK_BIN/rustup"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(TC_RUST_SENTINEL="$RUSTUP_UPDATE_SENTINEL" \
    PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# rustup update stable must have been called (not a curl-based fresh install)
[ -f "$RUSTUP_UPDATE_SENTINEL" ] \
    || { echo "FAIL: 'rustup update stable' was not called — wrong install path taken"; exit 1; }

# make must have been called (install proceeded after update)
[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called"; exit 1; }

# Output must mention updating/MSRV
echo "$OUTPUT" | grep -qi "updating\|update\|msrv\|1\.84\|1\.85\|required\|rust" \
    || { echo "FAIL: output should mention Rust update; got: $OUTPUT"; exit 1; }

echo "PASS: TC-RUST-009"
