#!/usr/bin/env bash
# TC-INT-001: Full end-to-end — Rust absent + install dir not on PATH → both fixed with -y
# curl mock installs Rust; after install, ~/.bashrc is updated with export line; exit 0.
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

# curl mock: simulates rustup installer — creates .cargo/env + binaries in .cargo/bin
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

# No cargo/rustc in MOCK_BIN — Rust is absent
# Create empty ~/.bashrc (bash shell) — install dir not on PATH
touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $T/usr/bin is NOT in PATH

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# --- Rust fix verification ---
# .cargo/env must exist (rustup ran)
[ -f "$FAKE_HOME/.cargo/env" ] \
    || { echo "FAIL: \$HOME/.cargo/env not created — Rust install did not run"; exit 1; }

# make must have been called (Rust check passed, install proceeded)
[ -f "$MAKE_SENTINEL" ] \
    || { echo "FAIL: make was not called — something failed before install"; exit 1; }

# --- PATH fix verification ---
# ~/.bashrc must contain the export line for the install dir
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line for install dir not found in ~/.bashrc"; \
         echo "~/.bashrc contents:"; cat "$FAKE_HOME/.bashrc"; exit 1; }

# Output must mention both Rust installation and PATH update activity
echo "$OUTPUT" | grep -qi "rust\|rustup\|install" \
    || { echo "FAIL: output should mention Rust installation; got: $OUTPUT"; exit 1; }

echo "PASS: TC-INT-001"
