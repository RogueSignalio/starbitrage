#!/usr/bin/env bash
# TC-INT-002: Full end-to-end — Old Rust (1.84.0) + install dir not on PATH → both fixed with -y
# rustup on PATH; "rustup update stable" upgrades to 1.85.0; ~/.bashrc updated; exit 0.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (present but old toolchain)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — 1.84.0 (below MSRV)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.0 (abc1234 2025-01-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# Mock rustup: succeeds on "update stable", creates .cargo/env + updated rustc 1.85.0
cat > "$MOCK_BIN/rustup" <<'RUSTUPEOF'
#!/usr/bin/env bash
if [ "$1" = "update" ] && [ "$2" = "stable" ]; then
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

# Create empty ~/.bashrc (bash shell) — install dir not on PATH
touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $T/usr/bin is NOT in PATH

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# --- Rust update verification ---
# .cargo/env must have been created by rustup update mock
[ -f "$FAKE_HOME/.cargo/env" ] \
    || { echo "FAIL: \$HOME/.cargo/env not created — rustup update mock did not run"; exit 1; }

# make must have been called (re-check passed 1.85.0, install proceeded)
[ -f "$MAKE_SENTINEL" ] \
    || { echo "FAIL: make was not called — version re-check or install failed"; exit 1; }

# Output must mention the old version / MSRV requirement
echo "$OUTPUT" | grep -qi "1\.84\|1\.85\|msrv\|required\|rust" \
    || { echo "FAIL: output should mention MSRV / old version; got: $OUTPUT"; exit 1; }

# --- PATH fix verification ---
# ~/.bashrc must contain the export line for the install dir
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line for install dir not found in ~/.bashrc"; \
         echo "~/.bashrc contents:"; cat "$FAKE_HOME/.bashrc"; exit 1; }

echo "PASS: TC-INT-002"
