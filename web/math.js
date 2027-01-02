// Starbitrage — deterministic orbital math & visualizer model (pure module).
//
// # Contract (issue #16, AC6 / TC-016-007)
//
// This module is PURE: zero DOM access, zero network, zero timers. It is
// shared verbatim by the browser UI and the `node` test driver
// (tests/web_visualizer.rs), which asserts every formula is IEEE-754 `f64`
// identical to the Rust reference implementation `src/physics/orbits.rs`.
//
// Angles are radians (IEEE-754 double — same as Rust `f64`). Reference
// epoch: the Unix epoch (t_ms = 0 = 1970-01-01T00:00:00.000Z).
//
// Genome byte map (STAR_SYSTEM_GENOME.md §4.1/§9.3):
//   planet_genome[48..52]  — epoch mean anomaly M_0 + argument of periapsis
//                            omega (u16 BE each, / 65536 * TAU, half-open).
//   moon_genome[16..24]    — lunar Keplerian + ring band geometry params.

export const TAU = 2 * Math.PI;
export const MS_PER_DAY = 86_400_000.0;

// ---------------------------------------------------------------------------
// Galaxy shape constants — must match src/genesis/coordinates.rs (TC-016-030)
// ---------------------------------------------------------------------------
export const GALAXY_RADIUS = 50_000.0; // light-years
export const GALAXY_ARMS = 4;
export const GALAXY_PITCH_DEG = 12.0;
export const CORE_BULGE = 3_000.0;
export const ARM_WIDTH = 3_000.0;
export const DISK_THICKNESS = 1_000.0;

// ---------------------------------------------------------------------------
// Fixed Kepler solver budget (matches KEPLER_SOLVER_ITERATIONS = 6)
// ---------------------------------------------------------------------------
export const KEPLER_SOLVER_ITERATIONS = 6;

// ---------------------------------------------------------------------------
// Genome extraction — planet_genome[48..52]
// ---------------------------------------------------------------------------

/// u16 big-endian read (matches Rust u16::from_be_bytes).
function u16be(genome, offset) {
  return (genome[offset] << 8) | genome[offset + 1];
}

/// Extract the epoch orbital angles from planet_genome[48..52].
/// Matches physics::orbits::{planet_epoch_mean_anomaly, planet_arg_of_periapsis}.
export function extractPlanetAngles(planetGenome) {
  if (planetGenome.length < 52) {
    throw new Error("planet genome must be >= 52 bytes for orbital extraction");
  }
  // WHY 65536.0: raw/65536 < 1 strictly, so both angles live in the
  // half-open [0, TAU) with no 0 == TAU endpoint duplication.
  const rawM0 = u16be(planetGenome, 48);
  const rawOmega = u16be(planetGenome, 50);
  return {
    m0: (rawM0 / 65536.0) * TAU,
    omega: (rawOmega / 65536.0) * TAU,
    rawM0,
    rawOmega,
  };
}

/// Raw (unscaled) epoch mean anomaly u16 — belt particle seed / width entropy.
export function rawEpochMeanAnomaly(planetGenome) {
  return u16be(planetGenome, 48);
}

// ---------------------------------------------------------------------------
// Kepler machinery (§3.2.A.2–4) — identical to orbits.rs
// ---------------------------------------------------------------------------

/// Euclidean modulo: result carries the sign of the (positive) divisor,
/// matching Rust rem_euclid — `%` alone truncates toward zero.
function remEuclid(x, m) {
  const r = x % m;
  return r < 0 ? r + m : r;
}

/// Mean anomaly M(t) at Unix-milliseconds t for a period in days.
/// Matches physics::orbits::mean_anomaly_at (negative t wraps identically).
export function meanAnomalyAt(m0, tMs, periodDays) {
  const periodMs = periodDays * MS_PER_DAY;
  if (!Number.isFinite(periodMs) || periodMs <= 0) {
    return remEuclid(m0, TAU);
  }
  const frac = remEuclid(tMs, periodMs) / periodMs;
  return remEuclid(m0 + TAU * frac, TAU);
}

/// Fixed 6-iteration Newton-Raphson Kepler solver from E_0 = M + e*sin(M).
/// Matches physics::orbits::solve_eccentric_anomaly.
export function solveKepler6(meanAnomaly, eccentricity) {
  const m = meanAnomaly;
  const e = eccentricity;
  // WHY this seed: for e < 1 the error of E_0 = M + e*sin(M) is O(e^2),
  // so Newton starts inside the quadratic basin for every orbit here.
  let ecc = m + e * Math.sin(m);
  for (let i = 0; i < KEPLER_SOLVER_ITERATIONS; i++) {
    const f = ecc - e * Math.sin(ecc) - m;
    const fp = 1.0 - e * Math.cos(ecc);
    if (Math.abs(fp) < Number.MIN_VALUE) break;
    ecc -= f / fp;
  }
  return ecc;
}

/// True anomaly from the eccentric anomaly.
/// Matches physics::orbits::true_anomaly (atan2 form — quadrant-correct).
export function trueAnomaly(e, eccentricAnomaly) {
  const half = eccentricAnomaly / 2;
  return (
    2 *
    Math.atan2(Math.sqrt(1 + e) * Math.sin(half), Math.sqrt(1 - e) * Math.cos(half))
  );
}

/// Full 2D Keplerian state. Matches physics::orbits::kepler_orbit_position_2d.
export function keplerOrbitPosition2d(a, e, periodDays, m0, omega, tMs) {
  const M = meanAnomalyAt(m0, tMs, periodDays);
  const E = solveKepler6(M, e);
  const nu = trueAnomaly(e, E);
  const r = a * (1 - e * Math.cos(E));
  const theta = nu + omega;
  return {
    meanAnomalyRad: M,
    eccentricAnomalyRad: E,
    trueAnomalyRad: nu,
    radius: r,
    polarAngleRad: theta,
    x: r * Math.cos(theta),
    y: r * Math.sin(theta),
  };
}

/// Planetary state from the genome angles + orbital elements.
/// Matches physics::orbits::planet_orbital_position.
export function planetPositionAt(planetGenome, a, e, periodDays, tMs) {
  const { m0, omega } = extractPlanetAngles(planetGenome);
  return keplerOrbitPosition2d(a, e, periodDays, m0, omega, tMs);
}

// ---------------------------------------------------------------------------
// Asteroid belt geometry (§3.2.A.5)
// ---------------------------------------------------------------------------

/// Belt annulus geometry. Matches physics::orbits::asteroid_belt_geometry.
export function asteroidBeltGeometry(semimajorAxisAU, rawEpochMeanAnomaly, periodDays) {
  const periodMs = periodDays * MS_PER_DAY;
  const widthFrac = 0.04 + 0.06 * (rawEpochMeanAnomaly / 65535.0);
  return {
    radialHalfWidthAU: semimajorAxisAU * widthFrac,
    angularVelocityRadPerMs: periodMs > 0 ? TAU / periodMs : 0,
  };
}

// ---------------------------------------------------------------------------
// Binary star barycentric orbit (§3.2.A.6)
// ---------------------------------------------------------------------------

export const BINARY_SEPARATION_AU = 0.04;

/// Binary pair orbit. Matches physics::orbits::binary_star_orbit.
export function binaryStarOrbit(primaryMassSolar, companionMassSolar, separationAU) {
  const total = primaryMassSolar + companionMassSolar;
  const q = total > 0 ? companionMassSolar / total : 0;
  const periodDays =
    total > 0 && separationAU > 0
      ? 365.25 * Math.pow(separationAU, 1.5) / Math.sqrt(total)
      : 0;
  return {
    massRatio: q,
    separationAU,
    primaryOrbitRadiusAU: q * separationAU,
    companionOrbitRadiusAU: (1 - q) * separationAU,
    periodDays,
  };
}

/// Binary pair angle — continuous rigid rotation.
export function binaryStarAngleAt(periodDays, tMs) {
  const periodMs = periodDays * MS_PER_DAY;
  if (periodMs <= 0) return 0;
  return TAU * (tMs / periodMs);
}

/// Barycentric pair positions. Matches physics::orbits::binary_star_positions_2d.
export function binaryStarPositionsAt(orbit, tMs) {
  const theta = binaryStarAngleAt(orbit.periodDays, tMs);
  const anti = theta + Math.PI;
  return {
    primary: [orbit.primaryOrbitRadiusAU * Math.cos(theta), orbit.primaryOrbitRadiusAU * Math.sin(theta)],
    companion: [orbit.companionOrbitRadiusAU * Math.cos(anti), orbit.companionOrbitRadiusAU * Math.sin(anti)],
  };
}

// ---------------------------------------------------------------------------
// Sub-orbital (moon & ring) geometry — moon_genome[16..24] (§3.2.B)
// ---------------------------------------------------------------------------

export const MOON_MIN_SEMI_MAJOR_AXIS_RP = 3.8;
export const LUNAR_PERIOD_CONSTANT_DAYS = 0.0585745;
export const MOON_PARENT_MASS_FLOOR_EARTH = 0.0005;
export const RING_INNER_EDGE_RP = 1.35;
export const RING_RANK_STEP_RP = 0.32;

/// Unpack moon_genome[16..24] into normalized [0, 1] params.
/// Matches physics::orbits::moon_orbital_params.
export function moonOrbitalParams(moonGenome) {
  if (moonGenome.length < 24) {
    throw new Error("moon genome must be >= 24 bytes for orbital extraction");
  }
  return {
    uRad: u16be(moonGenome, 16) / 65535.0,
    uEcc: u16be(moonGenome, 18) / 65535.0,
    uPhase: u16be(moonGenome, 20) / 65536.0,
    uOmega: u16be(moonGenome, 22) / 65536.0,
  };
}

function roundTo(value, decimals) {
  const factor = Math.pow(10, decimals);
  return Math.round(value * factor) / factor;
}

/// Moon semi-major axis in parent radii. Matches moon_semi_major_axis_rp.
export function moonSemiMajorAxisRp(moonGenome, moonRank) {
  const { uRad } = moonOrbitalParams(moonGenome);
  return (
    MOON_MIN_SEMI_MAJOR_AXIS_RP +
    moonRank * 2.4 +
    Math.pow(moonRank, 1.35) * 0.9 +
    uRad * 1.1
  );
}

/// Moon eccentricity: round(u_ecc * 0.08, 4).
export function moonEccentricity(moonGenome) {
  return roundTo(moonOrbitalParams(moonGenome).uEcc * 0.08, 4);
}

/// Physical Keplerian period around the parent, in days.
/// Matches physics::orbits::moon_orbital_period_days.
export function moonOrbitalPeriodDays(aMRp, parentRadiusEarth, parentMassEarth) {
  const effectiveMass =
    parentMassEarth > MOON_PARENT_MASS_FLOOR_EARTH
      ? parentMassEarth
      : MOON_PARENT_MASS_FLOOR_EARTH;
  return (
    (LUNAR_PERIOD_CONSTANT_DAYS * Math.pow(aMRp * parentRadiusEarth, 1.5)) /
    Math.sqrt(effectiveMass)
  );
}

/// Roche-zone ring band geometry. Matches physics::orbits::ring_band_geometry.
export function ringBandGeometry(moonGenome, ringRank, parentMassEarth, parentRadiusEarth) {
  const { uRad, uEcc, uPhase } = moonOrbitalParams(moonGenome);
  const innerRadiusRp = RING_INNER_EDGE_RP + ringRank * RING_RANK_STEP_RP + uRad * 0.08;
  const outerRadiusRp = innerRadiusRp + 0.14 + uEcc * 0.14;
  return {
    innerRadiusRp,
    outerRadiusRp,
    opticalDepth: 0.25 + 0.65 * uPhase,
    innerEdgePeriodDays: moonOrbitalPeriodDays(innerRadiusRp, parentRadiusEarth, parentMassEarth),
  };
}

/// Full 2D Keplerian lunar orbit state around the parent.
/// Matches physics::orbits::moon_orbital_position_2d.
export function moonOrbitAt(moonGenome, moonRank, parentMassEarth, parentRadiusEarth, tMs) {
  const aMRp = moonSemiMajorAxisRp(moonGenome, moonRank);
  const e = moonEccentricity(moonGenome);
  const { uPhase, uOmega } = moonOrbitalParams(moonGenome);
  const m0 = TAU * uPhase;
  const omega = TAU * uOmega;
  const periodDays = moonOrbitalPeriodDays(aMRp, parentRadiusEarth, parentMassEarth);
  const state = keplerOrbitPosition2d(aMRp, e, periodDays, m0, omega, tMs);
  return { aMRp, e, m0, omega, periodDays, ...state };
}

// ---------------------------------------------------------------------------
// Galaxy projection (Tier 0) — matches src/genesis/coordinates.rs constants
// ---------------------------------------------------------------------------

/// 4-arm logarithmic spiral background starfield sample (deterministic).
/// Pure positioning model for the Tier-0 dust lanes; the live system
/// positions come from the API (already derived from the genomes).
export function galaxySpiralAngle(armIndex, radius) {
  const armBase = (TAU / GALAXY_ARMS) * armIndex;
  const pitch = (GALAXY_PITCH_DEG * Math.PI) / 180;
  return armBase + (radius / GALAXY_RADIUS) * (TAU / Math.tan(pitch));
}

/// 3D galactic (x, y, z) -> 2D canvas projection with tilt.
export function project3d(x, y, z, tiltRad, cx, cy, scale) {
  const ct = Math.cos(tiltRad);
  const st = Math.sin(tiltRad);
  // Tilt the galaxy plane toward the viewer around the canvas x-axis.
  const yPrime = y * ct - z * st;
  const zPrime = y * st + z * ct;
  return { px: cx + x * scale, py: cy + yPrime * scale, depth: zPrime };
}

// ---------------------------------------------------------------------------
// Backend URL resolution (TC-016-029)
// ---------------------------------------------------------------------------

/// Resolve the backend origin for API + WS traffic.
///
/// * `search` — URLSearchParams (or { get(key) } duck) carrying `?backend=`.
/// * `globalOverride` — window.STARBITRAGE_BACKEND_URL (may be undefined).
/// * `locationOrigin` — window.location.origin fallback.
///
/// Precedence: explicit ?backend= > global override > same-origin.
/// Invalid or non-HTTP(S) schemes (e.g. `javascript:alert(1)`) are rejected
/// and fall back to the page origin. Trailing slashes are trimmed so the
/// WS URL always lands on a clean host root.
export function resolveBackendConfig(search, globalOverride, locationOrigin) {
  const get = (key) =>
    typeof search?.get === "function" ? search.get(key) : undefined;
  const candidates = [get("backend"), globalOverride];
  for (const candidate of candidates) {
    if (!candidate) continue;
    // WHY manual scheme parse instead of URL: `new URL("javascript:alert(1")`
    // happily parses; the rule is a narrow http(s) prefix check.
    const trimmed = String(candidate).replace(/\/+$/, "");
    const schemeMatch = trimmed.match(/^(https?):\/\/([^\/]+)/);
    if (schemeMatch) {
      return { origin: trimmed, scheme: schemeMatch[1] };
    }
  }
  return { origin: locationOrigin, scheme: /^https:/.test(locationOrigin) ? "https" : "http" };
}

/// WS endpoint for a resolved backend origin.
export function eventSocketUrl(config) {
  return config.origin.replace(/^http:/, "ws:").replace(/^https:/, "wss:") + "/ws/v1/events";
}

// ---------------------------------------------------------------------------
// Clock drift slewing (TC-016-032)
// ---------------------------------------------------------------------------

/// Create a clock-slew controller state: display offset slews exponentially
/// toward the target with alpha = 1 - exp(-dt/600ms) per frame — zero
/// discontinuous phase snap (AC4).
export function createClockSlew(targetOffsetMs = 0.0) {
  return { displayOffsetMs: 0.0, targetOffsetMs };
}

/// Advance the slew state by dtMs. Returns the stepped state (mutated in
/// place for frame-loop efficiency; pure w.r.t. everything else).
export function stepClockSlew(state, dtMs) {
  // WHY exp decay: alpha(dt) = 1 - e^(-dt/600) is frame-rate independent —
  // 125 x 16ms frames converge ~96.43% toward the target with zero snap.
  const alpha = 1 - Math.exp(-dtMs / 600.0);
  state.displayOffsetMs += (state.targetOffsetMs - state.displayOffsetMs) * alpha;
  return state;
}

// ---------------------------------------------------------------------------
// Recursive 4-tier navigation controller (TC-016-031, Ruling 5A)
// ---------------------------------------------------------------------------

export const TIER = {
  GALAXY: 0,
  STAR_SYSTEM: 1,
  PLANETARY_SYSTEM: 2,
  LEAF: 3,
};

/// Create a fresh navigation state at Tier 0 (Galaxy).
export function createNavState() {
  return {
    tier: TIER.GALAXY,
    watchedSystemId: null,
    breadcrumb: [{ label: "Galaxy", tier: TIER.GALAXY, systemId: null }],
    stack: [],
  };
}

// WHY copy-on-push: the controller is PURE — each transition returns a
// state structurally independent of its ancestors (callers may keep both).
// A shared-array push would let one branch's history corrupt a sibling.
function push(state, entry) {
  state.stack = [...state.stack, { ...state }];
  state.breadcrumb = [...state.breadcrumb, entry];
  state.tier = entry.tier;
  if (entry.systemId !== undefined) state.watchedSystemId = entry.systemId;
}

/// Tier 0 -> Tier 1: click a star system. Watches the system on the WS.
export function selectStar(state, systemId, starName) {
  if (state.tier !== TIER.GALAXY) return state; // invalid: ignore cleanly
  push(state, { label: starName, tier: TIER.STAR_SYSTEM, systemId });
  return state;
}

/// Tier 1 -> Tier 2 (only when the body HAS sub-orbital satellites) or the
/// direct Tier 1 -> Tier 3 bypass (satellite-free planets, belts, stars).
export function selectOrbitalBody(state, body) {
  // body: { name, hasSubOrbital } — hasSubOrbital = sub_orbital_bodies.length > 0
  if (state.tier !== TIER.STAR_SYSTEM) return state;
  if (body.hasSubOrbital) {
    push(state, { label: body.name, tier: TIER.PLANETARY_SYSTEM, systemId: state.watchedSystemId });
  } else {
    // Terminal bypass: breadcrumb length 3 (Galaxy / Star / Leaf).
    push(state, { label: body.name, tier: TIER.LEAF, systemId: state.watchedSystemId });
  }
  return state;
}

/// Tier 2 -> Tier 3: leaf for a moon, ring segment, or the central planet.
export function selectSubOrbitalBody(state, name) {
  if (state.tier !== TIER.PLANETARY_SYSTEM) return state;
  push(state, { label: name, tier: TIER.LEAF, systemId: state.watchedSystemId });
  return state;
}

/// Unwind exactly one tier (Esc / Back / zoom-out threshold).
export function stepUp(state) {
  if (state.tier === TIER.GALAXY) return state;
  if (state.stack.length === 0) return state;
  const parent = state.stack[state.stack.length - 1];
  state.stack = state.stack.slice(0, -1);
  state.tier = parent.tier;
  state.breadcrumb = [...parent.breadcrumb];
  state.watchedSystemId = parent.watchedSystemId;
  if (state.tier === TIER.GALAXY) state.watchedSystemId = null;
  return state;
}

/// Jump to any ancestor breadcrumb hop: unwinds the exact tier stack.
export function jumpToBreadcrumb(state, index) {
  if (index < 0 || index >= state.breadcrumb.length) return state;
  if (index === state.breadcrumb.length - 1) return state; // current hop: no-op
  // Unwind until the breadcrumb is truncated at `index`.
  while (state.breadcrumb.length > index + 1) {
    if (state.stack.length === 0) break;
    stepUp(state);
  }
  return state;
}

// ---------------------------------------------------------------------------
// Genesis ceremony beam animation model (TC-016-030, AC5)
// ---------------------------------------------------------------------------

export const CEREMONY_DURATION_MS = 2500;

/// Create one ceremony beam arc: provider (x,y,z) -> newborn (x,y,z).
export function createCeremonyBeam(providerPos, newbornPos, systemId, name) {
  return {
    systemId,
    name,
    provider: providerPos,
    newborn: newbornPos,
    startAtMs: null, // set when the event lands (animation clock)
    durationMs: CEREMONY_DURATION_MS,
    done: false,
  };
}

/// Step all beams forward by dtMs from the current animation time.
/// Beams expire cleanly (no memory leak, TC-016-030).
export function stepCeremonyBeams(beams, nowMs, dtMs) {
  const alive = [];
  for (const beam of beams) {
    if (beam.startAtMs === null) beam.startAtMs = nowMs;
    const t = (nowMs - beam.startAtMs) / beam.durationMs;
    if (t >= 1) {
      beam.done = true;
      continue; // expired — dropped from the model
    }
    beam.progress = t < 0 ? 0 : t;
    alive.push(beam);
  }
  return alive;
}

// ---------------------------------------------------------------------------
// In-universe event log formatter (TC-016-033/034)
// ---------------------------------------------------------------------------

/// Format one WS/universe event into a strictly in-universe log line.
/// ZERO network plumbing terms — the UI narrates astronomy, never topology.
export function formatUniverseEvent(event) {
  switch (event.type) {
    case "welcome":
      return null; // header event, never logged
    case "genesis_ceremony":
      return `Genesis synthesis complete — ${event.name} ignited`;
    case "system_online":
      return `Astrometric telemetry lock restored (${event.system_id.slice(0, 8)})`;
    case "system_offline":
      return `Signal anomaly — ${event.system_id.slice(0, 8)} dropped below the noise floor`;
    case "clock_sync":
      return event.offset_sample_valid
        ? `Clock correction applied (${event.clock_offset_ms} ms)`
        : null; // noisy sample: not narrated
    default:
      return null;
  }
}

// ---------------------------------------------------------------------------
// Shareable deep-link URL hash state machine (SE #1715, #29 / TC-029-008)
// ---------------------------------------------------------------------------

/**
 * Parse a strict unsigned decimal integer query parameter.
 *
 * WHY regex + Number.isSafeInteger: Number('1.5'), parseInt('1.5', 10), and
 * Number('') all silently coerce malformed strings; only exact ASCII digit
 * runs represent valid zero-based body indices.
 *
 * @param {string | null | undefined} raw
 * @returns {number | null}
 */
function parseNonNegativeIndex(raw) {
  if (typeof raw !== "string" || !/^[0-9]+$/.test(raw)) return null;
  const parsed = Number(raw);
  return Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : null;
}

/**
 * Parse a visualizer URL hash (`#system=<32hex>[&planet=<idx>[&sub=<subIdx>]][&leaf=star|planet]`)
 * into a validated, sanitized target descriptor.
 *
 * Rejects non-32-lowercase-hex system IDs, negative/non-integer indices,
 * orphan `sub` parameters without `planet`, and unrecognized `leaf` tokens
 * without throwing (`TC-029-008`).
 *
 * @param {string | null | undefined} hashStr
 * @returns {{ systemId: string | null, planetIdx: number | null, subIdx: number | null, leaf: 'star' | 'planet' | null }}
 */
export function parseDeepLinkHash(hashStr) {
  const empty = { systemId: null, planetIdx: null, subIdx: null, leaf: null };
  if (typeof hashStr !== "string" || hashStr.length === 0 || hashStr === "#") {
    return empty;
  }
  const raw = hashStr.startsWith("#") ? hashStr.slice(1) : hashStr;
  if (!raw) return empty;
  const params = new URLSearchParams(raw);
  const systemId = params.get("system");
  // WHY strict lowercase 32-hex check: matches backend is_valid_system_id()
  // (`^[0-9a-f]{32}$`) so uppercase, truncated, or script-injected IDs never
  // reach API fetches or DOM state.
  if (!systemId || !/^[0-9a-f]{32}$/.test(systemId)) {
    return empty;
  }
  const planetIdx = parseNonNegativeIndex(params.get("planet"));
  const subIdx =
    planetIdx !== null ? parseNonNegativeIndex(params.get("sub")) : null;
  const rawLeaf = params.get("leaf");
  let leaf = null;
  if (rawLeaf === "star" && planetIdx === null && subIdx === null) {
    leaf = "star";
  } else if (rawLeaf === "planet" && planetIdx !== null && subIdx === null) {
    leaf = "planet";
  }
  return { systemId, planetIdx, subIdx, leaf };
}

/**
 * Format the current 4-tier navigation state into a canonical shareable URL
 * hash (`""` at Tier 0 so `history.replaceState` leaves a clean URL).
 *
 * Accepts either a raw 32-hex `system_id` string or a system object carrying
 * `{ system_id }` for ergonomic use from both UI controllers and unit tests.
 *
 * @param {number} navTier
 * @param {string | { system_id?: string } | null | undefined} selectedSystem
 * @param {number | null | undefined} [selectedPlanetIdx=null]
 * @param {number | null | undefined} [selectedSubIdx=null]
 * @param {'star' | 'planet' | 'orbital' | 'sub' | null | undefined} [leafKind=null]
 * @returns {string}
 */
export function formatDeepLinkHash(
  navTier,
  selectedSystem,
  selectedPlanetIdx = null,
  selectedSubIdx = null,
  leafKind = null
) {
  const sysId =
    typeof selectedSystem === "string"
      ? selectedSystem
      : selectedSystem?.system_id ?? null;
  if (
    !sysId ||
    !/^[0-9a-f]{32}$/.test(sysId) ||
    !Number.isInteger(navTier) ||
    navTier <= TIER.GALAXY
  ) {
    return "";
  }
  const hasPlanet =
    Number.isInteger(selectedPlanetIdx) && selectedPlanetIdx >= 0;
  const hasSub =
    hasPlanet && Number.isInteger(selectedSubIdx) && selectedSubIdx >= 0;

  if (navTier === TIER.STAR_SYSTEM) {
    return "#system=" + sysId;
  }
  if (navTier === TIER.PLANETARY_SYSTEM) {
    return hasPlanet
      ? "#system=" + sysId + "&planet=" + selectedPlanetIdx
      : "#system=" + sysId;
  }
  if (navTier === TIER.LEAF) {
    if (leafKind === "star" || !hasPlanet) {
      return "#system=" + sysId + "&leaf=star";
    }
    if (hasSub) {
      return (
        "#system=" + sysId + "&planet=" + selectedPlanetIdx + "&sub=" + selectedSubIdx
      );
    }
    if (leafKind === "planet") {
      return "#system=" + sysId + "&planet=" + selectedPlanetIdx + "&leaf=planet";
    }
    return "#system=" + sysId + "&planet=" + selectedPlanetIdx;
  }
  return "";
}

// ---------------------------------------------------------------------------
// Unified multi-tier focal-point camera zoom & portable page links (#29)
// ---------------------------------------------------------------------------

/**
 * Zoom (and optionally translate during a 2-finger pinch) a unified tier
 * camera (`px = W/2 + (lx + cx) * (baseScale * zoom)`) around screen focal
 * point `(fx, fy)` while clamping `zoom` to `[minZoom, maxZoom]`.
 *
 * WHY focal-point anchor: anchoring zoom at `(0, 0)` or viewport center pulls
 * the star/planet beneath the cursor or pinch midpoint away from the user's
 * fingers. Solving `lx = (fx - W/2)/s0 - cx0` and `cx1 = (targetFx - W/2)/s1 - lx`
 * keeps the pinched/hovered world coordinate locked to `(targetFx, targetFy)`.
 *
 * @param {{ cx: number, cy: number, scale?: number, zoom?: number, tilt?: number }} camera
 * @param {number} factor
 * @param {number} fx
 * @param {number} fy
 * @param {number} viewportW
 * @param {number} viewportH
 * @param {number} baseScale
 * @param {number} minZoom
 * @param {number} maxZoom
 * @param {number} [targetFx=fx]
 * @param {number} [targetFy=fy]
 * @returns {{ cx: number, cy: number, scale: number, zoom: number, tilt: number }}
 */
export function zoomAroundPoint(
  camera,
  factor,
  fx,
  fy,
  viewportW,
  viewportH,
  baseScale,
  minZoom,
  maxZoom,
  targetFx = fx,
  targetFy = fy
) {
  const safeBase = Number.isFinite(baseScale) && baseScale > 0 ? baseScale : 1.0;
  const z0 = Number.isFinite(camera?.zoom) && camera.zoom > 0 ? camera.zoom : 1.0;
  const s0 = safeBase * z0;
  const safeFactor = Number.isFinite(factor) && factor > 0 ? factor : 1.0;
  const z1 = Math.min(maxZoom, Math.max(minZoom, z0 * safeFactor));
  const s1 = safeBase * z1;
  const cx0 = Number.isFinite(camera?.cx) ? camera.cx : 0;
  const cy0 = Number.isFinite(camera?.cy) ? camera.cy : 0;
  const wx = (fx - viewportW / 2) / s0 - cx0;
  const wy = (fy - viewportH / 2) / s0 - cy0;
  const cx1 = (targetFx - viewportW / 2) / s1 - wx;
  const cy1 = (targetFy - viewportH / 2) / s1 - wy;
  return {
    ...camera,
    cx: cx1,
    cy: cy1,
    zoom: z1,
    scale: s1,
    tilt: Number.isFinite(camera?.tilt) ? camera.tilt : 0.45,
  };
}

/**
 * Build a portable navigation href between the landing page (`/` or `index.html`)
 * and the visualizer (`/galaxy` or `galaxy.html`), preserving `?backend=<origin>`
 * query strings across both `sbd --web` and standalone static file servers.
 *
 * @param {'home' | 'galaxy'} target
 * @param {string | null | undefined} currentPathname
 * @param {string | null | undefined} currentSearch
 * @returns {string}
 */
export function buildPageHref(target, currentPathname, currentSearch) {
  const path = typeof currentPathname === "string" ? currentPathname : "/";
  const search = typeof currentSearch === "string" ? currentSearch : "";
  if (path.endsWith(".html")) {
    const file = target === "galaxy" ? "galaxy.html" : "index.html";
    const dir = path.replace(/[^/]*\.html$/, "");
    return (dir || "/") + file + search;
  }
  const route = target === "galaxy" ? "/galaxy" : "/";
  return route + search;
}