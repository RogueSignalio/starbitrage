#!/usr/bin/env bash
# =============================================================================
# install.sh — Starbitrage installer
#
# A wrapper around `make install` / `make uninstall` that handles:
#   - Interactive and non-interactive modes
#   - Prerequisite checks (make, Rust/cargo toolchain)
#   - Privilege escalation to root for system-wide installs
#   - Existing-install detection and upgrade-in-place
#   - Dry-run mode (prints the make command without executing it)
#   - PATH guidance after install
#   - systemd user service + passphrase source provisioning (STARBITRAGE_*
#     only) with a fail-closed 256-bit OS-CSPRNG passphrase generator
#
# EXIT CODES (normative)
#   0  Success
#   1  User abort (interactive mode, answered 'n' at confirm prompt)
#   2  Missing prerequisite or invalid argument
#         (make not found, cargo not found, empty --prefix, unknown flag,
#          read-only PREFIX)
#   3  Privilege escalation failed
#         (--system mode, not root, sudo unavailable or rejected)
#
# Non-interactive reinstall / upgrade-in-place:
#   When run with -y / --non-interactive against an existing install, the
#   script silently upgrades the binaries in place without prompting.
#   An upgrade notice is always printed to stdout so CI logs show what happened.
#   Use --help to see full documentation.
#
# STARBITRAGE_DATA_DIR / data directory:
#   The sbd daemon resolves its SQLite database path at runtime using
#   STARBITRAGE_DATA_DIR (if set) or ~/.starbitrage/ (default).  Pass
#   --data-dir to install.sh to create that directory with the right
#   permissions during install and to receive guidance on setting the env
#   var.  (#120 3A: the daemon resolves STARBITRAGE_DATA_DIR only — legacy
#   spellings are no longer consulted.)
# =============================================================================

set -euo pipefail

# ---------------------------------------------------------------------------
# Default values
# ---------------------------------------------------------------------------
INTERACTIVE=true          # false when -y / --non-interactive is set
DRY_RUN=false
DO_UNINSTALL=false
SCOPE=""                  # "user" or "system"; auto-detected if empty
PREFIX=""                 # resolved below based on SCOPE
PREFIX_GIVEN=false        # set to true when --prefix is explicitly passed
GAME_DIR_NAME="starbitrage"
DATA_DIR=""               # optional --data-dir override
BUDGET_MBPS=""            # optional --budget-mbps override (blank = probing)
_HAVE_BUDGET_FLAG=false   # tracks if --budget-mbps was passed
SYSTEMD=""                # "" = auto-detect, "yes" = force, "no" = skip
_HAVE_SYSTEMD_FLAG=false  # tracks if --systemd was passed
_HAVE_NO_SYSTEMD_FLAG=false  # tracks if --no-systemd was passed

# Data-directory name under $HOME (never hardcoded paths in this script —
# every use goes through $HOME so tests can sandbox with a fake HOME).
_SB_DATA_DIRNAME=".starbitrage"

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------
die()    { echo "error: $*" >&2; exit 2; }
die3()   { echo "error: $*" >&2; exit 3; }
abort()  { echo "Aborted." >&2; exit 1; }
info()   { echo "==> $*"; }
warn()   { echo "warning: $*" >&2; }

# ---------------------------------------------------------------------------
# Budget validation / config helpers (Issue #89 U8 — permanent installer code)
# ---------------------------------------------------------------------------

# Validate a user-supplied --budget-mbps value.
# Rejects empty (caller decides if empty is allowed), non-numeric, zero,
# negative, NaN and infinite values.  Mirrors Config::validate() in
# src/daemon/config.rs.
sb_validate_budget_mbps() {
    local _budget="$1"
    [[ -z "$_budget" ]] && return 0
    awk -v b="$_budget" 'BEGIN {
        if (b !~ /^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$/) {
            print "error: invalid --budget-mbps '\''" b "'\'': must be a positive number" > "/dev/stderr"
            exit 2
        }
        if (b <= 0) {
            print "error: invalid --budget-mbps '\''" b "'\'': must be > 0" > "/dev/stderr"
            exit 2
        }
        exit 0
    }'
}

# Return the path sbd uses for its config file.  The daemon's default is
# ~/.starbitrage/config.toml unless overridden by --config (not exposed by
# install.sh).
sb_config_path() {
    printf '%s/%s/config.toml\n' "$HOME" "$_SB_DATA_DIRNAME"
}

# Return the absolute path to the installed sbd binary.
sb_installed_sbd_path() {
    printf '%s\n' "${PREFIX/#~/$HOME}/bin/sbd"
}

# Add budget_mbps = <budget> to an existing config file, preserving comments
# and key ordering.  The new line is inserted just before available_default_mbps
# (the next network key after the budget block); if that key is missing it is
# appended to the [network] section.
sb_set_budget_mbps_in_config() {
    local _config="$1" _budget="$2"
    if grep -qE '^[[:space:]]*budget_mbps[[:space:]]*=' "$_config"; then
        return 0
    fi
    if grep -qE '^[[:space:]]*available_default_mbps[[:space:]]*=' "$_config"; then
        sed -i "/^[[:space:]]*available_default_mbps/i budget_mbps = $_budget" "$_config"
    else
        awk -v line="budget_mbps = $_budget" '
            /^\[network\]/ { print; in_network=1; next }
            in_network && /^\[/ { print line; in_network=0 }
            { print }
            END { if (in_network) print line }
        ' "$_config" > "$_config.tmp" && mv -f "$_config.tmp" "$_config"
    fi
    info "Added budget_mbps=${_budget} to ${_config}"
}

# Return the active budget_mbps value from a config file, or empty if absent.
sb_get_budget_mbps_in_config() {
    local _config="$1"
    grep -E '^[[:space:]]*budget_mbps[[:space:]]*=' "$_config" 2>/dev/null | head -n1 | sed -E 's/^[[:space:]]*budget_mbps[[:space:]]*=[[:space:]]*//'
}

# Apply the installer-selected budget to the daemon config.
#   - Fresh install (no config): generate it with sbd --init-config.
#   - Existing config: only add budget_mbps if it is not already present;
#     never clobber other keys or overwrite an existing budget.
#   - If an explicit --budget-mbps differs from an existing active value,
#     print a clear notice explaining that the existing value was kept.
sb_apply_budget_to_config() {
    local _budget="${1:-}"
    local _config _sbd _data_dir_arg=""
    _config=$(sb_config_path)
    _sbd=$(sb_installed_sbd_path)

    # Production must use the binary installed at PREFIX/bin/sbd.  A missing
    # or non-executable daemon here means the install did not complete
    # correctly; do not silently fall back to whatever sbd happens to be on
    # PATH (issue #89 U8).
    if [[ ! -x "$_sbd" ]]; then
        echo "error: installed sbd not found or not executable at ${_sbd}" >&2
        echo "The install step did not place a working sbd binary at PREFIX/bin/sbd." >&2
        return 1
    fi

    if [[ -n "$DATA_DIR" ]]; then
        _data_dir_arg="--data-dir=$DATA_DIR"
    fi

    if [[ ! -f "$_config" ]]; then
        # Fresh install: write the complete first-run config via sbd.
        if [[ -n "$_budget" ]]; then
            info "Creating initial config with budget_mbps=${_budget}..."
            "$_sbd" --init-config --budget-mbps="$_budget" --config="$_config" $_data_dir_arg
        else
            info "Creating initial config without budget (capacity probing will be used)..."
            "$_sbd" --init-config --config="$_config" $_data_dir_arg
        fi
    else
        # Existing config: preserve everything; only add budget if absent.
        if [[ -n "$_budget" ]]; then
            if grep -qE '^[[:space:]]*budget_mbps[[:space:]]*=' "$_config"; then
                local _existing
                _existing=$(sb_get_budget_mbps_in_config "$_config")
                info "Existing budget_mbps=${_existing} in ${_config}; leaving it untouched."
                if [[ "$_existing" != "$_budget" ]]; then
                    echo "Notice: --budget-mbps=${_budget} was requested, but the existing"
                    echo "        budget_mbps=${_existing} in ${_config} was kept."
                    echo "        To change it, edit ${_config} or remove the line and rerun."
                fi
            else
                sb_validate_budget_mbps "$_budget"
                sb_set_budget_mbps_in_config "$_config" "$_budget"
            fi
        fi
    fi

    # #119 / TC-119-005: system-scope installs run under a root-managed
    # runtime directory, so the config's PID file belongs in
    # /run/starbitrage (the service unit also carries
    # RuntimeDirectory=starbitrage).  User scope keeps the sbd.pid-relative
    # default ({data_dir}/sbd.pid).
    if [[ "$SCOPE" = "system" && -f "$_config" ]]; then
        if grep -qE '^[[:space:]]*pid_file[[:space:]]*=' "$_config"; then
            sed -i -E 's|^[[:space:]]*pid_file[[:space:]]*=.*$|pid_file = "/run/starbitrage/sbd.pid"|' "$_config"
        else
            printf '\n# System-scope install: the daemon runs as a service under /run/starbitrage.\npid_file = "/run/starbitrage/sbd.pid"\n' >> "$_config"
        fi
        info "System-scope PID file configured: /run/starbitrage/sbd.pid"
    fi
}

# ---------------------------------------------------------------------------
# Version comparison helpers (Issue #11)
# ---------------------------------------------------------------------------
# Returns 0 (success/true) if semver $1 >= semver $2  (X.Y.Z format)
version_gte() {
    local IFS='.'
    local -a v1=() v2=()
    read -r -a v1 <<< "$1"
    read -r -a v2 <<< "$2"
    local i n1 n2
    for i in 0 1 2; do
        n1="${v1[$i]:-0}"
        n2="${v2[$i]:-0}"
        if (( n1 > n2 )); then return 0; fi
        if (( n1 < n2 )); then return 1; fi
    done
    return 0  # equal
}

# Extract X.Y.Z semver string from 'rustc X.Y.Z (hash date)' output.
# Prints nothing if the version string is malformed / non-release.
rust_version_from_output() {
    printf '%s\n' "$1" | sed -n 's/^rustc \([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\).*/\1/p'
}

# ---------------------------------------------------------------------------
# install_rust_via_rustup
#   If rustup is already on PATH: run 'rustup update stable'.
#   Otherwise: download rustup via curl and install non-interactively.
#   Sources $HOME/.cargo/env if it exists after install.
#   Exits 2 on any failure.
# ---------------------------------------------------------------------------
install_rust_via_rustup() {
    if command -v rustup >/dev/null 2>&1; then
        info "Updating existing rustup toolchain to stable…"
        if ! rustup update stable; then
            echo "error: 'rustup update stable' failed." >&2
            exit 2
        fi
    else
        if ! command -v curl >/dev/null 2>&1; then
            echo "error: Neither 'rustup' nor 'curl' is available." >&2
            echo "Please install Rust manually: https://rustup.rs" >&2
            exit 2
        fi
        info "Downloading and running rustup installer (non-interactive)…"
        if ! curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable; then
            echo "error: rustup installation failed." >&2
            echo "Please install Rust manually: https://rustup.rs" >&2
            exit 2
        fi
    fi
    # Source the cargo environment into the current shell (if the file exists)
    if [[ -f "${HOME}/.cargo/env" ]]; then
        # shellcheck source=/dev/null
        source "${HOME}/.cargo/env"
    fi
}

# #105 helper: recover from a rustup shim with no default toolchain.
# Surfaces rustc's REAL stderr (never "<empty output>"), runs
# `rustup default stable` (falling back to update+default), and re-verifies.
sb_recover_rustup_default() {
    local _raw="$1"
    echo "rustc could not run:"
    printf '%s\n' "$_raw"
    echo ""
    echo "No active default Rust toolchain is configured (rustup shim present,"
    echo "but 'rustup default' was never set)."
    info "Running 'rustup default stable'…"
    if ! rustup default stable; then
        info "'rustup default stable' failed; trying 'rustup update stable' first…"
        rustup update stable
        rustup default stable
    fi
}

usage() {
    cat <<'EOF'
Usage: ./install.sh [OPTIONS]

Install Starbitrage by building from source and placing files under PREFIX.

OPTIONS
  -y, --yes, --non-interactive
      Non-interactive mode.  Use defaults; do not prompt.
      If an existing install is detected the binaries are SILENTLY UPGRADED
      IN PLACE (no prompt).  An upgrade notice is always printed to stdout.

  --non-interactive
      Alias of -y / --yes.

  --prefix=PATH
      Override the installation prefix.
      Default (user scope):   $HOME/starbitrage   (persisted in
                               ~/.starbitrage/install-prefix for upgrades
                               and --uninstall; #109)
      Default (system scope): /usr/local

  --game-dir-name=NAME
      Override the game sub-directory name.
      Default: starbitrage

  --data-dir=PATH
      Override the STARBITRAGE_DATA_DIR data directory.
      install.sh creates this directory (mode 0700) and prints guidance for
      setting STARBITRAGE_DATA_DIR in your shell.
      The sbd daemon reads STARBITRAGE_DATA_DIR at runtime; it is NOT
      hardcoded during install.

  --budget-mbps=MBPS
      Configure an optional positive upload bandwidth budget (in Mbps) in
      config.toml (via sbd --init-config --budget-mbps=MBPS on fresh
      installs, or inserted if absent on upgrades; omits budget_mbps for
      capacity probing when not specified).

  --system
      Force system-wide scope (PREFIX defaults to /usr/local; the generated
      config uses pid_file = /run/starbitrage/sbd.pid and the service unit
      carries RuntimeDirectory=starbitrage).
      If not root, install.sh will attempt to re-exec via sudo.

  --user
      Force user-local scope (PREFIX defaults to $HOME/starbitrage).
      sudo is never invoked.

  --dry-run
      Print the make command that would run without executing it.
      Exit 0.  No filesystem or systemctl mutations.

  --uninstall
      Run make uninstall with the resolved PREFIX (reading the persisted
      install-prefix when --prefix was not given).
      Also stops, disables, and removes any systemd user service, removes
      the persisted install-prefix, and PRESERVES ~/.starbitrage data.

  --systemd
      Always set up sbd as a systemd user service after install.
      In interactive mode, skips the [Y/n] service setup prompt.
      In non-interactive mode (-y), systemd is set up by default when
      systemctl and the user systemd bus are available; this flag makes
      that explicit but is otherwise redundant.
      Mutually exclusive with --no-systemd.

  --no-systemd
      Skip systemd service setup entirely, even if systemctl is available.
      Mutually exclusive with --systemd.

  -h, --help
      Print this help and exit 0.

NON-INTERACTIVE STDIN BEHAVIOUR
  If stdin is not a TTY and -y / --non-interactive was not specified, the
  script exits with code 2 and directs you to use -y.

EXIT CODES
  0  Success
  1  User abort (interactive mode only; user answered 'n' at confirm prompt)
  2  Missing prerequisite or invalid argument
       Triggers: make not found; cargo not found; empty --prefix=; unknown
       flag; non-TTY stdin without -y; PREFIX not writable; broken rustc
  3  Privilege escalation failed
       Triggers: --system mode, not root, sudo unavailable or rejected

UPGRADE-IN-PLACE DEFAULT
  Running with -y against an existing install (same PREFIX, binary already
  present) performs a silent upgrade in place.  The existing binaries are
  overwritten; game directories and ~/.starbitrage/ data are preserved.
  This behaviour is intentional and is always shown in stdout so logs are clear.

EXAMPLES
  ./install.sh                         # interactive, user-local defaults
  ./install.sh -y                      # non-interactive, user-local defaults
  ./install.sh -y --prefix=$HOME/starbitrage
  ./install.sh -y --system             # system-wide (may invoke sudo)
  ./install.sh -y --prefix=/opt/starbitrage --game-dir-name=my_starbitrage
  ./install.sh -y --dry-run            # print make command, do nothing
  ./install.sh -y --uninstall          # remove installed files
  ./install.sh -y --prefix=/usr/local --data-dir=$HOME/.starbitrage

MAKEFILE VARIABLES FORWARDED
  PREFIX, GAME_DIR_NAME
EOF
}

# ---------------------------------------------------------------------------
# Argument parsing
# ---------------------------------------------------------------------------
while [[ $# -gt 0 ]]; do
    case "$1" in
        -y|--yes|--non-interactive)
            INTERACTIVE=false
            shift
            ;;
        --prefix=*)
            PREFIX="${1#--prefix=}"
            PREFIX_GIVEN=true
            shift
            ;;
        --prefix)
            shift
            PREFIX="${1:-}"
            PREFIX_GIVEN=true
            shift
            ;;
        --game-dir-name=*)
            GAME_DIR_NAME="${1#--game-dir-name=}"
            shift
            ;;
        --game-dir-name)
            shift
            GAME_DIR_NAME="${1:-}"
            shift
            ;;
        --data-dir=*)
            DATA_DIR="${1#--data-dir=}"
            shift
            ;;
        --data-dir)
            shift
            DATA_DIR="${1:-}"
            shift
            ;;
        --budget-mbps=*)
            BUDGET_MBPS="${1#--budget-mbps=}"
            _HAVE_BUDGET_FLAG=true
            shift
            ;;
        --budget-mbps)
            shift
            BUDGET_MBPS="${1:-}"
            _HAVE_BUDGET_FLAG=true
            shift
            ;;
        --system)
            SCOPE="system"
            shift
            ;;
        --user)
            SCOPE="user"
            shift
            ;;
        --dry-run)
            DRY_RUN=true
            shift
            ;;
        --uninstall)
            DO_UNINSTALL=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --systemd)
            SYSTEMD="yes"
            _HAVE_SYSTEMD_FLAG=true
            shift
            ;;
        --no-systemd)
            SYSTEMD="no"
            _HAVE_NO_SYSTEMD_FLAG=true
            shift
            ;;
        -*)
            echo "error: unrecognized option: $1" >&2
            echo "Use --help for usage." >&2
            exit 2
            ;;
        *)
            echo "error: unexpected argument: $1" >&2
            echo "Use --help for usage." >&2
            exit 2
            ;;
    esac
done

# ---------------------------------------------------------------------------
# Validate argument values (after parsing so all flags are set)
# ---------------------------------------------------------------------------
if $PREFIX_GIVEN && [[ -z "${PREFIX// }" ]]; then
    echo "error: --prefix requires a non-empty path." >&2
    exit 2
fi

# Mutual exclusivity: --systemd and --no-systemd cannot both be given.
if $_HAVE_SYSTEMD_FLAG && $_HAVE_NO_SYSTEMD_FLAG; then
    echo "error: --systemd and --no-systemd are mutually exclusive." >&2
    exit 2
fi

# Validate --budget-mbps value early so the user gets a clear error before
# any build or service action runs.
if [[ -n "$BUDGET_MBPS" ]]; then
    sb_validate_budget_mbps "$BUDGET_MBPS"
fi

# ---------------------------------------------------------------------------
# Non-TTY stdin check (interactive mode only)
#   If stdin is not a TTY and we're still in interactive mode, refuse to hang.
#   Direct the user to use -y.  This is the Option A behaviour documented in
#   TC-SHI-007.
# ---------------------------------------------------------------------------
if $INTERACTIVE && ! [ -t 0 ]; then
    echo "error: stdin is not a TTY; cannot run in interactive mode." >&2
    echo "Use -y / --non-interactive for non-interactive installs." >&2
    exit 2
fi

# ---------------------------------------------------------------------------
# #109: persisted install-prefix helpers.
#   User-scope installs persist the chosen PREFIX in
#   ~/.starbitrage/install-prefix (mode 0600, dir 0700) so later runs without
#   --prefix upgrade the SAME prefix, and --uninstall finds it.
# ---------------------------------------------------------------------------
sb_install_prefix_path() {
    printf '%s/%s/install-prefix\n' "$HOME" "$_SB_DATA_DIRNAME"
}

sb_read_install_prefix() {
    local _file
    _file=$(sb_install_prefix_path)
    [[ -f "$_file" ]] || return 1
    local _value
    _value=$(head -n1 "$_file" 2>/dev/null || true)
    [[ -n "$_value" ]] || return 1
    printf '%s\n' "$_value"
}

sb_persist_install_prefix() {
    local _file _dir _value
    _file=$(sb_install_prefix_path)
    _dir="$(dirname "$_file")"
    install -d -m 700 "$_dir"
    _value="${PREFIX/#~/$HOME}"
    printf '%s\n' "$_value" > "$_file"
    chmod 600 "$_file"
    info "Install prefix recorded in ${_file} (used by future upgrades and --uninstall)"
}

sb_remove_install_prefix() {
    local _file
    _file=$(sb_install_prefix_path)
    if [[ -f "$_file" ]]; then
        rm -f "$_file"
        info "Removed ${_file}."
    fi
}

# ---------------------------------------------------------------------------
# Determine scope (user vs system) and default PREFIX
#   Done BEFORE prerequisite check so privilege escalation can happen first.
#   #109: user scope defaults to $HOME/starbitrage (visible prefix, not a
#   dot-dir) unless ~/.starbitrage/install-prefix records an earlier choice.
# ---------------------------------------------------------------------------
if [[ -z "$SCOPE" ]]; then
    # Auto-detect: if EUID is 0 default to system, else user
    if [[ "$EUID" -eq 0 ]]; then
        SCOPE="system"
    else
        SCOPE="user"
    fi
fi

if [[ -z "$PREFIX" ]]; then
    case "$SCOPE" in
        system) PREFIX="/usr/local" ;;
        user)
            # #109: prefer the persisted install-prefix from a previous
            # user-scope install; fall back to the visible default
            # $HOME/starbitrage.
            _persisted_prefix=$(sb_read_install_prefix || true)
            if [[ -n "$_persisted_prefix" ]]; then
                PREFIX="$_persisted_prefix"
            else
                PREFIX="${HOME:-/usr/local}/starbitrage"
            fi
            ;;
    esac
fi

# ---------------------------------------------------------------------------
# Privilege escalation for system scope  (BEFORE prerequisite check)
#   If system-wide install but not root, re-exec via sudo.
#   TC-SHP-001: sudo re-exec with all original arguments preserved.
#   TC-SHP-002: sudo unavailable → exit 3 (takes priority over the #103
#   make prerequisite check; TC-103-002a).
# ---------------------------------------------------------------------------
# #109/TC-109-003: --dry-run performs no privileged action, so a preview
# never escalates (and needs no sudo on PATH).
if [[ "$SCOPE" = "system" && "$EUID" -ne 0 ]] && ! $DRY_RUN; then
    if ! command -v sudo >/dev/null 2>&1; then
        die3 "sudo not found; cannot escalate to system-wide install. Please install sudo or run as root."
    fi
    info "Re-executing as root via sudo…"
    exec sudo "$0" "$@"
    # exec replaces the process; if we get here sudo failed
    die3 "sudo exec failed unexpectedly."
fi

# ---------------------------------------------------------------------------
# Prerequisite check #103: make  (Issue #103 / TC-103-001/002)
#   The installer wraps `make install`, so `make` is a hard prerequisite.
#   Runs INSIDE the non-dry-run block, AFTER the --system sudo escalation
#   (so TC-SHP-002 still exits 3 without make) and BEFORE any cargo/rustc/
#   rustup invocation (so a missing make short-circuits the toolchain
#   prompt).  --dry-run never reaches this block and stays exit 0 without
#   make on PATH (TC-103-002b).
# ---------------------------------------------------------------------------
if ! $DRY_RUN; then
    if ! command -v make >/dev/null 2>&1; then
        echo "error: 'make' is required to build and install Starbitrage but was not found on PATH." >&2
        echo "Please install make (e.g. 'sudo apt install make' / 'sudo dnf install make') and re-run." >&2
        exit 2
    fi
fi

# ---------------------------------------------------------------------------
# Prerequisite check: Rust toolchain  (Issue #11 + #105 / TC-105-001..003)
#   Runs after privilege escalation so we check in the right context.
#   Skipped in --dry-run mode (preview only; no build is performed).
#
#   #105: capture rustc's COMBINED stdout+stderr with the exit status intact
#   (`_rustc_rc=0; _raw_ver=$(rustc --version 2>&1) || _rustc_rc=$?`) —
#   never redirect stderr to /dev/null, never print "<empty output>".  Three
#   cases:
#     (a) rustc fails (rc != 0) or rustup reports no default toolchain:
#         surface the real stderr, then recover via `rustup default stable`
#         when rustup exists (TC-105-001).
#     (b) rustc works but is < MSRV: keep the legacy `_rust_old=true` path
#         via `rustup update stable` (preserving tc-rust-009/tc-rust-018
#         semantics; TC-105-002a).
#     (c) broken non-rustup rustc (e.g. shared-library error, exit 127):
#         display the real stderr and exit 2 (TC-105-003).
# ---------------------------------------------------------------------------
RUST_MSRV="1.85.0"
if ! $DRY_RUN; then
    _rust_missing=false
    _rust_old=false
    _rust_ver=""
    _rust_no_default=false

    if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
        _rust_missing=true
    else
        # #105: keep stderr — the rustup no-default-toolchain error and the
        # broken-binary diagnostic both live there, and the old
        # `2>/dev/null` swallowed them into "<empty output>".
        _rustc_rc=0
        _raw_ver=$(rustc --version 2>&1) || _rustc_rc=$?
        _rust_ver=$(rust_version_from_output "$_raw_ver")
        if [[ "$_rustc_rc" -ne 0 ]] || grep -q 'no default is configured' <<< "$_raw_ver"; then
            _rust_no_default=true
        elif [[ -z "$_rust_ver" ]]; then
            warn "Could not parse Rust version from: ${_raw_ver:-<empty output>}"
            _rust_old=true
        elif ! version_gte "$_rust_ver" "$RUST_MSRV"; then
            _rust_old=true
        fi
    fi

    if $_rust_no_default; then
        # Case (a): rustup shim present but no default toolchain selected.
        if ! command -v rustup >/dev/null 2>&1; then
            # Broken non-rustup rustc (case c): show the REAL stderr.
            echo "error: rustc failed and no working Rust toolchain is available:" >&2
            printf '%s\n' "$_raw_ver" >&2
            echo "Please install Rust from https://rustup.rs and re-run." >&2
            exit 2
        fi
        sb_recover_rustup_default "$_raw_ver"
        # Re-verify after recovery (#105: post-recovery rustc >= MSRV).
        _rustc_rc2=0
        _raw_ver2=$(rustc --version 2>&1) || _rustc_rc2=$?
        _rust_ver2=$(rust_version_from_output "$_raw_ver2")
        if [[ "$_rustc_rc2" -ne 0 || -z "$_rust_ver2" ]]; then
            echo "error: Could not verify Rust version after 'rustup default stable':" >&2
            printf '%s\n' "$_raw_ver2" >&2
            exit 2
        fi
        if ! version_gte "$_rust_ver2" "$RUST_MSRV"; then
            echo "error: Rust ${_rust_ver2} still does not meet MSRV ${RUST_MSRV} after toolchain recovery." >&2
            exit 2
        fi
        info "Recovered: rustc ${_rust_ver2} is active (>= ${RUST_MSRV})."
    elif $_rust_missing || $_rust_old; then
        echo ""
        if $_rust_missing; then
            echo "Rust toolchain (cargo/rustc) not found on PATH."
        else
            echo "Rust ${_rust_ver:-<unknown version>} found, but >= ${RUST_MSRV} is required (MSRV)."
        fi
        echo "Starbitrage requires Rust >= ${RUST_MSRV} to build."
        echo ""

        _do_rustup=false
        if $INTERACTIVE; then
            if $_rust_missing; then
                _rustup_prompt="Rust not found. Install via rustup? [Y/n]: "
            else
                _rustup_prompt="Rust ${_rust_ver:-<unknown version>} found but >= ${RUST_MSRV} required. Install current Rust via rustup? [Y/n]: "
            fi
            read -r -p "$_rustup_prompt" _rustup_ans
            _rustup_ans="${_rustup_ans:-y}"
            case "${_rustup_ans,,}" in
                y|yes|"") _do_rustup=true ;;
                *)
                    echo "Rust is required to build Starbitrage." >&2
                    echo "Install Rust from https://rustup.rs and re-run." >&2
                    exit 2
                    ;;
            esac
        else
            _do_rustup=true
        fi

        if $_do_rustup; then
            install_rust_via_rustup
            # Re-check version after installation
            _rustc_rc2=0
            _raw_ver2=$(rustc --version 2>&1) || _rustc_rc2=$?
            _rust_ver2=$(rust_version_from_output "$_raw_ver2")
            if [[ "$_rustc_rc2" -ne 0 || -z "$_rust_ver2" ]]; then
                echo "error: Could not verify Rust version after install:" >&2
                printf '%s\n' "$_raw_ver2" >&2
                echo "Check that ${HOME}/.cargo/env was created and re-run." >&2
                exit 2
            fi
            if ! version_gte "$_rust_ver2" "$RUST_MSRV"; then
                echo "error: Rust ${_rust_ver2} still does not meet MSRV ${RUST_MSRV} after rustup install." >&2
                exit 2
            fi
        fi
    fi
fi

# ---------------------------------------------------------------------------
# Read-only PREFIX check (user-local installs; system paths handled by sudo)
# ---------------------------------------------------------------------------
check_prefix_writable() {
    local bin_parent
    bin_parent="$(dirname "${PREFIX}/bin")"
    # We need to be able to create PREFIX/bin (or write to it if it exists).
    if [[ -d "${PREFIX}/bin" ]]; then
        if [[ ! -w "${PREFIX}/bin" ]]; then
            echo "error: PREFIX '${PREFIX}/bin' exists but is not writable." >&2
            echo "Choose a writable prefix or run as root for a system install." >&2
            exit 2
        fi
    else
        # Walk up until we find an existing parent; check it is writable.
        local p="${PREFIX}"
        while [[ ! -e "$p" ]] && [[ "$p" != "/" ]]; do
            p="$(dirname "$p")"
        done
        if [[ -e "$p" && ! -w "$p" ]]; then
            echo "error: PREFIX '${PREFIX}' is not writable (checked parent '$p')." >&2
            echo "Choose a writable prefix or run as root for a system install." >&2
            exit 2
        fi
    fi
}

# ---------------------------------------------------------------------------
# Systemd user service helpers (Issue #50 + #104/#106; permanent
# passphrase-source provisioning promoted from the retired #88 fence by
# #120 3A).
# ---------------------------------------------------------------------------

_SB_USER_UNIT_DIR="${HOME}/.config/systemd/user"

# Drop-in directory/file for the sbd.service passphrase source (#50/#106).
# Permanent since #120 3A (was inside the retired temporary #88 fence).
_SB_PASS_DROPIN_DIR="$_SB_USER_UNIT_DIR/sbd.service.d"
_SB_PASS_DROPIN_FILE="$_SB_PASS_DROPIN_DIR/passphrase.conf"

# Permanent uninstall helper: remove the sbd.service drop-in directory.
# WHY unconditional: the drop-in carries the only persisted reference to
# the passphrase file; leaving it behind after --uninstall would leave a
# stale Environment= pointing at a deleted (or reused) path (TC-120-018).
sb_remove_systemd_service() {
    local _unit="$_SB_USER_UNIT_DIR/sbd.service"
    if [[ -f "$_unit" ]]; then
        info "Stopping and disabling sbd.service..."
        systemctl --user stop sbd.service 2>/dev/null || true
        systemctl --user disable sbd.service 2>/dev/null || true
        rm -f "$_unit"
        # #120 3A (TC-120-018): drop-in removal is permanent installer
        # behaviour — sbd.service.d/ goes with the unit, no override needed.
        rm -rf "$_SB_PASS_DROPIN_DIR"
        systemctl --user daemon-reload 2>/dev/null || true
        info "sbd.service removed."
    else
        info "No sbd.service found; nothing to remove."
    fi
}

_SB_ETC_PASSPHRASE_FILE="${STARBITRAGE_ETC_KEYSTORE_PASS:-/etc/starbitrage/keystore.pass}"

# ---------------------------------------------------------------------------
# Passphrase generation + source detection (#120 3A).
#
# sb_generate_passphrase_file is the ONE passphrase creator, shared by the
# systemd and non-systemd provisioning paths.  Fail-closed (#120 3A /
# TC-120-020..022): a dead, short, or otherwise wrong entropy read aborts
# the install (exit 2) BEFORE any passphrase file, drop-in, or service
# enable/start exists.
# ---------------------------------------------------------------------------

# Generate a 256-bit passphrase file: base64 of EXACTLY 32 bytes read from
# the OS CSPRNG (/dev/urandom).  $1 = target path.
# WHY the explicit decoded-byte-count gate (not just pipefail): `set -o
# pipefail` only catches a NON-ZERO writer exit — a silent short read that
# exits 0 (e.g. a truncated or mocked `head`) would otherwise install a
# weak (<256-bit) passphrase.  The count is verified BEFORE the atomic
# mv, so no partial file is ever exposed under the final name.
sb_generate_passphrase_file() {
    local _pass_file="$1" _tmp="${1}.tmp" _b64 _decoded
    _b64=$(head -c 32 /dev/urandom | base64) \
        || { echo "error: /dev/urandom unreadable — refusing to install" >&2; exit 2; }
    _decoded=$(printf '%s' "$_b64" | base64 -d | wc -c | tr -d '[:space:]')
    [[ "$_decoded" = "32" ]] \
        || { echo "error: short entropy read (${_decoded} bytes != 32) — refusing to install" >&2; exit 2; }
    # base64 of exactly 32 bytes is 44 chars; belt-and-braces shape check
    # (a >44-char value would mean base64 emitted something unexpected).
    [[ "${#_b64}" -ge 44 ]] \
        || { echo "error: entropy read too short (${#_b64} base64 chars < 44) — refusing to install" >&2; exit 2; }
    # WHY subshell (Step 6 QA F3): a bare `umask 077` here would leak into
    # the whole installer process and clamp every later file — e.g.
    # sbd.service, written after this runs on a fresh install, would come
    # out 0600 instead of the caller-default 0644.  Isolating the umask in
    # a subshell creates the tmp file 0600 WITHOUT mutating the caller's
    # umask (TC-120-015 asserts sbd.service keeps mode 644).
    ( umask 077; printf '%s\n' "$_b64" > "$_tmp" )
    mv -f "$_tmp" "$_pass_file"      # atomic rename into place
    chmod 600 "$_pass_file"
}

# --- Passphrase-source detection (STARBITRAGE_* only, #120 3A) -------------
# Detection order (highest first): existing drop-in -> base-unit env lines
# -> systemd user environment / environment.d -> /etc passphrase file.
# A drop-in or unit carrying ONLY legacy variable names is NOT a source
# (TC-120-016): the installer must provision a STARBITRAGE_* source.

# Check user and /etc systemd drop-ins for passphrase directives.
sb_detect_dropin_source() {
    local _dir _f _envfile
    for _dir in "$_SB_PASS_DROPIN_DIR" "/etc/systemd/user/sbd.service.d"; do
        [[ -d "$_dir" ]] || continue
        for _f in "$_dir"/*.conf; do
            [[ -f "$_f" ]] || continue
            grep -qE '^Environment=.*STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=|(Load|Set)Credential(Encrypted)?=keystore-passphrase' "$_f" && return 0
            _envfile=$(grep -E '^EnvironmentFile=' "$_f" | sed 's/^EnvironmentFile=//' | head -n1)
            [[ -n "$_envfile" && -f "$_envfile" ]] && grep -qE '^STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=' "$_envfile" && return 0
        done
    done
    return 1
}

# Check the existing sbd.service unit for passphrase env lines.
sb_detect_unit_source() {
    local _unit="$_SB_USER_UNIT_DIR/sbd.service" _envfile
    [[ -f "$_unit" ]] || return 1
    grep -qE '^Environment=(.*STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=|(Load|Set)Credential(Encrypted)?=keystore-passphrase)' "$_unit" && return 0
    _envfile=$(grep -E '^EnvironmentFile=' "$_unit" | sed 's/^EnvironmentFile=//' | head -n1)
    [[ -n "$_envfile" && -f "$_envfile" ]] && grep -qE '^STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=' "$_envfile" && return 0
    return 1
}

# WHY the `$_envfile` quoting above matters (Step 6 QA F2): the unit-source
# probe previously tested `-n "_envfile"` — a literal string, always
# non-empty (SC2078) — so an EnvironmentFile= line pointing at a missing
# file would pass the -n gate and only fail the -f check.  `"$_envfile"`
# restores the intended empty-string guard.

# Check systemd user manager environment and environment.d.
sb_detect_environment_source() {
    local _f
    systemctl --user show-environment 2>/dev/null | grep -qE '^STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=' && return 0
    for _f in "${HOME}/.config/environment.d"/*.conf; do
        [[ -f "$_f" ]] || continue
        grep -qE '^STARBITRAGE_KEYSTORE_PASSPHRASE(_FILE)?=' "$_f" && return 0
    done
    return 1
}

# A complete source is one sbd can use without a new drop-in.
sb_detect_complete_source() {
    sb_detect_dropin_source && return 0
    sb_detect_unit_source && return 0
    sb_detect_environment_source && return 0
    [[ -f "$_SB_ETC_PASSPHRASE_FILE" ]] && return 0
    return 1
}

# Detect any passphrase source (complete or the user-config file only).
sb_detect_passphrase_source() {
    sb_detect_complete_source && return 0
    [[ -f "${HOME}/.config/starbitrage/keystore.pass" ]] && return 0
    return 1
}

# Write the passphrase drop-in pointing at the given file ($1).
sb_write_passphrase_dropin() {
    local _pass_file="$1"
    install -d -m 755 "$_SB_PASS_DROPIN_DIR"
    cat > "$_SB_PASS_DROPIN_FILE" <<EOF
[Service]
Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=${_pass_file}
EOF
    chmod 600 "$_SB_PASS_DROPIN_FILE"
}

# Create the passphrase file and a drop-in pointing at it.  NEVER
# overwrites an existing keystore.pass (TC-88-034 semantics, permanent).
sb_create_passphrase_source() {
    local _conf_dir="${HOME}/.config/starbitrage"
    local _pass_file="$_conf_dir/keystore.pass"
    if [[ -f "$_pass_file" ]]; then
        info "Passphrase source already exists at ${_pass_file}; leaving it untouched."
        return 0
    fi
    install -d -m 700 "$_conf_dir"
    sb_generate_passphrase_file "$_pass_file"
    sb_write_passphrase_dropin "$_pass_file"
    info "Created passphrase source at ${_pass_file}"
}

# Detect or create a passphrase source for sbd (STARBITRAGE_*-only).
# Existing sources are preserved untouched; only the drop-in pointing at
# an existing user keystore.pass is (re)written (TC-88-011 semantics).
sb_ensure_systemd_passphrase_source() {
    local _pass_file="${HOME}/.config/starbitrage/keystore.pass"
    if sb_detect_complete_source; then
        info "Existing complete passphrase source detected; leaving it untouched."
        return 0
    fi
    if sb_detect_passphrase_source; then
        info "Existing passphrase file detected; leaving it untouched and writing drop-in."
        sb_write_passphrase_dropin "$_pass_file"
        return 0
    fi
    sb_create_passphrase_source
}

# #104: is the user systemd bus usable?  `systemctl` on PATH is NOT enough —
# on headless hosts `systemctl --user show-environment` fails with
# "Failed to connect to user scope bus via local transport" (no user
# D-Bus session).  The mock in installer-test-common.sh supports this
# probe (its `show-environment` returns the $FAKE_HOME/environment file).
sb_systemd_user_bus_usable() {
    command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1
}

# Poll for up to ~20s until sbd is active with 0 restarts.
sb_verify_service_active() {
    local _i _state _restarts _max="${SB_VERIFY_SECONDS:-20}"
    for _i in $(seq 1 $_max); do
        _state=$(systemctl --user show sbd -p ActiveState -p NRestarts 2>/dev/null | grep '^ActiveState=' | cut -d= -f2)
        _restarts=$(systemctl --user show sbd -p ActiveState -p NRestarts 2>/dev/null | grep '^NRestarts=' | cut -d= -f2)
        [[ "$_state" = "active" && "$_restarts" = "0" ]] && return 0
        sleep 1
    done
    return 1
}

# #106: passphrase provenance for the non-systemd instruction printer.
#   created  — install.sh wrote ~/.config/starbitrage/keystore.pass just now
#   existing — ~/.config/starbitrage/keystore.pass already existed
#   etc      — /etc/starbitrage/keystore.pass is present
_SB_PASSPHRASE_STATUS=""

# #106: print non-systemd setup instructions parameterized by WHY systemd
# was skipped, so the reason is accurate and never contradictory:
#   flag       — the operator passed --no-systemd
#   no-bus     — systemctl exists but the user systemd bus is unusable (#104)
#   no-systemd — systemctl is not installed
# Only the `created` provenance prints creation instructions; `existing`
# and `etc` print the path + export line ONLY (never tell the operator to
# recreate a file that already exists — TC-106-002).
sb_print_passphrase_instructions() {
    local _reason="$1"
    local _pass_file="${HOME}/.config/starbitrage/keystore.pass"
    case "$_reason" in
        flag)       info "Service setup was skipped due to --no-systemd." ;;
        no-bus)     warn "systemd user bus is unavailable ('systemctl --user' cannot connect); skipping service setup." ;;
        no-systemd) info "systemd not available — skipping service setup." ;;
    esac
    echo ""
    if [[ "$_SB_PASSPHRASE_STATUS" = "existing" ]]; then
        echo "Existing passphrase file kept untouched at: ${_pass_file}"
    elif [[ "$_SB_PASSPHRASE_STATUS" = "etc" ]]; then
        echo "Using the system passphrase file at: ${_SB_ETC_PASSPHRASE_FILE}"
        _pass_file="$_SB_ETC_PASSPHRASE_FILE"
    else
        # TC-106-001/002: NEVER print creation instructions ("head -c 32
        # /dev/urandom" / "create a passphrase file") — the file was just
        # created by this installer; only the path + usage line matter.
        echo "Created passphrase file at: ${_pass_file} (mode 0600)."
    fi
    echo ""
    echo "Point sbd at the passphrase file and start it manually:"
    echo "  export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=\"${_pass_file}\""
    echo "  ${PREFIX/#~/$HOME}/bin/sbd"
    echo ""
    echo "Never print or share the passphrase file contents."
}

# #106: create a passphrase file for non-systemd installs (no drop-in, no
# systemctl), tracking provenance in _SB_PASSPHRASE_STATUS.  Uses the SAME
# unified fail-closed CSPRNG creator as the systemd path (#120 3A).
sb_ensure_nonsystemd_passphrase_source() {
    if [[ -f "$_SB_ETC_PASSPHRASE_FILE" ]]; then
        _SB_PASSPHRASE_STATUS="etc"
        return 0
    fi
    local _conf_dir="${HOME}/.config/starbitrage"
    local _pass_file="$_conf_dir/keystore.pass"
    if [[ -f "$_pass_file" ]]; then
        _SB_PASSPHRASE_STATUS="existing"
        return 0
    fi
    install -d -m 700 "$_conf_dir"
    sb_generate_passphrase_file "$_pass_file"
    _SB_PASSPHRASE_STATUS="created"
    info "Created passphrase file at ${_pass_file}"
}

# Write the unit, enable/start, and verify.  #120 3A (promoted from the
# retired #88 fence): stop an ACTIVE service before the new unit is
# written (quiescent data dir for the binary swap) and ensure a
# STARBITRAGE_*-only passphrase source — never overwriting an existing
# source (TC-88-005..011, TC-120-016/017).
# #104: any `systemctl --user daemon-reload` failure is caught gracefully —
# warn, fall back to non-systemd passphrase + manual-start guidance, and
# keep the overall install exit 0 (TC-104-003).
# #119: system scope adds RuntimeDirectory=starbitrage so the service can
# write /run/starbitrage/sbd.pid (matching the config's pid_file).
sb_install_systemd_service() {
    local _exec_start="${PREFIX/#~/$HOME}/bin/sbd" _unit="$_SB_USER_UNIT_DIR/sbd.service"
    # Pre-upgrade stop (TC-88-016 / TC-120-017): strictly BEFORE the unit
    # write / daemon-reload / start.  The `is-active` guard keeps first
    # installs on systemd-less hosts unaffected.
    if systemctl --user is-active sbd.service >/dev/null 2>&1; then
        info "Stopping sbd.service before upgrade..."
        systemctl --user stop sbd.service
    fi
    # #120 3A: provision (or detect) the passphrase source before the unit
    # is written so a fresh install never enables a service that cannot
    # unlock its keystore.
    sb_ensure_systemd_passphrase_source
    [[ -f "$_unit" ]] && info "Existing sbd.service found; upgrading..." || info "Installing systemd user service..."
    mkdir -p "$_SB_USER_UNIT_DIR"
    # #119 / TC-119-005: system scope adds RuntimeDirectory=starbitrage so
    # the service can create /run/starbitrage/sbd.pid (matching the
    # system-scope config's pid_file); user scope keeps the plain unit
    # (the PID lives in the data dir).  Unused placeholder lines render as
    # harmless blank lines inside the unit.
    local _runtime_dir_line=""
    if [[ "$SCOPE" = "system" ]]; then
        _runtime_dir_line="RuntimeDirectory=starbitrage"
    fi
    local _data_dir_line=""
    if [[ -n "$DATA_DIR" ]]; then
        _data_dir_line="Environment=STARBITRAGE_DATA_DIR=${DATA_DIR}"
    fi
    cat > "$_unit" <<UNIT_EOF
[Unit]
Description=Starbitrage P2P Daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=${_exec_start}
Restart=always
RestartSec=5
${_data_dir_line}
${_runtime_dir_line}

[Install]
WantedBy=default.target
UNIT_EOF
    if ! systemctl --user daemon-reload; then
        # #104 (TC-104-003): a failing daemon-reload must not crash the
        # installer (no raw set -e death) — fall back to the non-systemd
        # guidance path and exit 0 overall.
        rm -f "$_unit"
        warn "systemctl --user daemon-reload failed; the user systemd bus appears unavailable."
        sb_ensure_nonsystemd_passphrase_source
        sb_print_passphrase_instructions "no-bus"
        return 0
    fi
    systemctl --user enable sbd.service
    systemctl --user start sbd.service
    info "sbd.service installed, enabled, and started."
    if sb_verify_service_active; then
        info "sbd.service is active with 0 restarts."
    else
        echo "error: sbd.service did not start cleanly or has restarted." >&2
        echo "Check the logs with:" >&2
        echo "  journalctl --user -u sbd -n 50" >&2
        echo "Ensure a passphrase source is configured and the keyfile is readable." >&2
        exit 2
    fi
    echo ""
    echo "To keep sbd running after you log out (no active session required),"
    echo "enable user lingering:"
    echo "  loginctl enable-linger $USER"
    echo ""
    systemctl --user status sbd.service --no-pager || true
}
# ---------------------------------------------------------------------------
# Interactive mode: gather input via prompts
# ---------------------------------------------------------------------------
if $INTERACTIVE; then
    echo ""
    echo "Starbitrage Installer"
    echo "======================"
    echo ""

    # Prompt for PREFIX
    read -r -p "Installation prefix [${PREFIX}]: " user_prefix
    [[ -n "$user_prefix" ]] && PREFIX="$user_prefix"

    # Prompt for GAME_DIR_NAME
    read -r -p "Game directory name [${GAME_DIR_NAME}]: " user_game_dir
    [[ -n "$user_game_dir" ]] && GAME_DIR_NAME="$user_game_dir"

    # Prompt for DATA_DIR
    local_default_data="${HOME:-~}/${_SB_DATA_DIRNAME}"
    read -r -p "Data directory (for STARBITRAGE_DATA_DIR) [${local_default_data}]: " user_data_dir
    [[ -n "$user_data_dir" ]] && DATA_DIR="$user_data_dir"

    # Prompt for bandwidth budget
    echo ""
    echo "Starbitrage can use a configured bandwidth budget to derive its peer"
    echo "connection cap. Leave blank to let the node probe its own capacity."
    read -r -p "Upload bandwidth budget in Mbps [press Enter to skip]: " user_budget
    if [[ -n "$user_budget" ]]; then
        sb_validate_budget_mbps "$user_budget"
        BUDGET_MBPS="$user_budget"
    fi

    echo ""
fi

# ---------------------------------------------------------------------------
# Existing install detection
# ---------------------------------------------------------------------------
EXISTING_INSTALL=false
if [[ -f "${PREFIX}/bin/sb" ]]; then
    EXISTING_INSTALL=true
fi

if $EXISTING_INSTALL; then
    if $INTERACTIVE; then
        if $DO_UNINSTALL; then
            # Interactive uninstall: acknowledge existing install, skip upgrade prompt
            echo "Existing install detected at ${PREFIX}/bin/sb. Uninstalling..."
        else
            # Interactive upgrade: prompt for confirmation before upgrading
            echo "Existing install detected at ${PREFIX}/bin/sb"
            read -r -p "Upgrade in place? [Y/n]: " confirm_upgrade
            confirm_upgrade="${confirm_upgrade:-y}"
            case "${confirm_upgrade,,}" in
                y|yes|"") ;;  # proceed
                *)
                    abort
                    ;;
            esac
        fi
    else
        # Non-interactive: show intent-appropriate notice
        if $DO_UNINSTALL; then
            echo "==> existing install detected at ${PREFIX}; uninstalling..."
        else
            # silent upgrade with an observable notice (TC-SHN-010)
            echo "==> existing install detected at ${PREFIX}; upgrading in place"
        fi
    fi
elif $DO_UNINSTALL; then
    # Uninstall requested but no prior install detected at this prefix
    echo "No install detected at ${PREFIX}. Nothing to uninstall."
    exit 0
fi

# ---------------------------------------------------------------------------
# Build the make command
# ---------------------------------------------------------------------------
if $DO_UNINSTALL; then
    MAKE_CMD="make uninstall PREFIX=${PREFIX} GAME_DIR_NAME=${GAME_DIR_NAME}"
else
    MAKE_CMD="make install PREFIX=${PREFIX} GAME_DIR_NAME=${GAME_DIR_NAME}"
fi

# ---------------------------------------------------------------------------
# Dry-run: print and exit (TC-SHN-008)
# ---------------------------------------------------------------------------
if $DRY_RUN; then
    echo "[dry-run] Would execute: ${MAKE_CMD}"
    if ! $DO_UNINSTALL; then
        if [[ -n "$BUDGET_MBPS" ]]; then
            echo "[dry-run] Would set budget_mbps=${BUDGET_MBPS} in $(sb_config_path)"
        else
            echo "[dry-run] Would create config without budget_mbps (capacity probing)"
        fi
        if [[ "$SCOPE" = "system" ]]; then
            echo "[dry-run] System scope: config pid_file would be /run/starbitrage/sbd.pid"
        fi
    fi
    if ! $DO_UNINSTALL && [[ "$SYSTEMD" != "no" ]]; then
        if command -v systemctl >/dev/null 2>&1; then
            echo "[dry-run] Would create/enable systemd user service: ~/.config/systemd/user/sbd.service"
            echo "[dry-run]   ExecStart=${PREFIX/#~/$HOME}/bin/sbd"
            if [[ -f "$_SB_ETC_PASSPHRASE_FILE" || -f "${HOME}/.config/starbitrage/keystore.pass" ]]; then
                echo "[dry-run] Existing passphrase file detected; would leave it untouched"
            else
                echo "[dry-run] Would create passphrase file at ~/.config/starbitrage/keystore.pass"
                echo "[dry-run] Would create systemd drop-in at ~/.config/systemd/user/sbd.service.d/passphrase.conf"
            fi
        else
            echo "[dry-run] Would create passphrase file at ~/.config/starbitrage/keystore.pass"
        fi
    fi
    exit 0
fi

# ---------------------------------------------------------------------------
# Interactive: pre-flight summary + confirm (TC-SHI-004)
# ---------------------------------------------------------------------------
if $INTERACTIVE; then
    echo "Pre-flight summary"
    echo "------------------"
    if $DO_UNINSTALL; then
        echo "  Action        : UNINSTALL"
    else
        echo "  Action        : INSTALL"
    fi
    echo "  PREFIX        : ${PREFIX}"
    echo "  GAME_DIR_NAME : ${GAME_DIR_NAME}"
    [[ -n "$DATA_DIR" ]] && echo "  DATA_DIR      : ${DATA_DIR}"
    if [[ -n "$BUDGET_MBPS" ]]; then
        echo "  BUDGET_MBPS   : ${BUDGET_MBPS}"
    else
        echo "  BUDGET_MBPS   : (probing)"
    fi
    echo "  Command       : ${MAKE_CMD}"
    echo ""
    read -r -p "Proceed? [Y/n]: " confirm
    confirm="${confirm:-y}"
    case "${confirm,,}" in
        y|yes|"") ;;  # proceed
        *)
            abort
            ;;
    esac
    echo ""
fi

# ---------------------------------------------------------------------------
# Check PREFIX is writable (after prompts so user has had a chance to change it)
# ---------------------------------------------------------------------------
if ! $DO_UNINSTALL && ! $DRY_RUN; then
    check_prefix_writable
fi

# ---------------------------------------------------------------------------
# Systemd service uninstall (before removing binaries)
# ---------------------------------------------------------------------------
if $DO_UNINSTALL && command -v systemctl >/dev/null 2>&1; then
    sb_remove_systemd_service
fi

# ---------------------------------------------------------------------------
# Execute
# ---------------------------------------------------------------------------
info "Running: ${MAKE_CMD}"
eval "${MAKE_CMD}"

# ---------------------------------------------------------------------------
# Post-install: data directory setup + guidance
# ---------------------------------------------------------------------------
if ! $DO_UNINSTALL; then
    # Issue #89 U8: configure the daemon's bandwidth budget before the
    # service starts so sbd sees the setting on its first run.
    sb_apply_budget_to_config "$BUDGET_MBPS"

    if [[ -n "$DATA_DIR" ]]; then
        if [[ ! -d "$DATA_DIR" ]]; then
            info "Creating data directory: ${DATA_DIR}"
            install -d -m 700 "$DATA_DIR"
        fi
        echo ""
        echo "Data directory configured: ${DATA_DIR}"
        echo "To use it, set this in your shell (add to ~/.bashrc or ~/.profile):"
        echo "  export STARBITRAGE_DATA_DIR=${DATA_DIR}"
        echo ""
    fi

    # -----------------------------------------------------------------------
    # #109: persist the user-scope install prefix for future upgrades and
    # --uninstall (system scope never writes a user prefix record).
    # -----------------------------------------------------------------------
    if [[ "$SCOPE" != "system" ]]; then
        sb_persist_install_prefix
    fi

    # ---------------------------------------------------------------------------
    # Issue #12: Auto-add PATH export to shell rc file
    #   Skipped for system-wide installs (admin-managed PATH; TC-109-003)
    #   and when the install dir is already on PATH.
    # ---------------------------------------------------------------------------
    local_bin_dir="${PREFIX}/bin"
    _path_was_updated=false
    if [[ "$SCOPE" != "system" ]] && [[ ":${PATH}:" != *":${local_bin_dir}:"* ]]; then
        # Detect shell rc file based on $SHELL
        _shell_name="${SHELL:-}"
        if [[ "$_shell_name" == *zsh* ]]; then
            _rc_file="${HOME}/.zshrc"
        elif [[ "$_shell_name" == *bash* ]]; then
            _rc_file="${HOME}/.bashrc"
        else
            _rc_file="${HOME}/.profile"
        fi

        _do_add_path=false
        if $INTERACTIVE; then
            read -r -p "Install directory is not on your PATH. Add to ${_rc_file}? [Y/n]: " _path_ans
            _path_ans="${_path_ans:-y}"
            case "${_path_ans,,}" in
                y|yes|"") _do_add_path=true ;;
                *)
                    echo ""
                    echo "To use 'sb', add the install directory to your PATH:"
                    echo "  export PATH=${local_bin_dir}:\$PATH"
                    echo "Or add the above line to ${_rc_file}."
                    echo ""
                    ;;
            esac
        else
            _do_add_path=true
        fi

        if $_do_add_path; then
            # Check for duplicate before adding (idempotency)
            _path_already_present=false
            if [[ -f "$_rc_file" ]] && grep -qF "${local_bin_dir}" "$_rc_file" 2>/dev/null; then
                _path_already_present=true
            fi

            if ! $_path_already_present; then
                _export_comment="# Added by starbitrage installer"
                _export_stmt="export PATH=\"${local_bin_dir}:\$PATH\""
                if printf '\n%s\n%s\n' "$_export_comment" "$_export_stmt" >> "$_rc_file" 2>/dev/null; then
                    _path_was_updated=true
                else
                    warn "Could not write to ${_rc_file}; PATH not updated automatically."
                    echo "To add the install directory to your PATH, run:"
                    echo "  echo 'export PATH=${local_bin_dir}:\$PATH' >> ${_rc_file}"
                    echo "Or manually execute:"
                    echo "  export PATH=${local_bin_dir}:\$PATH"
                fi
            fi
        fi
    fi

    if $_path_was_updated; then
        echo ""
        echo "Install complete! sb, sbd, and sbadmin are installed to ${local_bin_dir}."
        echo ""
        echo "PATH updated in ${_rc_file}. Open a new terminal or run:"
        echo "  source ${_rc_file}"
        echo ""
        echo "You can run right now using the full path:"
        echo "  ${local_bin_dir}/sb --help"
        echo "  ${local_bin_dir}/sbd --help"
        echo "  ${local_bin_dir}/sbadmin --help"
    else
        info "Install complete.  Run 'sb', 'sbd', or 'sbadmin --help' to get started."
    fi

    # -------------------------------------------------------------------------
    # Systemd user service setup (Issue #50 + #104/#106)
    #   #104: systemctl on PATH is not sufficient — the user systemd BUS must
    #   be usable.  When it is not (headless host, no user D-Bus), fall back
    #   to the non-systemd passphrase + manual-start guidance and exit 0.
    #   #106: the instruction printer names the ACCURATE skip reason
    #   (--no-systemd flag / unavailable bus / systemd absent) and never
    #   tells the operator to recreate an existing passphrase file.
    # -------------------------------------------------------------------------
    if [[ "$SYSTEMD" != "no" ]]; then
        if sb_systemd_user_bus_usable; then
            _do_systemd=false
            if [[ "$SYSTEMD" = "yes" ]]; then
                # Explicit --systemd flag: always install without prompting.
                _do_systemd=true
            elif $INTERACTIVE; then
                # Interactive mode: prompt the user.
                echo ""
                read -r -p "Set up sbd as a systemd user service? [Y/n]: " _systemd_ans
                _systemd_ans="${_systemd_ans:-y}"
                case "${_systemd_ans,,}" in
                    y|yes|"") _do_systemd=true ;;
                    *)
                        info "Skipping service setup."
                        ;;
                esac
            else
                # Non-interactive without explicit flag: auto-install when
                # systemctl and the user bus are available.
                _do_systemd=true
            fi

            if $_do_systemd; then
                sb_install_systemd_service
            fi
        elif command -v systemctl >/dev/null 2>&1; then
            # #104: systemctl exists but the user bus is unusable — never
            # abort; ensure the passphrase file and print manual-start
            # guidance with the accurate no-bus reason (TC-104-001/002).
            sb_ensure_nonsystemd_passphrase_source
            sb_print_passphrase_instructions "no-bus"
        else
            # No systemctl at all (TC-106-003).
            sb_ensure_nonsystemd_passphrase_source
            sb_print_passphrase_instructions "no-systemd"
        fi
    else
        # Explicit --no-systemd (TC-106-001: never say "No systemd detected").
        sb_ensure_nonsystemd_passphrase_source
        sb_print_passphrase_instructions "flag"
    fi
fi

# ---------------------------------------------------------------------------
# Uninstall post-processing (#109): remove the persisted install-prefix.
#   The user DATA files (~/.starbitrage/{config.toml,node_keyfile.json,
#   peers.json,starbitrage.db}) are deliberately PRESERVED (TC-109-002).
# ---------------------------------------------------------------------------
if $DO_UNINSTALL; then
    sb_remove_install_prefix
    info "Uninstall complete.  ~/.starbitrage data files were preserved."
fi
