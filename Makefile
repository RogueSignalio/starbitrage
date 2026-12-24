# =============================================================================
# Starbitrage — Makefile
#
# Variables (all overridable on the command line):
#
#   PREFIX        Installation prefix              default: /usr/local
#   GAME_DIR_NAME Sub-directory name under games/  default: starbitrage
#   DESTDIR       Staging root for packagers        default: (empty)
#
# Standard targets:
#   make / make all    — build the release binaries
#   make install       — install binaries + provision directories
#   make uninstall     — remove installed binaries + directories
#   make test          — run cargo test + shell integration tests
#   make shell-test    — run shell integration tests only
#   make clean         — remove cargo build artefacts
#
# DESTDIR semantics (packaging / staged install):
#   make install PREFIX=/usr/local DESTDIR=/path/to/staging
#   Installs into $(DESTDIR)$(PREFIX)/... without touching the live host prefix.
#   When DESTDIR is set, ~/.starbitrage/ is NOT created (irrelevant in a
#   staging tree and wrong to create under the build user's home).
#
# #112 rebrand (SE run #1662 Chunk 6): game dir -> starbitrage, user data
# dir -> ~/.starbitrage (TC-109-001).
# =============================================================================

PREFIX        ?= /usr/local
GAME_DIR_NAME ?= starbitrage
DESTDIR       ?=

# Test-thread cap (#118/S1B): the multi-swarm integration tests (297
# test_cases + 14 integration binaries) are timing-sensitive under high
# thread concurrency — `make test` constrains the harness to 2 threads so
# `make test` / `make shell-test` behave identically on 8-core and 1-core
# hosts alike (override with CARGO_TEST_THREADS=N on the command line).
CARGO_TEST_THREADS ?= 2

BINARIES := sb sbd sbadmin
BIN_DIR  := $(DESTDIR)$(PREFIX)/bin
GAMES_DIR := $(DESTDIR)$(PREFIX)/games/rogue_signal/$(GAME_DIR_NAME)
SHARE_DIR := $(DESTDIR)$(PREFIX)/share/rogue_signal/$(GAME_DIR_NAME)

.PHONY: all build install uninstall test shell-test clean

# ---------------------------------------------------------------------------
# Default target
# ---------------------------------------------------------------------------
all: build

# ---------------------------------------------------------------------------
# build — compile release binaries (workspace: sb, sbd, sbadmin)
# ---------------------------------------------------------------------------
build:
	cargo build --release --workspace

# ---------------------------------------------------------------------------
# install — build (if needed) and install to prefix
# ---------------------------------------------------------------------------
install: build
	@echo "==> Installing $(BINARIES) to $(BIN_DIR)"
	install -d "$(BIN_DIR)"
	install -m 755 target/release/sb      "$(BIN_DIR)/sb"
	install -m 755 target/release/sbd     "$(BIN_DIR)/sbd"
	install -m 755 target/release/sbadmin "$(BIN_DIR)/sbadmin"
	@echo "==> Provisioning game directories"
	install -d "$(GAMES_DIR)"
	install -d "$(SHARE_DIR)"
	@# Create user data directory only for a real (non-DESTDIR) install.
	@# Packaging builds skip this because DESTDIR is a staging tree, not the
	@# actual target host (#109: the live user data dir is ~/.starbitrage).
	@if [ -z "$(DESTDIR)" ] && [ -n "$$HOME" ]; then \
		if [ ! -d "$$HOME/.starbitrage" ]; then \
			echo "==> Creating $$HOME/.starbitrage (mode 700)"; \
			install -d -m 700 "$$HOME/.starbitrage"; \
		fi; \
	fi
	@echo "==> Done.  Binaries installed at $(BIN_DIR)"

# ---------------------------------------------------------------------------
# uninstall — remove files installed by 'make install'
#
# Uses -f / --ignore-fail-on-non-empty so double-uninstall (TC-UN-003) and
# pre-install uninstall (TC-UN-004) both return exit 0.
#
# Never touches ~/.starbitrage/ (user data / SQLite DB).
# ---------------------------------------------------------------------------
uninstall:
	@echo "==> Removing $(BINARIES) from $(BIN_DIR)"
	-rm -f "$(BIN_DIR)/sb"
	-rm -f "$(BIN_DIR)/sbd"
	-rm -f "$(BIN_DIR)/sbadmin"
	@echo "==> Removing game directories"
	-rm -rf "$(GAMES_DIR)"
	-rm -rf "$(SHARE_DIR)"
	@echo "==> Done."

# ---------------------------------------------------------------------------
# test — cargo test + shell integration tests
#
# S1B: `--workspace` is explicit and the harness runs under the
# CARGO_TEST_THREADS cap (see above) — an unconstrained default
# (--test-threads=nproc) caused multi-swarm timing contention and 18+
# minute runs inside `make shell-test`.
# ---------------------------------------------------------------------------
test: build
	cargo test --workspace -- --test-threads=$(CARGO_TEST_THREADS)
	@$(MAKE) shell-test

# ---------------------------------------------------------------------------
# shell-test — run shell integration test scripts under tests/scripts/
# ---------------------------------------------------------------------------
shell-test:
	@echo "==> Running shell integration tests"
	@if [ -d tests/scripts ]; then \
		PASS=0; FAIL=0; SKIP=0; \
		for script in tests/scripts/tc-*.sh; do \
			[ -f "$$script" ] || continue; \
			if [ -x "$$script" ]; then \
				printf "  %-40s " "$$script"; \
				if "$$script" >/dev/null 2>&1; then \
					echo "PASS"; PASS=$$((PASS+1)); \
				else \
					echo "FAIL"; FAIL=$$((FAIL+1)); \
				fi; \
			else \
				printf "  %-40s SKIP (not executable)\n" "$$script"; \
				SKIP=$$((SKIP+1)); \
			fi; \
		done; \
		echo "==> Shell test results: $$PASS passed, $$FAIL failed, $$SKIP skipped"; \
		[ "$$FAIL" -eq 0 ]; \
	else \
		echo "==> No tests/scripts/ directory found; skipping shell tests"; \
	fi

# ---------------------------------------------------------------------------
# clean — remove cargo build artefacts
# ---------------------------------------------------------------------------
clean:
	cargo clean
