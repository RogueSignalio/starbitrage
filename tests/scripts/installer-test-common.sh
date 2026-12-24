#!/usr/bin/env bash
# =============================================================================
# installer-test-common.sh — shared sandbox + mock systemctl for installer tests
#
# Usage: source "$(dirname "$0")/installer-test-common.sh"
#
# After sourcing, the following are exported for the calling test:
#   FAKE_HOME          temp directory used as $HOME
#   XDG_CONFIG_HOME    $FAKE_HOME/.config
#   XDG_DATA_HOME      $FAKE_HOME/.local/share
#   XDG_STATE_HOME     $FAKE_HOME/.local/state
#   MOCK_SYSTEMCTL_DIR directory containing the mock systemctl
#   SYSTEMCTL_LOG      file where mock systemctl records every invocation
#
# The caller MUST add "$FAKE_HOME" to its own cleanup trap.
#
# #112 rebrand (SE run #1662 Chunk 6): mock state files renamed
# (sbd-active/sbd-restarts), the mock make installs sb/sbd/sbadmin, and
# the mock systemctl supports the #104 user-bus probe pattern
# (`--user show-environment` exit status via $FAKE_HOME/bus-unusable).
# =============================================================================

set -euo pipefail

# Avoid double-sourcing.
if [[ "${_SB_INSTALLER_COMMON_SOURCED:-}" = "1" ]]; then
    return 0
fi
_SB_INSTALLER_COMMON_SOURCED=1

# Reuse an existing FAKE_HOME if the test already created one.
# Capture real HOME before redirecting, so Rust toolchain defaults stay correct.
_SB_REAL_HOME="${HOME:-}"
if [[ -z "${FAKE_HOME:-}" ]]; then
    FAKE_HOME=$(mktemp -d)
fi
export FAKE_HOME
export HOME="$FAKE_HOME"
# Preserve real Rust toolchain dirs; rustc/rustup break if HOME is redirected
# and these are left pointing at the sandbox.
export CARGO_HOME="${CARGO_HOME:-$_SB_REAL_HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$_SB_REAL_HOME/.rustup}"
export XDG_CONFIG_HOME="$FAKE_HOME/.config"
export XDG_DATA_HOME="$FAKE_HOME/.local/share"
export XDG_STATE_HOME="$FAKE_HOME/.local/state"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME"

# Remove the session-bus addresses so that even if a test accidentally reaches
# the real systemctl binary it cannot connect to the user's systemd manager.
unset DBUS_SESSION_BUS_ADDRESS
unset XDG_RUNTIME_DIR

MOCK_SYSTEMCTL_DIR="$FAKE_HOME/.mock-systemctl"
mkdir -p "$MOCK_SYSTEMCTL_DIR"
export MOCK_SYSTEMCTL_DIR

SYSTEMCTL_LOG="$FAKE_HOME/systemctl.log"
export SYSTEMCTL_LOG

# Mock state files (tests may pre-create these to influence behaviour):
#   $FAKE_HOME/sbd-active      -> is-active reports active
#   $FAKE_HOME/sbd-restarts    -> show reports ActiveState=inactive and this NRestarts count
#   $FAKE_HOME/environment     -> show-environment emits these lines
#   $FAKE_HOME/bus-unusable    -> show-environment exits 1 (#104: no user D-Bus)

cat > "$MOCK_SYSTEMCTL_DIR/systemctl" <<'EOF'
#!/usr/bin/env bash
# Mock systemctl for installer tests. Logs every invocation to $SYSTEMCTL_LOG.
echo "systemctl $*" >> "$SYSTEMCTL_LOG"
case "$1" in
  --user)
    shift
    case "$1" in
      daemon-reload)
        # #104 / TC-104-003: pre-create $FAKE_HOME/daemon-reload-fails to
        # make this invocation exit 1 (simulated mid-setup failure).
        if [[ -f "$FAKE_HOME/daemon-reload-fails" ]]; then
          echo "Failed to connect to user scope bus via local transport" >&2
          exit 1
        fi
        exit 0
        ;;
      enable|start|stop|restart|status) exit 0 ;;
      is-active)
        if [[ -f "$FAKE_HOME/sbd-active" ]]; then
          echo "active"
          exit 0
        fi
        echo "inactive"
        exit 3
        ;;
      show)
        # Respect -p property requests like real systemctl --user show.
        local _want_active=false _want_restarts=false
        while [[ $# -gt 1 ]]; do
          case "$2" in
            -p)
              case "$3" in
                ActiveState) _want_active=true ;;
                NRestarts) _want_restarts=true ;;
              esac
              shift 2
              ;;
            *) shift ;;
          esac
        done
        if [[ -f "$FAKE_HOME/sbd-restarts" ]]; then
          $_want_active && echo "ActiveState=inactive"
          $_want_restarts && echo "NRestarts=$(cat "$FAKE_HOME/sbd-restarts")"
        else
          $_want_active && echo "ActiveState=active"
          $_want_restarts && echo "NRestarts=0"
        fi
        exit 0
        ;;
      show-environment)
        # #104 / TC-104-001: $FAKE_HOME/bus-unusable simulates a host where
        # the user systemd bus cannot connect ("Failed to connect to user
        # scope bus via local transport"); otherwise the $FAKE_HOME/
        # environment file lines (or nothing) are emitted with exit 0.
        if [[ -f "$FAKE_HOME/bus-unusable" ]]; then
          echo "Failed to connect to user scope bus via local transport" >&2
          exit 1
        fi
        if [[ -f "$FAKE_HOME/environment" ]]; then
          cat "$FAKE_HOME/environment"
        fi
        exit 0
        ;;
    esac
    ;;
esac
echo "mock-systemctl: unhandled invocation: $*" >&2
exit 1
EOF
chmod +x "$MOCK_SYSTEMCTL_DIR/systemctl"

# Prepend the mock to PATH so installer tests never call a real systemctl.
export PATH="$MOCK_SYSTEMCTL_DIR:$PATH"

# Guard: abort immediately if the resolved systemctl is not our mock.
# This catches tests or sub-shells that accidentally drop the mock from PATH.
_SB_RESOLVED_SYSTEMCTL=$(command -v systemctl || true)
if [[ "$_SB_RESOLVED_SYSTEMCTL" != "$MOCK_SYSTEMCTL_DIR/systemctl" ]]; then
    echo "FATAL: installer test sandbox leaked to real systemctl" >&2
    echo "  resolved: ${_SB_RESOLVED_SYSTEMCTL:-<not found>}" >&2
    echo "  expected: $MOCK_SYSTEMCTL_DIR/systemctl" >&2
    exit 1
fi

# Create a minimal mock `sbd` binary for installer tests. It supports the
# `--init-config --config=... [--budget-mbps=...] [--data-dir=...]` invocation
# used by install.sh after `make install`, writing a skeleton config file
# (including the user-scope `pid_file = "sbd.pid"` line that TC-119-005
# inspects).
# Usage: sb_install_mock_sbd <sbd_path>
sb_install_mock_sbd() {
    local sbd_path="$1"
    cat > "$sbd_path" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
_config=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --init-config) ;;
    --config=*) _config="${1#--config=}" ;;
    --budget-mbps=*|--data-dir=*) ;;
    *) echo "mock sbd: unhandled arg $1" >&2; exit 1 ;;
  esac
  shift
done
if [[ -n "$_config" ]]; then
  install -d "$(dirname "$_config")"
  cat > "$_config" <<'TOML'
[daemon]
pid_file = "sbd.pid"

[network]
available_default_mbps = 100
TOML
fi
exit 0
EOF
    chmod +x "$sbd_path"
}

# Write a mock `make` script that copies mock `sb`/`sbd`/`sbadmin` binaries
# into `$PREFIX/bin/` when invoked with `install PREFIX=...`.
# Usage: sb_install_mock_make <make_path> <sbd_source_path> [sentinel_path]
# If sentinel_path is supplied, the mock make touches that file after
# installing so tests can verify the install step ran.
sb_install_mock_make() {
    local make_path="$1"
    local sbd_source="$2"
    local sentinel_path="${3:-}"
    cat > "$make_path" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
while [[ $# -gt 0 ]]; do
  case "$1" in
    PREFIX=*|GAME_DIR_NAME=*) ;;
    install)
      for arg in "$@"; do
        case "$arg" in
          PREFIX=*) PREFIX="${arg#PREFIX=}" ;;
          DESTDIR=*) DESTDIR="${arg#DESTDIR=}" ;;
        esac
      done
      PREFIX="${DESTDIR:-}${PREFIX}"
      install -d "${PREFIX}/bin"
      install -m 755 "SBD_SRC" "${PREFIX}/bin/sbd"
      # The CLI + admin binaries are clones of the mock sbd (the installer
      # only executes sbd post-install; sb/sbadmin need only exist).
      install -m 755 "SBD_SRC" "${PREFIX}/bin/sb"
      install -m 755 "SBD_SRC" "${PREFIX}/bin/sbadmin"
      # Mirror the real Makefile: provision the game + share dirs.
      install -d "${PREFIX}/games/rogue_signal/starbitrage"
      install -d "${PREFIX}/share/rogue_signal/starbitrage"
      [[ -n "SENTINEL_PATH" ]] && touch "SENTINEL_PATH"
      exit 0
      ;;
    uninstall)
      # Parse PREFIX here too: the install arm's parsing never ran.
      for arg in "$@"; do
        case "$arg" in
          PREFIX=*) PREFIX="${arg#PREFIX=}" ;;
          DESTDIR=*) DESTDIR="${arg#DESTDIR=}" ;;
        esac
      done
      PREFIX="${DESTDIR:-}${PREFIX}"
      for _b in sb sbd sbadmin; do
        rm -f "${PREFIX}/bin/${_b}"
      done
      rm -rf "${PREFIX}/games/rogue_signal/starbitrage"
      rm -rf "${PREFIX}/share/rogue_signal/starbitrage"
      exit 0
      ;;
    *) echo "mock make: unhandled target/arg $1" >&2; exit 1 ;;
  esac
  shift
done
echo "mock make: no target specified" >&2
exit 1
EOF
    # Substitute the caller's paths into the script safely.
    sed -i "s|SBD_SRC|$sbd_source|g" "$make_path"
    sed -i "s|SENTINEL_PATH|$sentinel_path|g" "$make_path"
    chmod +x "$make_path"
}

unset _SB_RESOLVED_SYSTEMCTL
