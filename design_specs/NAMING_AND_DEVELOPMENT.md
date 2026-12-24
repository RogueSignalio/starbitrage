# Naming, Species & Development

*Design document for system naming, species identity, and multi-body development in Starbitrage*

**Version:** 0.2
**Last Updated:** 2026-05-27

---

## 1. System Naming

### 1.1 Bootstrap Naming

When a player bootstraps their star system, they choose:

1. **Star name** — Player-chosen, unique across the galaxy
2. **Homeworld name** — Player-chosen name for their starting planet
3. **Species name** — What their civilization is called

All other bodies use automatic derivative naming following real-astronomy
conventions extended to planets:

- **Planets:** `[Star] [Roman numeral]` — one-based, ordered by orbital distance
- **Moons:** `[Planet designation]-[lowercase letter]` — alphabetical by orbital index
- **Homeworld:** Player-chosen name replaces the Roman numeral designation
- **Homeworld moons:** Use the homeworld name: `[Homeworld]-[lowercase letter]`
- **Belts/Rings:** Same scheme — belts occupy a planet slot (Roman numeral),
  ring segments use the moon letter scheme under their parent planet

```
Star:         Arcturus             (player-chosen)
Planet 1:     Arcturus I           (automatic, closest orbit)
Planet 2:     Nova Terra           (player-chosen homeworld)
Planet 3:     Arcturus III         (automatic)
Planet 4:     Arcturus IV          (gas giant)
Planet 5:     Arcturus V           (asteroid belt)
Planet 6:     Arcturus VI          (ice giant)
Moon 1.a:     Arcturus I-a         (first moon of planet 1)
Moon 1.b:     Arcturus I-b         (second moon of planet 1)
Moon 2.a:     Nova Terra-a         (homeworld moon, uses homeworld name)
Moon 2.b:     Nova Terra-b
Moon 4.a:     Arcturus IV-a        (gas giant ring segment)
Moon 4.b:     Arcturus IV-b        (gas giant ring segment)
Moon 4.c:     Arcturus IV-c        (gas giant moon, after rings)
Moon 6.a:     Arcturus VI-a
```

**Delimiter rationale:** The dash before the moon letter binds it visually to
the parent designation (`III-a` reads as a single unit). Spaces separate the
star name from the body designator. This is consistent with real astronomical
naming (e.g., `Kepler-442b`) extended to the full hierarchy.

### 1.2 Naming Rules

- **Star names:** Must be unique across the galaxy. First-come-first-served. Registered on the network.
- **Planet designations:** Automatic: `[Star] [Roman numeral]` (I, II, III, ...). One-based, ordered by orbital distance from star. Unique within system by construction.
- **Moon designations:** Automatic: `[Planet designation]-[letter]` (a, b, c, ...). Lowercase, ordered by orbital index. Dash delimiter, no space.
- **Homeworld name:** Player-chosen at genesis commit (`sb system keep`). Replaces the Roman numeral designation for that planet. Homeworld moons inherit the new name (`Nova Terra-a` not `Arcturus II-a`).
- **Renaming:** Non-homeworld planets and moons can be renamed once developed (see §3). Costs resources.
- **Species names:** Must be unique across the galaxy. Registered at bootstrap.
- **Candidate labels:** During genesis candidate selection, before naming, systems use temporary labels (`Candidate 1`, `Candidate 2`, etc.). These are display-only and are replaced by proper names at commit time.

### 1.3 Name Registration

Names are stored as signed claims on the network:

```
{
    "type": "name_claim",
    "body_type": "star" | "planet" | "moon" | "species",
    "body_id": "<derivation_path>",     // e.g., star_hash, star_hash||0x01
    "name": "Arcturus",
    "owner_pubkey": "...",
    "timestamp": 1234567890,
    "signature": "..."                  // Ed25519 signature
}
```

Name disputes are resolved by timestamp — earliest valid claim wins. Names can be transferred (sold/traded) via signed transfer messages.

---

## 2. Species Identity

### 2.1 Species Definition

At bootstrap, players define their species:

```
{
    "name": "Kython",
    "homeworld": "<planet_hash>",
    "traits": {
        // Derived from homeworld conditions — see §2.2
    },
    "lore": "Optional player-written backstory (max 1000 chars)"
}
```

### 2.2 Species Traits

Species traits are **influenced by homeworld conditions** but with player choice:

A homeworld's characteristics create a **trait budget** — players allocate points within constraints set by their planet:

| Homeworld Condition | Trait Influence |
|---|---|
| High gravity | +Strength, -Agility |
| Low gravity | +Agility, -Strength |
| High radiation | +Radiation resistance, -Longevity |
| Low light (red dwarf) | +Low-light vision |
| High pressure | +Pressure tolerance |
| Water world | +Aquatic affinity |
| Extreme temps | +Temperature tolerance range |
| Rich atmosphere | +Atmospheric processing |
| Thin/no atmosphere | +Vacuum tolerance |

**Trait categories:**
- **Physical:** Strength, agility, endurance, size
- **Environmental:** Temperature range, pressure range, radiation tolerance, atmospheric needs
- **Cognitive:** Research speed, creativity, social cohesion
- **Special:** Unique abilities from exotic element exposure (e.g., psionium-rich world → latent psionic ability)

### 2.3 Species Evolution (Long-term)

As players colonize worlds with different conditions, sub-species or adaptations can emerge over very long timescales. This is a late-game mechanic — not MVP.

---

## 3. System Development

### 3.1 Starting Conditions

At bootstrap:
- Player selects one planet as **homeworld** (any planet in their system)
- Homeworld starts with basic infrastructure (population, mining, refining)
- All other planets, moons, and bodies are **undeveloped** (visible, scannable, but no infrastructure)
- Star itself provides baseline solar energy to all inner planets

### 3.2 Homeworld Selection Strategy

Choosing a homeworld is the first strategic decision:

| Choice | Advantage | Disadvantage |
|---|---|---|
| Habitable zone planet | Best starting conditions, population growth | May lack rare elements |
| Inner rocky planet | Rich in metals and refractories | Harsh conditions, slow population growth |
| Resource-rich world | Immediate economic advantage | May be inhospitable, high upkeep |
| Outer ice world | Abundant volatiles, hidden position | Far from star, energy-poor |

Players can scan all their planets' genomes before choosing.

### 3.3 Development Tiers

Planets (and moons) progress through development tiers:

| Tier | Name | Requirements | Unlocks |
|---|---|---|---|
| 0 | **Undeveloped** | — | Scanning, orbital observation |
| 1 | **Outpost** | Colony ship + basic materials | Surface mining, small population, basic comms |
| 2 | **Colony** | Construction materials + population | Refining, manufacturing, defense, renaming |
| 3 | **Settlement** | Industry + infrastructure | Full production chains, shipyard, trade port |
| 4 | **Developed** | Advanced materials + time | All tech trees, orbital infrastructure |
| 5 | **Metropolis** | Massive investment | System capital, megastructures |

### 3.4 Expansion Costs

Moving to a new planet within your system requires:

**Colony Ship:** Constructed at a Tier 3+ world
- Hull materials (Tritanium, Duranium)
- Life support (atmosphere-dependent on target)
- Fuel (Hydrogen/Dilithium)
- Population (colonists from existing world)

**Establishment costs scale with environment hostility:**
```
base_cost × hostility_multiplier

hostility_multiplier = f(
    temperature_deviation_from_ideal,
    pressure_deviation,
    gravity_deviation,
    radiation_level,
    atmosphere_toxicity
)
```

A planet at 300K with 1 atm and 1g costs 1× base.
A planet at 800K with 50 atm and 2.5g costs 5-10× base.
A vacuum world with no atmosphere costs 3-4× base.

### 3.5 Star Exploitation

The star itself is a resource:

**Solar Energy:**
- All planets receive energy based on distance from star and star luminosity
- Inner planets get more energy, outer planets less
- Solar collectors/satellites can boost energy collection
- Energy output = `star_luminosity / (orbital_radius²)`

**Stellar Mining (Advanced):**
- Late-game tech: extract plasma and elements from the star itself
- Requires extreme heat-resistant equipment (Copium, Neutronium)
- Yields: Hydrogen, Helium, trace heavy elements, plasma
- Risk: stellar instability if overmined

**Dyson Infrastructure (Endgame):**
- Dyson swarm components (not a solid sphere)
- Each component collects energy and beams it to planets
- Only possible at Tier 5 across multiple planets
- Effectively unlimited energy generation
- Visible to other players (strategic intelligence)

### 3.6 Multi-Planet Management

Players manage their system as a whole:

**Inter-planetary logistics:**
- Resources must be physically shipped between planets
- Ship travel time depends on orbital positions (variable!)
- Automated trade routes can be established
- Inner planets to outer planets = fuel-intensive
- Hohmann transfer windows for efficiency

**Specialization:**
- Each planet's genome makes it naturally suited for different roles
- Hot inner world → smelting, refining
- Habitable world → population center, research
- Gas giant → fuel harvesting, atmospheric mining
- Asteroid belt → mining without gravity penalty
- Ice world → volatile storage, cooling operations

---

## 4. Naming Economics

### 4.1 Renaming Costs

Renaming is an in-game action with real costs:

| Body | Rename Cost | Minimum Tier |
|---|---|---|
| Star | Extremely expensive (system-wide rebranding) | All planets Tier 3+ |
| Planet | Moderate (new signage, map updates) | Tier 2 (Colony) |
| Moon | Low | Tier 1 (Outpost) |

### 4.2 Name Trading

Names are assets. Famous system names have value. A player could:
- Sell naming rights to a planet
- Trade a well-positioned system name
- Name a moon after another player (diplomacy/tribute)

Names are transferred via signed messages on the network.

---

## 5. Open Questions

1. **System limits:** Is there a max number of planets a single player can actively develop? Or is it purely resource-constrained?

2. **Abandoned planets:** What happens to developed planets if a player goes offline permanently? Ruins? Claimable by others?

3. **Species interaction:** Do different species have trade bonuses/penalties based on compatibility?

4. **Naming conflicts:** What if two players try to claim the same star name simultaneously? Network consensus needed.

5. **System transfer:** Can you sell/trade an entire star system? Or individual planets?

6. ~~**AI species**~~ **RESOLVED:** No. Fallow nodes have no species and no AI/NPC presence. They are deterministic star system simulators. Only homestar nodes have species (always player-controlled).
