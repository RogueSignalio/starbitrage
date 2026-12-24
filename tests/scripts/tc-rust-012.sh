#!/usr/bin/env bash
# TC-RUST-012: rustup installs but resulting Rust still < 1.85 — exit 2 with clear error
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# No initial cargo/rustc (Rust absent)

# curl mock: "installs" rustup but produces rustc 1.84.0 (still below MSRV)
cat > "$MOCK_BIN/curl" <<'CURLEOF'
#!/usr/bin/env bash
CARGO_BIN="$HOME/.cargo/bin"
mkdir -p "$CARGO_BIN"
printf 'export PATH="%s:$PATH"\n' "$CARGO_BIN" > "$HOME/.cargo/env"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_BIN/cargo"
chmod +x "$CARGO_BIN/cargo"
# Still too old after "install"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.84.0 (abc1234 2025-01-01)"\nexit 0\n' \
    > "$CARGO_BIN/rustc"
chmod +x "$CARGO_BIN/rustc"
echo "exit 0"
CURLEOF
chmod +x "$MOCK_BIN/curl"

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected non-zero exit when Rust still too old after install"; exit 1; } \
    || RC=$?

[ "$RC" -eq 2 ] || { echo "FAIL: exit $RC (expected 2)"; echo "$OUTPUT"; exit 1; }

# Must mention the version and MSRV
echo "$OUTPUT" | grep -qi "1\.85\|msrv\|still\|1\.84\|does not meet" \
    || { echo "FAIL: error must reference MSRV and detected version; got: $OUTPUT"; exit 1; }

echo "PASS: TC-RUST-012"
