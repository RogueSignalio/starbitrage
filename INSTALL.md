# Installation

Starbitrage provides three binaries: `sb` (game CLI), `sbd` (daemon), and
`sbadmin` (admin CLI). All three are built from source using the Rust
toolchain and `make`.

## Prerequisites

- **Rust toolchain ≥ 1.85** — `cargo` and `rustc` on `PATH`
  - Rust 1.85+ is required because several transitive dependencies publish
    with `edition = "2024"`, which older Cargo versions cannot even parse.
  - `Cargo.lock` is committed to the repository and pins dependency versions
    that build cleanly on Rust 1.85 (issue #91). A fresh clone building
    against the committed lockfile does not need a newer toolchain just to
    resolve dependencies; delete/regenerate `Cargo.lock` only if you
    deliberately want the newest compatible dependency graph.
  - **Rolling-release distros** (Arch, Fedora 41+, Homebrew) ship a recent
    enough toolchain via the package manager.
  - **LTS distros** (Ubuntu 24.04, Debian 12) ship Rust 1.75 via `apt`, which
    is **too old**. Use [rustup](https://rustup.rs/) instead:
    ```bash
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source $HOME/.cargo/env
    ```
  - The installer detects an outdated Rust and offers to install a current
    version via rustup automatically. If `rustc` is a rustup shim with no
    default toolchain configured, the installer surfaces the real error and
    recovers via `rustup default stable` (#105).
- **`make`** — a hard prerequisite of the installer (#103); on Debian/Ubuntu
  install it with `sudo apt install make`.
- **A POSIX shell** — `bash` is used directly
- **`git`** — to clone the repo (optional if installing from a release tarball)

---

## Interactive Installer

For most Linux and macOS users, the interactive installer is the easiest path:

```bash
./install.sh                            # interactive (prompts for all options)
./install.sh -y                         # non-interactive; systemd service when the user bus is usable
./install.sh -y --no-systemd            # non-interactive; skip systemd service setup
./install.sh -y --budget-mbps 100       # non-interactive with a bandwidth budget
./install.sh -y --data-dir ~/.starbitrage # optional custom data directory
./install.sh -y --system                # system-wide install to /usr/local (may invoke sudo)
./install.sh --help                     # full option reference
```

The installer checks for `make` and a Rust toolchain, offering to install one
via `rustup` if missing. When `systemctl --user show-environment` is usable,
`install.sh` provisions a 256-bit (32-byte, base64-encoded, fail-closed
`/dev/urandom` CSPRNG) passphrase at `~/.config/starbitrage/keystore.pass`
(mode `0600` inside `0700` `~/.config/starbitrage`, preserving any existing
`STARBITRAGE_*` / credential source) and writes the systemd drop-in
`~/.config/systemd/user/sbd.service.d/passphrase.conf` (mode `0600`,
`Environment=STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=...`) alongside `sbd.service`.
On headless hosts without a user D-Bus (or when `--no-systemd` is passed), it
warns, generates the same 256-bit `~/.config/starbitrage/keystore.pass` (mode
`0600`), prints the `STARBITRAGE_KEYSTORE_PASSPHRASE_FILE` export hint plus
manual start instructions, and completes successfully (#104/#106).
User-scope installs default to `~/starbitrage` and record the chosen prefix in
`~/.starbitrage/install-prefix` so later upgrades and `--uninstall` find it
(#109). Upgrades and `--uninstall` operate strictly on the Starbitrage install
and `STARBITRAGE_*` configuration (removing `sbd.service` and
`sbd.service.d/` on `--uninstall` while preserving `~/.starbitrage` and
`keystore.pass`; no legacy environment-variable shims or automatic pre-`0.9.0`
migrations are performed).

For manual or packager workflows, see the sections below.

### Git-Free Release Tarball (hosts with Git < 2.42)

The repository uses Git `object-format=sha256`, which Git < 2.42 cannot
clone.  Install from the release tarball instead — no Git required:

```bash
curl -fsSL https://github.com/RogueSignalio/starbitrage/archive/refs/tags/v0.10.1.tar.gz | tar -xz
cd starbitrage-0.10.1
./install.sh -y
```

### Observatory Landing Page & Star System Visualizer

The daemon ships a built-in, strictly read-only HTTP + WebSocket observatory
(landing page at `/` and 4-tier Star System Visualizer at `/galaxy`; see
`DESIGN.md` for the design system).  It is disabled by default:

```toml
[web]
enabled = false                  # zero HTTP sockets unless enabled
listen_addr = "127.0.0.1:8080"  # bind address (port 0 = OS-assigned)
cors_origins = []                # [] = same-origin; ["*"]; or explicit origins
```

```bash
sbd --web                        # enable with the configured address
sbd --web-listen 127.0.0.1:8080  # override the bind address (implies --web)
```

Open `http://127.0.0.1:8080/` for the landing page or `http://127.0.0.1:8080/galaxy` for the Galactic Map (`#system=<32-hex>` deep links are shareable).  For standalone `web/`
deployments served from another origin, set `cors_origins` to the viewer
origin and load the UI with `?backend=https://<daemon-host>` (only
`http`/`https` schemes are accepted).

---

## Quick Start: Build and Run

1.  **Clone the repository** and `cd` into the checkout:
    ```bash
    git clone https://github.com/RogueSignalio/starbitrage.git
    cd starbitrage
    ```

2.  **Build the binaries:**
    ```bash
    make build        # or: cargo build --release --workspace
    ```
    The compiled `sb`, `sbd`, and `sbadmin` binaries will be located in
    `target/release/`. (The workspace's `default-members` includes `sb`, so
    a plain `cargo build --release` with no flags also rebuilds all three;
    `--workspace` is shown here to be explicit and future-proof.)

3.  **Start the daemon:**
    ```bash
    ./target/release/sbd
    ```
    `sbd` will automatically create a default configuration file at
    `~/.starbitrage/config.toml` if one doesn't exist. On a first-ever start
    (`peers.json` absent or empty) it dials the bootstrap list (Galactic
    Center at `starbitrage.roguesignal.io:4001`, PeerId
    `12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`) and any configured
    `favored_peers`; on later starts it dials
    routable known peers from `peers.json`, falling back to the bootstrap list
    immediately if all retained known peers are address-less (#108) or after
    `bootstrap_fallback_secs` if all known peers fail. You can customize its
    behavior by editing the config or by passing command-line flags. For a
    full list of options, including `--master-secret <HEX_SECRET>` for
    deterministic identity setup (or `STARBITRAGE_MASTER_SECRET`, #124)
    and
    `--init-config [--budget-mbps N]` for unattended config generation, run
    `./target/release/sbd --help`.

    **NAT & port forwarding:** player nodes behind home routers, firewalls,
    or CGNAT require **no inbound port forwarding**. Outbound TCP
    connectivity is sufficient (you may even set `listen_addrs = []` in
    `~/.starbitrage/config.toml` for pure outbound-only operation; direct
    TCP dials to such peers are classified `PeerReachability::Direct`, #117).
    Operators running a **public relay server** behind a static port forward
    or DNS hostname should set
    `external_addrs = ["/ip4/<PUBLIC_IP>/tcp/4001"]` (or `/dns4/<HOST>/tcp/4001`)
    in `[network]` so Circuit Relay v2 reservations advertise a dialable
    external address.

    **Upgrading to `0.10.1` (from `0.10.0`):** a wire-compatible patch
      release — `PROTOCOL_VERSION` stays `1.1.0` (`MIN_PROTOCOL_VERSION`
      `1.0.0`). SQLite performs an additive `v7 → v8` migration on the
      `discovered_systems` catalog (preserving signed `SyncCatalog` payload
      fields and adding the liveness probe timestamp, with an automatic
      `.pre-v7` online backup), the daemon re-announces local systems
      with self-healed signatures on first start, and existing `peers.json`,
      encrypted `node_keyfile.json`, `config.toml`, and database files load
      unchanged. `./install.sh` upgrades in place without touching user
      data.
    **Upgrading to `0.10.0` (from `0.9.x` or `0.8.0`):**
    - **From `0.9.x` (`0.9.0`–`0.9.2`):** `0.10.0` is wire-compatible with
      `0.9.x` — `PROTOCOL_VERSION` minor-bumps from `1.0.0` to `1.1.0` (adding
      `/starbitrage/galaxy` and `/starbitrage/system`, capability-gated per
      peer) while `MIN_PROTOCOL_VERSION` stays `1.0.0`. SQLite performs an
      additive `v6 → v7` migration creating `discovered_systems` (with an
      automatic `.pre-v6` online backup), config migration backfills the
      opt-in `[web]` section (`enabled = false`, `50 → 53` keys), and
      existing `peers.json` and encrypted `node_keyfile.json` files load
      unchanged. `./install.sh` upgrades in place without touching user data.
    - **From `0.8.0`:** `0.9.0+` introduced the Starbitrage rebrand: the
      license moved to PolyForm-Noncommercial-1.0.0, all binaries/paths/env
      variables were renamed (`sbd`, `~/.starbitrage`, `starbitrage.db`,
      `sbd.sock`, `{data_dir}/sbd.pid`, `STARBITRAGE_*`), the wire protocol
      moved to unified `1.0.0` over versionless `/starbitrage/*` streams
      (`UPGRADE_REQUIRED` against pre-`0.9.0` peers), all ten HKDF/Ed25519
      signature domains moved to `starbitrage/*` (`--master-secret` HKDF
      derivations and `0.8.0` signatures are domain-separated, while encrypted
      `node_keyfile.json` files load unchanged and preserve existing `PeerId`s),
      multi-IP/DNS relay circuit matching was hardened (#116), and
      `198.18.0.0/15` is filtered as private (`AddrScope::Private`, #113). Note
      that `v0.9.0+` (including `v0.10.1`) recognizes `STARBITRAGE_*` environment variables
      exclusively (no deprecated legacy shims) and `./install.sh` performs no
      automatic pre-`0.9.0` directory or service migration.

    **Keystore passphrase:** since issue #84, `sbd` encrypts the node keyfile
    and will prompt for a passphrase on first run (interactive TTY only). For
    non-interactive/service use, set `STARBITRAGE_KEYSTORE_PASSPHRASE` (or
    `STARBITRAGE_KEYSTORE_PASSPHRASE_FILE`, or a systemd `LoadCredential`
    named `keystore-passphrase`) before starting `sbd` (`STARBITRAGE_*` only;
    `./install.sh` provisions `keystore.pass` and
    `sbd.service.d/passphrase.conf` automatically). This step is skipped only
    when `--master-secret` is used.

4.  **Verify node status and peers:**
    Once `sbd` is running, inspect your node with `sb` (formatted summary)
    or `sbadmin` (raw JSON):
    ```bash
    ./target/release/sb node status
    ./target/release/sb node peers
    ./target/release/sbadmin network status
    ```
    For a comprehensive list of CLI commands, run
    `./target/release/sb --help` or `./target/release/sbadmin --help`.

---

## Running Tests

To run the full test suite (`make test` constrains Cargo test concurrency to
`CARGO_TEST_THREADS=2` by default so multi-swarm integration tests run
deterministically across host core counts, #118):

```bash
make test          # cargo test --workspace (--test-threads=2) + shell integration tests
```

**Note for Low-Memory Hosts:** The full integration test suite can be memory-intensive and may cause Out-Of-Memory (OOM) errors on systems with limited RAM. If you encounter OOM issues, override the test thread count to `1`:

```bash
make test CARGO_TEST_THREADS=1
# or directly:
cargo test --workspace -- --test-threads=1
```

---

## For Packagers and CI (`make` interface)

If you prefer to call `make` directly (e.g., from a package build script or CI pipeline), the `Makefile` exposes full install, uninstall, build, and test targets.

### Available targets

| Target | Description |
|--------|-------------|
| `make` / `make all` | Build the release binaries (`cargo build --release --workspace`) |
| `make install` | Build (if needed) and install `sb`, `sbd`, `sbadmin` to `$(PREFIX)/bin`; creates `~/.starbitrage/` (mode 0700) for live installs |
| `make uninstall` | Remove installed binaries; never touches `~/.starbitrage/` user data |
| `make test` | Run `cargo test --workspace -- --test-threads=$(CARGO_TEST_THREADS)` + shell integration tests |
| `make shell-test` | Run shell integration tests only |
| `make clean` | Remove `cargo` build artefacts |

### Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `PREFIX` | `/usr/local` | Installation root (user-scope installer default: `$HOME/starbitrage`) |
| `GAME_DIR_NAME` | `starbitrage` | Game sub-directory name under `PREFIX/games/rogue_signal/` |
| `DESTDIR` | *(empty)* | Staging root for packagers (e.g., `make install PREFIX=/usr/local DESTDIR=/tmp/pkg`) |
| `CARGO_TEST_THREADS` | `2` | Test-runner thread count passed to `cargo test --workspace` by `make test` (#118) |

---

## Troubleshooting

### `make: command not found` (exit 2 from install.sh)

The installer requires `make` (#103). Install it first:

```bash
sudo apt install make    # Debian/Ubuntu
sudo dnf install make     # Fedora
```

### `cargo: command not found` / `feature 'edition2024' is required`

The project requires Rust ≥ 1.85. Distro-packaged Rust on Ubuntu 24.04 and
Debian 12 (1.75) is too old. Install via rustup:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source $HOME/.cargo/env
rustc --version   # should be ≥ 1.85
```

If you already have an old distro Rust installed, rustup will take precedence
once `$HOME/.cargo/bin` is on your `PATH` (the rustup installer adds it to
your shell rc automatically). If `rustc` fails with *"no default is
configured"* (a rustup shim with no toolchain selected), the installer
recovers automatically via `rustup default stable` (#105).

### Build fails on `make build`

Run the build directly to see the full error:

```bash
cargo build --release --workspace
```

Most build failures are missing system libraries — install your distro's
development packages (`build-essential` on Debian/Ubuntu, `base-devel` on
Arch) and retry.

### `sbd` hangs or exits asking for a keystore passphrase

Since issue #84, the node keyfile is encrypted and `sbd` needs a passphrase to
load or generate it. On a non-interactive shell (e.g. CI, cron, a bare SSH
`command=`), there is no TTY to prompt on, so `sbd` fails closed. Set
`STARBITRAGE_KEYSTORE_PASSPHRASE` (or `..._FILE`) in the environment, or run
`sbd` on an interactive terminal once to be prompted.

### `sbd` runs but cannot create the database

Check that the data directory exists and is writable:

```bash
ls -ld "${STARBITRAGE_DATA_DIR:-$HOME/.starbitrage}"
```

If the directory is missing, create it manually with restrictive perms:

```bash
mkdir -m 700 -p "${STARBITRAGE_DATA_DIR:-$HOME/.starbitrage}"
```

The database file is `starbitrage.db` inside the data directory.
