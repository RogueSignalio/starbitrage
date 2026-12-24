# Genesis Rate Limiting & Provider Validation

*How players generate star systems with network-enforced rate limiting*

**Version:** 0.3
**Last Updated:** 2026-03-30

---

## 1. Overview

Players generate star systems by combining their own randomness with entropy from 10 established peer nodes. Each attempt produces exactly one system. If it's habitable, the player can keep it as an option. If not, they discard it and try again — but each new attempt requires fresh entropy from providers, who rate-limit by IP address.

Once the player picks their favorite habitable system, they submit **only that system** back to the providers who contributed entropy for that attempt. Each provider verifies their nonce was used correctly and signs the validated system. The genesis certificate — containing 10 provider signatures — is the player's proof of legitimate system generation.

---

## 2. The 5-Step Provider Flow

```
Step 1: Player → Provider
─────────────────────────
Player generates a random 32-byte system_nonce.
Player sends (requester_pubkey, system_nonce) to 10 established peers.

Step 2: Provider → Player
─────────────────────────
Each provider:
  - Checks IP rate limit → reject or delay if too frequent
  - Generates 32-byte entropy_nonce (CSPRNG)
  - Caches (requester_pubkey, system_nonce, entropy_nonce) locally (24h TTL)
  - Returns (provider_pubkey, entropy_nonce) to player

Step 3: Player generates system (local)
───────────────────────────────────────
Player assembles entropy pool:
  pool = concat(provider_0_pubkey || entropy_nonce_0,
                provider_1_pubkey || entropy_nonce_1,
                ...
                provider_9_pubkey || entropy_nonce_9)
  (sorted by provider_index, 640 bytes total)

Player derives system:
  star_genome = SHAKE256(pool || requester_pubkey || system_nonce, 128)

If habitable → it's an option. Player can stop here or try again.
If not habitable → discarded. Player generates new nonce, goes to step 1.

Step 4: Player → Provider (chosen system only)
──────────────────────────────────────────────
Player picks their favorite habitable system.
Player sends system data back to the 10 providers for THAT attempt only.
(Providers from other attempts never hear back — their cached data TTLs out.)

Step 5: Provider validates and signs
────────────────────────────────────
Each provider independently:
  a. Looks up cached (requester_pubkey, system_nonce) → retrieves their entropy_nonce
  b. Verifies their entropy_nonce appears in the submitted entropy pool
  c. Reconstructs: star_genome = SHAKE256(pool || requester_pubkey || system_nonce, 128)
  d. Confirms genome matches claimed genome
  e. Confirms system is habitable
  f. Signs (provider_pubkey, genome, requester_pubkey, system_nonce, entropy_nonce, timestamp)

10/10 signatures = valid genesis certificate.
```

---

## 3. Rate Limiting

### 3.1 IP-Based Enforcement

Providers rate-limit entropy requests by the requester's IP address. This is:

- **Unfakeable at the network layer** — IP spoofing doesn't work for TCP connections
- **Stateless for the provider** — standard rate limiting, no round tracking
- **Restart-proof** — restarting the client doesn't change the IP

Pubkeys and round numbers are player-controlled and can be faked. IP addresses cannot.

### 3.2 Delay Schedule

Doubling delay starting at 8 seconds:

| Attempt | Delay | Cumulative |
|---|---|---|
| 1 | instant | 0s |
| 2 | 8s | 8s |
| 3 | 16s | 24s |
| 4 | 32s | 56s |
| 5 | 64s | 2 min |
| 6 | 2 min | 4 min |
| 7 | 4 min | 8 min |
| 8 | 8 min | 16 min |
| 9 | 17 min | 34 min |
| 10 | 34 min | 1 hour |

```python
GENESIS_DELAY_BASE = 8  # seconds

def get_round_delay(attempt: int) -> int:
    """Attempt 1 = instant, Attempt N = 8 * 2^(N-2) seconds."""
    if attempt <= 1:
        return 0
    return GENESIS_DELAY_BASE * (2 ** (attempt - 2))
```

With ~40-46% of attempts producing habitable systems, players typically get:
- **1st option** in under 30 seconds
- **3 options** in under 2 minutes
- **5+ options** in under 10 minutes

Most players will be happy within the first few attempts.

---

## 4. Anti-Gaming

### 4.1 Can't Reuse Entropy With Different Nonces

Each provider's entropy_nonce was issued in response to a specific system_nonce. During validation (step 5), the provider checks that both nonces match their cached values. A player can't take one provider's entropy and combine it with a different system_nonce — the provider would reject it.

### 4.2 Can't Restart Around Rate Limits

Rate limiting is by IP. Restarting the client, generating new keypairs, or using different pubkeys doesn't reset the counter. The provider sees the same IP.

### 4.3 Can't Use Different Providers Per Attempt

Each attempt locks in 10 specific providers. The genesis certificate for the chosen system must contain signatures from those 10 — you can't mix providers across attempts.

### 4.4 New Identity = Fresh Start

Generating a new keypair means starting over as a completely new player. Previous attempts and options are abandoned. This is fine — the rate limit prevented them from accumulating unlimited options with their original identity.

### 4.5 VPN/Tor

**VPN and Tor are allowed.** No IP discrimination — privacy-conscious players are welcome. A player using different IPs via VPN could bypass rate limits at a single provider, but:
- The Sybil resistance gate (10 established node signatures) is the primary defense — even with unlimited entropy requests, you still need 10 reputable nodes to validate your genesis
- The node must be responsive to participate in the network
- IP-based rate limiting is a speed bump, not a wall — the social trust requirements carry the real weight

---

## 5. Provider Data Lifecycle

```
T = 0:        Player requests entropy. Provider caches
              (requester_pubkey, system_nonce, entropy_nonce).

T = 0 to 24h: Provider can validate genesis requests against cache.

T < 24h:      If player submits system for validation:
              Provider verifies → signs → can delete cache entry.

T = 24h:      Unclaimed cache entries expire and are deleted.
              (Player tried this attempt but picked a different one,
               or abandoned genesis entirely.)
```

Provider storage is bounded: each entry is ~96 bytes (32 + 32 + 32), TTL is 24h. Even under heavy load, this is negligible.

---

## 6. Genesis Certificate

The final output of the genesis process:

```
GenesisCertificate {
    requester_pubkey: bytes[32]       // Node's Ed25519 public key (not species key — species key is derived AFTER genesis)
    system_nonce: bytes[32]           // Player's nonce for this attempt
    star_genome: bytes[128]           // The generated star genome
    entropy_contributions: [          // 10 entries
        {
            provider_pubkey: bytes[32]
            entropy_nonce: bytes[32]
            provider_index: uint16
        }
    ]
    provider_signatures: [            // 10 entries
        {
            provider_pubkey: bytes[32]
            signature: bytes[64]      // Ed25519 over validation payload
            timestamp: uint64
        }
    ]
}
```

**Third-party verification:** Any node can verify a genesis certificate by:
1. Reconstructing the entropy pool from contributions
2. Deriving the star genome: `SHAKE256(pool || requester_pubkey || system_nonce, 128)`
3. Confirming the genome matches and the system is habitable
4. Verifying all 10 Ed25519 signatures

**Species key derivation:** After genesis is complete and virtue questions are answered, the player's **species key** is deterministically derived from the genesis certificate (see SPEC.md §7.4). The species key — not the node key — is what the player uses for all subsequent game actions. The `requester_pubkey` (node key) in the certificate serves as one of the inputs to species key derivation, cryptographically binding the species to both the star system and the node that bootstrapped it.

---

## 7. Resolved Questions

| Question | Resolution |
|---|---|
| VPN/Tor | **Allowed.** No IP discrimination. Responsiveness is what matters. |
| Provider incentive | **Reputation only.** Verifying genesis builds social trust in the network graph. No resource rewards — resources are genome-determined. |

## 8. Open Questions

1. **Partial provider failure:** What if some of the 10 providers go offline before the player submits their chosen system? Grace period? Allow 8/10 threshold?

2. **Parallel requests:** Should a player be able to request entropy from multiple sets of 10 providers simultaneously? Or must they complete one genesis session before starting another?

3. **Delay tuning:** 8s base with doubling feels right for prototyping. Playtest data will determine final values.

---

## 8. Post-Validation Cooldown

### 8.1 Two Separate Cooldowns

The genesis process has **two distinct rate-limiting mechanisms**:

1. **Generation cooldown** (§3) — Provider-enforced, IP-based rate limiting on
   entropy requests. Governs how fast a player can generate *candidate* systems.
   Doubling delay from 8s. Enforced by each entropy provider independently.

2. **Validation cooldown** (this section) — Network-enforced cooldown after a
   player submits a system for validation and receives a genesis certificate.
   Governs how soon a node can get *another* system validated by the network.

These are independent mechanisms with different enforcement points:
- Generation cooldown = provider → player (during Step 1-2)
- Validation cooldown = network → node (after Step 5)

### 8.2 Validation Cooldown Mechanics

Once a player submits a chosen system and receives 10/10 provider signatures
(a valid genesis certificate), a cooldown begins before the network will
participate in validating another system from the same node.

**Enforcement:** Providers track which `requester_pubkey` values have received
signed genesis certificates. When a node with a recent certificate requests
entropy for a new genesis attempt, providers refuse until the cooldown expires.

**Rationale:** Without this, a player could rapidly generate and validate
multiple star systems, accumulating nodes across the galaxy. The generation
cooldown slows candidate creation but doesn't prevent a determined player from
stockpiling validated systems over time. The validation cooldown ensures a
meaningful gap between *committed* systems.

### 8.3 Cooldown Duration

> **TODO:** Specific duration TBD. Candidates:
> - Fixed duration (e.g., 24 hours, 7 days)
> - Scaling with number of validated systems (longer gaps for each subsequent system)
> - Community-governed parameter
>
> The duration should be long enough to prevent rapid galaxy-filling but short
> enough that legitimate multi-system operators (fallow node providers) aren't
> blocked indefinitely.

### 8.4 Interaction With Generation Cooldown

The two cooldowns do not overlap — they apply to different phases:

```
Phase 1: Candidate Generation
  [entropy request] → generation cooldown → [entropy request] → ...
  (player explores candidates, no commitment yet)

Phase 2: Validation & Commitment
  [submit chosen system] → providers validate → genesis certificate issued
  → validation cooldown begins

Phase 3: Next Genesis (after validation cooldown expires)
  [new entropy request] → back to Phase 1
```

A player who generates 5 candidates and keeps one enters the validation
cooldown after that one is certified. They cannot begin generating candidates
for a *new* system until the validation cooldown expires, even though the
generation cooldown from Phase 1 has long since elapsed.

### 4.6 Custom Clients

**Custom clients are allowed and gain no advantage.** The genesis security
model is entirely server-side — the client is never trusted.

A player could replace the official `sb` gameplay CLI with a custom generator written
in any language. This changes nothing because:

1. **Entropy is server-gated.** Every candidate requires fresh entropy from 10
   providers. The player cannot generate candidates locally without provider
   cooperation, because the star genome depends on `entropy_nonce` values that
   only providers know.

2. **Each request is nonce-bound.** Entropy is issued for a specific
   `(requester_pubkey, system_nonce)` tuple. The player cannot reuse one set
   of entropy with different nonces — validation (Step 5) checks the cached
   tuple.

3. **Rate limits are IP-based.** The client's implementation doesn't change the
   IP address. Same IP = same rate limit regardless of software.

4. **Validation cooldown is pubkey-based.** Providers track which
   `requester_pubkey` values have received genesis certificates. A custom
   client uses the same keypair and hits the same post-validation cooldown.

The official `sb` client's local cooldown display is a UX convenience that mirrors
what providers will enforce anyway. Removing it from a custom client just means
the player gets rejected by providers instead of warned by their own software.
