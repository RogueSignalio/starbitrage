# Species Creation

*Environmental adaptation + virtue questions = unique species identity*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-03-30

---

## 1. Overview

Species creation happens on a homestar node after genesis, triggered by the first `sb` client connection via the API's `species.*` namespace. The daemon runs headless — all species creation interaction is driven by a gameplay client (e.g., a future 'sb' TUI client) connecting over its JSON-RPC API via Unix socket.

The species profile is shaped by two forces:

- **Environment** — The homeworld's physical properties (gravity, temperature, atmosphere, water, exotic elements) constrain and shape the species' physiology. You don't get to be a fragile butterfly on a 2g world.

- **Virtue Questions** — A series of Ultima IV-style moral dilemmas where two values conflict. The pattern of choices shapes the species' culture, priorities, and starting aptitudes.

The combination produces a species that feels *native* to its world and *distinct* in its values.

---

## 2. Environmental Shaping

The homeworld's properties determine the species' physical profile. These are not choices — they're consequences of where you live.

### 2.1 Physical Traits From Environment

| Factor | Low Range Effect | High Range Effect |
|---|---|---|
| **Gravity** (<0.4g / >0.8g) | Tall, light-boned, graceful. Low carry capacity. | Stocky, dense musculature, heavy-boned. High carry capacity. |
| **Temperature** (<220K / >350K) | Insulation (fur, blubber, subterranean). Cold tolerance. | Heat dissipation (scales, thin, radiator structures). Heat tolerance. |
| **Atmospheric pressure** (<0.5atm / >5atm) | Efficient respiratory system, large lung capacity. | Pressure-tolerant, compact respiratory system. |
| **Water coverage** (<20% / >70%) | Arid-adapted. Water efficiency, burrowing, desert traits. | Aquatic/amphibious traits. Swimming, water breathing, coastal. |
| **Radiation** (near neutron star/WD) | Radiation-hardened biology. DNA repair. | Standard biology. |
| **Exotic elements** (>5 present) | Standard carbon-based biochemistry. | Exotic biochemistry. Unique metabolic pathways, novel materials. |

### 2.2 Derivation

Environmental traits are deterministic from the planet genome — no randomness, no choice. Two players on identical planets would have the same physical baseline.

```python
def derive_physiology(planet: PlanetData) -> Physiology:
    """Derive species physical traits from homeworld properties."""
    
    phys = Physiology()
    
    # Gravity → Body plan
    if planet.surface_gravity < 0.3:
        phys.body_plan = "ethereal"      # Tall, thin, fragile
        phys.strength_mod = -2
        phys.agility_mod = +2
    elif planet.surface_gravity < 0.5:
        phys.body_plan = "gracile"       # Light, lean, nimble
        phys.strength_mod = -1
        phys.agility_mod = +1
    elif planet.surface_gravity < 0.8:
        phys.body_plan = "balanced"      # Human-like proportions
    elif planet.surface_gravity < 1.2:
        phys.body_plan = "robust"        # Stocky, strong
        phys.strength_mod = +1
        phys.agility_mod = -1
    else:
        phys.body_plan = "massive"       # Dense, powerful, slow
        phys.strength_mod = +2
        phys.agility_mod = -2
    
    # Temperature → Integument
    if planet.surface_temp_avg < 220:
        phys.integument = "insulated"    # Fur, blubber, or subterranean
        phys.cold_tolerance = +2
        phys.heat_tolerance = -1
    elif planet.surface_temp_avg < 280:
        phys.integument = "temperate"    # Moderate covering
    elif planet.surface_temp_avg < 350:
        phys.integument = "warm-adapted" # Light, efficient cooling
    else:
        phys.integument = "heat-hardened" # Scales, radiators, reflective
        phys.heat_tolerance = +2
        phys.cold_tolerance = -1
    
    # Atmosphere → Respiration
    if planet.atmospheric_pressure < 0.5:
        phys.respiration = "hyperefficient"  # Big lungs, high O2 extraction
        phys.endurance_mod = +1
    elif planet.atmospheric_pressure > 5.0:
        phys.respiration = "pressurized"     # Compact, pressure-tolerant
        phys.endurance_mod = +1
        phys.vulnerability = "decompression"
    else:
        phys.respiration = "standard"
    
    # Water → Locomotion affinity
    if planet.water_coverage < 50:   # <20% of 255
        phys.habitat = "arid"
        phys.water_efficiency = +2
    elif planet.water_coverage > 180:  # >70% of 255
        phys.habitat = "aquatic"
        phys.swim_speed = +2
    else:
        phys.habitat = "terrestrial"
    
    # Exotic elements → Biochemistry
    exotic_count = sum(1 for e in planet.elements if e.present and e.element_id > 118)
    if exotic_count > 10:
        phys.biochemistry = "exotic"     # Novel metabolic pathways
        phys.exotic_affinity = +2        # Better at using exotic materials
    elif exotic_count > 5:
        phys.biochemistry = "hybrid"     # Some exotic integration
        phys.exotic_affinity = +1
    else:
        phys.biochemistry = "standard"   # Carbon-based, nothing unusual
    
    return phys
```

### 2.3 Physical Traits Summary

A planet with 0.72g, 273K, 1.61atm, 87% water, 0 exotics would produce:

> **Body plan:** Balanced (0.72g — human-like proportions)
> **Integument:** Temperate (273K — moderate covering)
> **Respiration:** Standard (1.61atm — normal)
> **Habitat:** Aquatic (87% water — amphibious traits)
> **Biochemistry:** Standard (0 exotics — carbon-based)

The species looks like: an amphibious, well-proportioned, temperate-climate species. Makes sense for a water world.

---

## 3. Virtue Questions

After environmental traits are set, the player answers a series of moral dilemmas. Each question pits two values against each other. There are no right answers — just tradeoffs.

### 3.1 The Eight Virtues

Inspired by Ultima IV, adapted for spacefaring civilizations. Each virtue maps to a gameplay domain and carries both a bonus and a natural tension with other virtues.

| Virtue | Core Idea | Gameplay Domain | Bonus When High |
|---|---|---|---|
| **Valor** | Courage, willingness to fight | Military / Fleet | Combat strength, aggression |
| **Compassion** | Empathy, helping others | Diplomacy / Alliances | Alliance formation, trust building |
| **Curiosity** | Drive to understand | Research / Exploration | Tech speed, discovery range |
| **Industry** | Will to build | Production / Manufacturing | Build speed, infrastructure |
| **Integrity** | Honesty, keeping your word | Trade / Commerce | Trade reputation, better prices |
| **Cunning** | Cleverness, adaptability | Espionage / Intelligence | Black markets, intel ops |
| **Fortitude** | Resilience, endurance | Defense / Sustainability | Damage resistance, siege survival |
| **Ambition** | Drive to grow | Expansion / Colonization | Colony speed, influence range |

**Natural tensions (dilemma pairs):**

| Pair | The Dilemma |
|---|---|
| Valor vs Compassion | The warship or the rescue ship? |
| Curiosity vs Industry | Explore the unknown or build what you have? |
| Integrity vs Cunning | Play fair or play smart? |
| Fortitude vs Ambition | Protect your home or reach for more? |

### 3.2 Question Format

Each question presents a scenario where two virtues conflict. The player must choose one. Ultima IV used pairs; we use the same mechanic.

There are 8 virtues. A series of questions (tournament bracket style) narrows them down to a dominant virtue and a secondary virtue, which together define the species' cultural profile.

**First Round (4 questions, natural tension pairs):**

---

**Valor vs Compassion:**
*Your colony ship encounters a distressed alien vessel. Scans show they carry a pathogen dangerous to your species. The alien crew will die without help.*

- **Help them.** Risk exposure to save lives. *(Compassion)*
- **Maintain distance.** Your people's safety comes first. *(Valor)*

---

**Curiosity vs Industry:**
*Your colony faces a resource shortage. Scouts report an anomalous signal from a nearby system that could be a new discovery — but the expedition would divert workers from the mines for weeks.*

- **Send the expedition.** That signal could change everything. *(Curiosity)*
- **Keep mining.** The colony needs materials now, not mysteries. *(Industry)*

---

**Integrity vs Cunning:**
*Your trading partner has unknowingly underpriced a rare resource. You could buy their entire stock at the listed price — legally and perfectly within the agreement.*

- **Tell them about the error.** Fair dealing builds lasting partnerships. *(Integrity)*
- **Buy at the listed price.** It's not your job to run their business. *(Cunning)*

---

**Fortitude vs Ambition:**
*Your homeworld is secure but your population is growing. A nearby unclaimed system has rich resources but defending two systems would stretch your fleet thin.*

- **Consolidate.** Strengthen what you have before reaching further. *(Fortitude)*
- **Expand.** Growth is survival; stagnation is slow death. *(Ambition)*

---

**Second Round and Final are drawn from the four winners, using scenario questions appropriate to whichever virtues advance.**

### 3.3 Bracket Structure

```
First Round (natural tension pairs):
  Valor vs Compassion         → Winner A
  Curiosity vs Industry       → Winner B
  Integrity vs Cunning        → Winner C
  Fortitude vs Ambition       → Winner D

Second Round (cross-pair):
  Winner A vs Winner B        → Finalist 1
  Winner C vs Winner D        → Finalist 2

Final:
  Finalist 1 vs Finalist 2   → PRIMARY virtue
  (loser)                     → SECONDARY virtue
```

**7 questions total.** The first round uses the 4 natural tension pairs. Second round and final draw from a pool of scenarios for whichever virtues advance, so every playthrough feels different.

The matchup bracket is fixed (not randomized), ensuring every player faces the same fundamental tensions in round 1. The variety comes from which virtues advance into rounds 2 and 3.

### 3.4 Cultural Archetypes

The primary and secondary virtues combine to form an archetype. Each primary virtue gives **+15%** in its domain. Each secondary gives **+10%**. The primary's opposing domain takes a **-10%** penalty.

**Opposing domains:**
| Virtue | Opposes |
|---|---|
| Valor | Diplomacy |
| Compassion | Military |
| Curiosity | Production |
| Industry | Research |
| Integrity | Espionage |
| Cunning | Commerce reputation |
| Fortitude | Expansion |
| Ambition | Defense |

**Named archetypes (all 56 possible, grouped by primary):**

#### Valor Primary (Military +15%, Diplomacy -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Compassion | **Guardian** | Fights to protect the weak |
| Curiosity | **Pioneer** | Boldly goes where no one has gone |
| Industry | **War Machine** | Builds fleets, projects power |
| Integrity | **Paladin** | Honorable warrior, fights fair |
| Cunning | **Corsair** | Clever and dangerous, pirate king |
| Fortitude | **Bulwark** | Unyielding, unbreakable front line |
| Ambition | **Conqueror** | Military expansionist, takes what they want |

#### Compassion Primary (Diplomacy +15%, Military -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Peacekeeper** | Willing to fight, but only for peace |
| Curiosity | **Healer-Sage** | Seeks knowledge to help others |
| Industry | **Provider** | Builds abundance, shares it freely |
| Integrity | **Diplomat** | Honest broker, trusted mediator |
| Cunning | **Smuggler** | Breaks the rules to help people |
| Fortitude | **Sanctuary** | Safe haven, refugee harbor |
| Ambition | **Evangelist** | Spreads influence through generosity |

#### Curiosity Primary (Research +15%, Production -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Explorer** | Discovers through daring |
| Compassion | **Scholar** | Knowledge for the betterment of all |
| Industry | **Inventor** | Turns discoveries into working tech |
| Integrity | **Chronicler** | Seeks and shares truth openly |
| Cunning | **Spymaster** | Intelligence network, knows everyone's secrets |
| Fortitude | **Archivist** | Preserves knowledge against all threats |
| Ambition | **Vanguard** | Always pushing the frontier |

#### Industry Primary (Production +15%, Research -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Arsenal** | Builds the weapons, wins the wars |
| Compassion | **Breadbasket** | Feeds the sector, everyone's supply line |
| Curiosity | **Forge** | Turns raw ideas into refined products |
| Integrity | **Guildmaster** | Fair trade through quality goods |
| Cunning | **Profiteer** | Builds what sells, corners markets |
| Fortitude | **Citadel** | Dug in, productive, impossible to dislodge |
| Ambition | **Industrialist** | Factory worlds, economic empire |

#### Integrity Primary (Commerce +15%, Espionage -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Marshal** | Enforces agreements with force if needed |
| Compassion | **Mediator** | Everyone trusts them at the table |
| Curiosity | **Sage-Merchant** | Trades in knowledge and goods equally |
| Industry | **Merchant Guild** | Quality goods, fair prices, reliable supply |
| Cunning | **Dealmaker** | Honest but shrewd, always gets the best terms |
| Fortitude | **Steward** | Reliable, enduring, everyone's safe harbor |
| Ambition | **Trade Baron** | Builds commercial empire through trust |

#### Cunning Primary (Espionage +15%, Commerce reputation -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Raider** | Strikes fast, vanishes faster |
| Compassion | **Robin Hood** | Steals from the powerful, gives to the weak |
| Curiosity | **Shadow Broker** | Trades in secrets and information |
| Industry | **Counterfeiter** | Builds knockoffs, undercuts markets |
| Integrity | **Double Agent** | Plays all sides, somehow keeps their word |
| Fortitude | **Survivor** | Endures through cleverness and adaptation |
| Ambition | **Syndicate** | Shadow empire through subterfuge |

#### Fortitude Primary (Defense +15%, Expansion -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Fortress** | You shall not pass |
| Compassion | **Refuge** | Protects everyone, asks nothing in return |
| Curiosity | **Observatory** | Watches everything, ventures nowhere |
| Industry | **Bastion** | Self-sufficient fortress world |
| Integrity | **Warden** | Guards the borders, keeps the peace |
| Cunning | **Bunker** | Survives through preparation and misdirection |
| Ambition | **Hegemon** | Defends aggressively, dominates neighbors |

#### Ambition Primary (Expansion +15%, Defense -10%)
| Secondary | Archetype | Flavor |
|---|---|---|
| Valor | **Empire** | Expands by force, rules by might |
| Compassion | **Federation** | Grows through inclusion and mutual benefit |
| Curiosity | **Trailblazer** | Expands into the unknown |
| Industry | **Colony Engine** | Settles everything, builds everywhere |
| Integrity | **Commonwealth** | Grows through fair dealing and open borders |
| Cunning | **Infiltrator** | Expands through influence, not invasion |
| Fortitude | **Juggernaut** | Slow but unstoppable expansion |

---

## 4. Combined Profile

The species' full identity is the intersection of environment and culture:

```
SPECIES PROFILE: Pelagic Scholars
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

Homeworld: Planet [2] Rocky (small)
  0.72g | 273K | 1.61atm | 87% water | 0 exotics

Physiology (from environment):
  Body plan:     Balanced (0.72g)
  Integument:    Temperate (273K)
  Respiration:   Standard (1.61atm)
  Habitat:       Aquatic (87% water → swim +2)
  Biochemistry:  Standard (0 exotics)

Culture (from virtue questions):
  Primary:       Curiosity → Scholar (research +15%)
  Secondary:     Compassion        (diplomacy +10%)
  Archetype:     Scholar
  Penalty:       Production -10%

Starting Aptitudes:
  Research:      ████████████████░░░░  85%  (+15% Curiosity)
  Diplomacy:     █████████████░░░░░░░  70%  (+10% Compassion)
  Trade:         ██████████░░░░░░░░░░  50%
  Military:      ██████████░░░░░░░░░░  50%
  Expansion:     ██████████░░░░░░░░░░  50%
  Defense:       ██████████░░░░░░░░░░  50%
  Espionage:     ██████████░░░░░░░░░░  50%
  Production:    ████████░░░░░░░░░░░░  40%  (-10% Curiosity)
```

---

## 5. Determinism and Verification

- **Physical traits:** Fully deterministic from planet genome. Any node can verify.
- **Virtue answers:** Stored in the genesis certificate as a 7-bit vector (one bit per question). Deterministic mapping from answers to cultural profile. Any node can verify.
- **Combined profile:** Deterministic from (planet genome + virtue vector). No hidden state.
- **Species key:** Deterministically derived from (star_genome + node_pubkey + virtue_vector) via HKDF. The species keypair — the player's galactic identity — is a cryptographic consequence of their star system and cultural choices. See SPEC.md §7.4 for the full derivation.

The virtue questions themselves (which pairings, which scenarios) are determined by a seed derived from the player's pubkey, so different players see different orderings — but the mapping from answers to profile is fixed and verifiable.

**The virtue vector is an input to species key derivation.** This means a player's cultural identity (their answers to the virtue questions) is permanently baked into their cryptographic identity. Two players with the same star system but different virtue answers would produce different species keys. The species key proves not just *where* you're from, but *who* you are.

---

## 6. Open Questions

1. **Number of questions:** 7 (bracket) feels right. Too few = not enough differentiation. Too many = tedious. Could also do round-robin (more questions, finer gradients).

2. **Replayability:** Should players be able to re-answer virtue questions (before genesis is finalized)? Or are they locked in like the system choice?

3. **Species naming:** Player-chosen name + auto-generated descriptor (e.g., "Aquatic Scholars of Pelagia")? Or fully player-chosen?

4. **Hybrid environments:** Some planets have mixed conditions (hot but aquatic, low-g but thick atmosphere). The trait system handles this naturally, but some combinations might produce weird species. Feature or bug?

5. **Exotic biochemistry gameplay:** Species with exotic biochemistry could have unique crafting recipes, special resources, or environmental advantages. How deep does this go?

6. **Evolution:** Can species traits change over time? Or are they permanent from genesis? Some games allow gradual adaptation.

7. **Multiple homeworlds:** If a species colonizes a very different planet, do colonists adapt over generations? Or is the species profile fixed?

8. **Question pool depth:** Each virtue pair needs multiple scenario variants so repeat players don't memorize the "right" answer. How many scenarios per pair? 3-5 feels right.

9. **Second/third round scenarios:** These involve non-natural pairings (e.g., Compassion vs Integrity). Need scenarios for all 28 possible pairings, or at least the 16 that can occur in rounds 2-3. Some pairings are harder to write compelling dilemmas for.
