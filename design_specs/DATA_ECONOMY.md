# Data Economy

*Plans, research boosts, and the intragalactic data market*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-04-08

---

## 1. Overview

Technology plans are **data** — infinitely copyable once acquired, transmitted via communications networks, and tradeable independently of physical goods. This creates a parallel economy alongside the physical goods economy that operates through trading ports.

### 1.1 Two Parallel Economies

| | Physical Goods | Data / Plans |
|---|---|---|
| **Medium** | Ships carry cargo between ports | Transmitted via comms network |
| **Location** | Trading ports (location-bound) | Intragalactic data market (network-bound) |
| **Scarcity** | Physical — one unit per unit | Artificial — data is copyable; once you have it, selling doesn't remove it from your library |
| **Gatekeeping** | Port proximity + transport capability | Communications infrastructure (tech + power) |
| **Markets** | Legitimate ports + black market ports | Legitimate data market + black data market |

---

## 2. Tech Plans as Data

### 2.1 Plan Properties

Every tech plan (see TECH_TREES.md §1.2) is a data object:

```
TechPlan {
    id: hash                    // Unique identifier
    domain: TechDomain          // Which tech tree
    tier: 1-6                   // Complexity level
    name: String                // Human-readable name
    prerequisites: [plan_id]    // Required abilities
    research_boost: f32         // 0.0-1.0, how much this helps research
    ...
}
```

### 2.2 Plan Permanence

Once a plan enters your library, it is permanent. You cannot lose it (unless your homeworld is destroyed — see catastrophic loss rules). Selling or sharing a plan gives the buyer a copy; you retain the original.

**Implications:**
- Plans appreciate in value to the SELLER over time — more copies sold = more profit, zero marginal cost
- Plans depreciate in value to the BUYER over time — the more copies in circulation, the less competitive advantage
- First-mover advantage matters: being the first to sell a rare plan commands premium pricing

### 2.3 Plan Secrecy

A species that researches or acquires a plan can choose to:
- **Keep it private** — competitive advantage through exclusivity
- **Sell it on the legitimate market** — profit from wide distribution
- **Sell it on the black market** — profit while maintaining deniability
- **Share it with allies** — strengthen alliance tech base

Once sold, you cannot control redistribution. The buyer can resell. This is a feature, not a bug — it mirrors real information economics.

---

## 3. Plans and the Tech Tree

### 3.1 Ability vs. Plans

Two resources govern what a species can build:

| | Ability | Plans |
|---|---|---|
| **What it is** | A tech tree node that has been researched/unlocked | A specific blueprint for a specific item |
| **How acquired** | Cumulative research investment (time + resources) | Research, purchase, theft, reverse engineering |
| **What it grants** | Permission to USE plans at that tier/domain | Knowledge of HOW to build a specific item |
| **Analogy** | Having a PhD in physics | Having the blueprints for a fusion reactor |

**You need BOTH to build something.** Plans without ability = unusable blueprints you can't understand yet. Ability without plans = theoretical knowledge with no specific design to build.

### 3.2 Research Boost from Plans

Acquiring plans for a tech tree node **accelerates your research toward that node's ability**.

**Key rules:**
- Boost applies **from the time of acquisition forward only** — it cannot retroactively credit past research
- Boost applies **strictly to the related tech tree node** — Tier 3 Railgun plans only boost the Tier 3 Kinetic Weapons node, not Tier 2 or Tier 4
- Boost is proportional to the plan's `research_boost` value

### 3.3 Boost Values by Acquisition Method

| Acquisition Method | Typical Boost Range | Rationale |
|---|---|---|
| **Purchased plans** (complete, documented) | 40–60% | Full documentation, verified correct |
| **Stolen plans** (espionage) | 30–50% | May be incomplete, no supporting context |
| **Reverse-engineered plans** | 15–30% | Working backward from artifact, gaps in understanding |
| **Archaeological plans** | 10–40% (varies wildly) | Ancient tech may be poorly understood or brilliant |

### 3.4 Stacking and Diminishing Returns

Multiple sources of plans for the same tech tree node stack with **diminishing returns**:

```
effective_boost = first_plan_boost + (second_plan_boost × 0.5) + (third_plan_boost × 0.25) + ...
```

Each additional source of the same plans adds half the marginal value of the previous one. This prevents the degenerate case of buying 10 copies of the same plans to skip the tree entirely.

**Example:** A player acquires Tier 3 Railgun plans from three sources:
- Reverse engineered (20% boost): **20%** total
- Purchased from trader (50% boost): 50% × 0.5 = **25%** additional → 45% total
- Stolen via espionage (40% boost): 40% × 0.25 = **10%** additional → 55% total

They've cut 55% off their remaining Tier 3 Kinetic Weapons research time (applied from when each plan was acquired, not retroactively).

### 3.5 Plan-Derived Research Speed

The research boost reduces **remaining** research time, not total:

```
if player acquires plan at 60% through research:
    remaining = 40%
    boosted_remaining = remaining × (1.0 - plan_boost)
    
    // With a 50% boost plan:
    boosted_remaining = 0.40 × 0.50 = 0.20
    // Player is now effectively at 80% completion
```

This means plans acquired later in the research process are less impactful in absolute terms (but still proportionally valuable for the remaining work).

---

## 4. The Intragalactic Data Market

### 4.1 Communications Infrastructure Requirement

Access to the data market requires **communications infrastructure**, which is gated by both the Comms tech tree (TECH_TREES.md §2.8) and power production capacity.

**Comms range is a function of comms tech × available power.** Higher-tier comms equipment can reach farther, but each tier also demands more power to operate at range.

| Comms + Power Level | Market Access |
|---|---|
| Radio Comms + Basic Power | Local system only (face-to-face trade) |
| FTL Comm Relay + Fusion | Regional data market (nearby star systems) |
| Quantum Entangled Comm + Advanced Power | Sector-wide data market |
| Galaxy Net + High Power | Full galactic data market |

**Early game progression:**
1. Plans only from local research, combat loot, and face-to-face trade with visitors
2. FTL comms connects you to regional markets — suddenly you can buy plans from dozens of species
3. Quantum comms opens sector-wide access — hundreds of species, competitive pricing
4. Galaxy Net gives full galactic reach — every listed plan available, but also full competition

### 4.2 Legitimate Data Market

The public, identified market for technology plans.

**Properties:**
- **Identified sellers:** Species identity is attached to listings. Reputation matters.
- **Reputation system:** Sellers build trust through successful transactions. Higher reputation = premium pricing justified.
- **Public listings:** Anyone with comms access can browse. Pricing is visible.
- **Contract enforcement:** Legitimate market transactions are recorded on-chain. Disputes are arbitrable.

**What's traded:**
- Tech plans (the primary commodity)
- Star system scan data (geological surveys, resource maps)
- Navigation data (safe routes, hazard maps)
- Economic intelligence (trade volume data, pricing trends — if you choose to sell it)

### 4.3 Black Data Market

The anonymous, underground market. Operates on the same comms infrastructure but through encrypted channels.

**Properties:**
- **Anonymous or pseudonymous:** Sellers can list without revealing their species identity, or adopt a handle to build black market reputation separately from their legitimate identity.
- **No formal contract enforcement:** If you get scammed, no recourse. Reputation (via handles) provides some social enforcement.
- **Hidden listings:** Not browsable from the legitimate market interface.
- **Higher risk, potentially higher reward:** Stolen plans, restricted tech, intelligence about other players.

**What's traded:**
- Stolen plans (espionage loot)
- Restricted tech (plans with diplomatic consequences if traced back)
- Player intelligence (ship loadouts, fleet positions, defense configurations)
- Decoy/poisoned plans (buyer beware)

### 4.4 Pricing Dynamics

Plan pricing is driven by natural information economics:

- **Rarity:** Plans that few species have researched command high prices
- **Tier:** Higher-tier plans are inherently more valuable (larger research time savings)
- **Buyer's tech gap:** Tier 3 plans are worth a fortune to a Tier 1 species (saves months) but nearly worthless to someone already at Tier 3
- **Circulation:** As more copies enter the market, prices drop. First-to-market advantage is real.
- **Domain demand:** Plans in domains that many species are weak in (due to species traits) command premium

**Natural trade pressure:** Every species is strong in 2–3 tech domains and weak in others (see TECH_TREES.md §3). This means every species has plans that are cheap to them (researched easily) but valuable to others — and needs plans that are expensive for them but cheap for species with different strengths. Classic comparative advantage.

---

## 5. Data on Ships

### 5.1 Ship Data Libraries

Ships accumulate data during their operational lifetime:
- Plans the captain has loaded for field use
- Scan data from systems visited
- Trade records and route information
- Communications logs

This data **persists on the ship's computer** and is subject to capture if the ship is defeated (see COMBAT_SYSTEMS.md §5).

### 5.2 Data Transmission

When a ship acquires new data (e.g., reverse-engineers a captured plan, completes a system scan), it can transmit that data home via the comms network — subject to the species' comms infrastructure capability and range.

**Data acquired in the field is automatically added to the species' library upon transmission.** There is no need to physically return the data to the homeworld.

### 5.3 Data Persistence Decision

Data acquired by a ship **remains on the ship** even after being transmitted home. Ships do not auto-delete data after transmission.

**Rationale:** This creates strategic depth:
- A veteran ship that has been operating for months is a floating library — potentially containing dozens of plans, detailed scan data, and trade intelligence
- Capturing such a ship is a major intelligence windfall (see COMBAT_SYSTEMS.md §5.1)
- Players must make tactical decisions about which ships to send into dangerous space, knowing that capture means data loss to the enemy
- The Computer tech tree (COMBAT_SYSTEMS.md §5.3) provides progressive defense against data capture

### 5.4 No Data Deletion (MVP)

For MVP, data on ships cannot be selectively deleted or purged. The Computer tech tree provides defensive measures (encryption, auto-purge on capture) but not proactive data management.

**Post-MVP consideration:** Manual data management (choose what to carry on a mission) and field-erasure capabilities could be added as Computer tech tree extensions.

---

## 6. Future Considerations (Post-MVP)

- **Comms interception:** Intercepting data transmissions in transit (signals intelligence)
- **Comms blocking/jamming:** Preventing enemy transmissions during combat or blockade
- **Comms encryption tiers:** Graduated encryption that must be broken to intercept
- **Infiltration attacks:** Cyber warfare — remotely accessing enemy ship/port data
- **Data exclusivity contracts:** Social/reputation-enforced agreements not to redistribute plans
- **Plan quality tiers:** Plans from more advanced civilizations carry higher research boost values
- **Data decay:** Outdated scan data becomes less valuable over time as systems evolve

---

## 7. Open Questions

1. **Market fees:** Does the legitimate data market charge transaction fees? Flat fee, percentage, or free? Fees could fund market infrastructure.

2. **Market search:** How do buyers find plans they need? Category browsing? Search by tech tree node? Wanted/bounty boards?

3. **Bulk data pricing:** Is there a discount for buying a species' entire plan library vs. individual plans?

4. **Data market governance:** Who runs the legitimate market? Is it a protocol-level feature (decentralized) or do players build and operate market nodes?

5. **Transmission bandwidth:** Is there a limit on how much data can be transmitted per tick? Or is data transfer effectively instant once you have the comms capability?

6. **Black market discovery:** How do new players find the black market? Word of mouth? Specific comms tech unlocks it? Reputation-gated access?
