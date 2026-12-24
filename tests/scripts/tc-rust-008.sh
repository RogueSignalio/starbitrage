#!/usr/bin/env bash
# TC-RUST-008: Rust 1.84.9 (one patch below MSRV) — detected as too old, rustup triggered
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# 1.84.9 — one patch below MSRV, must be rejected
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.9 (abc1234 2025-02-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

# curl mock: installs rustup with 1.85.0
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

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0 after rustup update)"; echo "$OUTPUT"; exit 1; }

# Output must mention version requirement / MSRV
echo "$OUTPUT" | grep -qi "1\.85\|msrv\|required\|1\.84" \
    || { echo "FAIL: output must mention MSRV; got: $OUTPUT"; exit 1; }

[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called"; exit 1; }

echo "PASS: TC-RUST-008"
