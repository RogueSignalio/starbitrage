# Timekeeping & Game Clock

*Design document for decentralized time synchronization in Starbitrage*

**Version:** 0.1 (Draft)
**Last Updated:** 2026-03-30

---

## 1. The Problem

System clocks are untrustworthy:

- Players can set their clock forward/backward to cheat timestamps
- Clock drift varies wildly across consumer hardware (seconds to minutes)
- NTP service may not be running, misconfigured, or using bad upstream servers
- Virtualized environments and containers often have degraded clock accuracy
- A malicious player could fake timestamps on trades, combat commitments, resource generation, and genesis certificates

**Every game mechanic that involves time is vulnerable if we trust system clocks.**

Affected systems:
- Trade timestamps (who offered first?)
- Combat commit-reveal timing windows
- Resource generation rates (VRF ticks)
- Genesis certificate timestamps
- Cooldown timers (build, travel, respawn)
- Provider eligibility (7-day age requirement)
- Network event ordering

---

## 2. Built-in NTP

Every node runs its own NTP implementation — both client and server. No dependency on the host system's clock configuration.

### 2.1 NTP Client

Each node maintains time synchronization by querying multiple sources:

```
Time Sources (queried in parallel):
──────────────────────────────────

1. Public NTP pools (bootstrap / external reference)
   - pool.ntp.org stratum 2-3 servers
   - Multiple geographically distributed servers
   - Used as ground truth anchor

2. Peer nodes (game network time)
   - Every connected peer is an NTP server
   - Peer time is weighted by trust and connection quality
   - Forms a mesh of time references within the game

3. Local hardware clock
   - Monotonic clock for interval measurement
   - RTC as fallback only
```

### 2.2 NTP Server

Every node simultaneously serves time to peers:

```
Incoming NTP request from Peer B:
──────────────────────────────────

1. Node A receives request, records arrival timestamp (T2)
2. Node A records its current game clock time
3. Node A sends response with:
   - T1: Peer B's original send timestamp (from request)
   - T2: When Node A received the request
   - T3: When Node A sends the response
   - Node A's current stratum level
   - Node A's estimated accuracy (±ms)
4. Peer B records receive timestamp (T4)
5. Peer B calculates offset and round-trip delay:

   offset = ((T2 - T1) + (T3 - T4)) / 2
   delay  = (T4 - T1) - (T3 - T2)
```

### 2.3 Stratum Model

The game network forms its own stratum hierarchy:

| Stratum | Source | Accuracy |
|---|---|---|
| 0 | External NTP (pool.ntp.org) | Reference — not a game node |
| 1 | Game nodes synced directly to external NTP | ±10ms |
| 2 | Game nodes synced to stratum 1 game nodes | ±25ms |
| 3 | Game nodes synced to stratum 2 game nodes | ±50ms |
| 4+ | Deeper peers | ±100ms+ |

**Nodes prefer lower-stratum peers for synchronization but accept higher stratum as fallback.**

A node's stratum is dynamic — it climbs if external NTP becomes unreachable and descends when connectivity is restored.

---

## 3. Game Clock

The game clock is NOT wall-clock time. It's a logical clock anchored to real time but with game-specific properties.

### 3.1 Game Clock Definition

```
Game Time = NTP-synchronized UTC + game epoch offset

Game Epoch: 2026-01-01T00:00:00Z (or whenever the galaxy launches)
Game Tick:  1 tick = 1 real second (1:1 time ratio)
```

**Why 1:1?** The game is persistent and always-on. Players need to reason about real durations — "this build takes 2 hours" means 2 real hours. Accelerated time creates confusing UX for a game that runs 24/7.

### 3.2 Game Tick Counter

Internally, time is tracked as a monotonically increasing tick counter:

```
game_tick = floor((current_ntp_time - game_epoch) / tick_duration)
```

All game events reference ticks, not wall-clock timestamps:

```
{
    "type": "trade_offer",
    "game_tick": 7891234,          // When the offer was made
    "expiry_tick": 7891834,        // Offer expires in 600 ticks (10 min)
    ...
}
```

**Benefits:**
- Immune to timezone confusion
- Monotonically increasing — no ambiguity from DST, leap seconds, etc.
- Easy interval math: `duration = end_tick - start_tick`
- All nodes agree on what tick it is (within sync tolerance)

### 3.3 Tick Tolerance

Nodes won't perfectly agree on the current tick. The network defines acceptable tolerance:

```
TICK_TOLERANCE = 5 seconds (5 ticks)

Two nodes agree on time if:
  abs(node_a.current_tick - node_b.current_tick) <= TICK_TOLERANCE
```

**Events with timestamps outside tolerance are rejected:**
- A trade offer stamped 10 seconds in the future → rejected
- A combat move stamped 30 seconds in the past → rejected
- A resource claim with a tick from yesterday → rejected

### 3.4 Monotonic Enforcement

The game clock must never go backwards on a given node:

```python
class GameClock:
    def __init__(self):
        self.last_tick = 0
        self.ntp_offset = 0
    
    def current_tick(self) -> int:
        """Returns current game tick. Never goes backwards."""
        raw_tick = self._compute_tick_from_ntp()
        
        # Monotonic enforcement
        if raw_tick <= self.last_tick:
            # NTP adjustment moved us backwards — hold steady
            self.last_tick += 1  # Advance by minimum 1
            return self.last_tick
        
        self.last_tick = raw_tick
        return raw_tick
    
    def _compute_tick_from_ntp(self) -> int:
        monotonic_now = time.monotonic_ns()
        ntp_adjusted = monotonic_now + self.ntp_offset
        return int((ntp_adjusted - GAME_EPOCH_NS) // TICK_DURATION_NS)
```

---

## 4. Time-Based Anti-Cheat

### 4.1 Clock Manipulation Detection

Peers monitor each other's reported time:

```
Detection methods:
──────────────────

1. NTP response consistency
   - If a node's NTP responses show large offset from consensus → flag
   - Threshold: > 10 seconds from network median → warning
   - Threshold: > 60 seconds → reject as time-manipulating

2. Event timestamp consistency
   - Trade offers should have increasing ticks
   - If a node's events show non-monotonic ticks → flag
   - If events arrive with future timestamps → reject

3. Round-trip sanity
   - NTP round-trip delay should be consistent with network latency
   - Suspiciously low delay (forged timestamps) → flag
   - Suspiciously asymmetric delay → investigate
```

### 4.2 Time Cheating Scenarios

| Attack | Detection | Response |
|---|---|---|
| Clock set forward (future timestamps) | Peer NTP checks, tick tolerance | Events rejected, node warned |
| Clock set backward (replay old events) | Monotonic tick enforcement | Events rejected |
| Selective time (fast for resource gen) | Resource generation is VRF-based, not time-based — but VRF *ticks* are time-gated | Tick rate monitored by peers |
| NTP response spoofing | Multiple NTP sources, median filtering | Outlier responses discarded |
| Stalling clock (delay commitment reveals) | Combat has hard tick deadlines | Forfeit on timeout |

### 4.3 Trusted Time Assertions

For critical game events, nodes can request **time witnesses**:

```
Time Witness Request:
─────────────────────

Node A wants to timestamp a critical event (e.g., combat outcome).

1. Node A broadcasts: "I claim event X happened at tick T"
2. 3+ connected peers respond with:
   {
       "event_hash": SHA256(event),
       "claimed_tick": T,
       "witness_tick": <their current tick>,
       "delta": abs(T - witness_tick),
       "accepted": delta <= TICK_TOLERANCE,
       "witness_signature": "..."
   }
3. Event is stored with witness attestations
4. Disputes can be resolved by checking witness signatures
```

---

## 5. Time Synchronization Protocol

### 5.1 Startup Sync

When a node comes online:

```
1. Query 4+ public NTP servers (pool.ntp.org)
   - Use median offset (discard outliers)
   - Establish initial time reference

2. Connect to game network peers
   - Exchange NTP requests with all connected peers
   - Build peer time table

3. Compute game clock offset
   - Weighted average of external NTP and peer time
   - External NTP weight: 0.6 (ground truth anchor)
   - Peer time weight: 0.4 (game network consensus)

4. Begin serving NTP to other peers

5. Enter steady-state sync loop
```

### 5.2 Steady-State Sync

While running:

```
Every 60 seconds:
  - Poll 2 random peers for NTP exchange
  - Update peer time table
  - Adjust local offset using sliding window median

Every 300 seconds (5 minutes):
  - Poll 1 external NTP server
  - Verify game clock hasn't drifted from external reference
  - Log any adjustment > 100ms

Every 3600 seconds (1 hour):
  - Full NTP sync with 4+ external servers
  - Full peer time audit
  - Report stratum level to connected peers
```

### 5.3 Handling Network Partitions

If a node loses contact with external NTP:
- Rely on peer time consensus
- Increase stratum level by 1
- Log warning
- Continue operating — game shouldn't stop because NTP is unreachable

If a node loses contact with all peers:
- Rely on external NTP only
- Continue operating in isolation
- Events generated offline carry "unwitnessed" flag
- On reconnection, peers validate offline event timestamps

If a node loses BOTH external NTP and peers:
- Fall back to monotonic hardware clock
- Drift is inevitable but bounded (typical: < 1 second/day)
- Mark all events as "unsynchronized"
- On reconnection, submit events for retroactive validation

---

## 6. Game Calendar & Local Time

### 6.1 Galactic Standard Time (GST)

On top of the tick counter, the galaxy has a shared calendar system:

```
Galactic Standard Time (GST):
  1 GST day    = 86,400 ticks (= 1 real day)
  1 GST week   = 7 GST days
  1 GST cycle  = 30 GST days (≈ 1 real month)
  1 GST year   = 12 GST cycles (= 360 GST days ≈ 1 real year)
  
  Year 1, Cycle 1, Day 1 = Game Epoch
```

GST is the universal reference frame. All internal mechanics, protocols, and inter-node communication use tick counters. GST provides a shared calendar for galaxy-wide events, seasons, lore, and player communication.

### 6.2 Local Time

Every celestial body has its own local concept of time, derived deterministically from its genome (orbital mechanics and rotational physics):

**Planets and moons:**
- **Local day** = one rotation period (derived from axial rotation speed in genome)
- **Local year** = one orbital period around parent body (derived from orbital distance and parent mass)
- A fast-rotating inner world might have 4-hour local days
- A distant gas giant might have 30-year orbital periods
- A tidally-locked moon has a local "day" equal to its orbital period

**Star systems:**
- **System day/year** could be defined relative to the primary star's properties or the homeworld's orbit
- Each star system may adopt its homeworld's local time as the "system standard"

**Inhabited locations may use:**
- **GST only** — simplest, used for trade hubs and galactic-facing operations
- **Local time only** — immersive for planetary life (agriculture cycles, day/night economy)
- **Both** — display local time with GST reference (e.g., "Local: Day 47, Hour 3 | GST: Y1 C4 D12")

**Gameplay implications:**
- Local day/night cycles affect planetary environments — resource availability, NPC schedules, visibility, energy generation (solar vs. dark side)
- Local seasons (orbital position) can affect agriculture, weather hazards, trade goods availability
- A savvy trader learns the local calendars of their trade route — buying when a planet enters its productive season and selling during scarcity
- All of this is deterministic from the genome: `f(seed, tick) → local_time_state`

**Important:** Local time is a derived presentation layer. The authoritative time for all game mechanics is always the tick counter synchronized via NTP. Local time is computed from ticks + genome, never stored or transmitted independently.

---

## 7. Implementation Notes

### 7.1 NTP Libraries

**Rust:**
```toml
[dependencies]
# Lightweight NTP client/server
rsntp = "4"               # NTP protocol implementation
tokio = { version = "1", features = ["time", "net"] }
```

**TypeScript:**
```json
{
  "dependencies": {
    "sntp": "^4.0.0"
  }
}
```

### 7.2 Precision Requirements

| Context | Required Precision | Rationale |
|---|---|---|
| NTP sync | ±10ms | Standard NTP over internet |
| Game tick agreement | ±5 seconds | Combat and trade timing |
| Resource generation | ±1 tick (1 second) | VRF rate limiting |
| Event ordering | ±5 ticks | "Who acted first" |
| Genesis timestamps | ±60 seconds | Age verification (7 days) |

We don't need nanosecond precision. ±5 seconds is fine for all gameplay. The NTP layer gives us ±10ms which is far more than we need — the tolerance is generous by design to accommodate consumer hardware and variable network conditions.

---

## 8. Open Questions

1. **Leap seconds:** Ignore them? UTC ticks already handle this, but our game tick counter should be TAI-like (no leap seconds). Need to define clearly.

2. ~~**Time zones:**~~ **RESOLVED:** Game operates in GST (galactic) + local time (per body). No Earth time zones. Each celestial body derives local day/year from its genome physics. Inhabited locations may display GST, local time, or both. See §6.2.

3. **Slow-motion attacks:** A node deliberately runs its clock 4.9 seconds behind (within tolerance) to always see other players' moves slightly early. Is this exploitable? Probably mitigated by commit-reveal schemes.

4. **NTP amplification:** Could a malicious node use the game's NTP server to participate in DDoS amplification? Rate-limit NTP responses to game peers only.

5. **Time-locked content:** Some game events could be time-locked (e.g., "this wormhole opens every 7 days"). The game clock makes this deterministic across all nodes.

6. **Relativistic flavor:** Should travel time between stars introduce "time dilation" gameplay effects? Fun but complex.
