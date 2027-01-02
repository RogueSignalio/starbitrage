#!/usr/bin/env bash
# TC-88-032: sb --version reports the installed build's version after a full
# mocked install.  Derivation (#120 3A re-baseline): AC§88/§89§6 cross-issue
# version check pinned to the current release.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Mock sbd binary that supports --init-config.
sb_install_mock_sbd "$MOCK_BIN/sbd"

# Mock sb binary that reports the current version (0.10.1, #29 Chunk 4 / SE #1715).
cat > "$MOCK_BIN/sb" <<'EOF'
#!/usr/bin/env bash
if [[ "$1" == "--version" ]]; then
    echo "sb 0.10.1"
    exit 0
fi
echo "mock sb: unhandled arg $1" >&2
exit 1
EOF
chmod +x "$MOCK_BIN/sb"

# Mock make that installs both sb and sbd.
cat > "$MOCK_BIN/make" <<EOF
#!/usr/bin/env bash
set -euo pipefail
while [[ \$# -gt 0 ]]; do
  case "\$1" in
    PREFIX=*|GAME_DIR_NAME=*) ;;
    install)
      for arg in "\$@"; do
        case "\$arg" in
          PREFIX=*) PREFIX="\${arg#PREFIX=}" ;;
        esac
      done
      install -d "\${PREFIX}/bin"
      install -m 755 "$MOCK_BIN/sb" "\${PREFIX}/bin/sb"
      install -m 755 "$MOCK_BIN/sbd" "\${PREFIX}/bin/sbd"
      exit 0
      ;;
    uninstall) exit 0 ;;
    *) echo "mock make: unhandled target/arg \$1" >&2; exit 1 ;;
  esac
  shift
done
echo "mock make: no target specified" >&2
exit 1
EOF
chmod +x "$MOCK_BIN/make"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PREFIX="$T/usr"
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$PREFIX" >"$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install.sh exited $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

[ -x "$PREFIX/bin/sb" ] || { echo "FAIL: sb binary not installed at $PREFIX/bin/sb"; exit 1; }

VERSION_OUTPUT=$("$PREFIX/bin/sb" --version)
echo "sb --version output: $VERSION_OUTPUT"
[[ "$VERSION_OUTPUT" == *"0.10.1"* ]] || { echo "FAIL: sb --version does not report 0.10.1"; exit 1; }

echo "PASS: TC-88-032"
