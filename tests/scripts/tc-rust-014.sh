#!/usr/bin/env bash
# TC-RUST-014: Malformed/nightly rustc version output → treated as too old, offers rustup,
# install proceeds; no crash, no double-space in error message (BUG-001 guard).
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (present)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — nightly version (no semver X.Y.Z; rust_version_from_output returns empty)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc nightly-2025-01-01"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# curl mock: provides a valid 1.85.0 install so the overall run succeeds
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/usr/bin/env bash
CARGO_BIN="$HOME/.cargo/bin"
mkdir -p "$CARGO_BIN"
printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
chmod +x "$CARGO_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' \
    > "$CARGO_BIN/rustc"
chmod +x "$CARGO_BIN/rustc"
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

# Install must succeed (not crash)
[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# Output must contain a warning about the malformed version
echo "$OUTPUT" | grep -qi "warn\|could not parse\|nightly\|malformed" \
    || { echo "FAIL: output should warn about unparseable version; got: $OUTPUT"; exit 1; }

# BUG-001 guard: must NOT have double-space "Rust  found" (two consecutive spaces after "Rust ")
echo "$OUTPUT" | grep -q "Rust  " \
    && { echo "FAIL: BUG-001 — double-space found in output: $OUTPUT"; exit 1; } || true

# make must have been called (install proceeded past the malformed-version case)
[ -f "$MAKE_SENTINEL" ] \
    || { echo "FAIL: make was not called — install did not complete"; exit 1; }

echo "PASS: TC-RUST-014"
