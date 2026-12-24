# Game Things

Data model for in-game entities — from raw ores to spacecraft. Every item, material, part, and ship is a **Thing** with a standardized JSON representation.

## Quick Start

```bash
# Validate the recipe book (DAG check, hash, dependency tree)
python3 validate.py

# Validate a specific file
python3 validate.py thing-library.json
```

## Concept

- Every in-game entity is a **Thing** (ore, element, alloy, part, ship, facility...)
- Things with recipes form a **directed acyclic graph** (DAG) — components reference other Things
- Things without recipes (`recipe: null`) are naturally occurring (mined, harvested)
- All Things have `size_msqu` — volume in metric square units for cargo/storage
- The complete set of Things is the **Recipe Book**

## Consensus

All game nodes must agree on the recipe book. Consensus is verified by hashing:

```
recipe_book_hash = sha256(canonical_json(sort_by_id(things)))
```

Different recipe book = different network (like Bitcoin consensus rules). See [DESIGN.md](DESIGN.md) for the full consensus model.

## Files

| File | Description |
|------|-------------|
| `schema.json` | JSON Schema defining a Thing |
| `thing-library.json` | The recipe book (41 things, iron→steel→scout path) |
| `validate.py` | Validation: DAG integrity, hash, dependency tree |
| `DESIGN.md` | Full design document — taxonomy, consensus, tech tree |

## Current Recipe Book

- **41 things** across 10 types
- **Tech tree depth 0–6** (raw ore → scout ship)
- **Scout ship** — single-crew explorer, 25 msqu cargo, intra-system range
- Scout ship variants (aluminum, titanium, composite) planned — different recipes, same stats
- Progressions are intentionally over-detailed for now; will be simplified for gameplay

## Schema Overview

```json
{
  "id": "steel-plate",
  "type": "part",
  "name": "Steel Plate",
  "description": "...",
  "tags": ["structural", "panel"],
  "properties": {
    "size_msqu": 4,
    "material": "steel",
    "mass_kg": 9.4
  },
  "recipe": {
    "process": ["machining"],
    "components": [
      { "thing": "steel", "quantity": 10, "unit": "kg" }
    ],
    "output_quantity": 1,
    "facility": "rolling-mill",
    "duration": 30,
    "energy": 1500
  }
}
```
