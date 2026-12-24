# Combat Systems

*Weapons, shields, and the kinetic/energy metagame*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-04-08

---

## 1. Overview

Combat uses **deterministic instant resolution** (see SPEC.md §6.3). The outcome is entirely determined by preparation — ship loadout, tech tier, and environmental factors. This document covers the weapons vs. shields interaction model that drives the combat metagame.

### 1.1 Core Principle

Two weapon families (kinetic, energy) oppose a spectrum of shield types. No single defense is optimal against everything. The "best" loadout depends on what your opponent is running — creating a strategic metagame around intelligence, adaptation, and regional meta-awareness.

---

## 2. Weapon Families (MVP)

### 2.1 Kinetic Weapons

Physical projectiles — railgun slugs, guided torpedoes, relativistic kill vehicles. Damage comes from mass and velocity.

**Strengths:**
- Highly effective against unshielded or lightly-armored targets
- Ammunition is manufacturable from common elements (tungsten, iron, etc.)
- No power drain during firing (energy stored in projectile acceleration)

**Weaknesses:**
- Deflectable by magnetic/gravitational shields
- Finite ammunition (must be resupplied)
- Slower projectiles can be intercepted by point defense

**Tech tree:** See TECH_TREES.md §2.2 (Tier 1–4, from Railgun to Nova Bomb)

### 2.2 Energy Weapons

Directed energy — lasers, particle beams, plasma bolts. Damage comes from thermal/electromagnetic transfer.

**Strengths:**
- Highly effective against physical armor and hull plating
- No ammunition — limited only by power supply
- Near-instant at combat range (speed of light or near it)

**Weaknesses:**
- Can be absorbed or redirected by energy-tuned shields
- Heavy power draw — competes with shields and propulsion for reactor output
- Effectiveness degrades with range (beam diffusion)

**Tech tree:** See TECH_TREES.md §2.3 (Tier 1–4, from Pulse Laser to Stellar Lens)

---

## 3. Shield & Defense Spectrum

Shields exist on a spectrum between kinetic defense and energy defense. The key tradeoff: specialization is cheap but vulnerable; generalization is expensive but robust.

### 3.1 The Weapons ↔ Shields Grid

| Shield Type | vs. Kinetic | vs. Energy | Cost / Complexity | Tech Tier |
|---|---|---|---|---|
| Hull Plating | ★★★ | ★★ | Low | 1 |
| Deflector Screen | ★★ | ★★★ | Low | 1 |
| Ablative Armor | ★★★★ | ★★ | Medium | 2 |
| Phase Shield | ★★ | ★★★★ | Medium | 2 |
| Kinetic Barrier | ★★★★★ | ★ | Medium | 3 |
| Adaptive Shield | ★★★ | ★★★ | High | 3 |
| Fortress Shield | ★★★★ | ★★★★ | Very High | 4 |

**Reading the grid:**
- **Kinetic-specialized attacker** (railguns, torpedoes) → strong against Phase Shield users, weak against Kinetic Barrier users
- **Energy-specialized attacker** (lasers, particle beams) → strong against Ablative Armor users, weak against Phase Shield users
- **Adaptive Shield** covers both axes at ★★★ — adequate but not dominant against either. More expensive to research, build, and power. The "safe but costly" choice.
- **Fortress Shield** is the late-game endcap — strong against both but requires enormous power output and rare materials. Not practical on small ships.

### 3.2 The Metagame

The grid creates a natural rock-paper-scissors dynamic at the regional level:

1. **Region runs mostly energy weapons** → smart players fit Ablative Armor (cheap, effective) → energy weapon users suffer → kinetic weapons become more popular
2. **Kinetic weapons dominate** → Phase Shields become optimal → which opens vulnerability to energy weapons again
3. **Adaptive Shields** break the cycle but at higher cost — fewer ships or thinner elsewhere in the build

**Intelligence drives the meta.** Knowing what weapons your neighbors use is as valuable as having better weapons. This ties into the Sensors & Communications tech tree and the data economy (see DATA_ECONOMY.md).

### 3.3 Mixed Loadouts

Ships can mount both weapon families and multiple shield types, subject to:
- **Power budget:** Weapons and shields compete for reactor output
- **Slot limits:** Ships have finite hardpoints (weapon mounts) and defense slots
- **Weight/mass:** Kinetic ammo has physical mass; more ammo = slower ship

A balanced loadout (some kinetic, some energy, Adaptive Shield) is jack-of-all-trades — effective against anything but dominant against nothing. Min-maxed specialist builds are riskier but more lethal in the right matchup.

---

## 4. Combat Resolution

Combat is resolved via the deterministic function:

```
f(attacker_stats, defender_stats, environment, nonce) → outcome
```

### 4.1 Inputs

- **Attacker stats:** Ship class, weapon loadout (type, tier, quantity), ammo count, power allocation, crew/AI bonuses
- **Defender stats:** Ship class, shield loadout (type, tier), hull integrity, power allocation, point defense capability
- **Environment:** Local star system conditions (nebula interference, gravity wells, radiation — derived from the system genome)
- **Nonce:** Random factor provided by a third-party arbitrator node via commit-reveal scheme

### 4.2 Weapon vs. Shield Effectiveness

Each weapon type has an **effectiveness multiplier** against each shield type:

```
damage = base_damage × tier_modifier × effectiveness[weapon_type][shield_type] × environment_factor × nonce_variance
```

The effectiveness matrix is the numerical version of the grid above:

| | Hull Plating | Deflector | Ablative | Phase | Kinetic Barrier | Adaptive | Fortress |
|---|---|---|---|---|---|---|---|
| **Kinetic** | 0.7 | 0.8 | 0.4 | 1.2 | 0.2 | 0.7 | 0.4 |
| **Energy** | 1.2 | 0.7 | 1.2 | 0.4 | 1.4 | 0.7 | 0.4 |

Values < 1.0 = shield is effective against that weapon type.
Values > 1.0 = shield is weak against that weapon type.

*Exact values subject to playtesting and balance iteration.*

### 4.3 Defender Offline

The defender does not need to be online for combat to resolve. Their ship fights based on its on-chain loadout and a default power allocation strategy. Players can set standing orders for power allocation priority (e.g., "shields first, then weapons, then propulsion").

---

## 5. Ship Computer & Data Capture

Ships accumulate data during their operational lifetime — plans acquired, systems scanned, trade routes mapped. This data persists on the ship's computer systems.

### 5.1 Data Capture on Ship Defeat

When a ship is captured (not destroyed), the victor can attempt to download data from the defeated ship's computer. What they get depends on the ship's **Computer tier**:

| Computer Tier | Behavior on Capture | Effect |
|---|---|---|
| **Basic (Tier 1)** | Unerasable storage | All data freely downloadable. No defense. |
| **Secure (Tier 2)** | Erasable on command | Captain can initiate wipe — but only if they have time before capture completes. Instant capture (overwhelming force) = no wipe opportunity. |
| **Encrypted (Tier 3)** | Encrypted at rest | Captor needs decryption capability or brute-force time. Data not immediately usable. |
| **Compartmented (Tier 4+)** | Selective purge + decoy data | Auto-purge on capture trigger. Can plant false plans to poison enemy research. |

### 5.2 Veteran Ship Value

A ship that has been operating for months accumulates a data library: plans encountered, scan data from visited systems, trade partner information. Capturing a veteran ship can be an intelligence windfall — potentially dozens of plans the captor doesn't have.

This makes old ships strategically valuable beyond their combat capability. Raiders may target veteran ships specifically for their data, not their cargo.

### 5.3 Computer Tech Tree

See TECH_TREES.md §2.8 (Sensors & Communications) for the base tree. Ship computer tiers are a branch within the Electronics/Computing domain:

```
SHIP COMPUTER TREE

Tier 1: Basic Computer
└── Unerasable storage, basic nav, manual targeting

Tier 2: Secure Computer
├── requires: Basic Computer + Electronics Fab
└── Erasable storage, automated targeting, basic encryption

Tier 3: Encrypted Computer
├── requires: Secure Computer + Cybrium
└── Full disk encryption, secure comms, data compartments

Tier 4: Tactical Computer
├── requires: Encrypted Computer + Sensorium + Aionium
└── Auto-purge on capture, decoy data generation, predictive targeting
```

---

## 6. Future Considerations (Post-MVP)

These are acknowledged design directions that are explicitly **not in MVP scope**:

- **Additional weapon families:** Biological weapons, EMP/electronic warfare, gravity-based weapons (from wormhole tech). These would add a third axis to the weapons grid and force new shield research.
- **Comms interception/blocking/encryption** as combat warfare dimensions
- **Infiltration and data removal attacks** (cyber warfare on enemy ships/ports)
- **Plan quality tiers** — plans from more advanced civilizations could carry higher research boost values
- **Counter-tech depth** — deeper counter-relationships beyond the 2-axis kinetic/energy model

---

## 7. Open Questions

1. **Capture vs. destroy calculus:** What determines whether a defeated ship is captured (data accessible) vs. destroyed (wreckage only)? Weapon type? Attacker choice? Damage threshold?

2. **Power allocation granularity:** How fine-grained is the power split between weapons, shields, and propulsion? Percentage sliders? Discrete presets?

3. **Fleet combat:** How does multi-ship combat resolve? Sequential 1v1s? Simultaneous resolution with targeting priority? Focus fire mechanics?

4. **Retreat mechanics:** When can a ship disengage from combat? After how many rounds? Does the losing side get a retreat window?

5. **Boarding actions:** Ship capture implies boarding. Is this abstracted (capture = download complete) or is there a boarding combat sub-system?
