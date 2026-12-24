# System Scoring & Evaluation

*How players evaluate star systems during genesis candidate selection*

**Version:** 1.0
**Last Updated:** 2026-05-27

---

## 1. Overview

When a player generates candidate star systems during genesis, they need to make
a meaningful keep/discard decision. Raw data for a full system (star + planets +
moons + belts + rings + elements) is overwhelming in text form. The scoring
system provides a structured summary that surfaces the most decision-relevant
information while preserving access to full detail.

### Design Principles

- **Scores summarize, they don't hide.** Every score is backed by inspectable
  data. The summary says "Resource Score: 72/100 (Good)" and `--detail` shows
  exactly which elements on which bodies drove that number.
- **No score replaces judgment.** A system with a low overall score might have
  one incredibly rare exotic element that makes it worth keeping. Scores are
  decision aids, not decisions.
- **Deterministic.** Same system always produces the same scores. Scores are
  derived from genome data, never from random factors.

---

## 2. Scoring Components

The system evaluation produces three domain scores and one composite:

| Score | Range | What It Measures |
|-------|-------|------------------|
| Habitability | 0–100 | Can a species live and thrive here? |
| Resources | 0–100 | What can be mined, harvested, and exploited? |
| Strategic | 0–100 | How useful is this system's structure? |
| **Overall** | **0–100** | **Weighted composite of the three** |

### 2.1 Habitability Score (0–100)

Measures how well the system supports life — both for initial species evolution
(homeworld) and expansion (colony candidates).

**Inputs:**
- Planet-level `habitability_score` (0–255, already computed in physics engine)
- Body type filtering (gas/ice giants excluded as homeworlds)
- Moon habitability (tidally heated moons with sufficient mass can be habitable)
- Count of viable candidates (more options = higher score)

**Calculation:**

```
best_planet_hab = max(habitability_score for rocky/ocean planets) / 255 * 60
secondary_bodies = count(planets with hab >= 100, excluding best) * 5, cap 15
moon_bonus = count(moons with mass >= 0.01 M⊕ AND tidal_heating > 0.5) * 3, cap 9
water_bonus = (best_planet.water_coverage / 255) * 8
atmosphere_bonus = 8 if best_planet.atmospheric_pressure in [0.3, 3.0] else
                   4 if best_planet.atmospheric_pressure in [0.1, 10.0] else 0

habitability = clamp(best_planet_hab + secondary_bodies + moon_bonus
                     + water_bonus + atmosphere_bonus, 0, 100)
```

**Interpretation:**
| Range | Label | Meaning |
|-------|-------|---------|
| 80–100 | Excellent | Multiple habitable bodies, Earth-like conditions |
| 60–79 | Good | Strong homeworld candidate, maybe secondary options |
| 40–59 | Marginal | Habitable but challenging conditions |
| 20–39 | Poor | Barely viable, harsh environment |
| 0–19 | Barren | No viable homeworld (fallow system only) |

### 2.2 Resource Score (0–100)

Measures the aggregate extractable wealth across ALL bodies in the system —
planets, moons, asteroid belts, and ring segments.

**Inputs:**
- Element tables from all bodies (planets: 160 elements, moons: 54 elements)
- Element rarity tiers (from periodic table: rarity 1–10)
- Abundance values (0–127)
- Accessibility values (0–15)

**Element classification for scoring:**

| Category | Rarity Range | Examples |
|----------|-------------|---------|
| Common | 1–2 | H, He, C, N, O, Si, Fe |
| Uncommon | 3–4 | Li, B, Ti, Cu |
| Rare | 5–7 | Orichalcum, Beryllium, Chromium |
| Very Rare | 8–9 | Dilithium, Naquadah, Copium, Mithril |
| Legendary | 10 | Hopium, Unobtainium, Druidium |

**Calculation:**

```
# Score each element occurrence: value = rarity * abundance_factor * access_factor
#   abundance_factor = abundance / 127  (0.0 to 1.0)
#   access_factor = accessibility / 15  (0.0 to 1.0)
# Sum across all bodies, weighted by element category

common_points = sum(value for common elements, present=true) / expected_common * 15
uncommon_points = sum(value for uncommon elements) / expected_uncommon * 20
rare_points = sum(value for rare elements) / expected_rare * 25
very_rare_points = count(very_rare elements, present=true) * 5, cap 20
legendary_points = count(legendary elements, present=true) * 10, cap 20

resources = clamp(common_points + uncommon_points + rare_points
                  + very_rare_points + legendary_points, 0, 100)
```

The `expected_*` divisors are the median occurrence counts across a
representative sample of generated systems, ensuring scores distribute
around 50 for a "typical" system.

**Belt/ring bonus:** Asteroid belts and ring segments are inherently
mining-friendly (high accessibility). Their element contributions are
weighted 1.5× for accessibility since they don't require planetary landing.

**Interpretation:**
| Range | Label | Meaning |
|-------|-------|---------|
| 80–100 | Rich | Abundant rare/exotic resources, strong economic base |
| 60–79 | Good | Solid resource diversity, some rare finds |
| 40–59 | Moderate | Adequate for development, nothing exceptional |
| 20–39 | Poor | Limited extraction options, common elements only |
| 0–19 | Depleted | Very few accessible resources |

### 2.3 Strategic Score (0–100)

Measures how useful the system's physical structure is for civilization
development — infrastructure potential beyond raw resources.

**Inputs:**
- Body type composition (gas giants, asteroid belts, ice giants, etc.)
- Moon count and distribution
- Ring system presence
- Orbital slot count (more slots = more real estate)
- Star type stability (main sequence vs exotic)

**Calculation:**

```
# Infrastructure value of each body type
gas_giant_points = count(gas_giants) * 8, cap 16       # Fuel harvesting (H/He)
ice_giant_points = count(ice_giants) * 5, cap 10       # Water/volatiles
belt_points = count(asteroid_belts) * 10, cap 20       # Mining platforms
ring_points = count(ring_segments) * 2, cap 8          # Material harvesting
moon_points = total_moon_count * 2, cap 16             # Outposts/bases
slot_points = orbital_slots * 1.5, cap 15              # Real estate

# Star stability (main sequence preferred for long-term habitation)
star_stability = 15 if spectral in [F, G, K] else
                 10 if spectral in [A, M] else
                  5 if spectral in [O, B] else
                  3  # brown dwarf, white dwarf, neutron star, black hole

strategic = clamp(gas_giant_points + ice_giant_points + belt_points
                  + ring_points + moon_points + slot_points
                  + star_stability, 0, 100)
```

**Interpretation:**
| Range | Label | Meaning |
|-------|-------|---------|
| 80–100 | Excellent | Diverse infrastructure: fuel, mining, real estate |
| 60–79 | Good | Strong mix of strategic bodies |
| 40–59 | Moderate | Functional but limited infrastructure |
| 20–39 | Sparse | Few strategic assets |
| 0–19 | Minimal | Almost nothing to build on |

### 2.4 Overall System Score (0–100)

Weighted composite of the three domain scores.

```
overall = habitability * 0.45 + resources * 0.35 + strategic * 0.20
```

**Weight rationale:**
- **Habitability (45%):** Most important for homestar selection — you need
  somewhere to live
- **Resources (35%):** Second priority — economic foundation determines
  long-term viability
- **Strategic (20%):** Infrastructure potential matters but is less urgent
  than survival and economy

**Interpretation:**
| Range | Label |
|-------|-------|
| 80–100 | ★★★★★ Exceptional |
| 65–79 | ★★★★☆ Strong |
| 50–64 | ★★★☆☆ Average |
| 35–49 | ★★☆☆☆ Below Average |
| 0–34 | ★☆☆☆☆ Poor |

---

## 3. Display Tiers

### 3.1 Default View (`sb system show <name>`)

The default view shows star properties, planet overview table, habitable
planet detail blocks with per-planet resources, system resource aggregate,
and scores. This gives players enough information to evaluate a system
without needing the full data dump.

Sections displayed:

1. **Star block** — spectral class, temperature, mass, luminosity, age,
   metallicity, habitable zone bounds, orbital slots, binary status, position
2. **Planet table** — all bodies with type, orbit, temperature, atmospheric
   pressure, habitability score (★ marks best homeworld candidate, — for
   non-rocky bodies), and moon count
3. **Habitable planet details** — for each planet with a viable homeworld
   score: temperature (K and °C with range), atmosphere (pressure, greenhouse
   factor, gas composition), surface (water/ice coverage, terrain roughness),
   gravity/magnetic/escape velocity, moon summary, and top resources with
   abundance bars and accessibility ratings
4. **System resource aggregate** — top 10 resources across all bodies, with
   abundance bars and body count
5. **Scores** — habitability, resources, strategic, and overall with label
6. **Detail hint** — `Run 'sb system show <name> --detail' for full report`

### 3.2 Detail View (`sb system show <name> --detail`)

Expands the default view with per-body breakdowns for ALL bodies (not just
habitable ones). This is the complete data dump for players who want to
inspect everything.

Additional content beyond the default view:

- **Per-body orbital properties** — eccentricity, orbital period
- **Per-body physical properties** — mass (M⊕), radius (R⊕), density
- **Per-body geology** — geological activity, albedo, weather severity
- **Full element tables** — all present elements per body, sorted by rarity
  descending, with abundance bars and accessibility ratings
- **Moon/ring element tables** — each sub-orbital body gets its own element
  breakdown with mass, temperature, and tidal heating

### 3.3 Candidates View (`sb system candidates`)

Comparison table for genesis re-roll selection:

```
  #  Star Type      Score  Hab  Res  Str  Notable
  1  M3V Red Dwarf   38    22   48   44   Tritanium
  2  G5V Yellow      78    82   71   65   Dilithium, Copium
  3  K2V Orange      72    74   68   71   Druidium, Orichalcum

  Run 'sb system show <name>' for details
```

### 3.4 Compare View (`sb system compare <a> <b>`)

Side-by-side comparison of two specific candidates, showing scores,
body composition, and notable resource differences.

---

## 4. Implementation Notes

- All scores are computed at display time from existing genome-derived data.
  No new data is stored — scores are pure functions of the System struct.
- The `expected_*` normalization constants for resource scoring should be
  calibrated by generating 10,000 random systems and taking medians. These
  constants are committed as code constants, not runtime-computed.
- The default view shows the top 8 resources per habitable planet and
  top 10 system-wide aggregate resources, ranked by rarity and abundance.
  The detail view shows complete element tables for every body.
- Habitability scores for moons use a simplified version of the planet
  formula, weighted by mass (tiny moons can't hold atmosphere regardless
  of temperature).
