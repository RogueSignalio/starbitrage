# Technology Trees

*Research & acquisition paths for all technology domains*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-03-30

---

## 1. Overview

Technology is the primary progression axis. A species starts with basic FTL capability and advances through research or acquisition. No species can master everything — the tech trees are broad enough that specialization creates trade dependencies.

### 1.1 Ability vs. Plans

Technology progression requires **two resources**:

| | Ability | Plans |
|---|---|---|
| **What it is** | A tech tree node that has been researched/unlocked | A specific blueprint for a specific item |
| **How acquired** | Cumulative research investment (time + resources) | Research, purchase, theft, reverse engineering |
| **What it grants** | Permission to USE plans at that tier/domain | Knowledge of HOW to build a specific item |

**You need BOTH to build something.** Plans without ability = unusable blueprints. Ability without plans = theoretical knowledge with nothing specific to build.

See DATA_ECONOMY.md for the full plan acquisition and trading model.

### 1.2 Acquisition Methods

| Method | Grants | Notes |
|---|---|---|
| **Research** | Ability + Plans | Self-sufficient but slow. Plans can only be researched AFTER ability is unlocked for that node. |
| **Trade** | Plans only | Buy from the intragalactic data market (see DATA_ECONOMY.md §4) |
| **Salvage** | Plans only (partial) | Recover from destroyed ships. May need reverse engineering. |
| **Espionage** | Plans only | Steal from another player. Risk of detection and diplomatic fallout. |
| **Reverse Engineering** | Plans only | Capture a ship/device and study it. Provides research boost toward ability (see §1.4). |
| **Archaeology** | Plans only | Discover in fallow system anomaly sites. Can yield extinct-civilization tech. |
| **Collaboration** | Ability + Plans (shared) | Joint research with allied species. Shared cost, shared result. Requires trust and treaty. |

### 1.3 Research Boost from Plans

Acquiring plans for a tech tree node **accelerates your research toward that node's ability unlock**. Plans are a research catalyst, not a shortcut — you cannot achieve ability solely through acquiring plans.

**Rules:**
- Boost applies **from the time of acquisition forward only** — no retroactive credit
- Boost applies **strictly to the related tech tree node only** — Tier 3 Railgun plans only help with Tier 3 Kinetic Weapons ability
- Multiple plan sources stack with **diminishing returns** (each additional source adds half the marginal value)

| Acquisition Method | Typical Boost Range | Rationale |
|---|---|---|
| Purchased plans (complete) | 40–60% | Full documentation from seller |
| Stolen plans (espionage) | 30–50% | May be incomplete, no context |
| Reverse-engineered plans | 15–30% | Working backward from artifact |
| Archaeological plans | 10–40% (varies) | Ancient tech, variable understanding |

The boost reduces **remaining** research time, not total. Plans acquired late in the research process have proportionally less absolute impact.

See DATA_ECONOMY.md §3 for full details and stacking formulas.

### 1.4 Tech Plan Structure

Every technology is a **plan** — a data object that describes how to build something:

```
TechPlan {
    id: hash of plan contents
    domain: PropulsionDomain | WeaponsDomain | ...
    tier: 1-6
    name: "Alcubierre Drive"
    prerequisites: [plan_id, plan_id, ...]
    research_cost: {
        time_ticks: 86400,         // 1 day at 1 tick/sec
        elements: {
            "Dilithium": 500,
            "Titanium": 2000,
            "Quantium": 50,
        },
        energy: 50000,
    }
    build_cost: {                   // Per unit built from plan
        elements: { ... },
        energy: ...,
        time_ticks: ...,
    }
    effects: { ... }                // What it does
    research_boost: 0.0-1.0,       // How much this plan accelerates ability research
    species_modifier: optional      // Some species research faster in certain domains
}
```

Plans are **data** — infinitely copyable once acquired, transmittable via comms network, and tradeable on the intragalactic data market (see DATA_ECONOMY.md). A plan's ID is its content hash, so there's exactly one "Alcubierre Drive" definition in the universe. Once a plan enters your library, it is permanent — selling or sharing gives the buyer a copy while you retain the original.

---

## 2. Technology Domains

### 2.1 Propulsion

Movement through space. The fundamental constraint on gameplay pace.

```
PROPULSION TREE

Tier 1: Sublight
├── Chemical Rockets ────────── Starting tech (pre-FTL legacy)
├── Ion Drive ───────────────── Efficient in-system travel
├── Solar Sail ──────────────── Free propulsion from stellar radiation, slow but zero fuel
└── Fusion Torch ────────────── Fast in-system, high fuel cost

Tier 2: Basic FTL
├── Warp Bubble (Alcubierre) ── Standard FTL, moderate speed
│   └── requires: Fusion Torch + Dilithium
├── Jump Drive ─────────────── Instant point-to-point, cooldown
│   └── requires: Ion Drive + Quantium
├── Lightsail ─────────────── FTL-adjacent: laser-pushed sail, extreme interstellar speeds
│   └── requires: Solar Sail + ground/orbital laser array
└── Hyperspace Tunnel ─────── Fast but fixed entry/exit points
    └── requires: Fusion Torch + Hyperium

Tier 3: Advanced FTL
├── Warp Drive Mk II ────────── 2x warp speed
│   └── requires: Warp Bubble + Warpium
├── Jump Drive Mk II ────────── Reduced cooldown, longer range
│   └── requires: Jump Drive + Tachyonite
└── Hyperlane Network ────────── Build permanent fast-travel lanes
    └── requires: Hyperspace Tunnel + massive resources

Tier 4: Exotic Propulsion
├── Slipstream Drive ─────────── 5x warp, requires rare fuel
│   └── requires: Warp Mk II + Tachyonite + Darkmatter
├── Fold Drive ───────────────── Near-instant, enormous energy cost
│   └── requires: Jump Mk II + Gravitonium
└── Wormhole Generator ────────── Create temporary wormholes
    └── requires: Hyperlane Network + Voidstone + Gravitonium

Tier 5: Theoretical
├── Phase Drive ──────────────── Move through solid matter
│   └── requires: Fold Drive + Chronoton
└── Dimensional Shift ─────────── Shortcut through parallel space
    └── requires: Wormhole Generator + Voidstone + Chronoton

Tier 6: Precursor
└── Progenitor Gate ────────────── Reactivate ancient gate network
    └── requires: Dimensional Shift + Progenium + Nexium
    └── Archaeology required — cannot be purely researched
```

**Design note:** Three FTL branches (warp/jump/hyper) create natural specialization. A warp-focused species has constant reliable speed; a jump-focused species has burst mobility; a hyper-focused species builds infrastructure. Each has strategic tradeoffs.

---

### 2.2 Weapons — Kinetic

Physical projectiles. Effective against unshielded targets, less effective against energy shields.

```
KINETIC WEAPONS TREE

Tier 1: Primitive
├── Railgun ─────────────────── Magnetic acceleration, solid slugs
├── Missile Launcher ────────── Guided explosive, limited ammo
└── Point Defense Array ─────── Anti-missile/fighter screen

Tier 2: Advanced Kinetic
├── Gauss Cannon ────────────── Higher velocity railgun
│   └── requires: Railgun + Tungsten refining
├── Torpedo System ──────────── Heavy guided munitions
│   └── requires: Missile Launcher + Druidium
└── Flak Battery ────────────── Area denial, anti-swarm
    └── requires: Point Defense + advanced sensors

Tier 3: Exotic Kinetic
├── Mass Driver ─────────────── Relativistic projectiles
│   └── requires: Gauss Cannon + Gravitonium
├── Antimatter Warhead ──────── Annihilation torpedo
│   └── requires: Torpedo System + Antimatter
└── Kinetic Barrier Mines ───── Deploy fields of smart mines
    └── requires: Flak Battery + Sensorium

Tier 4: Devastating
├── Nova Bomb ───────────────── Planet-threatening weapon
│   └── requires: Antimatter Warhead + Strangelet
│   └── Diplomatic consequences: massive alignment hit
└── Relativistic Kill Vehicle ── Unstoppable at range, slow to deploy
    └── requires: Mass Driver + Tachyonite
```

---

### 2.3 Weapons — Energy

Directed energy. Effective against shields and armor, limited by power supply.

```
ENERGY WEAPONS TREE

Tier 1: Basic
├── Pulse Laser ─────────────── Short range, reliable
├── Particle Beam ───────────── Medium range, penetrating
└── Plasma Cannon ───────────── High damage, slow rate

Tier 2: Advanced
├── Phased Laser Array ──────── Multi-target, continuous
│   └── requires: Pulse Laser + Orichalcum
├── Heavy Particle Beam ─────── Long range, armor piercing
│   └── requires: Particle Beam + Plasmium
└── Plasma Torpedo ──────────── Guided plasma bolt
    └── requires: Plasma Cannon + Plasmium + Shieldite

Tier 3: Exotic
├── Disruptor ───────────────── Destabilizes molecular bonds
│   └── requires: Phased Laser + Entropium
├── Ion Cannon ──────────────── Disables systems without destroying
│   └── requires: Heavy Particle Beam + Sensorium
└── Fusion Beam ─────────────── Sustained thermonuclear lance
    └── requires: Plasma Torpedo + Tritanium

Tier 4: Devastating
├── Quantum Cascade ─────────── Ignores conventional shields
│   └── requires: Disruptor + Quantium + Chronoton
└── Stellar Lens ────────────── Focuses star energy as weapon (stationary)
    └── requires: Fusion Beam + orbital infrastructure
```

---

### 2.4 Shields & Defense

Protection systems. Different shields counter different weapon types.

```
SHIELDS & DEFENSE TREE

Tier 1: Basic
├── Hull Plating ────────────── Passive armor (Tritanium/Duranium)
├── Deflector Screen ────────── Basic energy shield
└── ECM Suite ───────────────── Electronic countermeasures, missile evasion

Tier 2: Advanced
├── Ablative Armor ──────────── Regenerating hull (good vs kinetic)
│   └── requires: Hull Plating + Copium
├── Phase Shield ────────────── Strong vs energy weapons
│   └── requires: Deflector Screen + Shieldite
└── Cloak ───────────────────── Stealth system (visible on close scan)
    └── requires: ECM Suite + Cloakium

Tier 3: Exotic
├── Adaptive Shield ─────────── Auto-tunes to incoming weapon type
│   └── requires: Phase Shield + Aionium
├── Kinetic Barrier ─────────── Stops physical projectiles cold
│   └── requires: Ablative Armor + Gravitonium
└── Advanced Cloak ──────────── Undetectable except by Tier 3+ sensors
    └── requires: Cloak + Cloakium + Sensorium

Tier 4: Ultimate
├── Fortress Shield ─────────── Planetoid-scale protection
│   └── requires: Adaptive Shield + Kinetic Barrier + massive power
└── Phase Shift ─────────────── Briefly become intangible (dodge)
    └── requires: Advanced Cloak + Chronoton + Voidstone
```

---

### 2.5 Mining & Extraction

Getting resources out of planets, asteroids, and space.

```
MINING & EXTRACTION TREE

Tier 1: Basic
├── Surface Mining ──────────── Open-pit, basic elements
├── Atmospheric Collector ───── Harvest gases from atmosphere
└── Ocean Harvester ─────────── Dissolved minerals, water processing

Tier 2: Advanced
├── Deep Core Mining ────────── Access deeper, rarer deposits
│   └── requires: Surface Mining + advanced drilling
├── Asteroid Mining Drone ───── Automated asteroid extraction
│   └── requires: Surface Mining + robotics
└── Trawler ─────────────────── Gas giant atmospheric mining
    └── requires: Atmospheric Collector + pressure-tolerant hulls

Tier 3: Exotic
├── Magma Tap ───────────────── Harvest from volcanic/lava worlds
│   └── requires: Deep Core Mining + heat-resistant tech
├── Neutron Harvester ───────── Extract neutronium from NS proximity
│   └── requires: Trawler + radiation hardening + Zortrium
└── Zero-G Refinery ─────────── Process in orbit (better yield)
    └── requires: Asteroid Mining Drone + orbital infrastructure

Tier 4: Theoretical
├── Molecular Disassembler ──── Break down any matter for elements
│   └── requires: Magma Tap + Entropium
└── Vacuum Extractor ────────── Mine trace elements from interstellar medium
    └── requires: Neutron Harvester + Sensorium + Tachyonite
```

---

### 2.6 Energy Collection & Storage

Power generation. Everything runs on energy — FTL, weapons, shields, industry.

```
ENERGY TREE

Tier 1: Basic
├── Fission Reactor ─────────── Uranium/thorium, reliable
├── Solar Array ─────────────── Free energy, star-dependent
└── Fuel Cell ───────────────── Portable, hydrogen-based

Tier 2: Advanced
├── Fusion Reactor ──────────── Hydrogen fusion, high output
│   └── requires: Fission Reactor + Deuterium mastery
├── Solar Concentrator ──────── Focused collection via orbital mirrors
│   └── requires: Solar Array + orbital infrastructure
├── Orbital Solar Farm ──────── Massive panel arrays in orbit
│   └── requires: Solar Concentrator + large-scale manufacturing
└── Geothermal Tap ──────────── Planet core heat extraction
    └── requires: Fuel Cell + Deep Core Mining

Tier 3: Exotic
├── Antimatter Reactor ──────── Extreme output, dangerous
│   └── requires: Fusion Reactor + Antimatter containment
├── Dyson Collector ─────────── Partial star energy capture (Dyson swarm)
│   └── requires: Orbital Solar Farm + Solar Concentrator + massive resources
└── Zero-Point Tap ──────────── Vacuum energy extraction
    └── requires: Fusion Reactor + Quantium + Voidstone

Tier 4: Theoretical
├── Singularity Engine ──────── Controlled micro black hole
│   └── requires: Antimatter Reactor + Gravitonium + Strangelet
└── Star Lifter ─────────────── Harvest stellar material directly
    └── requires: Dyson Collector + extreme shielding
```

---

### 2.7 Refining & Manufacturing

Turning raw materials into useful components and products.

```
REFINING TREE

Tier 1: Basic
├── Smelter ─────────────────── Basic metal refining
├── Chemical Processor ──────── Organic/chemical separation
└── Electronics Fab ─────────── Basic circuit manufacturing

Tier 2: Advanced
├── Alloy Forge ─────────────── Create advanced alloys (Tritanium, Duranium)
│   └── requires: Smelter + high-temp tech
├── Exotic Refinery ─────────── Process exotic elements safely
│   └── requires: Chemical Processor + containment tech
└── Nanoassembler ───────────── Molecular-scale construction
    └── requires: Electronics Fab + Cybrium

Tier 3: Exotic
├── Transmuter ──────────────── Convert between elements (inefficient)
│   └── requires: Alloy Forge + Exotic Refinery + enormous energy
├── Bio-Forge ───────────────── Grow biological components
│   └── requires: Nanoassembler + Bioplasm
└── Quantum Printer ─────────── Print complex structures atom by atom
    └── requires: Nanoassembler + Quantium

Tier 4: Theoretical
├── Replicator ──────────────── Duplicate any simple object from elements
│   └── requires: Transmuter + Quantum Printer + Replicite
└── Living Factory ──────────── Self-growing, self-repairing production
    └── requires: Bio-Forge + Aionium + Bioplasm
```

---

### 2.8 Sensors & Communications

Information is power. Knowing what's out there before it knows about you.

```
SENSORS & COMMS TREE

Tier 1: Basic
├── Radar/Lidar ─────────────── Short-range detection
├── Radio Comms ─────────────── Light-speed communication
└── Spectral Analyzer ──────── Identify materials at distance

Tier 2: Advanced
├── Subspace Scanner ────────── Detect ships in FTL
│   └── requires: Radar + Sensorium
├── FTL Comm Relay ──────────── Faster-than-light messaging
│   └── requires: Radio Comms + Quantium
└── Deep Scanner ────────────── Scan planet composition from orbit
    └── requires: Spectral Analyzer + Sensorium

Tier 3: Exotic
├── Quantum Entangled Comm ──── Instant communication, any distance
│   └── requires: FTL Comm Relay + Quantium + entangled pair
├── Precognitive Array ──────── Detect incoming FTL before arrival
│   └── requires: Subspace Scanner + Tachyonite
└── Cloak Detector ──────────── Reveal cloaked ships
    └── requires: Deep Scanner + Sensorium + Cloakium

Tier 4: Theoretical
├── Galaxy Net ──────────────── Network of quantum relays
│   └── requires: Quantum Entangled Comm + Nexium + infrastructure
└── Temporal Scanner ────────── See recent past events in a sector
    └── requires: Precognitive Array + Chronoton
```

---

### 2.9 Colonization & Habitation

Settling new worlds and building infrastructure.

```
COLONIZATION TREE

Tier 1: Basic
├── Colony Ship ─────────────── Transport colonists to new worlds
├── Habitat Dome ────────────── Survive on non-ideal planets
└── Terraforming Seed ───────── Begin long-term atmosphere modification

Tier 2: Advanced
├── Arcology ────────────────── Self-contained megastructure
│   └── requires: Habitat Dome + advanced materials
├── Ocean Colony ────────────── Underwater habitation
│   └── requires: Habitat Dome + pressure tech
└── Terraform Engine ────────── Active atmospheric processing
    └── requires: Terraforming Seed + Chemical Processor + time

Tier 3: Exotic
├── Orbital Habitat ─────────── Space station colony
│   └── requires: Arcology + orbital infrastructure
├── Underground City ────────── Subterranean megacity
│   └── requires: Arcology + Deep Core Mining
└── Bio-Dome ────────────────── Living ecosystem habitat
    └── requires: Terraform Engine + Bioplasm

Tier 4: Megastructure
├── Ring Station ────────────── Rotating orbital ring
│   └── requires: Orbital Habitat + massive resources
└── Worldship ───────────────── Mobile colony/planet
    └── requires: Ring Station + FTL + self-sustaining ecosystem
```

---

## 3. Species Modifiers

A species' physiology and culture affect research speed in specific domains:

| Environmental Trait | Research Bonus |
|---|---|
| High gravity physiology | +15% Kinetic Weapons, +10% Mining |
| Aquatic habitat | +15% Colonization (ocean), +10% Chemical Processing |
| Exotic biochemistry | +20% Exotic Refinery, +10% Bio-tech |
| Heat-hardened | +15% Energy Collection, +10% Smelting |
| Insulated/cold-adapted | +10% Shields, +10% Cryogenic tech |

| Cultural Virtue | Research Bonus |
|---|---|
| Curiosity (primary) | +15% all research speed |
| Industry (primary) | +15% Manufacturing, +10% Mining |
| Valor (primary) | +15% Weapons research |
| Fortitude (primary) | +15% Shields & Defense |
| Cunning (primary) | +15% Sensors & Espionage tech |
| Ambition (primary) | +15% Colonization & Propulsion |

These stack: an exotic-biochemistry species with Curiosity primary gets +20% Exotic Refinery + 15% general research speed = fast path to exotic tech.

---

## 4. Research vs Acquisition Economics

**Why you can't research everything:**
- Research costs escalate exponentially per tier
- Higher tiers require exotic elements you may not have
- Time is the real bottleneck — researching Tier 4 in one domain means years without advancing others
- Some techs require elements only found in specific star types (neutronium from neutron stars, etc.)

**Why trade matters:**
- A species on a volcanic world has abundant fuel ore tech but needs ocean/organic tech from others
- Espionage is risky but can leapfrog entire tiers
- Salvage from combat gives partial plans — combine fragments from multiple battles to complete
- Archaeology in fallow system anomaly sites can yield tech from extinct civilizations (random, powerful, sometimes incompatible)

**The intended dynamic:** Every species is strong in 2-3 domains and dependent on others for the rest. This creates natural trade pressure — you NEED other players, even rivals.

---

## 5. Open Questions

1. **Research time scaling:** Linear, exponential, or logarithmic per tier? How long should Tier 4 take?

2. ~~**Plan trading format:**~~ **RESOLVED:** Plans are data — infinitely copyable once acquired. No physical component. Once in your library, selling gives the buyer a copy; you retain the original. Traded via the intragalactic data market (comms network) or face-to-face. See DATA_ECONOMY.md.

3. ~~**Tech espionage mechanics:**~~ **RESOLVED:** Stealing plans gives the thief a copy of the plan data. The victim retains their copy (it's data). The stolen plans provide a research boost (30–50%) toward the corresponding ability node. Stolen plans can be resold on the black data market. See DATA_ECONOMY.md §3.3.

4. **Obsolescence:** Can higher-tier tech make lower-tier obsolete? Or do lower tiers stay relevant?

5. **Unique tech:** Should some plans be truly unique (one copy in the universe from an archaeological find)? Or can any tech be independently researched given enough time?

6. **Species-locked tech:** Should some tech branches be exclusive to certain species traits (e.g., only exotic-biochemistry species can research Bio-Forge)?

7. ~~**Counter-tech:**~~ **RESOLVED:** Weapons exist on two axes (kinetic and energy) for MVP. Shields exist on a spectrum from kinetic-specialized to energy-specialized, with expensive generalist options (Adaptive Shield, Fortress Shield). This creates a rock-paper-scissors metagame driven by intelligence about opponents' loadouts. See COMBAT_SYSTEMS.md §3.

8. **Civilian tech:** Agriculture, medicine, entertainment — do these matter for colony happiness/productivity?

9. ~~**Tech decay:**~~ **PARTIALLY RESOLVED:** Plans are permanent once acquired — they do not degrade. Plans persist in your species library indefinitely. Ship-local data (plans stored on ship computers) can be captured in combat, subject to the Computer tech tree defenses (see COMBAT_SYSTEMS.md §5). Homeworld library loss on total destruction is still TBD.

10. ~~**Reverse engineering:**~~ **RESOLVED:** Capturing an enemy ship allows downloading data from its computer (subject to Computer tier defenses — see COMBAT_SYSTEMS.md §5). Reverse-engineered plans provide a 15–30% research boost toward the corresponding ability node. RE gives plans only, never ability — you still must research the tech tree to USE the plans. See DATA_ECONOMY.md §3.3.
