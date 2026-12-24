# Game Things — Data Model Design

## Core Concept

Every in-game entity is a **Thing**. Things form a directed acyclic graph (DAG) through their recipes — each recipe's inputs reference other Things by `id`. The complete set of Things is the **Recipe Book**.

## Thing Taxonomy

```
ore ──(refining)──▸ element ──(alloying)──▸ alloy ──(machining)──▸ part ──(assembly)──▸ assembly
                        │                                              │
                        ├──(synthesis)──▸ compound                     │
                        │                    │                         │
                        │                    └──(polymerization)──▸ material ─────────────┘
                        │
                        └──(enrichment)──▸ fuel
```

### Type Hierarchy

| Type | Has Recipe? | Description |
|------|-------------|-------------|
| `ore` | ❌ No | Raw mineable resource. The base of all dependency chains. |
| `element` | ✅ refining | Purified from ore. Has atomic properties, purity level. |
| `compound` | ✅ synthesis | Chemical combination of elements (e.g., water, silica). |
| `alloy` | ✅ alloying | Metallic mixture with composition ratios (e.g., steel, bronze). |
| `material` | ✅ varies | Processed substances (polymers, ceramics, composites). Also includes byproduct materials (slag, scrap) with no recipe. |
| `fuel` | ✅ enrichment/distillation | Energy sources (deuterium, refined hydrogen). |
| `part` | ✅ machining/casting/printing | Single manufactured item from one material (plate, rod, gear). |
| `component` | ✅ assembly | Sub-assembly of multiple parts (circuit board, valve assembly). |
| `assembly` | ✅ assembly | Final constructed thing from parts/components (hull section, engine). |
| `consumable` | ✅ varies | Things consumed in use (ammunition, medical supplies). |

### Recipe = null means "naturally occurring"

If `recipe` is null, the thing exists in the world without needing to be made — you mine it, find it, or harvest it. Ores are the obvious case, but some materials (e.g., slag as a byproduct) can also be recipe-less.

## Dependency Chain Example

```
iron-ore (mine it)
  └──▸ iron (refine iron-ore → iron + slag)
         └──▸ steel (alloy iron + carbon)
                └──▸ steel-plate (machine steel → plate + scrap)
                       └──▸ hull-frame-section (assemble plates + rivets + sealant)
```

Each arrow is a recipe. Each recipe specifies:
- **process** — ordered array of transformation steps (e.g., `["smelting", "quenching", "tempering"]`)
- **components** — what Things go in (by id + quantity + unit)
- **output_quantity** — how many you get per recipe run
- **parameters** — process-specific settings (temperature, purity, method)
- **byproducts** — other Things produced (with probability)
- **facility** — what equipment is needed (itself a Thing)
- **duration** — time in seconds
- **energy** — energy cost in kJ

## Galactic Consensus via Recipe Book Hash

### The Problem
Multiple game nodes need to agree on what Things exist and how they're made. Adding a new ore or alloy should be incremental — you shouldn't need to re-sync the entire game state.

### The Solution

1. **Canonical ordering**: Sort the `things` array by `id` (lexicographic, lowercase).
2. **Deterministic serialization**: JSON with sorted keys, no whitespace, UTF-8 encoding.
3. **Hash**: SHA-256 over the canonical JSON of the `things` array.

```
recipe_book_hash = sha256(canonical_json(sort_by_id(things)))
```

### Consensus Rules — Network Membership

The recipe book hash is part of a broader set of **consensus rules** that define network membership. This follows the Bitcoin model: the rules are embedded in the software, all nodes must agree on them to participate, and changing the rules forks you onto a different network.

**Consensus rules include:**
1. **Genesis system** — The first hardcoded star system that bootstraps the network (like Bitcoin's genesis block). Every node must recognize this system and its initial state.
2. **Recipe book** — The canonical set of Things and their recipes. All nodes must share the same recipe book hash.
3. **Physics/mechanics rules** — How processes work, time scaling, energy costs, etc.
4. **Network protocol** — How nodes communicate, validate, and propagate state.

**If you change any consensus rule, you're on a different network.** That's not a bug — it's how modding, private servers, and alternative universes work. Your fork is valid, it's just a different game.

### Recipe Book Reconciliation

When two nodes connect and their recipe book hashes differ:

```
Node A (hash: abc123) ◄──────► Node B (hash: def456)
         │                              │
         └── exchange full recipe books ─┘
         │                              │
         ├── diff: B has "titanium-ore" │
         │   that A doesn't            │
         │                              │
         ├── validate: schema ok?       │
         │   DAG intact? no cycles?     │
         │   no id collisions?          │
         │                              │
         ├── A accepts → both now       │
         │   hash: ghi789               │
         │                              │
         └── OR A rejects → different   │
             networks, disconnect       │
```

**The reconciliation question:** Who's "right" when books differ? Without a central authority, there are a few options:

1. **Operator-maintained canonical book** — The network operators (us) maintain and release the official recipe book as part of the consensus rules in the node software. Like Bitcoin Core devs shipping the consensus code. Nodes auto-update or manually adopt new releases. This is the simplest model and probably the right starting point.

2. **Supermajority adoption** — A new Thing is accepted when N% of nodes adopt it (like Bitcoin's soft fork activation). More decentralized but adds complexity.

3. **Append-only with operator signing** — New Things are cryptographically signed by the network operators. Nodes accept any validly-signed Thing automatically. Provides provenance without requiring full software releases for recipe book updates.

**Recommended approach:** Start with option 1 — the recipe book ships as part of the node software's consensus rules. It's simple, deterministic, and mirrors the Bitcoin model exactly. Decentralize later if needed.

### Genesis System

The genesis star system is the anchor point of the network — hardcoded into the consensus rules like Bitcoin's genesis block. It defines:

- The first star system's topology (star type, planets, orbits)
- The initial set of mineable ores available
- The starting conditions for the first players
- A known-good state that every node can validate against

Every node, when it first joins the network, must be able to reconstruct or verify the genesis system. It's the root of trust for the entire game universe.

### Incremental Scaling

When the operators release a new recipe book version:
1. New Things are validated (schema, DAG integrity, no id collisions, no cycles)
2. The updated book is shipped with the node software (or signed and distributed separately)
3. Nodes update, recompute hash, and verify consensus with peers
4. Nodes running the old book can't participate in the new network until they update

This allows the game universe to grow over time — new ores, alloys, parts, entire tech tree branches — while maintaining deterministic consensus across all nodes.

## Size & Storage — Metric Square Units (msqu)

Every Thing has a `size_msqu` property — its volume in **metric square units**. Shape doesn't matter; it's purely a volume abstraction for cargo/storage calculations.

Storage containers (cargo bays, warehouses, fuel tanks) have a `capacity_msqu` property indicating how much they can hold.

**Scale examples:**
| Thing | size_msqu | Notes |
|-------|-----------|-------|
| Rivet | 0.1 | Tiny fastener |
| Copper wire spool | 0.5 | Compact |
| Steel ingot | 1 | Dense, small |
| Steel plate | 4 | 1m² flat panel |
| Fuel tank | 20 | Pressure vessel |
| Hull frame section | 30 | 2m × 2m structural |
| Basic thruster | 40 | Engine assembly |
| Scout ship | 800 | Complete vessel |

**Cargo capacity:**
- Scout ship cargo bay: **25 msqu** (sample gathering, not hauling — ~6 steel plates or ~250 rivets)
- Larger ships will have cargo bays in the hundreds or thousands of msqu for real trade

**Design rule:** `size_msqu` is required on every Thing. `capacity_msqu` is present on anything that holds other Things.

## Properties Are Type-Dependent

The `properties` object is intentionally untyped (additionalProperties: true) because different thing types have fundamentally different properties:

- **Elements**: atomic_number, symbol, melting_point_K, purity_percent
- **Alloys**: composition (ratios), corrosion_resistance, magnetic
- **Parts**: dimensions, mass, tolerance, material reference
- **Assemblies**: structural_integrity, pressure_rating, component count

A stricter approach would define per-type property schemas, but the flexible approach allows the game to evolve without schema migrations.

## Tech Tree Bootstrap — No Chicken/Egg Problems

The Thing graph is a **strict DAG** (directed acyclic graph) — no circular dependencies, by design. The tech tree bootstraps from naturally occurring materials the same way real civilization did:

```
clay (recipe: null) ──▸ clay-furnace ──▸ smelt copper ore ──▸ copper
stone (recipe: null) ──▸ stone tools
                              └──▸ better furnace ──▸ iron ──▸ steel ──▸ arc-furnace ──▸ ...
```

**Design rules:**
- Every dependency chain terminates at things with `recipe: null` (ores, clay, stone, wood, etc.)
- Facilities are Things like anything else — they just happen to be referenced in other recipes' `facility` field
- Primitive facilities are made from primitive materials. Advanced facilities are made from advanced materials. No cycles.
- **Validation**: When adding a new Thing, walk its full dependency graph. If you encounter a cycle → reject it. This is a simple topological sort check.

This is sci-fi — the universe is designed, not discovered. The tech tree is whatever we want it to be, and we make sure it's a clean progression from dirt to starships.

## Scout Ship — Starter Vessel & Minimum Tech Tree

The **scout-ship** is the simplest vessel that can get a player between worlds. It defines the minimum tech tree that every homeworld must support.

### Scout Ship Stats
- **Class:** Scout | **Crew:** 1 | **Cargo:** 25 msqu / 500 kg
- **Dry mass:** 2,200 kg | **Loaded:** 3,500 kg
- **Thrust:** 50 kN | **Δv:** 8,000 m/s | **Range:** intra-system
- **FTL:** No | **Weapons:** None | **Sensors:** Basic

The 25 msqu cargo bay is for gathering samples, not hauling freight. Enough to bring back a few ore samples or small parts — real trade requires a bigger ship.

### Tech Tree Depth: 6

```
Depth 0 (mine/harvest):  iron-ore, carbon-ore, chromium-ore, copper-ore,
                         silicon-ore, rubber-sap
Depth 1 (refine):        iron, carbon, chromium, copper, silicon
Depth 2 (process):       steel, stainless-steel, copper-wire, silicon-wafer,
                         sealant-compound
Depth 3 (fabricate):     steel-plate, steel-pipe, steel-nozzle,
                         stainless-steel-rivet, basic-circuit-board
Depth 4 (sub-assemble):  hull-frame-section, fuel-tank, basic-life-support,
                         basic-nav-computer, facilities
Depth 5 (assemble):      basic-thruster, cargo-bay-small, assembly-bay
Depth 6 (integrate):     scout-ship
```

### 28 Unique Things Required (for this variant)
The base `scout-ship` traces back to 28 things and 6 base resources. But this is just **one recipe path** — not a constraint on homeworlds.

### Starting Ship Variants — Adapt to Homeworld, Don't Constrain It
Homeworlds are varied. Rather than requiring every world to have the same resources, **scout ship variants source from different elements**. The variants share the same functional stats (crew, cargo, thrust, Δv) but have different recipes built from whatever's locally available.

Examples:
- **Iron-world variant** — steel hull, iron-based alloys (the base `scout-ship`)
- **Aluminum-world variant** — lighter hull from aluminum alloys, different ore chain
- **Titanium-world variant** — stronger but harder to process, needs different facilities
- **Composite-world variant** — carbon-fiber hull from organic-rich worlds, minimal metal

Each variant is its own Thing with `class: "scout"` and equivalent stats, but a completely different recipe and dependency tree. The game doesn't care *how* you got to a flying scout — just that you have one.

### New Player Experience
A new player starts with:
1. Their homeworld (with whatever resources it naturally has)
2. A homeworld-appropriate scout ship variant already built (or the resources + facilities to build one)
3. The tech tree path for their variant unlocked
4. Enough fuel for their first interplanetary trip

This keeps homeworld generation free from artificial constraints while ensuring every player can reach space.

## Open Questions

1. **Quality/grade variants**: Should a Thing have quality tiers (e.g., 99.5% vs 99.99% purity iron)? Or are those separate Things?
2. **Discovery/research gates**: Should some Things be hidden until researched? That's probably game state, not recipe book state.
3. **Parametric recipes**: Should recipe parameters affect output properties? (e.g., higher temperature → higher purity, but more energy cost.)

## Design Notes

- The current tech tree depth (6 levels, 28 things to build a scout) is likely too complex and will be simplified. The structure is right; the number of intermediate steps needs tuning for fun vs tedium.
- Specific values (energy costs, durations, masses) are placeholder — gameplay balancing comes later.
- The recipe book example focuses on the iron/steel path. Other material paths (aluminum, titanium, composites) will be added as scout ship variants are designed.

## Files

- `schema.json` — JSON Schema for a single Thing
- `thing-library.json` — Example recipe book (41 things, iron→steel→scout path)
- `validate.py` — Validation script (DAG check, hash, dependency tree)
