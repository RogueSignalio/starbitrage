# Sybil Resistance & Genesis Trust

*Design document for preventing Sybil attacks during star system bootstrapping*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-03-30

---

## 1. The Problem

A malicious player spins up 10 nodes in their garage. They all provide entropy to each other, verify each other's genomes, and walk into the network as a fully-verified cluster of colluding systems. Their genesis certificates look legitimate — 10/10 verification signatures — but the signatures are worthless because the verifiers are all fake.

**Goal:** A binary gate. Either a node is trusted enough to join the galaxy, or it's not. No "sort of trusted" middle ground.

---

## 2. Core Rule: Only Established Nodes Can Birth New Ones

The fundamental defense is simple: **your entropy providers and genesis verifiers must be well-established members of the network.** You can't be verified by nodes that are themselves unproven.

### 2.1 Provider Eligibility Requirements

To be eligible as an entropy provider / genesis verifier, a node MUST meet ALL of:

| Requirement | Threshold | Rationale |
|---|---|---|
| **Own genesis is verified** | Certificate with 4+ eligible signatures | Can't verify others if you aren't verified yourself |
| **Minimum age** | System created ≥ 7 days ago | Prevents rapid Sybil spinning |
| **Minimum trade volume** | ≥ 10 completed trades with ≥ 5 unique nodes | Proves real economic participation |
| **Minimum unique connections** | Active connections to ≥ 10 distinct nodes | Proves network integration |
| **Not in requester's chain** | Cannot have been verified BY the requesting node | Prevents mutual bootstrapping (A verifies B, B verifies A) |
| **Clique ratio check** | ≤ 30% of your verifications can be to the same cluster | Prevents verification mills |

**A node that doesn't meet ALL of these cannot provide entropy or sign genesis certificates.** Period.

### 2.2 Why This Works

The attack scenario collapses:

```
Attacker creates Node A:
  → Needs 10 established providers
  → No established nodes will verify a Sybil farm
  → Attacker can't use their own other fake nodes (they're not established)
  → Must get real, established nodes to participate
  → Real nodes are contributing real entropy and signing honestly
  → Node A is legitimate

Attacker can't create a self-referencing cluster because:
  → The first node has no established friends to verify it
  → Without a verified first node, the second node can't use it as a provider
  → The chain never starts
```

**The only way in is through the existing community of honest players.**

---

## 3. The First Nodes Problem

If established nodes are required to create new nodes, how does the network start?

### 3.1 Genesis Nodes (Hardcoded Trust Anchors)

The first generation of star systems is created by the game's developers and early community founders. Their genomes are embedded in the game's source code:

```rust
const GENESIS_NODES: &[GenesisNode] = &[
    GenesisNode {
        name: "Sol",
        pubkey: "ed25519:...",
        genome: include_bytes!("genesis/sol.genome"),
        created_by: "starbitrage founders",
    },
    GenesisNode {
        name: "Alpha Centauri",
        pubkey: "ed25519:...",
        genome: include_bytes!("genesis/alpha_centauri.genome"),
        created_by: "starbitrage founders",
    },
    // ... up to 20 genesis nodes
];
```

**Properties of genesis nodes:**
- Their genomes are generated using a publicly auditable ceremony (like Zcash's trusted setup)
- They are automatically "Fully Verified" — no provider requirements
- They immediately qualify as entropy providers for new nodes
- They are operated by known, accountable entities (open source project maintainers)
- Their trust is rooted in **code review** — anyone can inspect the source and verify the genesis genomes

### 3.2 Early Network Phase (Nodes 1-50)

During the early network phase:

```
Genesis nodes (hardcoded) → can verify Generation 1 nodes
Generation 1 nodes (7+ days old, active) → can verify Generation 2 nodes
Generation 2 nodes (7+ days old, active) → can verify Generation 3 nodes
...
```

The network grows organically, one generation at a time. Each generation must wait, trade, and integrate before they can birth the next. This is intentionally slow — a healthy galaxy grows over weeks and months, not hours.

### 3.3 Proof of Work Backstop

As an additional barrier during the early network phase (< 50 verified nodes), new nodes must also complete a Proof of Work challenge:

```
Valid PeerId = Ed25519 public key where SHA256(pubkey) has N leading zero bits

Early network (< 50 nodes):  N = 24 (~16 million hashes, minutes on modern hardware)
Growing network (50-500):    N = 20 (~1 million hashes, seconds)
Mature network (500+):       N = 16 (~65k hashes, trivial)
```

PoW difficulty decreases as the social trust network matures. Eventually it's negligible — the social verification requirements carry all the weight.

---

## 4. Anti-Clique Detection

Even with provider eligibility requirements, we should detect suspicious verification patterns:

### 4.1 Clique Signatures

The network maintains a public graph of "who verified whom." Suspicious patterns:

```
RED FLAGS:
─────────
A verified B, B verified C, C verified A           (circular)
A verified B, C, D, E, F, G, H, I, J, K           (one node verifying many)
A, B, C, D, E only ever verified each other        (isolated cluster)
10 nodes all created within the same hour           (batch creation)
All providers share the same IP subnet              (same infrastructure)
```

### 4.2 Verification Graph Analysis

Periodically (or on-demand), nodes can analyze the verification graph:

```python
def detect_clique(node_pubkey: str, graph: VerificationGraph) -> bool:
    """Check if a node is part of a suspicious clique."""
    
    # Get all nodes in this node's verification chain (2 hops)
    providers = graph.get_providers(node_pubkey)
    providers_of_providers = set()
    for p in providers:
        providers_of_providers.update(graph.get_providers(p))
    
    # Check: do the providers mostly verify each other?
    internal_edges = 0
    external_edges = 0
    cluster = providers | {node_pubkey}
    
    for p in providers:
        all_verified = graph.get_verified_by(p)
        for v in all_verified:
            if v in cluster:
                internal_edges += 1
            else:
                external_edges += 1
    
    # If > 70% of verification activity is internal, flag as clique
    if external_edges == 0:
        return True  # Completely isolated — definite clique
    
    ratio = internal_edges / (internal_edges + external_edges)
    return ratio > 0.7
```

### 4.3 Consequences of Clique Detection

If a clique is detected:
- **Flagged nodes** are marked as suspicious on the detecting node's local trust store
- **Gossip protocol** spreads clique warnings to connected peers
- **Not automatic ban** — false positives are possible (e.g., a group of friends who all joined around the same time but are legitimate)
- **Social resolution** — flagged nodes can demonstrate legitimacy by increasing diverse trade activity
- **Persistent offenders** can be denylisted by individual nodes (see §4.4 Decentralized Governance)

### 4.4 Decentralized Governance — No Central Authority

There is no central ban list. Each node makes its own denylisting decisions based on evidence it gathers and receives. Governance is emergent from individual enforcement, not top-down consensus.

**Periodic Validation:**
During idle or low-activity periods, nodes perform cryptographic validation of peer data:

- **Blockchain validation:** Verify peer star, planet, and moon blockchains by replaying `f(seed, tick) → state` and checking that recorded deviations (player actions) are properly signed and consistent
- **Genesis certificate audits:** Re-verify provider eligibility, entropy quality, and age requirements
- **Trade history consistency:** Spot-check that trade records on both sides of a transaction match
- **Reputation score audits:** Verify that a node's claimed reputation aligns with attestations from other peers

**Attestation Signatures:**
When a node validates a peer's blockchain through block N, it adds its attestation signature to that block. This creates a growing web of trust:

```
Block 5000 [attestations]:
  - Node A validated through here (signed 2026-04-01)
  - Node B validated through here (signed 2026-04-03)
  - Node C validated through here (signed 2026-04-04)
```

- Attestation signatures on older blocks can be discarded once a newer attestation from the same validator exists (only the high-water mark matters)
- Blocks with many independent attestations are considered highly trustworthy
- A blockchain with zero third-party attestations is suspicious — it may have been fabricated in isolation

**Anomaly Reporting:**
When validation detects an anomaly, the detecting node broadcasts a signed report to the network:

```
{
  "type": "anomaly_report",
  "reporter": "<reporter_pubkey>",
  "subject": "<suspect_node_pubkey>",
  "severity": "warning" | "critical" | "informational",
  "category": "chain_inconsistency" | "genesis_fraud" | "trade_mismatch" | "timestamp_manipulation",
  "evidence_hash": "<hash of validation data>",
  "tick": 12345678,
  "signature": "..."
}
```

Severity ratings:
- **Informational:** Minor oddity, possibly benign (e.g., slightly unusual genesis timing)
- **Warning:** Suspicious behavior that warrants monitoring (e.g., clique pattern detected, single trade mismatch)
- **Critical:** Strong evidence of cheating or fraud (e.g., blockchain state doesn't match deterministic replay, forged signatures)

**Node-Level Enforcement:**
Each node maintains its own denylist based on anomaly reports and its own validation results:

- Nodes set their own thresholds for how many reports or what severity triggers a denylist
- A node might tolerate a few warnings but immediately denylist on a critical report from a trusted peer
- Denylisted nodes are refused trade, transit, and communication
- There is no global "vote to ban" — the network effect of many nodes independently denylisting a bad actor achieves the same result organically
- Legitimate nodes naturally converge on denylisting truly malicious actors, while false positives remain localized

**Why no central consensus?**
Central ban mechanisms create power structures that can be captured or abused. If every node makes its own enforcement decisions based on cryptographic evidence, there's no single point of failure, no politics, and no appeals process to game. The math speaks for itself.

---

## 5. The Binary Gate

Combining all of the above, the admission decision is binary:

```python
def can_join_network(genesis_cert: GenesisCertificate) -> bool:
    """Binary YES/NO — is this node allowed to participate?"""
    
    # 1. Must have exactly 10 entropy providers
    if len(genesis_cert.entropy_providers) != 10:
        return False
    
    # 2. Every provider must be eligible
    for provider in genesis_cert.entropy_providers:
        if not is_eligible_provider(provider.pubkey):
            return False
    
    # 3. Must have verification signatures from all 10
    if len(genesis_cert.verification_signatures) != 10:
        return False
    
    # 4. All signatures must be cryptographically valid
    for sig in genesis_cert.verification_signatures:
        if not ed25519_verify(sig):
            return False
    
    # 5. Genome must be mathematically valid
    if not verify_genome_computation(genesis_cert):
        return False
    
    # 6. PoW requirement met (if early network)
    if network_size() < 500:
        if not meets_pow_requirement(genesis_cert.node_pubkey):
            return False
    
    # 7. No circular verification
    if has_circular_verification(genesis_cert):
        return False
    
    # ALL checks pass → welcome to the galaxy
    return True


def is_eligible_provider(pubkey: str) -> bool:
    """Is this node qualified to verify new systems?"""
    
    node = network.get_node(pubkey)
    
    if node is None:
        return False
    
    # Must be verified themselves
    if not node.is_verified:
        return False
    
    # Must be at least 7 days old
    if node.age_days < 7:
        return False
    
    # Must have real economic activity
    if node.completed_trades < 10:
        return False
    if node.unique_trade_partners < 5:
        return False
    
    # Must have diverse connections
    if node.unique_connections < 10:
        return False
    
    # Must not be a verification mill
    if node.clique_ratio > 0.3:
        return False
    
    return True
```

**Result: YES or NO.** No probationary states, no partial trust. Either you have 10 valid signatures from 10 eligible providers and pass all checks, or you don't join.

---

## 6. Ongoing Eligibility

Getting in is not permanent. Nodes must maintain minimum activity to remain eligible as providers (and eventually, to remain in the network at all):

### 6.1 Provider Eligibility Decay

A node that stops participating loses provider eligibility:

| Inactivity Period | Consequence |
|---|---|
| 30 days no trades | Loses provider eligibility |
| 90 days offline | Flagged as dormant |
| 180 days offline | System enters "ruins" state (claimable by others?) |

### 6.2 Revocation

If a provider is later discovered to be fraudulent (e.g., key compromise, confirmed collusion):

- Their verification signatures can be **revoked**
- Any genesis certificates that relied on them drop below the 10-signature threshold
- Affected nodes must seek **replacement signatures** from other eligible providers within a grace period
- If they can't get replacement signatures, they're suspended

This is the nuclear option — rarely used, but it ensures the system can heal from compromised nodes.

---

## 7. Summary

| Layer | Defense | Attack It Prevents |
|---|---|---|
| **Provider eligibility** | Only established, active nodes can verify | Self-referencing Sybil clusters |
| **10/10 requirement** | All providers must sign, no partial | Compromising a few nodes isn't enough |
| **Age requirement** | 7-day minimum for providers | Rapid Sybil spinning |
| **Trade volume** | Real economic activity required | Idle placeholder nodes |
| **Anti-circular** | Can't verify nodes in your own chain | Mutual bootstrapping (A↔B) |
| **Clique detection** | Graph analysis of verification patterns | Coordinated collusion rings |
| **Genesis nodes** | Hardcoded trust anchors | First-nodes bootstrapping problem |
| **Proof of Work** | Computational cost for early network | Mass-creation before social trust exists |
| **Ongoing eligibility** | Activity requirements don't stop at genesis | "Park and forget" Sybil nodes |
| **Revocation** | Signatures can be invalidated after the fact | Delayed discovery of fraud |

**The fundamental principle:** Joining the galaxy requires the endorsement of 10 established, active, diverse members of the existing community. There is no shortcut.

---

## 8. Resolved Questions

| Question | Resolution |
|---|---|
| VPN/Tor | **Allowed.** No IP discrimination as long as the node is responsive. Privacy-conscious players are welcome. |
| Provider incentives | **Reputation only.** Verifying genesis builds social trust/standing in the network graph. No resource rewards — available resources are genome-determined. |
| Key rotation | **Allowed with provable chain.** Each rotation is dual-signed (old + new key) with witness co-signatures. Chain from current key back to genesis pubkey is verifiable. See SPEC.md §7.9. |

## 9. Open Questions

1. **Exact thresholds:** Are 7 days, 10 trades, 5 unique partners the right numbers? These need playtesting.

2. **Geographic diversity:** Should providers be required to be in different network regions (different IP subnets)? This helps but penalizes regions with fewer players.

3. **Governance:** How does the community vote to ban confirmed Sybil clusters? On-chain governance? Alliance-based?

4. **Network partitions:** What if the network splits? Two halves might have different views of who is eligible. Rejoin protocol needed.
