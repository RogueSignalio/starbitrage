# Starbitrage — Design Specification

**Version:** 0.1 (Draft)
**Date:** 2026-03-26
**Authors:** Dustin D. Trammell, NOVA

---

## 1. Vision

A fully decentralized multiplayer space trading game where:
- Each player's device is a star system in the game universe
- Network topology between players defines the galaxy map
- Resources are cryptographically generated and provably fair
- All game assets are tokenized and player-owned
- No central server exists — the galaxy IS the network

This is Trade Wars rebuilt for the decentralized era.

---

## 2. Core Architecture

### 2.1 Node = Star System

Every game instance is a **node** that represents a complete star system in the game universe. When a player launches their app, they bring an entire stellar system into existence — a star, its planets, moons, and all celestial bodies within it.

```
┌─────────────────────────────────┐
│        Homestar Node            │
│                                 │
│  ┌───────────┐  ┌────────────┐  │
│  │  Star      │  │  Wallet /  │  │
│  │  System    │  │  Identity  │  │
│  │  State     │  │           │  │
│  └───────────┘  └────────────┘  │
│  ┌───────────┐  ┌────────────┐  │
│  │  Trade     │  │  P2P       │  │
│  │  Engine    │  │  Network   │  │
│  └───────────┘  └────────────┘  │
│  ┌───────────┐  ┌────────────┐  │
│  │  Combat    │  │  Crypto    │  │
│  │  System    │  │  Proofs    │  │
│  └───────────┘  └────────────┘  │
│                                 │
└─────────────────────────────────┘
```

**Node properties:**
- Persistent identity (cryptographic keypair)
- Self-sovereign: node owner controls their star system entirely
- Stores local game state + relevant state from connected nodes
- Runs game logic locally — no authoritative server
- Each star system contains multiple planets, moons, and other celestial bodies

### 2.2 Network = Galaxy

The network topology between nodes IS the galaxy map.

```
    [Node A: Mining Colony]
         │ (2 hops)
         │
    [Node B: Trade Hub] ──── (5 hops) ──── [Node D: Frontier Outpost]
         │
         │ (1 hop)
         │
    [Node C: Agricultural World]
```

**Distance model:**
- **Network hops** between nodes define interstellar distance
- More hops = farther away = longer travel time = higher fuel cost
- Measured via traceroute-style probing or overlay network metrics
- Creates natural **trade routes** — nearby nodes trade cheaply, distant nodes create arbitrage opportunities
- Geographic clustering of real-world players creates natural "star systems" and "sectors"

**Implications:**
- Players on the same LAN are neighbors — a "star system"
- Players across the internet are in different "sectors"
- Tor/VPN nodes are "deep space" — far from everyone
- The galaxy is alive — it grows and shrinks as players come online and go offline
- Network partitions are "warp disruptions" or "hyperspace storms"

### 2.3 Dynamic Universe Properties

The galaxy is not static. It reflects the living network:

| Network Event | Game Event |
|---|---|
| New node joins | New star system discovered |
| Node goes offline | Star system goes dark / enters "stasis" |
| Network partition | Hyperspace disruption — sectors cut off |
| Route change (hops change) | Gravitational shift — trade routes realign |
| Low-latency cluster | Dense star cluster / space station hub |
| High-latency link | Deep space frontier — dangerous, but profitable |

---

## 3. Cryptographic Resource Generation

### 3.1 Verifiable Random Functions (VRF)

Each planet's resources are generated using a **Verifiable Random Function** seeded by:

1. **Node identity** (public key) — ensures uniqueness per player
2. **Entropy from peer nodes** — prevents self-manipulation
3. **Epoch/block number** — time-varying component

```
planet_seed = VRF(node_private_key, peer_entropy || epoch)
resources = ResourceGenerator(planet_seed)
```

**Properties:**
- **Deterministic**: Given the same inputs, anyone can verify the output
- **Unpredictable**: Cannot predict output without the private key
- **Provable**: Any node can verify another node's resource claims
- **Non-manipulable**: Resources depend on entropy from OTHER nodes

### 3.2 Peer Entropy Protocol

To prevent a player from grinding node identities for favorable resources, star system genesis uses a **commit-reveal entropy exchange** with peer verification. See STAR_SYSTEM_GENOME.md §2 and §8 for the full protocol specification.

**Genesis Entropy Exchange (4 phases):**

```
Phase 1: Entropy Collection (commit-reveal)
  - Requesting node broadcasts genesis entropy request to connected peers
  - Each peer commits H(entropy_i) to requesting node
  - After all commitments received, peers reveal entropy_i (32 bytes each)
  - Late reveals or non-reveals → peer excluded from pool

Phase 2: Genome Generation
  - entropy_pool = concat(peer_0_entropy, peer_1_entropy, ..., peer_n_entropy)
  - star_genome = SHAKE256(entropy_pool || node_public_key || nonce, 128)
  - Nonce = timestamp || random_number (TODO: replace random with block height)

Phase 3: Verification Roundtrip
  - Requesting node sends genome + all inputs to each entropy provider
  - Each provider verifies their entropy is present, recomputes SHAKE256, confirms match
  - Valid → provider returns a verification signature (Ed25519 over genome hash + metadata)
  - Both sides store the verification signature

Phase 4: Genesis Certificate
  - Requesting node assembles all verification signatures into a Genesis Certificate
  - Certificate = genome + provider pubkeys + verification signatures + node signature
  - Certificate strength: 0 sigs = invalid, 4+ = minimum viable, 10 = fully verified
```

**Entropy combination uses `concat + SHAKE256`**, not XOR. Concatenation preserves the full entropy contribution from each peer (32 bytes × N peers), and SHAKE256 produces a fixed-size genome regardless of input pool size. This is the canonical approach per STAR_SYSTEM_GENOME.md §2.2.

**Temporary bootstrap behavior (until 10+ nodes exist):**
- Broadcast entropy request to all connected peers
- 30-second timeout, accept whatever responds
- No minimum peer count enforced
- Once network has 10+ nodes, switch to targeted collection (direct + routed solicitation)

### 3.3 Resource Types

Drawing from classic Trade Wars, but extended:

| Resource | Description | Generation Factor |
|---|---|---|
| **Fuel Ore** | Powers interstellar travel | Geological seed component |
| **Organics** | Food, biological materials | Atmospheric seed component |
| **Equipment** | Technology, manufactured goods | Industrial seed component |
| **Rare Elements** | High-value specialty goods | Low-probability VRF output |
| **Dark Matter** | Exotic resource, very rare | Requires multi-node entropy convergence |

**Resource scarcity is cryptographically enforced:**
- Each planet type has different resource probability distributions
- A "mining world" can't fake being an "agricultural paradise"
- Resource regeneration rates are also VRF-determined per epoch

### 3.4 Planet Classification

Planet type is derived from the VRF output, creating natural specialization:

```
body_type = classify(VRF_output)

Types:
  - Mining Colony     (high fuel ore, low organics)
  - Agricultural      (high organics, moderate equipment)  
  - Industrial Hub    (high equipment, moderate fuel ore)
  - Trade Station     (balanced, bonus to trade efficiency)
  - Research Outpost  (rare elements bonus, low base resources)
  - Frontier World    (random distribution, high variance)
```

Players can't choose their planet type — it's cryptographically assigned. This creates **natural trade dependencies** between planets.

---

## 4. Tokenized Game Economy

### 4.1 Galactic Currency: Bitcoin (via ZBD)

The galactic standard currency is **Bitcoin (sats)**, integrated via [ZBD](https://zbd.gg/) wallets using the **Lightning Network**. Real satoshis flow through the game economy — trades have real economic weight.

**Bitcoin/ZBD is a separate economy layer from the game blockchains.** Lightning handles money; the game chains track game state. They do not interleave. When a player pays sats for resources, the Lightning payment settles between ZBD wallets independently — the game chain records only the resource transfer (who sent what to where), not the payment itself.

**But currency is technology.** Species don't start with galactic currency access. They must develop monetary technology through the economics tech tree:

| Tech Level | Currency Type | Scope | How It Works |
|---|---|---|---|
| **Tier 0** | Barter | Direct swap only | Resource-for-resource, no abstraction |
| **Tier 1** | Element money | Local system | Rare elements (gold, latinum) used as medium of exchange |
| **Tier 2** | Local currency | System/alliance | Fiat currency issued by a system or alliance government |
| **Tier 3** | Galactic currency | Galaxy-wide | Bitcoin/sats via ZBD Lightning — connected to the real galactic economy |

A species that hasn't researched monetary technology literally cannot participate in the galactic economy beyond barter. This creates:
- **Natural trade barriers** — early-game species are isolated economically
- **Tech incentive** — economics research has massive payoff
- **Regional economies** — alliances may share a local currency before anyone has galactic access
- **Progression arc** — barter → local trade → regional markets → galactic bitcoin standard

**Local currencies** are in-game tokens issued by a system or alliance. They compete with each other and with element money. Their value is determined by the issuing economy's strength. A species at Tier 2 can trade with other Tier 2+ species using their respective currencies (exchange rates emerge from bilateral trade).

### 4.2 Deterministic Star Systems & Game Blockchains

All star system nodes — homestar and fallow — are **deterministic state machines**. Given a seed and tick count, any node can independently compute the natural state via `f(seed, tick) → state`. The *only* deviations from the deterministic prediction are player actions (resource extractions, construction, combat, trades). NPC/bot actions may be added post-launch but are not part of v1.

#### 4.2.1 Hierarchical Blockchain Architecture

Each star system uses a hierarchy of blockchains, one per game object tier, anchored upward:

```
Galactic Chain (collaborative, PoW consensus)
  └── Star Chain (per-star, anchored into galactic chain)
        └── Planet Chain (per-planet, anchored into star chain)
              └── Moon Chain (per-moon, anchored into planet chain)
```

**Anchoring:** Each tier includes hash references to its parent tier's chain, matched by tick. A planet block at tick T includes the hash of the corresponding star block at tick T (or the most recent star block ≤ T). This creates a verifiable hierarchy — you can drill down from the galactic chain to a specific moon's state, or roll up from a moon to prove its parent chain is consistent.

**The galactic chain** is a lightweight **state proof chain**. It does not record game events directly — only hash commitments of each star system's state at a given tick. Blocks target **~5 minute intervals** via CPU-bound Proof of Work (scrypt or similar memory-hard algorithm — GPU/ASIC resistant). 

**Block producer eligibility:** Only valid star system nodes (homestar or fallow) can submit galactic blocks. There are no "mining-only" nodes. This prevents pooled-resource 51% attacks — to dominate the galactic chain, an attacker would need to control a majority of legitimate, genesis-verified star systems, each of which passed the full Sybil resistance protocol.

**Galactic block structure:**
```
{
  "block_height": 42,
  "prev_hash": "...",
  "tick": 518400,
  "pow_nonce": "...",
  "state_proofs": [
    { "star_id": "abc...", "chain_tip_hash": "...", "tick": 518400 },
    { "star_id": "def...", "chain_tip_hash": "...", "tick": 518398 },
    ...
  ],
  "producer_node": "ghi...",
  "producer_sig": "..."
}
```

To produce a valid block, the block producer must verify that all included state proofs are accurate — if any star system hash is fraudulent, other nodes will reject the block. This makes galactic block producers also implicit auditors.

**Trade recording** happens locally, not on the galactic chain. A trade is recorded at the specific hierarchy level where the action occurs, signed by all participating species. Example: shipping iron from Moon A of Planet 3 of Star X to Planet 2 of Star Y records:
- **Moon A's chain:** iron deducted, signed by sending species
- **Planet 3's chain:** transit recorded (anchors moon block hash)
- **Star X's chain:** outbound shipment (anchors planet block hash)
- **Star Y / Planet 2's chain:** iron received, signed by receiving species
- **Galactic chain:** eventually includes updated state hashes for both Star X and Star Y — but never the trade details themselves

All sub-chains are maintained by their respective node operators.

#### 4.2.2 Sparse Block Design

Blocks are only created when there is an actual change to record. The deterministic algorithms tell the node exactly when changes occur at a given tick and a new block needs to be written.

**Full state snapshots** are included every X blocks (e.g., once per game-day). Between snapshots, blocks record only **deltas** — deviations from the last full-state block. To reconstruct current state: load the most recent snapshot, apply subsequent deltas.

```
Block 1000 [SNAPSHOT]: Full system state at tick 86400
Block 1001 [DELTA]:    Player extracted 50 fuel ore from Planet 3 (tick 86521)
Block 1002 [DELTA]:    Geological event added 12 iron to Planet 1 (tick 87200)
  ... (no blocks if nothing happens — quiet systems stay small)
Block 1003 [DELTA]:    Player built refinery on Planet 3 (tick 91800)
Block 2000 [SNAPSHOT]: Full system state at tick 172800
```

**Storage scales with activity, not time.** A quiet fallow system with no visitors might write only snapshot blocks for days. An active trading hub writes frequently. This keeps chains compact across the galaxy.

#### 4.2.3 Verification & Attestation

**Three tiers of interaction with a star system's state:**

| Tier | Operation | Cost | Purpose |
|------|-----------|------|---------|
| **Read** | Query recent blockchain for current data | Cheap | Normal gameplay — get resource balances, events |
| **Verify** | Replay `f(seed, tick)` and compare against chain | Expensive | Audit — confirm chain honesty |
| **Attest** | Sign the block through which you've verified | Free (after verify) | Vouch for chain accuracy, boost trust score |

**Reading** is the normal path. Query the chain for current state — no simulation needed.

**Verification triggers:** The natural time to verify a star system is **when a node first encounters it on the P2P network**. On first encounter, the verifier replays the full chain from genesis. For a system previously attested, the verifier replays only from its last signed block through current — **incremental verification**. This distributes the audit workload across encounters rather than requiring bulk verification.

**Attestation** creates an organic trust economy. After verifying, the verifier signs the block through which they've verified. These signatures accumulate, forming a **trust score**:
- **Node operators** are incentivized to be honest (fraud caught by verifiers)
- **Verifiers** build reputation as trustworthy auditors
- **Players** prefer high-trust systems for trade (reduced risk)

**Fraud detection & broadcast:** If a node discovers an infraction during audit (fraudulent blocks, impossible state transitions, tampered data), it broadcasts an **infraction report** to the network containing:
- The specific infraction (which block, what was wrong)
- The evidence (expected vs actual state, relevant chain segments)
- The auditing node's connection decision: `INFO` (noted), `WARN` (reduced trust), or `BAN` (disconnecting)

Every receiving node can **independently verify** the infraction using the same evidence. Each node then makes its own connection decision — no central authority bans anyone. In practice, a node caught fabricating data will be insta-banned across the network once a single honest node notices and broadcasts, because every other node can trivially confirm the fraud. Dishonesty cannot survive first contact with an auditor.

### 4.3 Asset Tokenization

Game assets are cryptographic tokens owned by player wallets:

**Fungible Tokens:**
- Resource units (fuel ore, organics, equipment, etc.)
- Local currencies (system/alliance-issued)
- Reputation points

**Non-Fungible Tokens (NFTs):**
- Ships (with unique stats derived from construction inputs)
- Ship components / upgrades
- Planet improvements (structures, defenses)
- Trade route licenses
- Star maps (discovered routes)
- Sector claims

### 4.4 Economic Loops

```
Gather Resources (VRF-generated)
        │
        ▼
Trade with Other Nodes (P2P)
        │
        ▼
Earn Credits / Acquire Resources
        │
        ▼
Upgrade Ship / Planet / Defenses
        │
        ▼
Explore Further (reach more distant nodes)
        │
        ▼
Access Rarer Resources & Markets
        │
        ▼
       (loop)
```

**Price discovery is emergent:**
- No central exchange sets prices
- Prices emerge from bilateral trades between nodes
- Distance creates natural price gradients (fuel is cheap near mining worlds, expensive at agricultural planets far away)
- Information asymmetry is real — you only know prices at nodes you've visited or received gossip from

---

## 5. Networking Layer

### 5.1 P2P Overlay Network

Built on an existing P2P framework:

**Candidates:**
- **libp2p** (used by IPFS, Filecoin, Ethereum 2.0) — mature, multi-transport, NAT traversal
- **Hyperswarm** (used by Holepunch/Keet) — lightweight, DHT-based, excellent hole punching
- **Yggdrasil** — encrypted mesh network, built-in routing

**Recommendation:** **libp2p** for maturity, NAT traversal, and protocol flexibility. Hyperswarm as a strong alternative for simplicity.

### 5.2 Distance Measurement

**Hop count** is the primary distance metric:

```
distance(A, B) = number_of_overlay_hops(A, B)
```

Measured by:
- Overlay routing table depth
- DHT distance (XOR-based in Kademlia)
- Active probing (TTL-limited messages)

**Anti-gaming measures:**
- Distance proofs require multi-path verification
- Nodes can't fake being "close" without actual network proximity
- Sybil resistance through proof-of-work on node identity or staking

### 5.3 Node Discovery & Galaxy Formation

```
1. New node generates identity (Ed25519 keypair via HKDF)
2. Starts sbd daemon, connects to bootstrap nodes (Galactic Center)
3. Discovers nearby peers via Kademlia DHT
4. Establishes connections, completes Starbitrage handshake protocol
5. Player initiates genesis via sb CLI → sbd JSON-RPC
6. sbd runs entropy exchange protocol with connected peers (see §3.2)
7. Star system genome generated from combined peer entropy + node pubkey + nonce
8. Verification roundtrip: peers confirm genesis, sign genesis certificate
9. System stored in sbd's database with genesis certificate
10. Node announces presence: "New star system discovered!"
11. Nearby nodes update their star maps
```

**All genesis logic lives in `sbd`.** The `sb` CLI is a JSON-RPC client that issues commands; `sbd` is the persistent game process that holds the database, runs the P2P protocols, and executes game logic.

### 5.4 Multi-Node Deployment

Multiple star system nodes can run on the same physical server or PC. Each node is a **separately configured individual process** with its own:
- Working directory (containing chain data, config, keys)
- Network ports (P2P, API)
- Process identity and lifecycle

```
/opt/starbitrage/
  ├── node-alpha/      # Homestar node — port 9001
  │   ├── config.toml
  │   ├── chain/
  │   └── keys/
  ├── node-beta/       # Fallow node — port 9002
  │   ├── config.toml
  │   ├── chain/
  │   └── keys/
  └── node-gamma/      # Another fallow — port 9003
      └── ...
```

**Local network optimization:** Nodes that detect other nodes running on the same server or local network can connect via the local network interface (loopback or LAN) instead of routing through the P2P overlay. This provides near-zero-latency communication between co-hosted nodes while maintaining the same protocol — they're still independent nodes from the network's perspective.

### 5.5 Offline & Persistence

- **Online nodes**: Active star systems — tradeable, attackable, productive
- **Offline nodes**: Star system enters "stasis" — protected from attack, no resource generation
- **Stale nodes**: Extended offline → star system becomes "ruins" — explorable by nearby players
- **Node state**: Persisted locally. Relevant state (trade history, reputation) gossiped to peers.

### 5.6 Protocol Versioning & Network Compatibility

**Rolling 3-version window.** The official network only accepts nodes running version N, N-1, or N-2. Nodes on older versions are rejected during the P2P handshake.

```
Version handshake:
1. Connecting node sends: { protocol_version, software_version, min_compatible }
2. Receiving node checks: is software_version >= (my_version - 2)?
3. If no → reject with UPGRADE_REQUIRED message
4. If yes → proceed with protocol negotiation
```

**Upgrade paths:**
- **Daemon (`sbd`):** Supports auto-update. Downloads and applies new versions automatically when available, with configurable policies (immediate, on-restart, manual approval). The deterministic simulation guarantees state consistency across versions — only the protocol layer changes.
- **Client apps (web, mobile, gameplay CLI):** Prompt users to update on launch. Clients older than N-2 can't connect to updated daemons. The `sbadmin` CLI is for node administration, not gameplay.
- **Forks:** Nodes that refuse to upgrade can form their own static network with other nodes on the same version. They maintain their own galaxy state independently. This is by design — source availability under the PolyForm Noncommercial License 1.0.0 preserves noncommercial modding and experimentation.

**Why 3 versions?** Balances security/feature delivery with operator convenience. Gives node operators roughly 2 release cycles to upgrade before disconnection.

> **Implementation note (updated v0.10.1, Issues #16, #29–#33, #80, #111, #112):** All ten `/starbitrage/*` libp2p stream protocol IDs are versionless (`src/daemon/protocol.rs` defines 7 constants including `/starbitrage/galaxy` and `/starbitrage/system`; `src/daemon/transport.rs` registers `/starbitrage/identify` and `/starbitrage/kad`; `src/daemon/keepalive.rs` defines `/starbitrage/disconnect`). `protocol::handshake_compatible()` (using `strict_semver()`) evaluates the bidirectional 3-minor-version compatibility window (with strict major-version equality and mutual `min_compatible` floor enforcement) on `HandshakePayload.protocol_version` rather than `software_version`. At `v0.10.0` (issue #16), `PROTOCOL_VERSION` minor-bumped to `"1.1.0"` while `MIN_PROTOCOL_VERSION` stays `"1.0.0"` so `v0.10.0` and `v0.9.x` peers interoperate, with outbound galaxy/system streams capability-gated (`supports_galaxy_v1_1`); cross-major pre-`0.9.0` peers (`3.0.0`/`2.0.0`) are rejected with `UPGRADE_REQUIRED`. `v0.10.1` (issues #29–#33) is a wire-compatible patch release — the protocol constants are unchanged and the SQLite storage layer migrates additively `v7 → v8` (preserving signed `SyncCatalog` payload fields and adding the 3-state liveness probe timestamp; see `ARCH_DAEMON.md` §5.6). See `ARCH_DAEMON.md` §2.7.

### 5.7 Code Integrity Verification

Self-reported version strings are trivially spoofable. The network needs proof that a node is running the code it claims.

**Layer 1: Reproducible Builds (foundation)**
Official releases use deterministic build processes — the same source commit produces the same binary hash on every target platform. Without reproducible builds, there's no reference hash to verify against. Build reproducibility is auditable by anyone.

**Layer 2: Binary Hash Commitment**
During P2P handshake, nodes commit the hash of their running binary alongside version info. This is a public commitment — not sufficient alone (a lying node could report the correct hash while running modified code), but it establishes an on-record claim that other verification layers can test against.

```
Extended version handshake:
1. Node sends: { protocol_version, software_version, binary_hash, platform }
2. Peer checks: binary_hash ∈ known_hashes[software_version][platform]?
3. If unknown hash → flag for verification challenges (don't reject outright)
```

**Layer 3: Deterministic Computation Challenges**
The deterministic simulation architecture (`f(seed, tick) → state`) enables powerful integrity checks. Any node can challenge another:

- **State challenges:** "Compute system X state at tick Y" — answer must match exactly
- **Intermediate hash challenges:** "What is the simulation hash at step Z?" — exercises specific code paths and catches modified algorithms even if final outputs look plausible
- **Random seed challenges:** Fresh throwaway seeds that couldn't have been precomputed

Modified binaries produce different intermediate states. Challenges are cheap to verify (the challenger knows the answer) and expensive to fake (requires running the real algorithm). Nodes that fail challenges lose trust score. Repeated failures trigger network-wide alerts.

**Layers 1-3 are the target for launch.** Computation challenges are the real teeth — uniquely enabled by the deterministic simulation architecture.

**Layer 4: Hardware Attestation (future, optional)**
Nodes with TPM / Secure Boot support could provide hardware-backed proof of the loaded binary. Platform-dependent. Not planned for v1 — may be added later as a trust score bonus for nodes that support it.

| Layer | Guarantee | Required? | Difficulty to Spoof | Target |
|-------|-----------|-----------|---------------------|--------|
| Reproducible builds | Known-good hashes exist | Yes (build infra) | N/A | v1 |
| Binary hash commitment | Public claim on record | Yes (handshake) | Trivial (just lie) | v1 |
| Computation challenges | Running correct algorithm | Yes (periodic) | Hard (must produce identical intermediate states) | v1 |
| Hardware attestation | Specific binary is loaded | No (bonus trust) | Very hard (requires hardware compromise) | Future |

---

## 6. Gameplay Systems

### 6.1 Trading

The core loop. Players trade resources between planets for profit.

**Mechanics:**
- Direct P2P trades — negotiate price, execute atomically via cryptographic swap
- **Order books** — public buy/sell orders at any location with a developed trading port (see §6.1.1)
- Trade routes — establish recurring automated trades with trusted peers
- Gossip protocol — learn about prices at distant planets through intermediary nodes
- **Automated trading**: Players can configure their homestar to run automated market-making while offline (standing orders, price rules)

#### 6.1.1 Trading Ports & Order Books

A **trading port** is a planetary/station improvement that enables structured commerce. Any location with a developed trading port maintains:

- **Order book:** Public buy/sell offers, visible to anyone who can reach the location. Orders are signed by the offering species and recorded on the location's blockchain.
- **Trade log:** Public record of completed trades — who traded what, when, at what price. Recorded as events on the location's blockchain, signed by both parties.

This is the trading port's public ledger — like a real commodity exchange's tape. Anyone visiting can see the order book and trade history. When an order is filled, both the order book update and the trade execution are recorded on-chain.

**Privacy model:**
- **Locally transparent:** All trades at a trading port are public at that location. This is the port's log — it's how markets function. Price discovery requires transparency.
- **Galactically private:** The galactic chain sees only state hashes, never trade details. You'd have to visit (or query) a specific location to see its trade history.
- **Private trades (future):** Zero-knowledge proofs could enable encrypted private trades that are verifiable on-chain without revealing the participants or terms. Post-MVP — complex cryptography but architecturally compatible.

**Port control & fees:** The species that controls a trading port can impose trading fees (a percentage or flat rate on transactions). Fees are recorded on-chain as part of the trade event. Control of ports can change hands through **hostile takeover** (combat/conquest — see §6.3) or through **trade** (buying/selling port ownership like any other asset). This makes ports valuable strategic assets — controlling a busy port is a revenue stream.

**Not every location has a trading port.** A raw, undeveloped moon has no order book. Players must build port infrastructure (part of the tech tree) to enable structured trading at a location. Direct P2P barter between ships doesn't require a port.

**Atomic swaps:**
```
1. Alice wants to sell 100 Fuel Ore for 500 Credits
2. Alice creates a signed offer: {sell: 100 FuelOre, want: 500 Credits, expires: epoch+10}
3. Bob sees the offer, signs acceptance
4. Both signatures + assets are exchanged atomically
5. If either side fails to deliver, the swap reverts (hash time-locked contract)
```

### 6.2 Travel & Exploration

#### 6.2.1 Ship Movement & Travel Verification

Ships carry their own **trip blockchain** — a mini-chain of events for each journey that serves as a verifiable travel receipt. As a ship moves from source to destination, every arrival and departure is logged on both the ship's trip chain and the location's blockchain.

**Course plotting:**
- **Direct course:** Shortest path from source to destination. The ship may pass through star systems that lie directly along the path — it must arrive and depart each one. Systems not on the direct path are skipped entirely.
- **Waypoint course:** Player plots a route through specific star systems to gain benefits (collecting solar energy, trading, refueling) but may also encounter hazards. Longer travel time, more risk/reward.

**Star system boundaries:** The "edge" of a star system is a constant distance from its outermost orbiting object. This boundary is deterministic from the star genome (orbital configuration at any given tick).

**Distance computation — all distances are deterministic and verifiable:**

| Distance Type | Source |
|---------------|--------|
| Between star systems | Galactic coordinates from both star genomes |
| Edge to internal destination | Star genome (orbital positions at tick T) + constant edge distance |
| Internal source to edge | Star genome (orbital positions at tick T) + constant edge distance |
| Across a star system (direct traversal) | Star genome (diameter from outermost objects) |

**Ship speed** is determined by engine type. Engine speeds are either **universal consensus constants** (standard engine classes defined in the protocol) or **specifically defined on the ship** (custom/upgraded engines with on-chain stats).

**Travel time = distance / ship_speed**, measured in ticks.

**Leg-by-leg calculation:** Multi-hop routes are computed as a series of independent legs. Each leg's travel time is `leg_distance / engine_speed`. The total travel time is the sum of all leg durations. This matters because:
- Each leg transits through a specific location's environment
- **Travel routes may be interrupted during any leg** by events occurring in that leg's location — pirate ambush, environmental hazard, faction blockade, distress signal, gravitational anomaly, etc.
- Interruptions force the ship to stop at that location, resolving the event before continuing (or rerouting)
- A 5-leg journey isn't a guaranteed 5-leg transit time — it's 5 opportunities for the galaxy to intervene

#### 6.2.1.1 FTL Engine Types

FTL engines use the same travel validation framework — same distance math, same time enforcement — just with much faster speed constants and different path rules:

| Engine Class | Speed | Path Rule | Pass Through Systems? |
|---|---|---|---|
| **Sub-light** (Tier 0-1) | Slow | Must stop at all systems in direct path | Yes — arrive/depart each |
| **Warp Bubble** (Tier 2) | Fast | Must slow and pass through intervening systems | Yes — reduced transit time but still logged |
| **Warp Drive** (Tier 3) | Very fast | Travels between systems without stopping at intervening ones | No — point-to-point, but still time-validated |
| **Jump Drive** (Tier 4) | Near-instant | Jumps directly to destination | No — arrival time ≈ departure time + minimal ticks |
| **Wormhole** (Tier 4+) | Instant | Uses wormhole network (if available) | No — entry/exit points only |

**All FTL methods use the same validation math.** A jump drive still records departure and arrival events, still requires `elapsed_ticks ≥ distance / engine_speed`, and is still verifiable by any third party. The speed constant is just much higher (or effectively infinite for wormholes with a flat tick cost). This means:
- Sub-light ships must stop at every system on their path — creating ambush opportunities
- Warp propulsion ships still interact with systems they pass through (slower transit, logged, potential encounters)
- Jump/wormhole ships bypass intervening space entirely — faster but more expensive (fuel, tech requirements)
- Time validation prevents any engine type from violating physics — even a "near-instant" jump drive still takes minimum ticks proportional to the engine's rated speed

#### 6.2.2 Time-Validated Transit

Every location **enforces travel time** before accepting or logging transit events. This makes teleportation exploits structurally impossible.

**Departure validation (source system):**
A star system will not log a departure event from its edge unless sufficient ticks have elapsed for the ship to travel from its internal location to the system edge (or across the system for direct traversal):
```
required_ticks = distance(ship_location, system_edge) / ship_speed
if (current_tick - last_event_tick) < required_ticks → REJECT departure
```

**Arrival validation (destination system):**
A star system will not accept and log a ship arrival event unless sufficient ticks have elapsed since the departure event from the previous system, based on the interstellar distance:
```
required_ticks = distance(source_star, destination_star) / ship_speed
if (current_tick - departure_tick) < required_ticks → REJECT arrival
```

**Intra-system arrival:**
After arriving at a system edge, travel to an internal destination (planet, moon, station) also requires validated time:
```
required_ticks = distance(system_edge, destination_object) / ship_speed
```

**Verification by third parties:**
Any node can verify a ship's travel history by:
1. Reading the ship's trip chain (sequence of departure/arrival events with ticks)
2. Computing expected distances from star genomes (deterministic)
3. Confirming each leg's elapsed ticks ≥ required ticks for the distance and engine speed
4. Flagging any impossibly fast transits

#### 6.2.3 Trip Blockchain

Each ship maintains a trip chain for its current journey:
```
Trip Chain for Ship "Wanderer" (Species: Zal'keth)
  Block 0: DEPART Moon A, Planet 3, Star X    tick=100000  signed_by=star_x_node
  Block 1: DEPART Star X edge                 tick=100045  signed_by=star_x_node
  Block 2: TRANSIT interstellar               tick=100045→100520
  Block 3: ARRIVE Star Y edge                 tick=100520  signed_by=star_y_node
  Block 4: ARRIVE Planet 2, Star Y            tick=100580  signed_by=star_y_node
```

Each event is signed by the relevant star system node, making the receipt tamper-proof. The trip chain is presented to each system upon arrival as proof of legitimate transit.

#### 6.2.4 Exploration

- Players start knowing only their immediate neighbors
- Discovering new routes (to more distant nodes) requires exploration
- Star maps are tradeable assets — sell routes to other players
- First-discovery bonuses for finding new nodes
- Encounters possible in transit (pirates, anomalies, derelicts — resolved deterministically per §6.3)

### 6.3 Combat

Combat follows the same deterministic pattern as the rest of the architecture: **instant resolution via a deterministic function**, not turn-based rounds or real-time interaction.

#### 6.3.1 Deterministic Combat Resolution

```
f(attacker_stats, defender_stats, environment, nonce) → outcome
```

**Inputs:**
- **Attacker stats:** Ship loadout, crew, weapons, shields, hull, tech level, species combat modifiers
- **Defender stats:** Same — pulled from on-chain ship configuration. The defender does NOT need to be online.
- **Environment:** Local conditions at the combat location (gravity, radiation, asteroid density, proximity to star — all deterministic from the system seed + tick)
- **Nonce:** A random value provided by an agreed-upon **uninvolved third-party node** (an arbitrator). Both combatants must agree on the arbitrator before combat initiates.

**Resolution is instant and verifiable.** The same inputs always produce the same outcome. The combat event is recorded on the blockchain of the location where it happened — any node can independently verify the result by running the same function with the same inputs.

#### 6.3.2 Combat Flow

```
1. Attacker initiates: signs combat declaration at location L
2. Both parties agree on arbitrator node (uninvolved, high trust score)
3. Arbitrator provides signed nonce (committed before seeing ship stats)
4. Resolution function runs: f(attacker, defender, env(L, tick), nonce) → outcome
5. Outcome recorded on location L's blockchain, signed by arbitrator
6. Ship damage / destruction / loot applied to respective chains
```

**Key properties:**
- **No waiting.** Combat resolves in one computation, not rounds of moves.
- **Offline defense.** Defender's ship fights based on its on-chain loadout and standing orders. Strategy is about preparation (ship configuration, defensive posture, positioning), not reaction time.
- **Cheat-proof.** The nonce prevents pre-computing favorable scenarios. The arbitrator commits the nonce before seeing stats, so they can't game it either. If anyone disputes, any third party can re-run the function to verify.
- **Arbitrator trust.** Players would prefer high-trust-score nodes as arbitrators. This creates demand for trustworthy neutral nodes — another incentive for honest fallow node operators.

#### 6.3.3 Defensive Ship Scoping

Ships assigned to defensive duty can be scoped to respond at different intrastellar tiers:

| Scope | Coverage | Use Case |
|-------|----------|----------|
| **Moon** | Defends a single moon only | Protecting a specific mining operation or outpost |
| **Planet + Moons** | Defends a planet and all its moons | Guarding a developed world and its satellites |
| **Star + Planets + Moons** | Defends the entire star system | System-wide patrol fleet |

Defensive scope determines which combat events the ship participates in automatically. A moon-scoped defender won't respond to an attack on a sibling planet. A system-scoped defender responds to any hostile action within the star system.

**Future scopes (post-MVP):**
- **Sector scope:** Defend a region of the galaxy (multiple star systems)
- **Alliance scope:** Respond to attacks on any allied system

#### 6.3.4 Planet Assault

- Attacking a planet requires proximity (low hop count)
- Defenders have home advantage (environmental modifiers favor the defender at their homeworld)
- Planetary defenses (turrets, shields, orbital platforms) factor into defender stats
- Defensive ships scoped to that planet or higher automatically join the defense
- Sieges: sustained presence + repeated combat rounds near a node to weaken defenses over multiple ticks
- Conquered planets: attacker gains resource extraction rights and **port control** (if a trading port exists)

### 6.4 Factions & Alliances

- Players can form alliances (multi-sig governance)
- Alliance territory = connected cluster of allied nodes
- Shared defense agreements
- Trade preferences / tariffs for non-alliance members
- Classic TW factions (Federation, Ferrengi, Rebels) as opt-in alignment systems

### 6.5 The StarDock (Homage)

A special node type — **StarDock** — that any player can declare if they meet requirements:
- Must be a high-connectivity hub (many peers)
- Must maintain uptime guarantees
- Provides: ship marketplace, news terminal, faction offices
- Acts as a social hub and trade nexus
- Earns fees from transactions facilitated

---

## 7. Cryptographic Identity

### 7.1 Three-Key Architecture

> **Amended 2026-08-29** (issue #81). Previously specified as a two-key architecture (node + species). A third layer — the **Star System key** — was added because system-level events had no valid signer. See §7.1.1 for rationale.

The game has three distinct identity layers with separate keypairs and separate concerns:

| Key | Purpose | Created When | Represents |
|---|---|---|---|
| **Node Key** | Infrastructure — P2P networking, transport encryption, peer auth | First launch of daemon | The machine running the game |
| **Star System Key** | System physics — orbital mechanics, stellar evolution, deterministic system events | At genesis, per star system (**including fallow systems**) | The star system itself, as a physical object |
| **Species Key** | Gameplay — player identity, game action signing, economic activity | After genesis completes | The civilization that evolved in this star system |

The **node key is independent** — generated from its own master seed, with its own lifecycle. The **star system key and species key are derived**, forming a cryptographic chain that mirrors the causal one: a node bootstraps a system, and a species evolves within that system. See §7.3.1 for the derivation chain.

A node key and a species key are **not** derived from the same seed. Compromising the machine must not compromise the galactic identity.

#### 7.1.1 Why a Star System key exists

Star systems emit events independently of any species. Per `STAR_SYSTEM_GENOME.md` §11:

> All star system behavior (stellar output, geological processes, element decay, resource regeneration, orbital mechanics) is computed via `f(seed, tick) → state`.

These are **physics events that occur whether or not a species exists.** Two gaps in the original two-key design:

1. **Fallow systems have no species key at all.** A node hosts exactly one Player/Species, but **may host multiple star systems** — the extras being systems with no home species. Those systems still evolve and still emit events, with no valid signer under a two-key model.

2. **Even in an inhabited system, species-unrelated events were misattributed.** Orbital mechanics and body movement are properties of the *system*, not of the civilization living there. Signing them with the species key asserts the wrong authority.

A per-system key also keeps system authority distinct from node authority. Without it, a node hosting N systems would sign all their events with its single species key, and a peer verifying a routed event could only conclude *"this node's species vouches for this"* — never *"this system vouches for this."*

```
┌─────────────────────────────────────────────────────────────┐
│                    NODE KEY (Infrastructure)                 │
│                                                             │
│  Generated: First daemon launch (before genesis)            │
│  Type: Ed25519                                              │
│  Identity: libp2p PeerId                                    │
│  Used for:                                                  │
│    • P2P network identity (Noise handshake)                 │
│    • Transport encryption (ChaCha20-Poly1305)               │
│    • Entropy requests during genesis                        │
│    • Node-to-node routing and protocol messages             │
│                                                             │
│  NOT used for:                                              │
│    • Any gameplay action whatsoever                          │
│    • Trading, combat, resource claims, alliances            │
│    • Anything a player "does" in the game                   │
│                                                             │
│  Analogy: This is your network card's MAC address.          │
│           It gets packets to you. It's not "you."           │
│                                                             │
│  Backup: BIP-39 mnemonic (24 words) — "node phrase"        │
└─────────────────────────────────────────────────────────────┘

┌─────────────────────────────────────────────────────────────┐
│                  SPECIES KEY (Gameplay)                      │
│                                                             │
│  Generated: Deterministically from genesis certificate      │
│  Type: Ed25519                                              │
│  Identity: Species ID (public key fingerprint)              │
│  Used for:                                                  │
│    • All gameplay actions (trade, combat, diplomacy)         │
│    • Resource claims and planet state updates                │
│    • Alliance membership and governance votes                │
│    • Reputation attestations                                │
│    • Economic activity and token ownership                   │
│                                                             │
│  NOT used for:                                              │
│    • P2P transport or network-level operations              │
│                                                             │
│  Analogy: This is your passport. It proves who you are      │
│           and where you're from. Every action you take       │
│           in the galaxy is stamped with it.                  │
│                                                             │
│  Backup: BIP-39 mnemonic (24 words) — "species phrase"     │
│  Provenance: Derivation from genesis is publicly verifiable │
└─────────────────────────────────────────────────────────────┘
```

**Why separate keys?**

1. **Different trust models.** A node key says "this machine exists on the network." A star system key says "this system exists and evolves." A species key says "this civilization was born in this star system." They shouldn't be conflated — compromising a server shouldn't compromise a galactic identity.

2. **Provable origin.** The species key is derived from the genesis certificate, which means anyone can verify: "This species provably originated in this star system." The node key has no such binding — it's just a network address.

3. **Operator ≠ Player.** A node operator (sysadmin) and a player (species owner) might be different people. The operator's node key manages infrastructure; the player's species key manages gameplay. They don't need to trust each other with the other's key.

4. **Homestar binding.** The species key is validated by derivation from the node key — the daemon can verify that a species key belongs to *this* node without contacting any other node. Players only connect to their own homestar; there is no cross-node player authentication.

### 7.2 Ed25519

All three keys use **Ed25519**:

- **Fast**: ~50μs sign, ~120μs verify
- **Small**: 32-byte keys, 64-byte signatures — minimal overhead for P2P gossip
- **Deterministic**: Same message + key = same signature (no nonce vulnerabilities)
- **Native to libp2p**: Zero translation layer for P2P identity
- **Battle-tested**: SSH, Signal, Tor, WireGuard, Solana, and most modern crypto protocols

**Why NOT SSL/X.509 certificates:**
- Require a Certificate Authority — antithetical to decentralization
- Bloated format (X.509 ASN.1 encoding is 10-100x larger than raw keys)
- Expiration and renewal require infrastructure that doesn't exist in a serverless galaxy
- Designed for hierarchical trust, not peer-to-peer webs of trust

### 7.3 Node Key Derivation

The node key is generated at first daemon launch, independent of gameplay:

```
Node Master Seed (256 bits, CSPRNG)
│
│   Backed up as BIP-39 mnemonic (24 words) — "node phrase"
│
├── Ed25519 Keypair
│   │
│   │   Derivation: HKDF-SHA256(seed, "starbitrage/node/ed25519")
│   │
│   ├── PeerId (libp2p network identity)
│   ├── Noise Protocol handshake (transport auth + encryption)
│   └── Genesis entropy requests (pre-gameplay)
│
└── secp256k1 Keypair (optional, for future chain interop)
    │
    │   Derivation: BIP-32/BIP-44 from same master seed
    │   Path: m/44'/[coin_type]'/0'/0/0
    │
    └── Cross-chain bridging (if/when needed)
```

The node key exists before genesis. It's what allows the daemon to join the P2P network, find peers, and begin the genesis process. A node without a species key is a fallow node — it participates in the network but has no civilization.

### 7.3.1 Derivation Chain (node → system → species)

> **Added 2026-08-29** (issue #81).

The star system key and species key are deterministically derived, forming a chain that mirrors the causal relationship: a node bootstraps a system; a species evolves within that system.

```
genesis node_pubkey   ← PINNED: taken from the genesis certificate,
│                        NOT the node's current/live key (see below)
│
└── Star System Key
    │
    │   system_seed = HKDF-SHA256(
    │       ikm  = star_genome (128 bytes),
    │       salt = genesis_node_pubkey (32 bytes),
    │       info = "starbitrage/system/ed25519",
    │       len  = 32 )
    │
    │   system_keypair = Ed25519_from_seed(system_seed)
    │
    └── Species Key
        │
        │   species_seed = HKDF-SHA256(
        │       ikm  = star_genome (128 bytes),
        │       salt = system_pubkey (32 bytes),
        │       info = "starbitrage/species/ed25519" || virtue_vector (1 byte),
        │       len  = 32 )
        │
        └── species_keypair = Ed25519_from_seed(species_seed)
```

The entire chain is **publicly re-derivable** from the genesis certificate plus the virtue vector. Any observer can verify a system or species signature without a key exchange.

#### ⚠️ Property 1: Anti-collision binding is INHERITED, not lost

The original §7.4 used `salt = node_pubkey`, justified as *"binds to the node that bootstrapped (prevents two nodes claiming the same system)."*

The species salt is now `system_pubkey` — but the system key itself derives from `genesis_node_pubkey`, so **the node binding remains present transitively.** The anti-collision guarantee survives one level up the chain.

This is stated explicitly because it is not visible at the species derivation site. A reader seeing `salt = system_pubkey` in isolation would not observe the anti-collision property; it is inherited through the system key.

#### ⚠️ Property 2: Rotation stability — pin to the ORIGINAL genesis pubkey

§7.9 guarantees that rotating the node key does **not** change the species key.

Because the system key derives from the node pubkey, that input **must be pinned to the original genesis certificate pubkey**, never the live one. Otherwise a node key rotation cascades:

```
new node key → new system key → new species key    ← WRONG: breaks §7.9,
                                                      orphans every prior signature
```

Correct behavior: derived identities stay pinned to genesis; the §7.9 rotation chain separately proves that the *current operator* is the legitimate successor. Rotation changes who controls the node, not who the system or species **is**.

### 7.4 Species Key Derivation

> **Amended 2026-08-29** (issue #81): salt changed from `node_pubkey` to `system_pubkey`. See §7.3.1.

The species key is **deterministically derived from the genesis certificate**, binding the player's identity to their star system's origin:

```
Species Key Derivation:

    species_seed = HKDF-SHA256(
        ikm  = star_genome (128 bytes),
        salt = system_pubkey (32 bytes),
        info = "starbitrage/species/ed25519" || virtue_vector (7 bits, padded to 1 byte),
        len  = 32 bytes
    )

    species_keypair = Ed25519_from_seed(species_seed)
```

**Inputs to derivation:**
| Input | Source | Purpose |
|---|---|---|
| `star_genome` | Genesis certificate | Binds species to this specific star system |
| `system_pubkey` | Star system key (public), itself derived from `genesis_node_pubkey` | Binds the species to the system it evolved in. **Transitively inherits** the node binding that prevents two nodes claiming the same system (see §7.3.1, Property 1) |
| `virtue_vector` | Species creation answers | Binds cultural identity (7-bit vector from virtue questions) |

> **Note on species genomes:** changing this salt affects **only the resulting keypair bytes**. No game-visible species property derives from key material — `star_genome` remains the `ikm`, and the virtue vector still comes from the player's answers. Species traits are unaffected.

**Properties:**

- **Deterministic:** Given the same genesis certificate and virtue answers, anyone can derive the same species public key. The species identity is an inevitable consequence of the system's birth.

- **Verifiable provenance:** Any node can verify a species key by:
  1. Obtaining the genesis certificate (public)
  2. Extracting star_genome, genesis_node_pubkey, virtue_vector
  3. Re-deriving the star system public key, then the species public key
  4. Confirming it matches the claimed identity

- **Unforgeable:** You can't produce a valid species key without a valid genesis certificate signed by 10 established providers. The key is only as forgeable as the genesis itself.

- **One system, one species:** The derivation is unique per (star_genome, system_pubkey, virtue_vector) tuple — and `system_pubkey` is itself unique per (star_genome, genesis_node_pubkey). No two systems produce the same species key.

```
Verification (any node can do this):

    Given: species_pubkey, genesis_certificate, virtue_vector

    1. Extract star_genome from genesis_certificate
    2. Extract genesis_node_pubkey from genesis_certificate
    3. Verify genesis_certificate signatures (10/10 providers)
    4. Recompute: system_seed   = HKDF-SHA256(star_genome, genesis_node_pubkey,
                                              "starbitrage/system/ed25519")
                  system_pubkey = Ed25519_pubkey_from_seed(system_seed)
    5. Recompute: expected_seed = HKDF-SHA256(star_genome, system_pubkey,
                                              "starbitrage/species/ed25519" || virtue_vector)
    6. Derive: expected_pubkey = Ed25519_pubkey_from_seed(expected_seed)
    7. Assert: expected_pubkey == species_pubkey

    If step 6 passes → this species provably originated in this star system.
```

### 7.5 Species Key Backup

The species key is deterministic — it can always be re-derived from the genesis certificate + virtue answers. But players should also have an independent backup:

```
Species Seed (32 bytes, from HKDF derivation)
│
│   Backed up as BIP-39 mnemonic (24 words) — "species phrase"
│   This is a CONVENIENCE backup. The canonical derivation
│   is from the genesis certificate.
│
└── Ed25519 Keypair
    │
    ├── Species Identity (public key fingerprint)
    ├── Game Action Signing (trades, combat, claims)
    └── Token Ownership (ships, planets, assets)
```

**Two ways to recover:**
1. **From genesis certificate + virtue vector:** Deterministic re-derivation (canonical)
2. **From species mnemonic:** Direct seed restoration (convenience)

Both produce the same keypair. The mnemonic is a portable backup that doesn't require the full genesis certificate to restore.

### 7.6 What Gets Signed (and by Which Key)

| Action | Signed With | Verified By | Purpose |
|---|---|---|---|
| **P2P handshake** | Node Key | Connecting peer | Authenticate network connection |
| **Genesis entropy request** | Node Key | Entropy providers | Identify requesting node |
| **Genesis certificate** | Node Key | All peers | Node signs its own genesis |
| **Trade offer** | Species Key | Buyer + arbitrators | Proves offer from this species |
| **Trade acceptance** | Species Key | Seller + arbitrators | Completes atomic swap |
| **Resource claim** | Species Key | Any peer | Proves VRF output for this system |
| **Combat move** | Species Key | Opponent + witnesses | Commitment scheme — no take-backs |
| **Star map entry** | Species Key | Map buyer | Proves route discovery (via P2P) |
| **Reputation attestation** | Species Key | Anyone | "I traded with X, they were honest" |
| **Alliance vote** | Species Key | Alliance members | Multi-sig governance |
| **Planet state update** (player-caused) | Species Key | Connected peers | Canonical state transitions |
| **Planet rename** | Species Key | Network | Proves naming authority |
| **Orbital mechanics / body movement** | **Star System Key** | Any peer | Deterministic system physics |
| **Stellar evolution / output change** | **Star System Key** | Any peer | Deterministic system physics |
| **Element decay / resource regeneration** | **Star System Key** | Any peer | Deterministic system physics |
| **Any fallow-system event** | **Star System Key** | Any peer | System with no home species still emits events |

**Rule of thumb:** If it touches the network layer → node key. If it is deterministic system physics → star system key. If it is a species acting → species key.

> **Amended 2026-08-29** (issue #81). The physics-vs-player split mirrors `STAR_SYSTEM_GENOME.md` §11: *"The star system blockchain records only player-caused deviations."* Deterministic `f(seed, tick) → state` evolution is signed by the system; deviations caused by a civilization are signed by that species.

**Multi-system nodes:** a node hosts exactly one Player/Species but **may host multiple star systems**. Each system signs its own events with its own derived system key, so system authority never collapses into node authority. A peer verifying a routed system event MUST confirm the signing system key is the one legitimately derived for the originating system — not merely that the signature is well-formed.

### 7.7 Transport Encryption

Node-to-node communication is encrypted using the **Noise Protocol Framework** (built into libp2p), authenticated with **node keys**:

```
Node A (Node Key)                   Node B (Node Key)
      │                                   │
      ├── Noise XX handshake ─────────────┤
      │   (mutual authentication)         │
      │                                   │
      ├── Encrypted channel established ──┤
      │   (ChaCha20-Poly1305)             │
      │                                   │
      │   All game traffic encrypted      │
      │   Both sides authenticated        │
      │   No TLS, no certificates         │
      └───────────────────────────────────┘
```

Game-level messages traveling over this encrypted channel are additionally signed with the sender's **species key**, providing two layers:
- **Transport auth (node key):** "This message came from that machine."
- **Game auth (species key):** "This action was taken by that civilization."

**Properties:**
- **Mutual authentication**: Both nodes prove network identity during handshake
- **Forward secrecy**: Ephemeral Diffie-Hellman per session
- **No CA dependency**: Trust established directly between peers
- **Lightweight**: Noise handshake is 1-2 round trips

### 7.8 Identity Lifecycles

**Node Key Lifecycle:**
```
1. First Daemon Launch
   ├── Generate master seed (CSPRNG, 256 bits)
   ├── Display 24-word node mnemonic — operator writes it down
   ├── Derive Ed25519 keypair → PeerId
   ├── Optional: PoW grind on PeerId for vanity/Sybil cost
   └── Store encrypted keyfile locally (passphrase-protected)

2. Normal Operation
   ├── Load keyfile, decrypt with passphrase
   ├── Authenticate to peers via Noise handshake
   └── Route and relay network traffic

3. Migration (move to new hardware)
   ├── Enter 24-word node mnemonic on new device
   ├── Re-derive keypair → same PeerId
   └── Network sees the same node, different IP

4. Recovery
   ├── Lost device? Enter node mnemonic → node identity restored
   ├── Lost mnemonic? Generate new node key → new PeerId
   └── NOTE: system and species keys derive from the ORIGINAL genesis
       node pubkey (§7.3.1), not the current node key. Generating a new
       node key does NOT regenerate them — but without a §7.9 rotation
       chain link, peers cannot verify the new key's continuity.
```

**Star System Key Lifecycle:**
```
1. At Genesis (per star system)
   ├── star_genome finalized + certificate signed (10/10 providers)
   ├── Derive: HKDF-SHA256(star_genome, genesis_node_pubkey,
   │                       "starbitrage/system/ed25519")
   └── Exists for EVERY system the node hosts, including fallow ones

2. Normal Operation
   ├── Signs deterministic system physics events (§7.6)
   └── Publicly re-derivable — any peer verifies without key exchange

3. Rotation Independence
   └── Pinned to the ORIGINAL genesis node pubkey; a node key rotation
       does NOT change the system key (§7.3.1 Property 2)

4. Recovery
   └── Never "lost" — deterministically re-derivable from the genesis
       certificate, which is public. No mnemonic required.
```

**Species Key Lifecycle:**
```
1. Genesis Completes + First Client Connection
   ├── Star genome generated and verified (10/10 signatures)
   ├── Gameplay client (e.g., a future 'sb' TUI client) connects locally, virtue questions answered → virtue_vector
   ├── Species seed derived: HKDF(star_genome, node_pubkey, info)
   ├── Species keypair generated from seed
   ├── Display 24-word species mnemonic — player writes it down
   └── Species key stored in encrypted keyfile (separate from node key)

2. Normal Gameplay
   ├── Load species keyfile
   ├── Sign all game actions (trades, combat, claims, votes)
   ├── Authenticate to homestar daemon via API (challenge-response)
   └── Verify species signatures on incoming game data

3. Homestar Only
   ├── Players connect ONLY to their own homestar node
   ├── Species key is validated by derivation from node key
   ├── Foreign species keys are rejected — no cross-node player auth
   └── Inter-system interactions happen node-to-node via P2P

4. Recovery
   ├── Lost device? Enter species mnemonic → species identity restored
   ├── Lost mnemonic? Re-derive from genesis certificate + virtue_vector
   ├── Lost BOTH? Species is gone. Star system becomes ruins.
   └── Self-sovereignty means self-responsibility
```

### 7.9 Node Key Rotation

A node key can be rotated (compromise, migration, upgrade) while preserving the node's identity and the validity of its genesis certificate. Since the original node pubkey is an input to the star system seed, the rotation must maintain a **cryptographically verifiable chain** from the current key back to the original genesis key.

**Rotation record:**
```json
{
    "type": "key_rotation",
    "old_pubkey": "ed25519:abc...",
    "new_pubkey": "ed25519:def...",
    "reason": "compromise|upgrade|migration",
    "timestamp": 1234567890,
    "signature_old": "...",
    "signature_new": "...",
    "witnesses": [
        { "pubkey": "ed25519:...", "signature": "..." }
    ]
}
```

**Properties:**
- **Dual-signed:** Both the old key and the new key sign the rotation record. This proves the rotator possesses both keys (or, in the case of compromise, had the old key at rotation time).
- **Witnessed:** Established peers co-sign the rotation as witnesses, adding social proof.
- **Chained:** Multiple rotations form a linked list: `genesis_key → key_2 → key_3 → current_key`. Each link is a signed rotation record.
- **Verifiable:** Any node can walk the chain from the current key back to the original pubkey in the genesis certificate to verify continuity.

**Rotation chain stored in `~/.starbitrage/key_rotations.json`** and published to the P2P network so peers can verify the current key's lineage.

**Derived-key impact (amended 2026-08-29, issue #81):** rotating the node key does NOT change the star system key or the species key. Both derive from the **original** genesis node pubkey recorded in the genesis certificate, never the current/live node key (see §7.3.1, Property 2):

```
genesis_node_pubkey  →  system key  →  species key      (all PINNED to genesis)
current node key     →  rotation chain proves operator continuity
```

If derivation used the live key, a rotation would cascade — new node key → new system key → new species key — orphaning every prior signature and breaking this guarantee. The rotation chain proves the current operator is the legitimate successor of the original; it does not alter who the system or species **is**.

**Multi-system nodes:** every system the node hosts keeps its own key pinned to that system's genesis certificate. A rotation does not disturb any of them, including systems acquired after the rotation (each carries its own originating `genesis_node_pubkey`).

**Compromise scenario:** If the old key is compromised and the attacker also knows the old key, the legitimate owner must race to rotate before the attacker does. Witness signatures from established peers help resolve disputes — peers who can physically verify the operator's identity provide social recovery.

### 7.10 Key Storage

> **Amended 2026-08-29** (issue #81): covers the star system key. Note the storage asymmetry — only *seed-bearing* keys need keyfiles.

The **node key** and **species key** use the same encrypted keyfile format (similar to Ethereum keystore v3), stored separately:

```
~/.starbitrage/
├── node_keyfile.json       # Node key (infrastructure)
└── species_keyfile.json    # Species key (gameplay)
```

**The star system key is NOT stored by default.** It is deterministically re-derivable from `(star_genome, genesis_node_pubkey)` — both of which the node already holds in its genesis certificate, and both of which are *public*. Persisting it would add a secret-at-rest with no security benefit.

⚠️ **Open question (issue #81):** a node hosting N systems must re-derive N keys per signing operation. If profiling shows this is hot, the mitigation is an **in-memory derived-key cache** (never an on-disk keyfile), populated lazily and cleared on shutdown. Decision deferred to implementation; benchmark first, cache only if warranted.

```json
{
  "version": 1,
  "id": "uuid",
  "key_type": "node" | "species",
  "public_key": "ed25519:...",
  "identity": "12D3KooW..." | "species:...",
  "genesis_hash": null | "sha256:...",
  "crypto": {
    "cipher": "xchacha20-poly1305",
    "ciphertext": "...",
    "kdf": "argon2id",
    "kdfparams": {
      "memory": 65536,
      "iterations": 3,
      "parallelism": 4,
      "salt": "..."
    },
    "mac": "..."
  }
}
```

**Argon2id** for key derivation from passphrase — memory-hard, GPU-resistant. XChaCha20-Poly1305 for encryption. The mnemonics are the ultimate backups; the keyfiles are the daily-use credentials.

**The two keyfiles can have different passphrases.** An operator running a node for someone else would have access to the node keyfile but not the species keyfile.

#### ⚠️ Implementation status (updated 2026-10-18, issue #84)

**The node key now meets this section; the species key does not yet.** `src/daemon/keystore.rs` implements the encrypted keyfile format for the **node key**: Argon2id (memory 65536 KiB / 64 MiB, 3 iterations, parallelism 4) + XChaCha20-Poly1305, with KDF parameters below the compiled-in floor rejected fail-closed. `src/daemon/identity.rs` now loads/saves the node keyfile through `keystore.rs` (`NodeIdentity::load_or_generate_encrypted`) instead of writing the old plaintext `KeyfileJson`.

A few concrete fields differ from the JSON example above: the real `EncryptedKeyfile` is `{ version: 2, key_type, public_key, crypto: { cipher, ciphertext, kdf, kdfparams } }` — there is no top-level `id` (uuid), `identity`, or `genesis_hash` field, and no separate `mac` field (the XChaCha20-Poly1305 authentication tag is embedded in `ciphertext`, prefixed with the 24-byte nonce). `kdfparams` does match this section exactly (`memory`, `iterations`, `parallelism`, `salt`).

**The species keyfile is not yet implemented** — species/genesis signing remains Phase 4 (in progress), so `species_keyfile.json` does not exist in `src/` yet. This note should be updated again once that lands.

---

## 8. Reputation

### 8.1 Decentralized Reputation

Reputation is built from verifiable, cryptographically signed actions:

- **Trade history**: Completed trades (signed receipts from both parties)
- **Combat record**: Verified outcomes (witnessed by arbitrator nodes)
- **Uptime**: Consistent availability (attested by peers who track presence)
- **Community standing**: Vouches from other players (signed attestations)

Reputation is **local and contextual** — different peers may view you differently based on their direct experience and gossip from mutual connections. There is no global reputation score — just a web of trust.

### 8.2 Sybil Resistance

Preventing one player from running thousands of fake nodes:

**Layered approach:**
1. **Proof of Work on identity generation** — Creating a valid PeerId requires computational work (e.g., finding a key whose hash has N leading zero bits). Moderate cost per identity, prohibitive at scale.
2. **Resource throttling** — New nodes start with minimal resources and build over time. A swarm of fresh Sybil nodes has negligible economic power.
3. **Social vouching** (optional) — Established nodes can vouch for newcomers, accelerating their resource ramp. Vouchers stake reputation.
4. **Behavioral analysis** — Nodes that appear to be coordinated Sybils (identical behavior patterns, resource funneling to a single node) can be flagged by peers.

---

## 9. Technical Stack (Preliminary)

| Component | Candidate Technologies |
|---|---|
| **Language** | Rust (performance, safety, crypto ecosystem) |
| **P2P Networking** | libp2p (Noise protocol for transport encryption) |
| **Identity** | Ed25519 node key (P2P/transport) + Ed25519 species key (gameplay/signing) |
| **Key Derivation** | Node: BIP-39 → HKDF (independent seed). Species: HKDF(star_genome, node_pubkey, virtue_vector) |
| **Key Storage** | Argon2id KDF + XChaCha20-Poly1305 encrypted keyfile |
| **Cryptography** | VRF (resources), SHA-256 (commitments), Noise XX (transport) |
| **Token Layer** | Custom lightweight ledger, or existing L2/sidechain |
| **Storage** | SQLite (local node state), IPFS/DAG (distributed state) |
| **UI** | Terminal (ANSI — homage to BBS roots), Web, Mobile |
| **Game Protocol** | Custom binary protocol over libp2p streams |

### 9.1 Client Targets

The game daemon exposes a JSON-RPC API. `sbadmin` ships with the daemon for node administration. All gameplay UIs — including the `sb` CLI — are external applications that connect through the API. See [INTERFACES.md](INTERFACES.md) for the full architecture.

**Ships with the daemon (Phase 1):**
1. **`sbadmin` CLI** — Node operator administration (OS-level, not through the API). This is the primary command-line tool for managing your `sbd` daemon.

**Third-party (separate projects, consume the same API as `sb`):**
3. **Web client** (WebSocket to daemon API)
4. **Desktop app** (Tauri or Electron via API)
5. **Mobile** (React Native or native via API)
6. **Bots/tools** (TCP to daemon API)

### 9.2 Minimum Viable Game

Phase 1 MVP (Implemented):
1. **P2P Daemon (`sbd`)**:
   - Asynchronous peer-to-peer daemon binary.
   - Ed25519+HKDF identity, TCP+Noise+Yamux transport, Identify+Kademlia protocols.
   - Graceful SIGINT/SIGTERM shutdown.
   - Unix socket JSON-RPC listener (scaffold).
2. **Admin CLI (`sbadmin`)**:
   - Initial scaffold with `network status`, `network peers`, `system version` subcommands.
3. **Config Management**:
   - TOML configuration file support (`~/.starbitrage/config.toml`).
   - Command-line interface (CLI) overrides and sensible defaults.
4. **Test Suite**:
   - 102 unit tests + 288 integration tests (note: full suite may cause Out-Of-Memory errors on low-memory hosts).

Phase 2 (Implemented — v0.5.0; **bootstrap-mode behavior below superseded in v0.7.0, issue #89 — see `ARCH_DAEMON.md` §2.6**):
1. **Bootstrap Mode (Galactic Center)** *(as of v0.5.0 — see note)*:
   - `--bootstrap` CLI flag and `[node] bootstrap = true` config.
   - Kademlia Server mode for bootstrap nodes; elevated peer limit (500).
   - Bootstrap marker in Identify `agent_version`.
   - Default Galactic Center address (`starbitrage.roguesignal.io`) auto-injected.
2. **Custom DHT Protocol**:
   - `/starbitrage/kad` replaces the default IPFS Kademlia protocol ID, isolating the Starbitrage DHT.
   - Periodic DHT random-walk refresh (`dht_refresh_interval_secs`).
3. **Peer Management (`PeerManager`)**:
   - Full connection state lifecycle tracking (`Connected` / `Disconnecting` / `Disconnected`).
   - Max-peer enforcement with bootstrap peer bypass *(v0.5.0; as of v0.7.0 favored peers are admitted into non-rotating capacity instead — see §Phase 2 note above)*.
   - Peer address bookkeeping for reconnection.
   - Peer scoring placeholder (Phase 3 will add scoring logic).
   - Peer store persistence (`peers.json`): saved on shutdown, loaded on startup.
4. **Auto-Reconnect**:
   - Exponential backoff reconnection to bootstrap peers on disconnect *(renamed to favored peers in v0.7.0)*.
   - Configurable via `reconnect_initial_delay_secs`, `reconnect_max_delay_secs`, `reconnect_interval_secs`.
5. **JSON-RPC Fully Functional** *(historical v0.5.0 snapshot; `mode` and `is_bootstrap` were removed in v0.7.0, v0.8.0 added `protocol_version`, `reachability`, `relay_reservations_max`, `active_relay_addrs`, `pending_pre_handshake`, and per-peer `reachability`, and v0.9.1 added `last_connection_type` plus `null` disconnected `connection_type` — see `ARCH_DAEMON.md` §2.4)*:
   - `node.status` returns `{peer_id, mode, peer_count, version}`.
   - `node.peers` returns full peer list with connection state, bootstrap flag, and uptime.
6. **Expanded Test Suite**:
   - Phase 2 adds TC-BST, TC-DHT, TC-DSC, TC-PMG, TC-CFG-P2, and TC-INT test categories covering all Phase 2 functionality.

---

## 10. Resolved Questions

| Question | Resolution |
|---|---|
| Token economics | **Bitcoin (sats) via ZBD** as galactic currency. Local currencies created via economics tech tree (barter → element money → local currency → galactic bitcoin). |
| VPN/Tor | **Allowed.** No IP discrimination. Node must be responsive to participate. |
| Provider incentives | **Reputation only**, not resources. Available resources are genome-determined. |
| Key rotation | **Allowed with provable chain.** Each rotation is signed by both old and new keys, forming a verifiable chain back to the original genesis pubkey. |

## 11. Open Questions

1. ~~**Galactic chain architecture**~~ **RESOLVED:** Hierarchical chains (moon → planet → star → galactic) with hash anchors by tick. Galactic chain is a state proof chain (~5min blocks, CPU-bound PoW, only star system nodes can produce blocks). Sparse block design — blocks only on change, periodic full snapshots. Trades recorded locally at the specific hierarchy level involved, signed by participating species. Bitcoin/ZBD (Lightning) is a separate economy layer — handles money independently of game chains.
2. ~~**Real-time vs turn-based combat?**~~ **RESOLVED:** Neither. Combat uses **deterministic instant resolution**: `f(attacker_stats, defender_stats, environment, nonce) → outcome`. A third-party arbitrator node provides the random nonce. Resolution is instant, verifiable, and works even when the defender is offline (their ship fights based on on-chain loadout). See §6.3.
3. ~~**Game speed / travel time**~~ **RESOLVED:** Real-time at 1 tick = 1 second. Nodes maintain an internal game clock (not tied to system clock) synchronized via built-in NTP on startup and continuously. Travel time = engine_speed × distance, calculated independently per leg of a route. Routes may be interrupted during any leg by events in that location's environment. See TIMEKEEPING.md for full clock design.
10. ~~**Historical name licensing**~~ **RESOLVED (v0.9.0, issue #112):** Rebranded the project to **Starbitrage** under the PolyForm Noncommercial License 1.0.0 (`Copyright (c) 2026 Rogue Signal`), avoiding any historical game trademark.
4. ~~**Mobile as planet**~~ **RESOLVED:** Mobile devices are API clients (lightweight game interfaces or reporting/visibility apps), not in-game entities. The daemon runs on servers/desktops; mobile connects via the same API as any other client.
5. ~~**AI players**~~ **RESOLVED:** No. Fallow nodes don't have species and don't need AI/NPC agents. They run deterministic star system simulations from their seed — all resources, events, and physics are `f(seed, tick) → state`. The star system blockchain records only player action deviations from the predicted path, keeping it compact and independently verifiable.
7. ~~**Governance**~~ **RESOLVED:** Source-available community governance under Rogue Signal (`PolyForm-Noncommercial-1.0.0` outbound, `MIT OR Apache-2.0` inbound per `CONTRIBUTING.md`). Protocol upgrades go through the public repository process (PRs, review, release). A **rolling 3-version compatibility window** enforces upgrades: nodes running protocol versions older than N-2 are rejected from the official network. They can fork into their own noncommercial static network but won't participate in mainnet. The daemon supports **auto-updates** (downloads and applies new versions automatically). Client apps prompt users to update on launch.
8. ~~**Privacy**~~ **RESOLVED:** Trade history is **locally transparent, galactically private**. Trading ports maintain public order books and trade logs on-chain at the location — this is how markets function (price discovery requires transparency). The galactic chain sees only state hashes, never trade details. Encrypted private trades via zero-knowledge proofs are architecturally compatible but deferred to post-MVP. See §6.1.1.
9. ~~**Cross-chain interop**~~ **REMOVED:** Not in scope. No cross-chain bridging planned.

---

## 11. Competitive Landscape

| Game | Similarity | Key Difference |
|---|---|---|
| **EVE Online** | Deep economy, player-driven | Centralized servers, subscription |
| **Star Citizen** | Space trading/combat | Centralized, AAA production |
| **Dark Forest** | Crypto + space exploration | On-chain, ZK-based fog of war |
| **Influence** | Crypto space game | Asteroid-focused, Starknet-based |
| **Trade Wars 2002** | Direct ancestor | BBS-era, centralized per-server |
| **Pardus** | Browser space trader | Centralized server |

**Our differentiator:** True decentralization where network topology IS the game world. No servers. No company running the universe. The galaxy is the players.

---

## 12. Inspirations & References

- **Trade Wars 2002** (1991) — Gary Martin / John Pritchett
- **Star Trader** (1974) — Dave Kaufman
- **Dark Forest** (2020) — Blockchain space strategy with ZK proofs
- **Urbit** — P2P computing with identity-first design
- **Scuttlebutt** — Social gossip protocol
- **Bitcoin** — Decentralized consensus without central authority
- **EVE Online** — Emergent player-driven economy at scale

---

*This document is a living specification. It will evolve as design decisions are made and prototyping begins.*
