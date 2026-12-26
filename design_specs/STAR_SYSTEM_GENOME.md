# Star System Genome

*Design document for deterministic star system generation in Starbitrage*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-03-30 (v0.10.0 addendum, 2026-12-26: orbital phase/orientation bytes §4.8 and lunar Keplerian/ring geometry §9.7)

---

## 1. Overview

Each node in the Starbitrage network represents a **star system**, not just a planet. When a new node bootstraps onto the network, it generates a deterministic "star genome" from network-provided entropy combined with the node's public key. This star genome defines the star's properties and deterministically seeds all planets in the system.

**Key principles:**
- One entropy collection event generates the entire system
- Star properties constrain planetary possibilities (realistic astrophysics)
- Every planet derives deterministically from the star hash
- Any node can verify any system given the star genome
- Players own systems, not just worlds — strategic depth through multi-planet development

---

## 2. Bootstrap Procedure

### 2.1 Entropy Collection

When a new node joins the network:

```
1. New node connects to up to 10 existing nodes
2. Each connected node generates 32 bytes of cryptographic entropy
3. Each node STORES the entropy it provided (for later validation)
4. New node collects all entropy contributions

Entropy Pool = [
    node_1_entropy (32 bytes),
    node_2_entropy (32 bytes),
    ...
    node_n_entropy (32 bytes)   // n ≤ 10
]
```

**Validation requirement:** Entropy-providing nodes must remember what they gave. During disputes or verification, they can prove they participated in a system's genesis.

### 2.2 Star Hash Generation

```
Input:
    entropy_pool      = concat(node_1_entropy, ..., node_n_entropy)  // up to 320 bytes
    node_public_key   = Ed25519 public key of new node (32 bytes)
    bootstrap_nonce   = timestamp || network_block_height (8 bytes)

Star Genome = SHAKE256(
    entropy_pool || node_public_key || bootstrap_nonce,
    output_length = 128 bytes
)
```

**Why SHAKE256?**
- Variable output length — we specify exactly how many bytes we need
- SHA-3 family — modern, secure, no length-extension attacks
- Deterministic — same inputs always produce same output
- Fast verification — anyone can recompute given the inputs

### 2.3 Orbital Body Derivation

Each orbital body (planet or asteroid belt) is deterministically derived from the star hash:

```
Orbital[i] Genome = SHAKE256(
    star_genome || orbital_index (1 byte),
    output_length = 512 bytes
)
```

Where `orbital_index` is 0x00 for the innermost body, 0x01 for the next, etc. The `body_type` field (byte 0) of each derived genome determines whether the slot is a planet or asteroid belt. Probability of each body type is governed by spectral class + orbital position via hardcoded lookup tables.

**The star genome determines how many orbital slots exist** (`orbital_slots`, byte 18). A red dwarf might only have slots 0-4, while a sun-like star might have 0-11. Attempting to derive a body beyond the system's slot count is invalid.

**Asteroid belt cap:** The star genome's `max_belts` field (byte 30) limits how many slots can be asteroid belts. Once the cap is hit, remaining slots that hash as belt type are reinterpreted as dwarf planets.

### 2.4 Sub-Orbital Derivation

Moons and rings derive from their parent body using the same pattern:

```
Sub-Orbital[j] Genome = SHAKE256(
    planet_genome || orbital_index (1 byte),
    output_length = 256 bytes
)
```

Consistent derivation at all levels: `SHAKE256(parent_genome || orbital_index, size)`. Body type (moon vs ring) is determined by byte 0, constrained by the parent's `max_rings` cap (byte 42).

**Genome sizes reflect information density per body type:**
| Body | Genome Size | Rationale |
|------|-------------|----------|
| Star | 128 bytes | System container — ~20 meaningful fields + expansion |
| Planet / Asteroid Belt | 512 bytes | Full element table (160 elements × 2 bytes = 320 bytes) |
| Moon / Ring | 256 bytes | Reduced element table (54 elements × 2 bytes = 108 bytes) |

---

## 3. Star Genome Structure (128 bytes)

The 128-byte star genome encodes all stellar properties:

| Bytes | Field | Description |
|-------|-------|-------------|
| 0-1 | spectral_class | Star classification (see §3.1) |
| 2-5 | mass | Stellar mass (solar masses × 10000, uint32) |
| 6-9 | luminosity | Stellar luminosity (solar luminosities × 1000, uint32) |
| 10-13 | age | Star age in millions of years (uint32) |
| 14-15 | metallicity | Heavy element abundance (int16, scaled) |
| 16-17 | stellar_activity | Flare frequency, solar wind intensity |
| 18 | orbital_slots | Number of orbital bodies (derived from mass, but stored) |
| 19-20 | habitable_zone_inner | Inner HZ boundary (AU × 1000, uint16) |
| 21-22 | habitable_zone_outer | Outer HZ boundary (AU × 1000, uint16) |
| 23 | binary_flags | Binary star flag (bit 7 = is_binary; lower bits reserved) |
| 24-27 | companion_mass | If binary: raw companion mass entropy (uint32 BE, scaled to up to 0.8 × primary mass) |
| 28-29 | companion_separation | If binary: orbital separation (reserved — v1 ignores) |
| 30 | max_belts | Maximum asteroid belts allowed in system (0-3 typical, caps belt-type slots) |
| 31-33 | reserved_belt | Reserved for future belt parameters |
| 34-35 | kuiper_density | Outer system debris density |
| 36-39 | oort_cloud_mass | Oort cloud total mass estimate |
| 40-47 | stellar_composition | Elemental ratios (H, He, C, N, O, Fe, Si, other) |
| 48-63 | system_seed | Additional randomness for procedural details |
| 64-127 | reserved | Future expansion / anomaly flags |

### 3.1 Spectral Classification

The `spectral_class` field (2 bytes) encodes:

**Byte 0 — Primary class (weighted byte-range distribution):**

Genome byte 0 is mapped through a weighted lookup table (`spectral_class_from_byte`) to produce the spectral class code. This ensures realistic stellar frequency distributions rather than a flat distribution across the 13 class codes.

| Byte Range | Code | Class | Description | Typical Planets | Approx % |
|------------|------|-------|-------------|-----------------|----------|
| 0–3 | 0x00 | O | Blue giant (hot, massive, short-lived) | 1-3 | 1.6% |
| 4–11 | 0x01 | B | Blue-white (hot, luminous) | 2-4 | 3.1% |
| 12–31 | 0x02 | A | White (hot) | 3-6 | 7.8% |
| 32–63 | 0x03 | F | Yellow-white | 4-8 | 12.5% |
| 64–107 | 0x04 | G | Yellow (sun-like) | 5-10 | 17.2% |
| 108–159 | 0x05 | K | Orange (cooler) | 4-8 | 20.3% |
| 160–211 | 0x06 | M | Red dwarf (most common) | 2-5 | 20.3% |
| 212–221 | 0x10 | WD | White dwarf (stellar remnant) | 0-2 | 3.9% |
| 222–227 | 0x11 | NS | Neutron star | 0-2 | 2.3% |
| 228–231 | 0x12 | BH | Black hole | 0-1 | 1.6% |
| 232–243 | 0x20 | RG | Red giant (evolved) | 2-6 | 4.7% |
| 244–249 | 0x21 | SG | Supergiant | 0-4 | 2.3% |
| 250–255 | 0x30 | BD | Brown dwarf (failed star) | 0-3 | 2.3% |

**Byte 1 — Subclass and flags:**
- Bits 0-3: Subclass (0-9, e.g., G2 for sun-like)
- Bit 4: Variable star flag
- Bit 5: High proper motion flag
- Bits 6-7: Reserved

### 3.2 Orbital Slot Calculation

The number of orbital slots is primarily determined by stellar mass:

```python
def calculate_orbital_slots(spectral_class: int, mass: float) -> int:
    base_slots = {
        0x00: 2,   # O-type
        0x01: 3,   # B-type
        0x02: 4,   # A-type
        0x03: 6,   # F-type
        0x04: 8,   # G-type (sun-like)
        0x05: 6,   # K-type
        0x06: 4,   # M-type (red dwarf)
        0x10: 1,   # White dwarf
        0x11: 1,   # Neutron star
        0x12: 1,   # Black hole
        0x20: 4,   # Red giant
        0x21: 2,   # Supergiant
        0x30: 2,   # Brown dwarf
    }.get(spectral_class, 4)
    
    # Mass modifier: more mass = potentially more slots
    mass_modifier = int(mass / 0.5)  # +1 slot per 0.5 solar masses
    
    return min(base_slots + mass_modifier, 15)  # Cap at 15
```

---

## 4. Planet Genome Structure (512 bytes)

Each planet's 512-byte genome is derived from its star and orbital position.

### 4.1 Physical Properties (Bytes 0-63)

| Bytes | Field | Description |
|-------|-------|-------------|
| 0 | body_type | Body classification: rocky, gas giant, ice giant, dwarf, asteroid belt (see §4.6) |
| 1 | orbital_index | This body's orbital position (0 = innermost) |
| 2-5 | orbital_radius | Semi-major axis (AU × 10000, uint32) |
| 6-7 | orbital_eccentricity | Orbit shape (0 = circular, uint16 scaled) |
| 8-9 | orbital_inclination | Tilt from ecliptic (degrees × 100) |
| 10-13 | orbital_period | Year length in Earth days (uint32) |
| 14-17 | mass | Planet mass (Earth masses × 1000, uint32) |
| 18-21 | radius | Planet radius (Earth radii × 1000, uint32) |
| 22-25 | density | Average density (g/cm³ × 1000, uint32) |
| 26-29 | surface_gravity | Surface g (Earth g × 1000, uint32) |
| 30-33 | escape_velocity | km/s × 100 (uint32) |
| 34-37 | rotation_period | Day length in hours × 100 (uint32) |
| 38-39 | axial_tilt | Degrees × 100 (int16, can be negative for retrograde) |
| 40-41 | magnetic_field | Raw entropy for field strength (uint16; runtime decodes to 0–3 Earth-equivalents) |
| 42 | max_rings | Maximum ring segments allowed in sub-orbital slots (caps ring-type sub-slots) |
| 43 | sub_orbital_slots | Number of sub-orbital bodies: moons + rings (derived from mass, but stored) |
| 44-47 | reserved_sub | Reserved for future sub-orbital parameters |
| 48-49 | epoch_mean_anomaly | Epoch (t = 0) mean anomaly `M_0`: u16 big-endian, scaled `(raw / 65536) * 2π` into the half-open `[0, 2π)` — the visualizer orrery phase anchor (see §4.8) |
| 50-51 | arg_of_periapsis | Argument of periapsis `ω`: u16 big-endian, scaled `(raw / 65536) * 2π` into the half-open `[0, 2π)` — orients the ellipse in the ecliptic plane |
| 52-63 | reserved | Future physical properties |

### 4.2 Thermal Properties (Bytes 64-95)

| Bytes | Field | Description |
|-------|-------|-------------|
| 64-67 | surface_temp_min | Minimum surface temp, Kelvin (uint32) |
| 68-71 | surface_temp_max | Maximum surface temp, Kelvin (uint32) |
| 72-75 | surface_temp_avg | Average surface temp, Kelvin (uint32) |
| 76-79 | core_temp | Core temperature, Kelvin (uint32) |
| 80-83 | atmospheric_pressure | Surface pressure, atmospheres × 1000 (uint32) |
| 84-87 | greenhouse_factor | Atmospheric heating multiplier × 1000 |
| 88 | atmosphere_type | Primary atmosphere composition class |
| 89 | weather_severity | Storm frequency/intensity (0-255) |
| 90-91 | albedo | Reflectivity × 10000 (uint16) |
| 92-95 | reserved | Future thermal properties |

### 4.3 Geological Properties (Bytes 96-127)

| Bytes | Field | Description |
|-------|-------|-------------|
| 96-97 | geological_activity | Tectonic/volcanic activity (0-65535) |
| 98-99 | seismic_frequency | Earthquake frequency |
| 100-101 | volcanic_activity | Eruption frequency/intensity |
| 102 | terrain_roughness | Surface buildability factor (0-255) |
| 103 | water_coverage | Liquid surface percentage (0-255) |
| 104 | ice_coverage | Frozen surface percentage (0-255) |
| 105 | continental_count | Number of major landmasses |
| 106-109 | highest_elevation | Meters above datum (int32) |
| 110-113 | lowest_elevation | Meters below datum (int32) |
| 114-117 | crust_thickness | Average crust depth, km × 10 (uint32) |
| 118-121 | mantle_thickness | Mantle depth, km × 10 (uint32) |
| 122-125 | core_radius | Core radius, km × 10 (uint32) |
| 126-127 | reserved | Future geological properties |

### 4.4 Elemental Composition (Bytes 128-447)

**160 elements × 2 bytes each = 320 bytes**

Each element is encoded as follows:

```
Byte 0 (high byte):
    Bit 7:    Present flag (1 = element exists on this planet)
    Bits 6-0: Abundance (0-127 relative scale, log-scaled)

Byte 1 (low byte):
    Bits 7-4: Purity/accessibility (0-15, extraction difficulty)
    Bits 3-0: Isotope variant / special properties
```

**Abundance scale (log-scaled for dynamic range):**
| Value | Meaning |
|-------|---------|
| 0 | Trace (parts per trillion) |
| 1-20 | Rare (ppm range) |
| 21-50 | Uncommon (0.01-0.1%) |
| 51-80 | Common (0.1-5%) |
| 81-110 | Abundant (5-25%) |
| 111-127 | Dominant (>25% of crust/atmosphere) |

**Purity/accessibility:**
| Value | Meaning |
|-------|---------|
| 0-3 | Deep/difficult extraction (core-locked, diffuse) |
| 4-7 | Underground mining required |
| 8-11 | Surface mining viable |
| 12-15 | Easy extraction (pure veins, atmosphere, oceans) |

### 4.5 Additional Properties (Bytes 448-511)

| Bytes | Field | Description |
|-------|-------|-------------|
| 448 | habitability_class | Pre-calculated habitability (0-255) |
| 449 | biosphere_potential | Life-supporting potential (0-255) |
| 450-451 | strategic_value | Pre-calculated strategic score |
| 452-453 | rarity_score | How unusual this planet is |
| 454 | anomaly_flags | Special features (ruins, wormhole, etc.) |
| 455 | anomaly_type | If anomaly present, what kind |
| 456-463 | anomaly_seed | Details for anomaly generation |
| 464-479 | terrain_seed | Procedural terrain generation seed |
| 480-495 | biome_seed | Procedural biome generation seed |
| 496-511 | reserved | Future expansion |

### 4.6 Body Type Classification

The `body_type` field (byte 0) classifies each orbital body:

| Value | Type | Description |
|-------|------|-------------|
| 0x00 | Rocky (small) | Terrestrial, < 2 Earth masses |
| 0x01 | Rocky (large) | Super-Earth, 2-10 Earth masses |
| 0x02 | Ocean world | Predominantly liquid surface |
| 0x03 | Mini-Neptune | Gas/ice envelope, 10-30 Earth masses |
| 0x04 | Gas giant | Hydrogen/helium dominated, > 30 Earth masses |
| 0x05 | Ice giant | Methane/ammonia/water ice dominated |
| 0x06 | Asteroid belt | Debris field occupying orbital slot (see §4.7) |
| 0x07 | Dwarf planet | Sub-planetary body, < 0.1 Earth masses |
| 0x08-0x0F | Reserved | Future body types |

Body type is determined by the SHAKE256 output, constrained by star spectral class and orbital position via hardcoded probability tables. The `max_belts` field in the star genome caps how many slots can be type 0x06.

### 4.7 Asteroid Belt Genome

Asteroid belts use the same 512-byte genome structure as planets but with `body_type = 0x06`. The fields are reinterpreted for a debris field:

- **Physical properties:** Total belt mass, radial extent (inner/outer edge), average particle size, density distribution
- **Thermal/geological:** Average surface temperature of belt material, collision frequency
- **Elemental composition:** Same 160-element table as planets — belts contain the same range of materials as rocky/metallic bodies
- **Additional:** Strategic value (mining potential), anomaly flags (derelicts, hidden bases)

Belt slots are independent — a wide belt spanning multiple orbital indices is represented as multiple adjacent belt-type slots, each with its own genome derived from its own orbital_index.

### 4.8 Orbital Phase & Orientation Bytes (`planet_genome[48..52]`, v0.10.0)

Bytes 48–51 were reserved through v0.9.2 and are read additively from v0.10.0 onward (the Star System Visualizer). They carry no mass, type, thermal, geological, or elemental information — flipping them changes **only** the epoch orbital phase angles, leaving every field `parse_planet` reads, the star genome, and every genesis certificate bit-for-bit identical:

```text
raw_M0    = u16_be(planet_genome[48..50])
raw_omega = u16_be(planet_genome[50..52])

M_0    = (raw_M0    / 65536.0) * 2*pi      // half-open [0, 2*pi)
omega  = (raw_omega / 65536.0) * 2*pi      // half-open [0, 2*pi)
```

* **Why the 65536 divisor:** `raw / 65536` is strictly `< 1`, so both angles live in the half-open `[0, 2π)` with no `0 == 2π` endpoint duplication (65535 maps to `6.283089434… < 2π`).
* **Mean anomaly at time t (Unix ms):** `M(t) = rem_euclid(M_0 + 2π * frac(t), 2π)` with `frac(t) = rem_euclid(t_ms, T_ms) / T_ms`, `T_ms = T_days * 86_400_000` — Euclidean modulo so negative (pre-epoch) timestamps wrap identically in every runtime.
* **Kepler solver:** fixed 6-iteration Newton-Raphson from `E_0 = M + e·sin(M)` on `M = E - e·sin(E)` (deterministic iteration count, converges below 1e-15 rad for all `e ≤ 0.3`).
* **Position:** `ν = 2·atan2(√(1+e)·sin(E/2), √(1−e)·cos(E/2))`, `r = a(1 − e·cos E)`, `θ = ν + ω`, `(x, y) = (r·cos θ, r·sin θ)`.
* **Asteroid-belt slots** reuse `raw_M0` as the belt radial-half-width entropy (`Δa = a·(0.04 + 0.06·(raw_M0 / 65535))`) and as the deterministic particle seed.

Reference implementation: `src/physics/orbits.rs` (`planet_epoch_mean_anomaly`, `planet_arg_of_periapsis`, `kepler_orbit_position_2d`, `asteroid_belt_geometry`).

---

## 5. Periodic Table of the Starbitrage Universe

### 5.1 Real Elements (1-118)

The first 118 elements match the real periodic table. Key gameplay elements:

**Energy & Fuel:**
| # | Element | Role |
|---|---------|------|
| 1 | Hydrogen | Fusion fuel, most abundant |
| 2 | Helium | Fusion fuel, superfluid coolant |
| 3 | Lithium | Batteries, fusion catalyst |
| 6 | Carbon | Life, materials, fuel |
| 92 | Uranium | Fission fuel |
| 94 | Plutonium | Fission fuel, weapons |

**Construction & Industry:**
| # | Element | Role |
|---|---------|------|
| 26 | Iron | Construction, steel |
| 13 | Aluminum | Lightweight construction |
| 22 | Titanium | High-strength alloys |
| 29 | Copper | Electronics, wiring |
| 14 | Silicon | Electronics, solar |
| 74 | Tungsten | High-temp applications |

**Precious & Trade:**
| # | Element | Role |
|---|---------|------|
| 79 | Gold | Currency, electronics |
| 47 | Silver | Currency, electronics |
| 78 | Platinum | Catalysts, luxury |
| 45 | Rhodium | Rare industrial |

**Strategic:**
| # | Element | Role |
|---|---------|------|
| 27 | Cobalt | Batteries, alloys |
| 60 | Neodymium | Magnets, lasers |
| 72 | Hafnium | Nuclear control |
| 77 | Iridium | Hardness, density |

### 5.2 Exotic Elements (119-160)

Fictional elements that drive sci-fi gameplay:

| # | Symbol | Name | Properties | Gameplay Role |
|---|--------|------|------------|---------------|
| 119 | Dt | Dilithium | Piezoelectric energy crystal | FTL fuel, power regulation |
| 120 | Nq | Naquadah | Extreme energy density | Weapons, reactors |
| 121 | Nq+ | Naquadria | Unstable naquadah variant | High-risk power source |
| 122 | Cp | Copium | Ultra-dense inert gas, kinetic energy absorption | Barriers, shields, cloaking |
| 123 | Hp | Hopium | Ultra-light reactive gas, extreme specific impulse | Propulsion, fuel enrichment |
| 124 | Mh | Mithril | Lightweight super-strength | Elite equipment |
| 125 | Or | Orichalcum | Energy-conductive metal | Ancient tech |
| 126 | Tr | Tritanium | Standard starship hull | Ship construction |
| 127 | Du | Duranium | Heavy starship armor | Ship construction |
| 128 | Lt | Latinum | Unreplicable currency | Trade standard |
| 129 | Qz | Quantium | Quantum-entangled matter | FTL communication |
| 130 | Zt | Zortrium | Radiation shielding | Reactor containment |
| 131 | To | Thorilium | Thorium-based fuel | Clean fission |
| 132 | Pl | Plasmium | Plasma containment crystal | Weapons, reactors |
| 133 | Dr | Druidium | Energy-storing detonation crystal | Ammunition, propellant |
| 134 | Dm | Darkmatter | Negative mass material | Exotic propulsion |
| 135 | An | Antimatter | Matter annihilation fuel | Ultimate energy |
| 136 | St | Strangelet | Strange quark matter | Extremely dangerous |
| 137 | Ty | Tachyonite | FTL particle lattice | Advanced FTL |
| 138 | Nm | Neutronium | Degenerate neutron matter | Neutron star cores |
| 139 | Xt | Xentrium | Alien alloy (unknown origin) | Ancient artifacts |
| 140 | Bp | Bioplasm | Living crystal matrix | Organic tech |
| 141 | Ps | Psionium | Psionic resonance crystal | Neural interfaces |
| 142 | Ch | Chronoton | Time-affecting particles | Temporal tech |
| 143 | Gv | Gravitonium | Gravity manipulation | Artificial gravity |
| 144 | Hy | Hyperium | Hyperspace transition fuel | Jump drives |
| 145 | Wp | Warpium | Space-warping material | Warp drives |
| 146 | Sh | Shieldite | Energy barrier crystal | Shield generators |
| 147 | Ck | Cloakium | Light-bending material | Stealth tech |
| 148 | So | Sensorium | Detection enhancement | Scanners |
| 149 | Rp | Replicite | Molecular template matter | Replication tech |
| 150 | Me | Medichine | Medical nanomaterial | Healing tech |
| 151 | Cb | Cybrium | Cybernetic interface | Implants |
| 152 | Ai | Aionium | AI substrate crystal | Sentient machines |
| 153 | Vo | Voidstone | Null-space material | Pocket dimensions |
| 154 | Pg | Progenium | Precursor alloy | Ancient tech |
| 155 | Ae | Ascendite | Transcendence catalyst | Endgame material |
| 156 | En | Entropium | Decay-inducing matter | Weapons |
| 157 | Sy | Synthesium | Universal catalyst | Advanced crafting |
| 158 | Rx | Residium | Processing byproduct | Waste/recycling |
| 159 | Ub | Unobtainium | Ultra-rare quest material | Ultra-rare quests |
| 160 | Nx | Nexium | Network-binding crystal | P2P mesh technology |

### 5.3 Rarity Distribution

Element rarity is constrained by star metallicity and planet type:

**Star metallicity is deterministic from the star hash** — it constrains which elements can appear on any planet in the system:
- High metallicity → more heavy elements possible on all planets
- Low metallicity → hydrogen, helium dominant across system, few metals anywhere
- Exotic elements require specific stellar conditions (neutron stars, supergiants, etc.)
- A planet's element table is filtered by its star's metallicity — no planet can have elements the star can't support

**Planet position affects:**
- Inner planets: refractory elements (metals, silicates)
- Outer planets: volatiles (ices, gases)
- Gas giants: hydrogen, helium, trace exotics in cores

---

## 6. State of Matter Calculation

Element states are NOT stored — they're calculated from element properties + planet conditions.

### 6.1 Exotic Element Physical Constants

**Density cap: 100 g/cm³.** Real elements max at ~22.6 (osmium). Exotic elements are capped at 100 g/cm³ to keep game math tractable. Neutronium, Strangelet, and other ultra-dense exotics are pinned at this cap — they're *supposed* to be nearly impossible to work with, but a single cubic centimeter shouldn't outmass a starship.

**Null melting/boiling points.** Some exotic elements (Darkmatter, Antimatter, Voidstone, Ascendite) have no conventional phase transitions. These have `null` melting and boiling points. The state-of-matter function returns `"exotic"` for these elements — they exist in a non-conventional state regardless of temperature and pressure.

### 6.2 State Calculation

```python
def get_element_state(element_id: int, planet: PlanetGenome) -> str:
    """Determine physical state of element on planet surface."""
    
    element = PERIODIC_TABLE[element_id]
    
    # Exotic elements with no conventional phase transitions
    if element.melting_point is None or element.boiling_point is None:
        return "exotic"
    
    temp = planet.surface_temp_avg
    pressure = planet.atmospheric_pressure
    
    # Adjust melting/boiling points for pressure
    # (Simplified — real calculation is more complex)
    melting_point = element.melting_point * (pressure ** 0.1)
    boiling_point = element.boiling_point * (pressure ** 0.2)
    
    # Plasma threshold (very high temp)
    plasma_point = boiling_point * 3
    
    if temp < melting_point:
        return "solid"
    elif temp < boiling_point:
        return "liquid"
    elif temp < plasma_point:
        return "gas"
    else:
        return "plasma"
```

---

## 7. Derived Scores

These values are calculated from the genome, not stored (except as cache optimization):

### 7.1 Habitability Score

```python
def calculate_habitability(planet: PlanetGenome) -> int:
    """0-255 habitability score."""
    score = 128  # Start neutral
    
    # Temperature (optimal: 250-320K)
    temp = planet.surface_temp_avg
    if 273 <= temp <= 310:
        score += 40
    elif 250 <= temp <= 320:
        score += 20
    elif temp < 200 or temp > 400:
        score -= 40
    
    # Pressure (optimal: 0.5-2.0 atm)
    pressure = planet.atmospheric_pressure / 1000
    if 0.5 <= pressure <= 2.0:
        score += 30
    elif 0.1 <= pressure <= 5.0:
        score += 10
    elif pressure < 0.01 or pressure > 100:
        score -= 50
    
    # Gravity (optimal: 0.5-1.5g)
    gravity = planet.surface_gravity / 1000
    if 0.5 <= gravity <= 1.5:
        score += 20
    elif 0.1 <= gravity <= 3.0:
        score += 5
    else:
        score -= 30
    
    # Water presence
    if planet.water_coverage > 0:
        score += min(planet.water_coverage // 10, 20)
    
    # Magnetic field (radiation protection)
    if planet.magnetic_field > 0.5:
        score += 15
    elif planet.magnetic_field < 0.1:
        score -= 20
    
    # Atmosphere type bonuses/penalties
    # (oxygen-nitrogen = good, chlorine = bad, etc.)
    
    return max(0, min(255, score))
```

### 7.2 Strategic Value

```python
def calculate_strategic_value(planet: PlanetGenome) -> int:
    """0-65535 strategic value score."""
    value = 0
    
    # Rare element bonuses
    for element_id in range(160):
        if planet.has_element(element_id):
            abundance = planet.get_abundance(element_id)
            accessibility = planet.get_accessibility(element_id)
            rarity = PERIODIC_TABLE[element_id].rarity
            
            element_value = abundance * accessibility * rarity
            value += element_value
    
    # Position bonuses (trade routes, etc.)
    # Calculated separately from network topology
    
    return min(65535, value)
```

---

## 7.3 Star→Planet Physics Formulas

These formulas govern how stellar properties constrain planetary environments. They are deterministic and part of the verification protocol.

**a) Equilibrium temperature:**
```
T_eq = (L × (1 - albedo) / (16π × σ × a²))^0.25
surface_temp = T_eq × greenhouse_factor
```
Where: L = stellar luminosity (from star genome), a = orbital radius (from planet genome), albedo (from planet genome), σ = Stefan-Boltzmann constant (5.67×10⁻⁸ W/m²K⁴), greenhouse_factor (from planet genome, typically 1.0-3.0).

**b) Metallicity → element availability:**
Star metallicity (int16 in genome) sets a ceiling on heavy element availability system-wide. Elements with atomic number above a metallicity-derived threshold have zero abundance on all planets in the system. Low metallicity star = hydrogen/helium dominated, few metals. High metallicity = full periodic table accessible.

**c) Body type probability by spectral class:**
Hardcoded probability tables per star type + orbital position. Inner slots favor rocky, outer favor gas/ice, mid-system slots have belt probability. These tables are versioned constants (see §7.4).

| Star Type | Inner Slots | Mid Slots | Outer Slots |
|-----------|-------------|-----------|-------------|
| O/B | Rocky 60%, Dwarf 30%, Belt 10% | Gas 50%, Ice 30%, Belt 20% | Gas 40%, Ice 40%, Belt 20% |
| A/F | Rocky 70%, Belt 10%, Dwarf 20% | Rocky 30%, Gas 40%, Belt 20%, Ice 10% | Gas 30%, Ice 50%, Belt 15%, Dwarf 5% |
| G | Rocky 80%, Belt 10%, Dwarf 10% | Rocky 20%, Gas 40%, Belt 25%, Ice 15% | Gas 20%, Ice 50%, Belt 20%, Dwarf 10% |
| K | Rocky 75%, Belt 15%, Dwarf 10% | Rocky 25%, Gas 35%, Belt 25%, Ice 15% | Ice 50%, Gas 20%, Belt 20%, Dwarf 10% |
| M | Rocky 70%, Dwarf 20%, Belt 10% | Rocky 30%, Ice 30%, Belt 25%, Dwarf 15% | Ice 60%, Belt 25%, Dwarf 15% |
| WD/NS/BH | Dwarf 50%, Rocky 30%, Belt 20% | Belt 50%, Dwarf 30%, Ice 20% | Belt 60%, Dwarf 30%, Ice 10% |

*These are initial values subject to playtesting. All values are part of the peer verification protocol.*

### 7.4 Peer Validation Principle

**All hardcoded constants are part of the verification protocol.** This includes:
- Body type probability tables (§7.3c)
- Star→planet physics formulas (§7.3a, §7.3b)
- Element physical constants (melting points, boiling points, density)
- Habitability scoring thresholds (§7.1)
- Strategic value calculation (§7.2)
- Orbital slot calculations (§3.2)
- Sub-orbital slot constraints (§9.2)
- Belt/ring caps

Peers re-derive systems from genome and must get **identical results**. Divergent implementations produce different universes and fail verification. Constants must be versioned — protocol version determines which constant table is in effect. This is how honest nodes detect dishonest ones: they independently derive the system and compare.

---

## 8. Genesis Verification Protocol

Star system creation is a multi-step handshake. The new node doesn't just collect entropy — it must prove the result back to every contributor and collect their verification signatures. A system without sufficient verification signatures is considered **unverified** and may be rejected by the network.

### 8.1 Full Bootstrap Handshake

```
Phase 1: Entropy Collection
─────────────────────────────────────────────
New Node ──→ Node A: "I'm bootstrapping, give me entropy"
New Node ──→ Node B: "I'm bootstrapping, give me entropy"
...
New Node ──→ Node J: "I'm bootstrapping, give me entropy"

Each provider returns:
{
    "entropy": <32 bytes>,
    "provider_pubkey": "...",
    "provider_index": 0-9,          // Agreed ordering
    "timestamp": 1234567890,
    "signature": "..."              // Signs: entropy || new_node_pubkey || timestamp
}

Providers store their contribution locally for Phase 2.

Phase 2: Genome Generation
─────────────────────────────────────────────
New Node locally computes:

    entropy_pool = concat(
        provider_0_entropy,     // in agreed index order
        provider_1_entropy,
        ...
        provider_n_entropy
    )

    star_genome = SHAKE256(
        entropy_pool || node_public_key || bootstrap_nonce,
        output_length = 128
    )

Phase 3: Verification Roundtrip
─────────────────────────────────────────────
New Node ──→ Node A: "Here's my genome and all inputs. Verify."
New Node ──→ Node B: "Here's my genome and all inputs. Verify."
...
New Node ──→ Node J: "Here's my genome and all inputs. Verify."

Verification request payload:
{
    "star_genome": <128 bytes>,
    "node_pubkey": "...",
    "bootstrap_nonce": "...",
    "entropy_contributions": [
        {"index": 0, "entropy": <32 bytes>, "provider_pubkey": "..."},
        {"index": 1, "entropy": <32 bytes>, "provider_pubkey": "..."},
        ...
    ]
}

Each provider independently:
1. Confirms their own entropy is present at the correct index
2. Recomputes SHAKE256 from all inputs
3. Verifies the result matches the claimed star_genome
4. If valid → returns a verification signature

Verification signature:
{
    "type": "genesis_verification",
    "star_genome_hash": SHA256(star_genome),  // Fingerprint, not full genome
    "node_pubkey": "...",                      // The new node being verified
    "provider_pubkey": "...",                  // Who is verifying
    "provider_index": 3,                       // Their position in entropy pool
    "verified_at": 1234567890,
    "signature": "..."                         // Ed25519 over all above fields
}

Phase 4: Genesis Certificate
─────────────────────────────────────────────
New node assembles all verification signatures into a Genesis Certificate:

{
    "type": "genesis_certificate",
    "star_genome": <128 bytes>,
    "node_pubkey": "...",
    "bootstrap_nonce": "...",
    "created_at": 1234567890,
    "entropy_providers": [
        {"pubkey": "...", "index": 0},
        {"pubkey": "...", "index": 1},
        ...
    ],
    "verification_signatures": [
        <sig from provider 0>,
        <sig from provider 1>,
        ...
    ],
    "node_signature": "..."         // New node signs the whole certificate
}
```

### 8.2 Verification Thresholds

A Genesis Certificate's strength depends on how many providers verified:

| Verified Signatures | Status | Network Treatment |
|---|---|---|
| 0 | **Invalid** | Rejected — system cannot participate |
| 1-3 | **Weak** | Probationary — limited trading, can't join alliances |
| 4-6 | **Provisional** | Normal participation, slight trust penalty |
| 7-9 | **Verified** | Full network participation |
| 10 | **Fully Verified** | Maximum trust, eligible for governance roles |

**Minimum viable:** At least 4 verification signatures required to participate in the network at all. This prevents a player from bootstrapping with only colluding nodes.

### 8.3 Provider Records

Each entropy provider permanently stores their contribution record:

```
{
    "recipient_pubkey": "...",
    "entropy_provided": <32 bytes>,
    "provider_index": 3,
    "timestamp": 1234567890,
    "genesis_genome_hash": SHA256(star_genome),
    "verification_issued": true,
    "signature": "..."
}
```

This serves multiple purposes:
- **Dispute resolution:** Provider can prove they participated
- **Reputation building:** Verifying other nodes' genesis builds social trust
- **Fraud detection:** If a genome doesn't match stored entropy, the provider can flag it
- **Historical record:** The network can trace any system's lineage

### 8.4 Third-Party Verification

Any node on the network can verify a system at any time:

```python
def verify_genesis_certificate(cert: GenesisCertificate) -> bool:
    """Any node can verify a star system's legitimacy."""
    
    # 1. Verify we have enough signatures
    if len(cert.verification_signatures) < 4:
        return False
    
    # 2. Verify each provider's signature is valid
    for sig in cert.verification_signatures:
        if not ed25519_verify(sig.provider_pubkey, sig.signature, sig.signed_payload):
            return False
    
    # 3. Verify the genome hash matches across all signatures
    genome_hash = sha256(cert.star_genome)
    for sig in cert.verification_signatures:
        if sig.star_genome_hash != genome_hash:
            return False
    
    # 4. Verify the node's own signature over the certificate
    if not ed25519_verify(cert.node_pubkey, cert.node_signature, cert.body):
        return False
    
    # 5. Optionally: recompute genome from entropy
    #    (only possible if entropy values are available,
    #     which they may not be for privacy reasons)
    
    return True
```

### 8.5 Entropy Privacy

**Design choice:** The full entropy values are shared during bootstrap verification but are NOT included in the Genesis Certificate that's published to the network. The certificate only contains:
- The resulting genome
- Provider public keys and indices
- Verification signatures

This means third-party verification checks signatures (cryptographic proof that providers verified the math) without needing to recompute from raw entropy. The raw entropy stays between the new node and its providers.

**Why:** If entropy values were public, anyone could verify by recomputation. But keeping them semi-private means the providers themselves are the trust anchors — their signatures attest they checked the math. This gives providers ongoing relevance in the network's trust graph.

---

## 9. Sub-Orbital Body Derivation (Moons & Rings)

Sub-orbital bodies (moons and rings) derive from their parent planet's genome, following the same consistent derivation pattern used for planets:

### 9.1 Sub-Orbital Hash Generation

```
Sub-Orbital[j] Genome = SHAKE256(
    planet_genome || orbital_index (1 byte),
    output_length = 256 bytes
)
```

Same derivation pattern as planets from stars. The `orbital_index` field is used at all levels. Body type (moon vs ring) is determined by byte 0 (`body_type`) of the resulting genome, constrained by the parent planet's `max_rings` cap (byte 42).

### 9.2 Sub-Orbital Slot Count

Total sub-orbital slots are stored in the planet genome (byte 43, `sub_orbital_slots`) but constrained by planet type:

| Planet Type | Typical Sub-Slots | Max |
|---|---|---|
| Rocky (small) | 0-2 | 3 |
| Rocky (large) | 0-3 | 5 |
| Gas giant | 2-25 | 45 |
| Ice giant | 1-15 | 25 |
| Dwarf planet | 0-1 | 2 |
| Asteroid belt | 0 | 0 |

Within these slots, `max_rings` (byte 42) caps how many can be ring segments. Once the ring cap is hit, remaining slots that hash as ring type are reinterpreted as dwarf moons.

### 9.3 Moon Genome Structure (256 bytes)

| Bytes | Field | Description |
|-------|-------|-------------|
| 0 | body_type | Moon or ring segment |
| 1 | orbital_index | Position in sub-orbital sequence (0 = closest to parent) |
| 2-15 | Physical properties (core) | Mass, radius, gravity, rotation, tidal lock flag |
| 16-23 | Orbital parameters | Lunar Keplerian orbit / ring band geometry (see §9.7) |
| 24-47 | Physical properties (extended) | Reserved future sub-orbital properties |
| 48-79 | Thermal/geological | Surface temp, geological activity, tidal heating, ice coverage |
| 80-95 | Atmospheric | Thin atmosphere composition (if any), pressure |
| 96-203 | Elemental composition | 54 elements × 2 bytes (see §9.4) |
| 204-255 | Additional | Habitability score, anomaly flags, terrain seed, reserved |

### 9.4 Moon Element Table (54 slots)

Moons carry a reduced element table reflecting their simpler composition. The current implementation iterates **54 slots** populated from a curated list of 54 element IDs:

**28 real elements** (atomic numbers in parentheses):
- Rock-forming / lithophile (10): H(1), He(2), C(6), N(7), O(8), Na(11), Mg(12), Al(13), Si(14), P(15)
- Volatile / halide (5): S(16), Cl(17), Ar(18), K(19), Ca(20)
- Transition metals (5): Ti(22), Fe(26), Co(27), Ni(28), Cu(29)
- Other metals & noble (4): Zn(30), Ag(47), Sn(50), Xe(54)
- High-value (4): Au(79), Pb(82), Th(90), U(92)

**26 naturally occurring exotics** (119-160 range, iterated):
Dt(119), Nq(120), Cp(122), Mh(124), Tr(126), Lt(128), Qz(129), Zt(130), To(131), Pl(132), Dm(134), An(135), Nm(138), Xt(139), Bp(140), Hy(144), Sh(146), So(148), Rp(149), Me(150), Ai(152), Pg(154), En(156), Sy(157), Rx(158), Ub(159).

Only exotics that form geologically (crystals, ores, mineral deposits) are eligible. Some engineered / synthesized exotics still appear in this set today.

**Constraint:** A moon cannot have elements its parent planet doesn't. The moon's element table is filtered against the parent planet's composition.

### 9.5 Ring Segment Genome

Ring segments use the same 256-byte genome but with a ring-specific `body_type` flag. Ring genomes encode:
- Particle size distribution, total mass, radial extent
- Composition (mostly ice + rock) with a compact element table
- Rings are compositionally simpler than moons — predominantly H₂O ice, silicates, and trace metals

### 9.6 Key Differences From Planets

- Moons can be tidally locked to their parent (common for close moons)
- Tidal heating from the parent planet drives geological activity (think Io, Europa)
- Moon elements are a subset of parent planet's — a moon can't have elements its planet doesn't
- Gas giant moons are often more interesting than the gas giant itself (ice moons with subsurface oceans, volcanic moons, etc.)
- Moons may have thin atmospheres (Titan, Triton) — the atmospheric bytes support this

### 9.7 Lunar Keplerian Orbits & Ring Band Geometry (`moon_genome[16..24]`, v0.10.0)

Bytes 16–23 were reserved through v0.9.2 and are read additively from v0.10.0 onward. Because `SubOrbitalBodyType::Moon` and `SubOrbitalBodyType::RingSegment` are mutually exclusive variants of the same 256-byte genome (byte 0 + the `max_rings` cap decide which), the same eight bytes cleanly encode **lunar Keplerian orbital parameters** for `Moon` slots and **ring band inner/outer geometry** for `RingSegment` slots — with zero overlap and zero change to any existing hash, score, element, or genesis certificate:

```text
u_rad   = u16_be(moon_genome[16..18]) / 65535.0
u_ecc   = u16_be(moon_genome[18..20]) / 65535.0
u_phase = u16_be(moon_genome[20..22]) / 65536.0
u_omega = u16_be(moon_genome[22..24]) / 65536.0
```

**`Moon` slots (moon_rank = 0-based index among moons of this planet):**

```text
a_m_Rp  = 3.8 + moon_rank*2.4 + moon_rank^1.35 * 0.9 + u_rad*1.1   // parent radii, >= 3.8 R_p
e_m     = round(u_ecc * 0.08, 4)                                    // lunar eccentricity
M_m0    = 2*pi * u_phase                                           // epoch mean anomaly, [0, 2*pi)
omega_m = 2*pi * u_omega                                            // argument of periapsis, [0, 2*pi)

T_m_days = 0.0585745 * (a_m_Rp * R_p)^1.5 / sqrt(max(M_p, 0.0005))
```

The period formula is physical: `0.0585745` Earth days is the circular-orbit period at `1 R_⊕` around `1 M_⊕` (`2π·√(R_⊕³/GM_⊕) = 5060.84 s`), with `R_p` in Earth radii and `M_p` in Earth masses. Real astrophysical periods emerge automatically — Earth's Moon (`a_m_Rp = 60.3`, `R_p = 1.0`, `M_p = 1.0`) lands at ≈ 27.4 days and Io (`a_m_Rp = 5.9`, `R_p = 11.2`, `M_p = 317.8`) at ≈ 1.77 days. The `max(M_p, 0.0005)` floor keeps zero-mass parents finite (no NaN/Inf). Moon positions `(x_Rp, y_Rp)` at time `t` use the exact same fixed 6-iteration Newton-Raphson Kepler solver as planets, with `a = a_m_Rp`, `e = e_m`, period `T_m_days`, `M_m0`, and `omega_m`.

**`RingSegment` slots (ring_rank = 0-based index among ring segments of this planet):**

```text
r_inner_Rp = 1.35 + ring_rank*0.32 + u_rad*0.08          // Roche zone [1.35, 3.20] R_p
r_outer_Rp = r_inner_Rp + 0.14 + u_ecc*0.14
tau        = 0.25 + 0.65*u_phase                          // optical depth
```

Bands are concentric, monotonic, and non-overlapping in `ring_rank` (the `0.32 R_p` rank step dominates the `<= 0.08 R_p` inner jitter), strictly inside the Roche zone `1.35–3.20 R_p`, while every moon sits strictly outside it (`>= 3.8 R_p`). The inner-edge Keplerian rotation period follows the same planetary-mass formula as moons evaluated at `r_inner_Rp`.

Reference implementation: `src/physics/orbits.rs` (`moon_orbital_params`, `moon_orbital_position_2d`, `ring_band_geometry`).

---

## 10. Galactic Coordinates

Every star system has a fixed position in the galaxy, derived deterministically from its genome and the node's public key. The galaxy has a spiral structure — not a random scatter.

### 10.1 Two-Layer Coordinate Derivation

Coordinates are derived in two layers to guarantee uniqueness:

**Layer 1 — Macro-position (from star genome):**
Determines the system's galactic neighborhood: which spiral arm, distance from the core, height above/below the disk. Two systems with different genomes land in different neighborhoods (with overwhelming probability).

**Layer 2 — Micro-offset (from node pubkey):**
A small deterministic offset within the neighborhood. Since Ed25519 public keys are provably unique, final coordinates are provably unique. Two systems in the same neighborhood will have different house numbers.

```
final_position = galactic_position(star_genome) + micro_offset(node_pubkey)
```

### 10.2 Galaxy Shape

The galaxy is a barred spiral with the following parameters:

| Parameter | Value | Description |
|---|---|---|
| Arm count | 4 | Major spiral arms |
| Galaxy radius | 50,000 LY | Edge of habitable disk |
| Core radius | 5,000 LY | Dense central bulge |
| Disk thickness | 1,000 LY | At the edge (thins outward) |
| Core bulge height | 3,000 LY | Thicker near center |
| Arm width | ~3,000 LY | With spread/noise |
| Arm pitch angle | 12° | How tightly wound |

### 10.3 Derivation Algorithm

```python
import math
from hashlib import shake_256

def derive_galactic_position(star_genome: bytes, node_pubkey: bytes) -> tuple:
    """Derive unique 3D galactic coordinates (x, y, z) in light-years.
    
    Layer 1: Macro-position from genome → spiral galaxy distribution
    Layer 2: Micro-offset from pubkey → unique within neighborhood
    """
    
    # === Layer 1: Macro-position from star genome ===
    # Use bytes 48-63 (system_seed) from the genome for positioning
    pos_bytes = star_genome[48:64]
    
    # Extract uniform random values [0, 1) from genome bytes
    # Use 4 bytes each for better precision
    u_radius = int.from_bytes(pos_bytes[0:4], 'big') / 0xFFFFFFFF
    u_angle  = int.from_bytes(pos_bytes[4:8], 'big') / 0xFFFFFFFF
    u_arm    = int.from_bytes(pos_bytes[8:10], 'big') / 0xFFFF
    u_height = int.from_bytes(pos_bytes[10:14], 'big') / 0xFFFFFFFF
    u_jitter = int.from_bytes(pos_bytes[14:16], 'big') / 0xFFFF
    
    # Radius: exponential falloff (more systems near center)
    # Inverse CDF of exponential: r = -scale * ln(1 - u)
    GALAXY_RADIUS = 50000.0     # light-years
    RADIUS_SCALE = 15000.0      # exponential scale parameter
    radius = min(-RADIUS_SCALE * math.log(1.0 - u_radius * 0.999), GALAXY_RADIUS)
    
    # Spiral arm selection (4 arms, evenly spaced at 90°)
    NUM_ARMS = 4
    arm_index = int(u_arm * NUM_ARMS)
    arm_base_angle = (2 * math.pi / NUM_ARMS) * arm_index
    
    # Spiral: angle increases with radius (logarithmic spiral)
    PITCH_ANGLE = math.radians(12)  # how tightly wound
    spiral_angle = arm_base_angle + (radius / GALAXY_RADIUS) * (2 * math.pi / math.tan(PITCH_ANGLE))
    
    # Arm spread: Gaussian-like jitter perpendicular to arm
    # More spread at larger radii
    ARM_WIDTH = 3000.0  # light-years base width
    spread = ARM_WIDTH * (0.5 + 0.5 * radius / GALAXY_RADIUS)
    # Map uniform to approximate Gaussian using Box-Muller-like transform
    angle_jitter = spread * (u_jitter - 0.5) * 2.0 / radius if radius > 100 else 0
    
    # Final angle
    theta = spiral_angle + angle_jitter + (u_angle * 0.3 - 0.15)  # Small additional noise
    
    # Convert polar to Cartesian (x, y)
    macro_x = radius * math.cos(theta)
    macro_y = radius * math.sin(theta)
    
    # Height: thin disk, thicker at center (Gaussian profile)
    DISK_THICKNESS = 1000.0     # at edge
    CORE_BULGE = 3000.0         # at center
    thickness = DISK_THICKNESS + (CORE_BULGE - DISK_THICKNESS) * math.exp(-radius / 8000.0)
    macro_z = thickness * (u_height - 0.5)  # Uniform within thickness for now
    
    # === Layer 2: Micro-offset from pubkey (guarantees uniqueness) ===
    offset_hash = shake_256(node_pubkey).digest(24)  # 24 bytes = 8 per axis
    
    MAX_OFFSET = 50.0  # light-years — small enough to not distort galaxy shape
    dx = (int.from_bytes(offset_hash[0:8], 'big') / 0xFFFFFFFFFFFFFFFF - 0.5) * 2 * MAX_OFFSET
    dy = (int.from_bytes(offset_hash[8:16], 'big') / 0xFFFFFFFFFFFFFFFF - 0.5) * 2 * MAX_OFFSET
    dz = (int.from_bytes(offset_hash[16:24], 'big') / 0xFFFFFFFFFFFFFFFF - 0.5) * 2 * MAX_OFFSET
    
    return (macro_x + dx, macro_y + dy, macro_z + dz)


def distance_ly(pos_a: tuple, pos_b: tuple) -> float:
    """Euclidean distance between two systems in light-years."""
    return math.sqrt(sum((a - b) ** 2 for a, b in zip(pos_a, pos_b)))
```

### 10.4 Coordinate Properties

**Deterministic:** Same genome + same pubkey always produces the same coordinates. Any node can independently compute any system's position.

**Unique:** The micro-offset layer uses the node's Ed25519 public key, which is provably unique. No two systems can occupy the same coordinates.

**Structured:** The macro-position produces a spiral galaxy, not a random scatter. Systems cluster along arms, thin toward the edges, and bulge at the center. The map looks like a real galaxy.

**Verifiable:** Coordinates are part of the genesis certificate. Any node can verify them by recomputing from the genome and pubkey.

### 10.5 Gameplay Implications

**Travel time:** Proportional to `distance_ly(A, B)`. Nearby systems trade cheaply; distant systems require investment to reach.

**Spiral arm corridors:** Systems along the same arm are natural trade partners. Cross-arm travel is expensive (long gaps between arms).

**Core vs rim:** Core systems are closer together (dense, competitive, resource-rich). Rim systems are spread out (isolated, frontier, but less contested).

**Habitable clustering:** Homestar systems require habitable planets, which are more likely around K/G/F-class stars with higher metallicity. These naturally cluster, creating "civilization bands" with dead space (neutron stars, black holes, brown dwarfs) between them.

### 10.6 Scale Reference

| Distance | Meaning | Travel Time (sub-light engine) |
|---|---|---|
| < 10 LY | Immediate neighbors | Minutes |
| 10-100 LY | Local cluster | Hours |
| 100-1,000 LY | Same arm region | Days |
| 1,000-10,000 LY | Same arm, distant | Weeks |
| 10,000-50,000 LY | Cross-arm | Months |
| > 50,000 LY | Opposite side of galaxy | Impractical |

*Travel times vary by engine type. Game clock runs real-time at 1 tick = 1 second, synchronized via built-in NTP. See TIMEKEEPING.md and SPEC.md §6.2 for details.*

---

## 11. Open Questions

1. **Binary star systems:** How do dual stars affect habitable zones and planet generation?

2. ~~**System evolution**~~ **RESOLVED:** Yes, deterministically. All star system behavior (stellar output, geological processes, element decay, resource regeneration, orbital mechanics) is computed via `f(seed, tick) → state`. Stars age, elements decay, geology adds/removes resources — all predictable from the seed. The star system blockchain records only player-caused deviations.

3. **Artificial planets:** Can players construct planets/habitats? Different genome rules?

4. ~~**Element decay**~~ **PARTIALLY RESOLVED:** Yes — element decay (and creation via geological/stellar processes) is part of the deterministic simulation. Unstable elements naturally decay over ticks; this affects resource balances. Whether this requires active *player* maintenance (gameplay mechanic) vs. just happening in the background (simulation detail) is still open.

5. **Cross-system consistency:** How do we ensure the periodic table is identical across all nodes?

6. **Genesis fraud:** What if someone claims false entropy contributions? Dispute resolution?

7. **System development limits:** Pure resource constraint, or hard cap on active worlds? (See NAMING_AND_DEVELOPMENT.md)

8. **Galaxy scale tuning:** Are 50,000 LY radius and 4 arms right? Depends on expected player count — too big = lonely, too small = crowded.

9. **Coordinate precision:** Using f64 gives ~15 significant digits. At 50,000 LY scale that's sub-meter precision. More than enough.

---

## 12. Implementation Notes

### 12.1 Libraries

**Rust:**
```toml
[dependencies]
sha3 = "0.10"       # SHAKE256
ed25519-dalek = "2" # Key operations
```

**TypeScript:**
```json
{
  "dependencies": {
    "js-sha3": "^0.9.0",
    "@noble/ed25519": "^2.0.0"
  }
}
```

### 12.2 Reference Implementation

Canonical implementation modules in `src/`:
- `src/genesis/{mod,star,planet,moon,coordinates}.rs` — Star genome generation, planet/moon/ring derivation, and 3D galactic coordinates
- `src/physics/{elements,formulas}.rs` — 160-element periodic table, 54-slot moon element list, orbital/thermal physics, and state-of-matter calculation
- `src/scoring/mod.rs` — Habitability, resource, strategic, and composite system scoring
- `src/daemon/entropy.rs` — Commit-reveal-verify network entropy exchange and `GenesisCertificate` verification

---

## Appendix A: Complete Element Table

*[To be expanded with full melting points, boiling points, rarity values, and gameplay attributes for all 160 elements]*

---

## Appendix B: Star Class Details

*[To be expanded with detailed stellar evolution paths, lifetime calculations, and planet type probability distributions per star class]*
