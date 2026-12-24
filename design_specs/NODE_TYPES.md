# Node Types: Homestar vs Fallow Systems

*Design document for differentiating player homeworlds from raw star systems*

**Version:** 0.2 (Draft)
**Last Updated:** 2026-04-01

---

## 1. Overview

The galaxy has two types of nodes:

| Type | Purpose | Genesis Rule |
|---|---|---|
| **Homestar** | A player's home system — where their species evolved | Must have ≥1 habitable planet. Genesis re-rolls until viable. |
| **Fallow** | Raw star system joined to the network | Takes whatever the hash gives. No habitability requirement. |

Both are real nodes on the network. Both store data, route traffic, and contribute to the galaxy's topology. The difference is **intent** — homestar nodes host civilizations, fallow nodes are unclaimed space.

**All nodes are deterministic.** Every star system — homestar or fallow — is a deterministic state machine: `f(seed, tick) → state`. Natural processes (stellar output, geological events, element decay, resource regeneration) are fully predictable from the seed. The only deviations are player actions. Each node maintains a hierarchical blockchain (star → planet → moon chains) recording state changes, with blocks written only when changes occur and periodic full-state snapshots for compact storage. See SPEC §4.2 for the full blockchain architecture.

---

## 2. Homestar Genesis

### 2.1 Habitability Requirement

A homestar's genesis MUST produce a system with at least one planet meeting the **habitability threshold**:

```python
HABITABILITY_THRESHOLD = 100  # Out of 255

def is_viable_homeworld(planet: PlanetGenome) -> bool:
    """Can a species plausibly evolve here?"""
    
    # Must meet minimum habitability score
    if planet.habitability_score < HABITABILITY_THRESHOLD:
        return False
    
    # Must have a solid or liquid surface (not gas/ice giant)
    if planet.body_type in (3, 4, 5):  # Mini-Neptune, Gas giant, Ice giant
        return False
    
    # Must have SOME atmosphere
    if planet.atmospheric_pressure < 0.001:
        return False
    
    # Must not be absurdly hot or cold
    # Wide range because alien species adapt, but there are limits
    if planet.surface_temp_avg < 100 or planet.surface_temp_avg > 600:
        return False
    
    return True

def system_has_homeworld(star: StarGenome) -> bool:
    """Does this system have at least one viable homeworld?"""
    return any(is_viable_homeworld(p) for p in star.planets)
```

**Note:** The threshold is deliberately broad. "Habitable" doesn't mean Earth-like — it means a species *could plausibly* evolve there. A 500K high-pressure sulfur world with liquid metal oceans? Sure, if your species is built for it. The species traits (see NAMING_AND_DEVELOPMENT.md §2) will be shaped by whatever world they get.

### 2.2 Re-Roll Mechanism

If the initial hash doesn't produce a viable system, the genesis process increments a nonce and tries again:

```python
def generate_homestar_system(
    entropy_pool: bytes,
    node_pubkey: bytes,
    base_nonce: bytes
) -> tuple[StarGenome, int]:
    """Generate a star system guaranteed to have a habitable planet.
    
    Returns (star_system, nonce_iterations).
    """
    MAX_ITERATIONS = 10000
    
    for i in range(MAX_ITERATIONS):
        # Append iteration counter to nonce
        nonce = base_nonce + i.to_bytes(4, 'big')
        
        star = generate_system(entropy_pool, node_pubkey, nonce)
        
        if system_has_homeworld(star):
            return star, i
    
    # This should be astronomically unlikely with reasonable thresholds
    raise GenesisError("Failed to generate viable system after {MAX_ITERATIONS} attempts")
```

**The iteration count is stored in the Genesis Certificate** so verifiers can reproduce the exact system:

```json
{
    "type": "genesis_certificate",
    "node_type": "homestar",
    "nonce_iterations": 7,        // It took 7 tries
    "base_nonce": "...",
    "star_genome": "...",
    ...
}
```

Any verifier can confirm: "With this entropy + pubkey + base_nonce + 7 iterations, I get the same star genome, and it has a habitable planet."

### 2.3 What Players Do With Their System

1. **Survey all planets** — the genesis reveals the full system
2. **Choose a homeworld** — pick which habitable planet to start on
3. **Name their star, homeworld, and species** (see NAMING_AND_DEVELOPMENT.md)
4. **Species traits are shaped by homeworld** — high gravity world = strong species, etc.
5. **Begin development** — homeworld starts at Tier 1, everything else is undeveloped

---

## 3. Fallow Node Genesis

### 3.1 No Re-Roll

Fallow nodes take whatever the hash gives. The system might be:

- **A rich mining system** — no habitable planets but loaded with rare elements
- **A barren void** — brown dwarf with one dwarf planet. Nearly worthless.
- **A hazard** — neutron star or black hole system. Dangerous but potentially valuable.
- **A hidden gem** — unexpectedly habitable planet that a player could later colonize
- **A fuel depot** — gas giant system perfect for hydrogen harvesting

Fallow nodes are the landscape. Some are treasure, some are trash, most are in between.

Fallow nodes follow the same deterministic simulation model as all nodes (see §1 Overview), but have **no species and no player presence** unless visited. Their chains tend to be very sparse — mostly periodic snapshots with few player-action deltas.

### 3.2 Who Runs Fallow Nodes?

Several scenarios:

| Operator | Motivation |
|---|---|
| **Game infrastructure** | Genesis nodes, relay nodes, backbone |
| **Players (alt accounts)** | Extra systems for resources/territory |
| **Guilds/alliances** | Shared resource nodes, frontier outposts |

**Sybil note:** Fallow genesis still requires the full verification protocol (10 established providers). Running fallow nodes costs the same social capital as homestar nodes. You can't spam the galaxy with junk nodes.

### 3.3 Fallow Genesis Certificate

```json
{
    "type": "genesis_certificate",
    "node_type": "fallow",
    "nonce_iterations": 0,        // Always 0 — no re-roll
    "base_nonce": "...",
    "star_genome": "...",
    ...
}
```

---

## 4. Colonization (Homestar → Fallow)

A homestar can **colonize** planets in nearby fallow systems:

1. Player must have a Tier 3+ world (capable of building colony ships)
2. Colony ship travels to the fallow system (travel time based on network hop distance)
3. Player establishes an outpost on a planet in the fallow system
4. That planet begins the development tier progression
5. The fallow system is now partially claimed — other players can still colonize other planets in it

**The fallow node operator doesn't own the planets.** They provide the infrastructure (network node), but planetary ownership goes to whoever colonizes. This creates interesting dynamics:

- Fallow node operators are like landlords — they control the node but not the planets
- Players compete to colonize the best planets in valuable fallow systems
- Fallow node operators benefit from traffic/trade passing through their system

---

## 5. Unclaimed Habitable Planets

Sometimes a fallow node's hash produces a habitable planet by chance. These are **unclaimed habitable worlds** — valuable real estate waiting for colonization.

Discovery and claiming:
1. Any player can **scan** fallow systems they can reach
2. Scans reveal planet genomes (publicly verifiable — anyone can derive them)
3. First player to land a colony ship claims the planet
4. Rush mechanics: multiple players might race to colonize a rare find

This creates exploration gameplay — scouting fallow systems for hidden gems.

---

## 6. System Classification Tags

Every system gets auto-tagged based on its genome for network-level metadata:

```python
def classify_system(star: StarGenome, node_type: str) -> list[str]:
    """Generate classification tags for a system."""
    tags = [node_type]  # "homestar" or "fallow"
    
    # Star type
    tags.append(f"star:{star.spectral_class}")
    
    # Habitability
    habitable_count = sum(1 for p in star.planets if is_viable_homeworld(p))
    if habitable_count == 0:
        tags.append("barren")
    elif habitable_count == 1:
        tags.append("habitable:1")
    else:
        tags.append(f"habitable:{habitable_count}")
        tags.append("multi_habitable")  # Rare and valuable
    
    # Resource richness
    exotic_count = 0
    for p in star.planets:
        for e in p.elements:
            if e.present and e.element_id > 118:
                exotic_count += 1
    if exotic_count >= 5:
        tags.append("exotic_rich")
    elif exotic_count == 0:
        tags.append("mundane")
    
    # Hazards
    if star.spectral_class_code in (0x11, 0x12):  # Neutron star, Black hole
        tags.append("hazardous")
    
    # Strategic
    if star.is_binary:
        tags.append("binary")
    
    if any(p.body_type == 4 and p.mass_earth > 500 for p in star.planets):
        tags.append("fuel_depot")  # Massive gas giant = hydrogen source
    
    return tags
```

**Example tags:**
- `["homestar", "star:G", "habitable:2", "multi_habitable"]` — G-type star with two habitable worlds
- `["fallow", "star:NS", "barren", "hazardous", "exotic_rich"]` — Neutron star, no habitable planets, but loaded with exotic elements
- `["fallow", "star:M", "habitable:1", "mundane"]` — Red dwarf with one habitable planet but no exotic elements — colonizable but not exciting

---

## 7. Open Questions

1. **Fallow node incentives:** What does a fallow node operator get for running a node? They maintain the star system blockchain — potential incentives include transaction fees from player actions recorded on the chain, routing fees for P2P traffic, strategic value of controlling the system, and building trust score through honest operation (verified by third-party attestations). Higher trust score attracts more player activity.

2. **Claiming empty homestar slots:** If a fallow node has a habitable planet, can a new player choose to bootstrap THERE instead of generating a fresh system? (Adopting an existing planet vs. rolling a new one)

3. **Fallow-to-homestar conversion:** Can a fallow node be "upgraded" to a homestar if someone colonizes it and makes it their primary?

4. **System density:** What's the target ratio of homestar:fallow nodes in a healthy galaxy? Too many fallow nodes = empty space. Too few = no exploration.

5. **Fallow decommission:** What happens to colonies on a fallow node if the operator takes the node offline?
