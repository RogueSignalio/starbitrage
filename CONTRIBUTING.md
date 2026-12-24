# Contributing to Starbitrage

Thank you for your interest in contributing to **Starbitrage**, the
decentralized peer-to-peer space trading daemon and core engine maintained by
**Rogue Signal**.

Before you start, please read this document carefully — it explains the
licensing terms that apply to your contributions. By submitting a contribution
(a pull request, patch, or any other form of code, documentation, or material)
to this repository, you agree to the terms below.

## Licensing

### Outbound license (how we distribute Starbitrage)

Distribution of this repository and its binaries is governed by the
**PolyForm Noncommercial License 1.0.0** — see [`LICENSE`](LICENSE).
Under that license you may use, change, and share the software for any
noncommercial purpose; commercial use requires a separate commercial license
from Rogue Signal.

### Inbound license (what you grant us when you contribute)

By submitting a contribution to this repository, you grant **Rogue Signal** a
**perpetual, worldwide, non-exclusive, royalty-free** license to use, reproduce,
prepare derivative works of, and distribute your contribution under the terms
of **`MIT OR Apache-2.0`** (your choice of either license, at Rogue Signal's
option, including the right to sublicense).

Rogue Signal remains free to distribute Starbitrage — including your
contributions — to others under the outbound **PolyForm-Noncommercial-1.0.0**
terms of [`LICENSE`](LICENSE), under separate commercial license terms, or
under both. The inbound license above exists solely so Rogue Signal's
distribution options are never blocked by a contribution; it does not change
the rights you retain in your own work.

## How to contribute

1. **Fork & branch.** Create a feature branch off `main`
   (e.g. `feat/123-short-description`).
2. **Read the issue.** Work is tracked in GitHub issues; link your branch and
   pull request to the driving issue.
3. **Test your work.** The workspace must build warning-free
   (`RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`) and all
   test suites must pass before a pull request is considered.
4. **Document your code.** Every new or changed function carries a header
   comment explaining purpose, inputs, outputs, and side effects; non-obvious
   logic gets a WHY comment.
5. **Open a pull request.** Keep changes minimal and focused; describe what
   changed and why, and disclose any test-assertion edits you made.

## Code of conduct

Be respectful and constructive. We are all here to build a good game engine
and a good P2P network.
