//! Deterministic Keplerian orbital mechanics for the Star System Visualizer
//! (issue #16, AC6).
//!
//! Every function in this module is a pure `f64` computation with **zero
//! side effects**, byte-exact identical in Rust and JavaScript (IEEE-754
//! double precision), and deterministic for arbitrary signed timestamps
//! (including negative pre-epoch timestamps, via Euclidean modulo).
//!
//! Genome byte map (see `design_specs/STAR_SYSTEM_GENOME.md` §4.1/§9.3):
//! * `planet_genome[48..52]` — epoch mean anomaly `M_0` (u16 BE) and
//!   argument of periapsis `omega` (u16 BE), each scaled
//!   `raw / 65536.0 * TAU` into the half-open interval `[0, 2*pi)`.
//! * `moon_genome[16..24]` — lunar Keplerian orbital parameters and ring
//!   band geometry (see [`moon_orbital_params`] and [`ring_band_geometry`]).
//!
//! Reference epoch: the Unix epoch, `J_UNIX_EPOCH_MS = 0`
//! (1970-01-01T00:00:00.000Z).

use std::f64::consts::TAU;

/// Milliseconds per Earth day.  WHY 86_400_000: 24 h * 60 min * 60 s * 1000 ms.
pub const MS_PER_DAY: f64 = 86_400_000.0;

/// Fixed iteration count of the Newton-Raphson Kepler solver.
///
/// WHY exactly 6: for all eccentricities in this universe (`e <= 0.3` for
/// planets, `e <= 0.08` for moons) six iterations starting from
/// `E_0 = M + e*sin(M)` converge below 1e-15 rad (full `f64` precision)
/// with zero branch divergence between Rust and JS (identical iteration
/// count everywhere — see SE Run #1692 Step 2 §3.2.3).
pub const KEPLER_SOLVER_ITERATIONS: u32 = 6;

// ---------------------------------------------------------------------------
// Planetary genome extraction — `planet_genome[48..52]` (§3.2.A.1)
// ---------------------------------------------------------------------------

/// Minimum required length of a planet genome for orbital extraction.
///
/// WHY 52: bytes `[48..52]` are the highest-index orbital bytes read by this
/// module; `parse_planet` requires the full 512-byte genome anyway.
pub const PLANET_ORBITAL_BYTES_MIN: usize = 52;

/// Extract the epoch mean anomaly `M_0` from `planet_genome[48..50]`.
///
/// * Purpose: epoch (t = 0) mean anomaly of the planet on its orbit.
/// * Inputs: `planet_genome` — 512-byte planet genome (`[48..52]` read here).
/// * Output: `M_0 = u16_be(genome[48..50]) / 65536.0 * TAU`.
///   WHY the 65536.0 divisor (not 65535.0): the result is strictly less than
///   `2*pi` for every raw value including `0xFFFF`, giving the half-open
///   interval `[0, 2*pi)` with no `0 == 2*pi` endpoint duplication.
/// * Side effects: none (pure).  Panics only on an undersized genome slice.
pub fn planet_epoch_mean_anomaly(planet_genome: &[u8]) -> f64 {
    assert!(
        planet_genome.len() >= PLANET_ORBITAL_BYTES_MIN,
        "planet genome must be at least {PLANET_ORBITAL_BYTES_MIN} bytes for orbital extraction"
    );
    let raw = u16::from_be_bytes([planet_genome[48], planet_genome[49]]);
    (raw as f64 / 65536.0) * TAU
}

/// Extract the raw (unscaled) epoch mean anomaly u16 from
/// `planet_genome[48..50]`.
///
/// * Purpose: deterministic asteroid-belt particle seed / belt width entropy
///   (§3.2.A.5) — consumers need the raw u16 scaled against 65535.0, not the
///   `[0, 2*pi)` angle.
/// * Side effects: none (pure).
pub fn planet_raw_epoch_mean_anomaly(planet_genome: &[u8]) -> u16 {
    assert!(
        planet_genome.len() >= PLANET_ORBITAL_BYTES_MIN,
        "planet genome must be at least {PLANET_ORBITAL_BYTES_MIN} bytes for orbital extraction"
    );
    u16::from_be_bytes([planet_genome[48], planet_genome[49]])
}

/// Extract the argument of periapsis `omega` from `planet_genome[50..52]`.
///
/// * Purpose: orientation of the orbital ellipse within the ecliptic plane.
/// * Output: `omega = u16_be(genome[50..52]) / 65536.0 * TAU` in `[0, 2*pi)`.
/// * Side effects: none (pure).
pub fn planet_arg_of_periapsis(planet_genome: &[u8]) -> f64 {
    assert!(
        planet_genome.len() >= PLANET_ORBITAL_BYTES_MIN,
        "planet genome must be at least {PLANET_ORBITAL_BYTES_MIN} bytes for orbital extraction"
    );
    let raw = u16::from_be_bytes([planet_genome[50], planet_genome[51]]);
    (raw as f64 / 65536.0) * TAU
}

// ---------------------------------------------------------------------------
// Kepler machinery (§3.2.A.2–4) — identical in Rust & JS
// ---------------------------------------------------------------------------

/// Mean anomaly `M(t)` at Unix time `t_ms` for an orbit of `period_days`.
///
/// * Purpose: advance the epoch mean anomaly `m0_rad` along the orbit,
///   wrapping Euclidean-modulo into `[0, 2*pi)` so that negative
///   (pre-epoch) and arbitrarily large timestamps behave identically in
///   every runtime.
/// * Inputs: `m0_rad` — epoch mean anomaly in radians (any value; it is
///   reduced modulo `2*pi` internally); `t_ms` — signed Unix milliseconds
///   since the epoch; `period_days` — orbital period in Earth days (> 0).
/// * Output: `M(t) = ((m0 + 2*pi * frac(t)) mod 2*pi)` where
///   `frac(t) = rem_euclid(t_ms, T_ms) / T_ms` and
///   `T_ms = period_days * MS_PER_DAY`.
/// * Side effects: none (pure).  A non-positive/non-finite period degrades
///   deterministically to `rem_euclid(m0, 2*pi)` (no rotation defined)
///   instead of producing NaN.
pub fn mean_anomaly_at(m0_rad: f64, t_ms: i64, period_days: f64) -> f64 {
    let period_ms = period_days * MS_PER_DAY;
    if !period_ms.is_finite() || period_ms <= 0.0 {
        // Degenerate orbit (never produced by genesis: every body has
        // a > 0 AU and M > 0 solar masses).  Fall back to the epoch angle.
        return rem_euclid_f64(m0_rad, TAU);
    }
    let frac = rem_euclid_f64(t_ms as f64, period_ms) / period_ms;
    rem_euclid_f64(m0_rad + TAU * frac, TAU)
}

/// Euclidean modulo for `f64`: the result has the sign of the divisor.
///
/// * Purpose: `%` in Rust truncates toward zero (`-1 % 3 == -1`), but both
///   JS `%` and the spec require Euclidean behavior so negative pre-epoch
///   timestamps wrap identically in every runtime.
///   JS note: `%` there is also remainder — JS callers must use the same
///   Euclidean helper (`((x % m) + m) % m`), which is what `web/math.js`
///   implements.
/// * Side effects: none (pure).  A non-positive modulus is a caller bug and
///   asserts here.
fn rem_euclid_f64(x: f64, m: f64) -> f64 {
    debug_assert!(m > 0.0, "Euclidean modulo requires a positive modulus");
    let r = x % m;
    if r < 0.0 { r + m } else { r }
}

/// Solve Kepler's equation `M = E - e*sin(E)` for the eccentric anomaly `E`
/// with a fixed 6-iteration Newton-Raphson descent from `E_0 = M + e*sin(M)`.
///
/// * Purpose: deterministic eccentric anomaly with a fixed iteration count
///   (no convergence branching) so Rust and JS produce bit-identical `E`.
/// * Inputs: `mean_anomaly_rad` in radians (any sign — it is used as-is);
///   `eccentricity` in `[0, 1)` (this universe caps planets at 0.3 and
///   moons at 0.08).
/// * Output: `E` after exactly [`KEPLER_SOLVER_ITERATIONS`] update steps:
///   `E_{k+1} = E_k - (E_k - e*sin(E_k) - M) / (1 - e*cos(E_k))`.
/// * Side effects: none (pure).  Residual `|E - e*sin(E) - M| < 1e-15` rad
///   for `e <= 0.3`.
pub fn solve_eccentric_anomaly(mean_anomaly_rad: f64, eccentricity: f64) -> f64 {
    let m = mean_anomaly_rad;
    let e = eccentricity;
    // WHY this seed: for e < 1 the error of E_0 = M + e*sin(M) is O(e^2),
    // so Newton starts inside the quadratic basin for every orbit here.
    let mut ecc = m + e * m.sin();
    for _ in 0..KEPLER_SOLVER_ITERATIONS {
        let f = ecc - e * ecc.sin() - m;
        let fp = 1.0 - e * ecc.cos();
        // WHY the guard: fp == 0 only for e >= 1 (parabolic+); the genome
        // can never produce it, but a guarded halt keeps the function
        // NaN-free for adversarial inputs instead of panicking.
        if fp.abs() < f64::MIN_POSITIVE {
            break;
        }
        ecc -= f / fp;
    }
    ecc
}

/// True anomaly `nu` from the eccentric anomaly `E`.
///
/// * Purpose: convert the solver's `E` into the observation angle `nu`
///   measured from periapsis.
/// * Formula: `nu = 2 * atan2(sqrt(1 + e) * sin(E/2), sqrt(1 - e) * cos(E/2))`
///   — numerically stable for all `e < 1` and correct in every quadrant.
/// * Side effects: none (pure).
pub fn true_anomaly(eccentricity: f64, eccentric_anomaly_rad: f64) -> f64 {
    let e = eccentricity;
    let half = eccentric_anomaly_rad / 2.0;
    2.0 * ((1.0 + e).sqrt() * half.sin()).atan2((1.0 - e).sqrt() * half.cos())
}

/// A full 2D orbital state at one instant, in the units of the semi-major
/// axis passed in (AU for planets/belts, parent radii `R_p` for moons).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitalPosition {
    /// Mean anomaly `M(t)` in radians, `[0, 2*pi)`.
    pub mean_anomaly_rad: f64,
    /// Eccentric anomaly `E(t)` in radians (6-iteration Newton solution).
    pub eccentric_anomaly_rad: f64,
    /// True anomaly `nu(t)` in radians.
    pub true_anomaly_rad: f64,
    /// Heliocentric (planet) / parent-centric (moon) distance `r = a(1 - e cos E)`.
    pub radius: f64,
    /// Polar angle `theta = nu + omega` in radians.
    pub polar_angle_rad: f64,
    /// Plane coordinate `x = r * cos(theta)`.
    pub x: f64,
    /// Plane coordinate `y = r * sin(theta)`.
    pub y: f64,
}

/// Compute the full 2D Keplerian orbital state at Unix time `t_ms`.
///
/// * Purpose: single deterministic entry point composing the epoch
///   extraction, mean anomaly, Kepler solver, true anomaly, radius, and
///   plane coordinates — the exact pipeline shared by the Rust renderer,
///   the API projections, and (mirrored) `web/math.js`.
/// * Inputs: `a` — semi-major axis (AU, or `R_p` for moons); `e` —
///   eccentricity; `period_days` — orbital period in Earth days;
///   `m0_rad`/`omega_rad` — epoch orbital angles;
///   `t_ms` — signed Unix milliseconds.
/// * Output: [`OrbitalPosition`] with `r`, `theta`, `(x, y)` in the units
///   of `a`: `r = a(1 - e cos E)`, `theta = nu + omega`,
///   `x = r cos(theta)`, `y = r sin(theta)`.
/// * Side effects: none (pure).
pub fn kepler_orbit_position_2d(
    a: f64,
    e: f64,
    period_days: f64,
    m0_rad: f64,
    omega_rad: f64,
    t_ms: i64,
) -> OrbitalPosition {
    let mean_anomaly_rad = mean_anomaly_at(m0_rad, t_ms, period_days);
    let eccentric_anomaly_rad = solve_eccentric_anomaly(mean_anomaly_rad, e);
    let true_anomaly_rad = true_anomaly(e, eccentric_anomaly_rad);
    let radius = a * (1.0 - e * eccentric_anomaly_rad.cos());
    let polar_angle_rad = true_anomaly_rad + omega_rad;
    OrbitalPosition {
        mean_anomaly_rad,
        eccentric_anomaly_rad,
        true_anomaly_rad,
        radius,
        polar_angle_rad,
        x: radius * polar_angle_rad.cos(),
        y: radius * polar_angle_rad.sin(),
    }
}

/// Planetary 2D orbital state at `t_ms`, extracting `M_0` and `omega` from
/// `planet_genome[48..52]`.
///
/// * Purpose: convenience wrapper binding the genome-reserved orbital bytes
///   (§4.1) to the shared Kepler pipeline; the exact path used by the
///   visualizer orrery and the cross-language parity fixtures.
/// * Side effects: none (pure).
pub fn planet_orbital_position(
    planet_genome: &[u8],
    a_au: f64,
    eccentricity: f64,
    period_days: f64,
    t_ms: i64,
) -> OrbitalPosition {
    kepler_orbit_position_2d(
        a_au,
        eccentricity,
        period_days,
        planet_epoch_mean_anomaly(planet_genome),
        planet_arg_of_periapsis(planet_genome),
        t_ms,
    )
}

// ---------------------------------------------------------------------------
// Asteroid belt geometry (§3.2.A.5)
// ---------------------------------------------------------------------------

/// Radial width fraction of the belt annulus at `raw = 0`.
pub const BELT_WIDTH_BASE_FRAC: f64 = 0.04;
/// Additional radial width fraction spanned as `raw` goes 0 → 65535.
pub const BELT_WIDTH_SPAN_FRAC: f64 = 0.06;

/// Debris-band geometry of one `BodyType::AsteroidBelt` orbital slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AsteroidBeltGeometry {
    /// Radial half-width `delta_a` in AU of the annulus centred on `a`:
    /// `delta_a = a * (0.04 + 0.06 * (raw_m0 / 65535.0))`.
    pub radial_half_width_au: f64,
    /// Mean angular velocity `2*pi / T_ms` in radians per millisecond.
    pub angular_velocity_rad_per_ms: f64,
}

/// Compute the deterministic belt annulus geometry.
///
/// * Inputs: `semimajor_axis_au` — belt centre; `raw_epoch_mean_anomaly` —
///   the raw u16 from `planet_genome[48..50]` (belt width entropy +
///   deterministic particle seed, §3.2.A.5); `period_days` — Keplerian
///   period at the belt centre (from the parent star).
/// * Side effects: none (pure).
pub fn asteroid_belt_geometry(
    semimajor_axis_au: f64,
    raw_epoch_mean_anomaly: u16,
    period_days: f64,
) -> AsteroidBeltGeometry {
    let period_ms = period_days * MS_PER_DAY;
    let width_frac = BELT_WIDTH_BASE_FRAC
        + BELT_WIDTH_SPAN_FRAC * (raw_epoch_mean_anomaly as f64 / 65535.0);
    AsteroidBeltGeometry {
        radial_half_width_au: semimajor_axis_au * width_frac,
        angular_velocity_rad_per_ms: if period_ms > 0.0 {
            TAU / period_ms
        } else {
            0.0
        },
    }
}

// ---------------------------------------------------------------------------
// Binary star barycentric orbit (§3.2.A.6)
// ---------------------------------------------------------------------------

/// Visual separation of a binary pair in AU.
///
/// WHY 0.04: small enough to sit strictly inside the innermost planet slot
/// (`base_au >= 0.1 * 0.8 = 0.08` AU at index 0), so the companion never
/// overlaps a planet's orbit in the Tier-1 orrery.
pub const BINARY_SEPARATION_AU: f64 = 0.04;

/// Barycentric orbit of a binary star pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BinaryStarOrbit {
    /// Mass ratio `q = M_comp / (M_pri + M_comp)`.
    pub mass_ratio: f64,
    /// Pair separation `d` in AU.
    pub separation_au: f64,
    /// Primary's orbital radius around the barycenter: `q * d`.
    pub primary_orbit_radius_au: f64,
    /// Companion's orbital radius around the barycenter: `(1 - q) * d`,
    /// diametrically opposite (`+ pi` rad) to the primary.
    pub companion_orbit_radius_au: f64,
    /// Keplerian binary period in days:
    /// `T_bin = 365.25 * d^1.5 / sqrt(M_pri + M_comp)`.
    pub period_days: f64,
}

/// Compute the binary star barycentric orbit (§3.2.A.6).
///
/// * Inputs: component masses in solar masses (both > 0) and the pair
///   separation in AU.
/// * Side effects: none (pure).  Degenerate masses clamp `q` to 0 and the
///   period to 0 rather than producing NaN/inf.
pub fn binary_star_orbit(
    primary_mass_solar: f64,
    companion_mass_solar: f64,
    separation_au: f64,
) -> BinaryStarOrbit {
    let total = primary_mass_solar + companion_mass_solar;
    let q = if total > 0.0 { companion_mass_solar / total } else { 0.0 };
    let period_days = if total > 0.0 && separation_au > 0.0 {
        365.25 * separation_au.powf(1.5) / total.sqrt()
    } else {
        0.0
    };
    BinaryStarOrbit {
        mass_ratio: q,
        separation_au,
        primary_orbit_radius_au: q * separation_au,
        companion_orbit_radius_au: (1.0 - q) * separation_au,
        period_days,
    }
}

/// Binary pair angle at `t_ms` — continuous rigid rotation
/// `theta = 2*pi * t_ms / T_ms` (no wrap needed; `cos`/`sin` are periodic).
///
/// * Side effects: none (pure).  A zero period returns 0.
pub fn binary_star_angle_rad(period_days: f64, t_ms: i64) -> f64 {
    let period_ms = period_days * MS_PER_DAY;
    if period_ms <= 0.0 {
        return 0.0;
    }
    TAU * (t_ms as f64 / period_ms)
}

/// Barycentric 2D positions `((x, y)_primary, (x, y)_companion)` at `t_ms`.
///
/// * Purpose: render both stars of a binary pair orbiting their barycenter
///   (primary at angle `theta`, companion at `theta + pi`).
/// * Side effects: none (pure).
pub fn binary_star_positions_2d(
    orbit: &BinaryStarOrbit,
    t_ms: i64,
) -> ((f64, f64), (f64, f64)) {
    let theta = binary_star_angle_rad(orbit.period_days, t_ms);
    let primary = (
        orbit.primary_orbit_radius_au * theta.cos(),
        orbit.primary_orbit_radius_au * theta.sin(),
    );
    let companion = (
        orbit.companion_orbit_radius_au * (theta + std::f64::consts::PI).cos(),
        orbit.companion_orbit_radius_au * (theta + std::f64::consts::PI).sin(),
    );
    (primary, companion)
}

// ---------------------------------------------------------------------------
// Sub-orbital (moon & ring) geometry — `moon_genome[16..24]` (§3.2.B)
// ---------------------------------------------------------------------------

/// Minimum required length of a moon genome for orbital extraction.
///
/// WHY 24: bytes `[16..24]` are the highest orbital bytes read here;
/// `parse_moon` requires the full 256-byte genome anyway.
pub const MOON_ORBITAL_BYTES_MIN: usize = 24;

/// Inner edge of the Roche-zone ring band region, in parent radii (`R_p`).
pub const RING_INNER_EDGE_RP: f64 = 1.35;
/// Outer limit of the Roche-zone ring band region, in parent radii.
pub const RING_OUTER_LIMIT_RP: f64 = 3.20;
/// Radial step per `ring_rank` inside the Roche zone.
pub const RING_RANK_STEP_RP: f64 = 0.32;
/// Jitter of the inner edge from `moon_genome[16..18]`.
pub const RING_INNER_JITTER_RP: f64 = 0.08;
/// Base band width in parent radii.
pub const RING_WIDTH_BASE_RP: f64 = 0.14;
/// Jitter of the band width from `moon_genome[18..20]`.
pub const RING_WIDTH_JITTER_RP: f64 = 0.14;
/// Base optical depth of a ring band.
pub const RING_OPTICAL_DEPTH_BASE: f64 = 0.25;
/// Optical depth span covered by `moon_genome[20..22]`.
pub const RING_OPTICAL_DEPTH_SPAN: f64 = 0.65;

/// Minimum moon semi-major axis in parent radii — strictly outside the ring
/// Roche zone (§3.2.B.3: `a_m_Rp >= 3.8 R_p`).
pub const MOON_MIN_SEMI_MAJOR_AXIS_RP: f64 = 3.8;
/// Linear outward step per `moon_rank`.
pub const MOON_SEMI_MAJOR_STEP_RP: f64 = 2.4;
/// Curvature factor: `moon_rank^1.35 * 0.9` widens spacing for late moons.
pub const MOON_SEMI_MAJOR_CURVE: f64 = 0.9;
/// Jitter of the semi-major axis from `moon_genome[16..18]`.
pub const MOON_SEMI_MAJOR_JITTER_RP: f64 = 1.1;
/// Maximum lunar eccentricity: `e_m = round(u_ecc * 0.08, 4)`.
pub const MOON_MAX_ECCENTRICITY: f64 = 0.08;
/// Orbital period of a circular 1 R_earth orbit around a 1 M_earth parent,
/// in Earth days.  Derivation (§3.2.B.3):
/// `T_0 = 2*pi*sqrt(R_earth^3 / mu_earth) = 5060.84 s = 0.0585745 days`
/// with `R_earth = 6.371e6 m`, `mu_earth = GM_earth = 3.986004418e14 m^3/s^2`.
pub const LUNAR_PERIOD_CONSTANT_DAYS: f64 = 0.0585745;
/// Mass floor for the lunar period denominator (zero-mass guard):
/// `T_m = 0.0585745 * (a_m_Rp * R_p)^1.5 / sqrt(max(M_p, 0.0005))`.
pub const MOON_PARENT_MASS_FLOOR_EARTH: f64 = 0.0005;

/// The four unpacked lunar/ring orbital values from `moon_genome[16..24]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoonOrbitalParams {
    /// `u_rad = u16_be(genome[16..18]) / 65535.0` — radial placement entropy.
    pub u_rad: f64,
    /// `u_ecc = u16_be(genome[18..20]) / 65535.0` — eccentricity / width entropy.
    pub u_ecc: f64,
    /// `u_phase = u16_be(genome[20..22]) / 65536.0` — epoch mean anomaly phase
    /// (moons) / optical depth (rings).
    pub u_phase: f64,
    /// `u_omega = u16_be(genome[22..24]) / 65536.0` — argument of periapsis
    /// (moons; unused by ring bands).
    pub u_omega: f64,
}

/// Unpack `moon_genome[16..24]` into normalized `[0, 1]` orbital values.
///
/// * Side effects: none (pure).  Panics only on an undersized genome slice.
/// * WHY the mixed divisors: `u_rad`/`u_ecc` divide by 65535.0 (full
///   inclusive `[0, 1]` range — belt-width-style entropy), while
///   `u_phase`/`u_omega` divide by 65536.0 so the derived angles
///   `TAU * u` land in the half-open `[0, 2*pi)`.
pub fn moon_orbital_params(moon_genome: &[u8]) -> MoonOrbitalParams {
    assert!(
        moon_genome.len() >= MOON_ORBITAL_BYTES_MIN,
        "moon genome must be at least {MOON_ORBITAL_BYTES_MIN} bytes for orbital extraction"
    );
    let u_rad = u16::from_be_bytes([moon_genome[16], moon_genome[17]]) as f64 / 65535.0;
    let u_ecc = u16::from_be_bytes([moon_genome[18], moon_genome[19]]) as f64 / 65535.0;
    let u_phase = u16::from_be_bytes([moon_genome[20], moon_genome[21]]) as f64 / 65536.0;
    let u_omega = u16::from_be_bytes([moon_genome[22], moon_genome[23]]) as f64 / 65536.0;
    MoonOrbitalParams { u_rad, u_ecc, u_phase, u_omega }
}

/// Round `val` to `decimals` decimal places (deterministic quantization).
fn round_to(val: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (val * factor).round() / factor
}

/// Non-overlapping Roche-zone ring band geometry for one
/// `SubOrbitalBodyType::RingSegment` slot (§3.2.B.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingBandGeometry {
    /// Inner edge in parent radii:
    /// `1.35 + ring_rank * 0.32 + u_rad * 0.08`.
    pub inner_radius_rp: f64,
    /// Outer edge in parent radii:
    /// `inner + 0.14 + u_ecc * 0.14`.
    pub outer_radius_rp: f64,
    /// Optical depth `tau = 0.25 + 0.65 * u_phase` (dimensionless).
    pub optical_depth: f64,
    /// Keplerian rotation period of the inner band edge around the parent
    /// (same planetary-mass formula as moons, §3.2.B.3), in Earth days.
    pub inner_edge_period_days: f64,
}

/// Compute the ring band geometry for one ring segment.
///
/// * Inputs: `moon_genome` — the 256-byte sub-orbital genome;
///   `ring_rank` — 0-based index among ring segments of this planet;
///   parent mass in Earth masses and parent radius in Earth radii.
/// * Output: bands strictly inside `[1.35, 3.20] R_p`, monotonic and
///   non-overlapping in `ring_rank` (`r_inner` grows by 0.32 per rank).
/// * Side effects: none (pure).
pub fn ring_band_geometry(
    moon_genome: &[u8],
    ring_rank: u32,
    parent_mass_earth: f64,
    parent_radius_earth: f64,
) -> RingBandGeometry {
    let p = moon_orbital_params(moon_genome);
    let inner_radius_rp =
        RING_INNER_EDGE_RP + (ring_rank as f64) * RING_RANK_STEP_RP + p.u_rad * RING_INNER_JITTER_RP;
    let outer_radius_rp = inner_radius_rp + RING_WIDTH_BASE_RP + p.u_ecc * RING_WIDTH_JITTER_RP;
    RingBandGeometry {
        inner_radius_rp,
        outer_radius_rp,
        optical_depth: RING_OPTICAL_DEPTH_BASE + RING_OPTICAL_DEPTH_SPAN * p.u_phase,
        inner_edge_period_days: moon_orbital_period_days(inner_radius_rp, parent_radius_earth, parent_mass_earth),
    }
}

/// Moon semi-major axis in parent radii (§3.2.B.3):
/// `a_m_Rp = 3.8 + moon_rank * 2.4 + moon_rank^1.35 * 0.9 + u_rad * 1.1`.
///
/// * Side effects: none (pure).  Strictly monotonic in `moon_rank` (the
///   `rank^1.35 * 0.9` term dominates the `u_rad * 1.1 <= 1.1` jitter for
///   every `moon_rank >= 1`; at rank 0 the floor is 3.8 > 1.1).
pub fn moon_semi_major_axis_rp(moon_genome: &[u8], moon_rank: u32) -> f64 {
    let p = moon_orbital_params(moon_genome);
    MOON_MIN_SEMI_MAJOR_AXIS_RP
        + (moon_rank as f64) * MOON_SEMI_MAJOR_STEP_RP
        + (moon_rank as f64).powf(1.35) * MOON_SEMI_MAJOR_CURVE
        + p.u_rad * MOON_SEMI_MAJOR_JITTER_RP
}

/// Moon eccentricity from the genome: `e_m = round(u_ecc * 0.08, 4)`.
///
/// * Side effects: none (pure).
pub fn moon_eccentricity(moon_genome: &[u8]) -> f64 {
    round_to(moon_orbital_params(moon_genome).u_ecc * MOON_MAX_ECCENTRICITY, 4)
}

/// Moon epoch mean anomaly: `m0 = TAU * u_phase` in `[0, 2*pi)`.
///
/// * Side effects: none (pure).
pub fn moon_epoch_mean_anomaly(moon_genome: &[u8]) -> f64 {
    TAU * moon_orbital_params(moon_genome).u_phase
}

/// Moon argument of periapsis: `omega_m = TAU * u_omega` in `[0, 2*pi)`.
///
/// * Side effects: none (pure).
pub fn moon_arg_of_periapsis(moon_genome: &[u8]) -> f64 {
    TAU * moon_orbital_params(moon_genome).u_omega
}

/// Physical Keplerian period around the parent planet (§3.2.B.3):
/// `T_m_days = 0.0585745 * (a_m_Rp * R_p)^1.5 / sqrt(max(M_p, 0.0005))`.
///
/// * Inputs: `a_m_rp` — semi-major axis in parent radii; `R_p` — parent
///   radius in Earth radii; `M_p` — parent mass in Earth masses.
/// * Output: orbital period in Earth days.  Real astrophysical periods
///   emerge automatically (Earth's Moon ≈ 27.4 d, Io ≈ 1.77 d).
/// * Side effects: none (pure).  The `max(M_p, 0.0005)` floor keeps the
///   result finite and positive even for zero-mass parents (no NaN/Inf).
pub fn moon_orbital_period_days(
    a_m_rp: f64,
    parent_radius_earth: f64,
    parent_mass_earth: f64,
) -> f64 {
    let effective_mass = if parent_mass_earth > MOON_PARENT_MASS_FLOOR_EARTH {
        parent_mass_earth
    } else {
        MOON_PARENT_MASS_FLOOR_EARTH
    };
    LUNAR_PERIOD_CONSTANT_DAYS * (a_m_rp * parent_radius_earth).powf(1.5) / effective_mass.sqrt()
}

/// Full 2D Keplerian state of one moon around its parent at `t_ms`,
/// with coordinates in parent radii (`R_p`).
///
/// * Purpose: the Tier-2 planetary-system renderer's lunar positions —
///   the exact same 6-step Newton-Raphson solver as planets, applied with
///   `a = a_m_Rp` (parent-radius units), `e_m`, `m0`, `omega_m`, and the
///   physical period `T_m_days`.
/// * Side effects: none (pure).
pub fn moon_orbital_position_2d(
    moon_genome: &[u8],
    moon_rank: u32,
    parent_mass_earth: f64,
    parent_radius_earth: f64,
    t_ms: i64,
) -> OrbitalPosition {
    let a_m_rp = moon_semi_major_axis_rp(moon_genome, moon_rank);
    kepler_orbit_position_2d(
        a_m_rp,
        moon_eccentricity(moon_genome),
        moon_orbital_period_days(a_m_rp, parent_radius_earth, parent_mass_earth),
        moon_epoch_mean_anomaly(moon_genome),
        moon_arg_of_periapsis(moon_genome),
        t_ms,
    )
}

// =============================================================================
// Tests — SE Run #1692, Chunk 1 (TC-016-003 .. TC-016-006)
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};
    use crate::genesis::planet::{derive_planet_genome, parse_planet};
    use crate::genesis::star::{generate_star_genome, parse_star};

    /// Two-assertion helper: value within `tol` of the reference literal.
    fn close(actual: f64, expected: f64, tol: f64, what: &str) {
        assert!(
            (actual - expected).abs() < tol,
            "{what}: expected {expected}, got {actual} (|d| = {})",
            (actual - expected).abs()
        );
    }

    // -------------------------------------------------------------------------
    // TC-016-003 — `planet_genome[48..52]` extraction, half-open `[0, 2pi)`
    // bounds, and zero-perturbation invariant.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_003_planet_orbital_bytes_half_open_and_zero_perturbation() {
        // --- Boundary 1: all-zero bytes → M_0 == 0.0, omega == 0.0. ---
        let zero_genome = vec![0u8; 512];
        close(planet_epoch_mean_anomaly(&zero_genome), 0.0, 1e-15, "M_0 at raw=0");
        close(planet_arg_of_periapsis(&zero_genome), 0.0, 1e-15, "omega at raw=0");

        // --- Boundary 2: all-0xFF bytes → strictly < 2*pi (half-open). ---
        // Derivation: raw = 65535 → 65535/65536 * 2*pi = 6.283089434873545…
        let max_genome = vec![0xFFu8; 512];
        let m0_max = planet_epoch_mean_anomaly(&max_genome);
        close(m0_max, (65535.0 / 65536.0) * TAU, 1e-15, "M_0 at raw=65535");
        assert!(m0_max < TAU, "M_0 must be strictly < 2*pi (half-open)");
        assert!(m0_max >= 0.0, "M_0 must be >= 0");
        let omega_max = planet_arg_of_periapsis(&max_genome);
        close(omega_max, (65535.0 / 65536.0) * TAU, 1e-15, "omega at raw=65535");
        assert!(omega_max < TAU, "omega must be strictly < 2*pi (half-open)");

        // --- Perturbation: flip all 4 bytes in planet_raw[48..52]. ---
        // Invariant: bytes [48..52] are unread by parse_planet (Step 2
        // §3.1 audit), so every field parse_planet *reads* — physical,
        // thermal, geological, elemental, habitability — plus the star
        // genome and genesis certificate stay bit-for-bit identical; only
        // the extracted M_0/omega change.
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let star = parse_star(&star_genome);
        let planet_raw = derive_planet_genome(&star_genome, 0);
        let baseline = parse_planet(&planet_raw, 0, &star);

        let mut flipped = planet_raw.clone();
        for b in &mut flipped[48..52] {
            *b ^= 0xFF;
        }
        let perturbed = parse_planet(&flipped, 0, &star);

        // M_0 and omega MUST change.
        assert_ne!(
            planet_epoch_mean_anomaly(&planet_raw),
            planet_epoch_mean_anomaly(&flipped),
            "flipping genome[48..52] must change M_0"
        );
        assert_ne!(
            planet_arg_of_periapsis(&planet_raw),
            planet_arg_of_periapsis(&flipped),
            "flipping genome[48..52] must change omega"
        );

        // Every parse_planet-read field stays bit-for-bit identical.
        // NOTE (spec deviation, disclosed in the Chunk 1 report): the
        // moon *payloads* are NOT part of this invariant because
        // derive_moon_genome hashes the FULL planet genome (§2.4); only
        // the fields parse_planet reads directly are claimed invariant.
        assert_eq!(perturbed.orbital_index, baseline.orbital_index);
        assert_eq!(perturbed.body_type, baseline.body_type);
        assert_eq!(perturbed.orbital_radius_au, baseline.orbital_radius_au);
        assert_eq!(perturbed.orbital_eccentricity, baseline.orbital_eccentricity);
        assert_eq!(perturbed.orbital_period_days, baseline.orbital_period_days);
        assert_eq!(perturbed.mass_earth, baseline.mass_earth);
        assert_eq!(perturbed.radius_earth, baseline.radius_earth);
        assert_eq!(perturbed.density_gcc, baseline.density_gcc);
        assert_eq!(perturbed.surface_gravity, baseline.surface_gravity);
        assert_eq!(perturbed.escape_velocity_kms, baseline.escape_velocity_kms);
        assert_eq!(perturbed.rotation_period_hours, baseline.rotation_period_hours);
        assert_eq!(perturbed.axial_tilt, baseline.axial_tilt);
        assert_eq!(perturbed.magnetic_field, baseline.magnetic_field);
        assert_eq!(perturbed.max_rings, baseline.max_rings);
        assert_eq!(perturbed.sub_orbital_slots, baseline.sub_orbital_slots);
        assert_eq!(perturbed.surface_temp_min, baseline.surface_temp_min);
        assert_eq!(perturbed.surface_temp_max, baseline.surface_temp_max);
        assert_eq!(perturbed.surface_temp_avg, baseline.surface_temp_avg);
        assert_eq!(perturbed.core_temp, baseline.core_temp);
        assert_eq!(perturbed.atmospheric_pressure, baseline.atmospheric_pressure);
        assert_eq!(perturbed.greenhouse_factor, baseline.greenhouse_factor);
        assert_eq!(perturbed.weather_severity, baseline.weather_severity);
        assert_eq!(perturbed.albedo, baseline.albedo);
        assert_eq!(perturbed.geological_activity, baseline.geological_activity);
        assert_eq!(perturbed.terrain_roughness, baseline.terrain_roughness);
        assert_eq!(perturbed.water_coverage, baseline.water_coverage);
        assert_eq!(perturbed.ice_coverage, baseline.ice_coverage);
        assert_eq!(perturbed.elements, baseline.elements);
        assert_eq!(perturbed.habitability_score, baseline.habitability_score);
        // Sub-orbital slot count (genome byte 43) is unchanged.
        assert_eq!(perturbed.moons.len(), baseline.moons.len());

        // The star genome itself is untouched (it is the derivation root).
        assert_eq!(star.raw_genome, star_genome);
    }

    // -------------------------------------------------------------------------
    // TC-016-004 — Non-identity planetary Kepler solver & 2D position
    // (Fixture P1) + mutation kills.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_004_planet_kepler_solver_fixture_p1_and_mutation_kills() {
        // Fixture P1 (TC-016-004): genome[48..52] = [0x5A, 0x3C, 0xB4, 0x19]
        // → raw_m0 = 0x5A3C = 23100, raw_omega = 0xB419 = 46105;
        // a = 1.68 AU, e = 0.23, T = 714.35 days, t = 1_798_301_234_567 ms.
        let mut planet_genome = vec![0u8; 512];
        planet_genome[48..52].copy_from_slice(&[0x5A, 0x3C, 0xB4, 0x19]);
        let (a, e, t_days, t_ms) = (1.68f64, 0.23f64, 714.35f64, 1_798_301_234_567i64);

        // Derivation of every expected literal below: independently
        // re-implemented in Python (IEEE-754 double precision) from the
        // §3.2 formulas; identical to the hand-derived references in
        // tests/TEST-CASES-ISSUE-16.md §1 (TC-016-004).
        let m0 = planet_epoch_mean_anomaly(&planet_genome);
        let omega = planet_arg_of_periapsis(&planet_genome);
        // raw/65536 * 2*pi: 23100/65536 = 0.352478…, 46105/65536 = 0.703476…
        close(m0, 2.214684762510, 1e-12, "P1 M_0");
        close(omega, 4.420261514092, 1e-12, "P1 omega");

        let pos = planet_orbital_position(&planet_genome, a, e, t_days, t_ms);
        // T_ms = 714.35 * 86_400_000 = 61_719_840_000; rem_euclid(t, T_ms)
        // = 8_425_874_567 → frac = 0.136518088300 (Python-verified).
        // M(t) = rem_euclid(M_0 + 2*pi*frac, 2*pi):
        close(pos.mean_anomaly_rad, 3.072453209083, 1e-12, "P1 M(t)");
        // 6-iteration Newton from E_0 = M + e*sin(M):
        close(pos.eccentric_anomaly_rad, 3.085376187129, 1e-12, "P1 E");
        close(pos.true_anomaly_rad, 3.097109135825, 1e-12, "P1 nu");
        // r = a*(1 - e*cos(E)):
        close(pos.radius, 2.065789592540, 1e-12, "P1 r_au");
        // theta = nu + omega = 7.517370649917 rad (> 2*pi, cos/sin periodic):
        close(pos.polar_angle_rad, 7.517370649917, 1e-12, "P1 theta");
        close(pos.x, 0.682310000964, 1e-12, "P1 x_au");
        close(pos.y, 1.949856328869, 1e-12, "P1 y_au");

        // Kepler residual must be at machine precision.
        let residual =
            (pos.eccentric_anomaly_rad - e * pos.eccentric_anomaly_rad.sin() - pos.mean_anomaly_rad).abs();
        assert!(residual < 1e-15, "P1 Kepler residual {residual} must be < 1e-15");

        // --- Mutation kill checks (TC-016-004): every bug class fails. ---
        // Kill 1 — dropping omega (omega := 0) shifts x by > 2.74 AU.
        let no_omega = kepler_orbit_position_2d(a, e, t_days, m0, 0.0, t_ms);
        close(no_omega.x, -2.063746, 1e-6, "P1 mutation: no-omega x");
        assert!(
            (no_omega.x - pos.x).abs() > 2.74,
            "dropping omega must shift x by > 2.74 AU (got {})",
            (no_omega.x - pos.x).abs()
        );
        // Kill 2 — ignoring eccentricity (e := 0) shifts x by > 0.088 AU.
        let circular = kepler_orbit_position_2d(a, 0.0, t_days, m0, omega, t_ms);
        close(circular.x, 0.593812, 1e-6, "P1 mutation: e=0 x");
        assert!(
            (circular.x - pos.x).abs() > 0.088,
            "e=0 must shift x by > 0.088 AU (got {})",
            (circular.x - pos.x).abs()
        );
        // Kill 3 — sign flip in r = a*(1 - e*cos(E)) → a*(1 + e*cos(E))
        // shifts x to ≈ 0.427465 (|dx| > 0.254 AU).
        let flipped_radius = a * (1.0 + e * pos.eccentric_anomaly_rad.cos());
        let flipped_x = flipped_radius * pos.polar_angle_rad.cos();
        close(flipped_x, 0.427465, 1e-6, "P1 mutation: radius-sign-flip x");
        assert!(
            (flipped_x - pos.x).abs() > 0.254,
            "radius sign flip must shift x by > 0.254 AU (got {})",
            (flipped_x - pos.x).abs()
        );
    }

    // -------------------------------------------------------------------------
    // TC-016-005 — High-eccentricity negative-epoch wrap (Fixture P2),
    // binary star barycenter, and asteroid belt geometry.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_005_fixture_p2_binary_and_belt() {
        // --- Fixture P2: negative pre-epoch timestamp, high eccentricity. ---
        let mut planet_genome = vec![0u8; 512];
        planet_genome[48..52].copy_from_slice(&[0xC1, 0x07, 0x3E, 0x8A]);
        // raw_m0 = 0xC107 = 49415, raw_omega = 0x3E8A = 16010;
        // a = 4.35 AU, e = 0.27, T = 2912.6 days, t = -43_219_876_543 ms.
        let pos = planet_orbital_position(&planet_genome, 4.35, 0.27, 2912.6, -43_219_876_543);
        // All literals Python-verified against the §3.2 formulas
        // (TEST-CASES-ISSUE-16.md §1, TC-016-005): Euclidean modulo turns
        // the negative t into frac = 0.828253089137 and a positive M.
        close(pos.mean_anomaly_rad, 3.658486122695, 1e-12, "P2 M");
        close(pos.eccentric_anomaly_rad, 3.551006714403, 1e-12, "P2 E");
        close(pos.true_anomaly_rad, 3.453840823750, 1e-12, "P2 nu");
        close(pos.radius, 5.427432538664, 1e-12, "P2 r_au");
        close(pos.x, 1.481069066720, 1e-12, "P2 x_au");
        close(pos.y, -5.221442174472, 1e-12, "P2 y_au");
        let residual = (pos.eccentric_anomaly_rad
            - 0.27 * pos.eccentric_anomaly_rad.sin()
            - pos.mean_anomaly_rad)
            .abs();
        assert!(residual < 1e-15, "P2 Kepler residual {residual} must be < 1e-15");
        // Every output is finite — no NaN/Inf from the negative timestamp.
        assert!(pos.x.is_finite() && pos.y.is_finite() && pos.radius.is_finite());

        // --- Binary star barycenter (fixture: M_pri = 1.35, M_comp = 0.65,
        // d = 0.04 AU). Derivations: q = 0.65/2.00 = 0.325;
        // primary radius = q*d = 0.013 AU; companion = (1-q)*d = 0.027 AU;
        // T_bin = 365.25 * 0.04^1.5 / sqrt(2.0) = 2.066166014627 d. ---
        let orbit = binary_star_orbit(1.35, 0.65, BINARY_SEPARATION_AU);
        close(orbit.mass_ratio, 0.325, 1e-12, "binary q");
        close(orbit.primary_orbit_radius_au, 0.013, 1e-12, "binary primary radius");
        close(orbit.companion_orbit_radius_au, 0.027, 1e-12, "binary companion radius");
        close(orbit.period_days, 2.066166014627, 1e-12, "binary period days");
        // Strictly inside the innermost planet slot (base_au >= 0.08 AU):
        assert!(
            orbit.primary_orbit_radius_au + orbit.companion_orbit_radius_au < 0.08,
            "binary pair must sit inside the innermost planet slot"
        );
        // Barycentric positions: opposite phases, equal and opposite radii.
        let ((px, py), (cx, cy)) = binary_star_positions_2d(&orbit, 1_798_301_234_567);
        let pr = (px * px + py * py).sqrt();
        let cr = (cx * cx + cy * cy).sqrt();
        close(pr, orbit.primary_orbit_radius_au, 1e-12, "primary on its circle");
        close(cr, orbit.companion_orbit_radius_au, 1e-12, "companion on its circle");
        // The pair is diametrically opposed through the barycenter (0, 0):
        // position vectors are collinear (cross product ≈ 0) and point in
        // opposite directions (dot product < 0).
        let cross = px * cy - py * cx;
        close(cross, 0.0, 1e-15, "binary positions are collinear with barycenter");
        let dot = px * cx + py * cy;
        assert!(dot < 0.0, "companion must orbit anti-phase to the primary (dot = {dot})");
        // Mass-weighted lever arms: M_pri * r_pri == M_comp * r_comp.
        close(1.35 * pr, 0.65 * cr, 1e-12, "barycenter mass balance");

        // --- Asteroid belt geometry (fixture: a = 2.85 AU, raw = 23100,
        // T = 1756.2 days). delta_a = 2.85*(0.04 + 0.06*(23100/65535)) =
        // 0.174274662 AU (Python-verified per the §3.2.A.5 formula; the
        // TEST-CASES doc literal 0.174276463 carries a hand-arithmetic
        // rounding slip in the 6th decimal — the formula is authoritative).
        // Angular velocity = 2*pi / (1756.2 * 86_400_000) rad/ms. ---
        let belt = asteroid_belt_geometry(2.85, 23100, 1756.2);
        close(belt.radial_half_width_au, 0.174274662394, 1e-9, "belt radial half-width");
        close(
            belt.angular_velocity_rad_per_ms,
            TAU / (1756.2 * MS_PER_DAY),
            1e-18,
            "belt angular velocity",
        );
        assert!(belt.radial_half_width_au.is_finite() && belt.angular_velocity_rad_per_ms.is_finite());
    }

    // -------------------------------------------------------------------------
    // TC-016-006 — `moon_genome[16..24]` Roche-zone rings vs. physical
    // Keplerian lunar orbits (Fixtures M1, R0, R1, zero-mass clamp,
    // Earth-Moon & Io astrophysical sanity).
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_006_moon_keplerian_orbits_and_ring_bands() {
        // --- Fixture M1: moon_rank = 2, M_p = 14.6 M_earth,
        // R_p = 3.85 R_earth, t = 1_798_301_234_567 ms. All literals
        // Python-verified per the §3.2.B formulas
        // (TEST-CASES-ISSUE-16.md §1, TC-016-006). ---
        let mut moon_genome = vec![0u8; 256];
        moon_genome[16..24].copy_from_slice(&[0x92, 0x49, 0xD5, 0x55, 0x4C, 0xCC, 0xA8, 0x11]);
        let (m_p, r_p, t_ms) = (14.6f64, 3.85f64, 1_798_301_234_567i64);

        let p = moon_orbital_params(&moon_genome);
        // raw_rad = 0x9249 = 37449 → 37449/65535 = 0.571435111…
        close(p.u_rad, 37449.0 / 65535.0, 1e-15, "M1 u_rad");
        // raw_ecc = 0xD555 = 54613 → 54613/65535 = 0.833340963…
        close(p.u_ecc, 54613.0 / 65535.0, 1e-15, "M1 u_ecc");
        // raw_phase = 0x4CCC = 19660 → 19660/65536 = 0.299987793…
        close(p.u_phase, 19660.0 / 65536.0, 1e-15, "M1 u_phase");
        // raw_omega = 0xA811 = 43025 → 43025/65536 = 0.656509399…
        close(p.u_omega, 43025.0 / 65536.0, 1e-15, "M1 u_omega");

        // a_m_Rp = 3.8 + 2*2.4 + 2^1.35*0.9 + u_rad*1.1 = 11.522787751285:
        let a_m = moon_semi_major_axis_rp(&moon_genome, 2);
        close(a_m, 11.522787751285, 1e-9, "M1 a_m_Rp");
        assert!(a_m >= MOON_MIN_SEMI_MAJOR_AXIS_RP, "moons sit outside the ring Roche zone (>= 3.8 R_p)");
        // e_m = round(u_ecc * 0.08, 4) = round(0.066667277…, 4) = 0.0667:
        close(moon_eccentricity(&moon_genome), 0.0667, 1e-12, "M1 e_m");
        // m0 = 2*pi * u_phase = 1.884878893114; omega = 4.124970212424:
        close(moon_epoch_mean_anomaly(&moon_genome), 1.884878893114, 1e-12, "M1 m0");
        close(moon_arg_of_periapsis(&moon_genome), 4.124970212424, 1e-12, "M1 omega_m");
        // T_m = 0.0585745 * (11.522787751285 * 3.85)^1.5 / sqrt(14.6):
        let t_m = moon_orbital_period_days(a_m, r_p, m_p);
        close(t_m, 4.529597370407, 1e-9, "M1 T_m_days");

        let pos = moon_orbital_position_2d(&moon_genome, 2, m_p, r_p, t_ms);
        close(pos.mean_anomaly_rad, 2.123160898365, 1e-10, "M1 M");
        close(pos.eccentric_anomaly_rad, 2.177940326552, 1e-10, "M1 E");
        close(pos.x, 11.928956859361, 1e-10, "M1 x_Rp");
        close(pos.y, 0.878692284263, 1e-10, "M1 y_Rp");
        let residual =
            (pos.eccentric_anomaly_rad - moon_eccentricity(&moon_genome) * pos.eccentric_anomaly_rad.sin()
                - pos.mean_anomaly_rad).abs();
        assert!(residual < 1e-13, "M1 Kepler residual {residual} must be tiny");
        assert!(pos.x.is_finite() && pos.y.is_finite());

        // --- Ring fixtures R0 (rank 0) and R1 (rank 1). ---
        // R0: u_rad = 0x8000/65535 = 0.500007629…, u_ecc = 0xC000/65535,
        // u_phase = 0x4000/65536 = 0.25 → inner = 1.35 + 0 + 0.5*0.08 =
        // 1.390000610361; outer = inner + 0.14 + 0.750007629*0.14 =
        // 1.635002212558; tau = 0.25 + 0.65*0.25 = 0.4125. ---
        let mut r0 = vec![0u8; 256];
        r0[16..24].copy_from_slice(&[0x80, 0x00, 0xC0, 0x00, 0x40, 0x00, 0x10, 0x00]);
        let ring0 = ring_band_geometry(&r0, 0, m_p, r_p);
        close(ring0.inner_radius_rp, 1.390000610361, 1e-9, "R0 inner");
        close(ring0.outer_radius_rp, 1.635002212558, 1e-9, "R0 outer");
        close(ring0.optical_depth, 0.4125, 1e-12, "R0 tau");

        // R1: u_rad = 0x6000/65535 = 0.375005722…, u_ecc = 0xA000/65535,
        // u_phase = 0xB000/65536 = 0.6875 → inner = 1.35 + 0.32 +
        // 0.375005722*0.08 = 1.700000457771; outer = inner + 0.14 +
        // 0.625004768*0.14 = 1.927501792935; tau = 0.696875. ---
        let mut r1 = vec![0u8; 256];
        r1[16..24].copy_from_slice(&[0x60, 0x00, 0xA0, 0x00, 0xB0, 0x00, 0x20, 0x00]);
        let ring1 = ring_band_geometry(&r1, 1, m_p, r_p);
        close(ring1.inner_radius_rp, 1.700000457771, 1e-9, "R1 inner");
        close(ring1.outer_radius_rp, 1.927501792935, 1e-9, "R1 outer");
        close(ring1.optical_depth, 0.696875, 1e-12, "R1 tau");

        // Roche-zone containment and non-overlap (§3.2.B.2):
        for ring in [&ring0, &ring1] {
            assert!(
                ring.inner_radius_rp >= RING_INNER_EDGE_RP && ring.outer_radius_rp <= RING_OUTER_LIMIT_RP,
                "ring band [{}, {}] must sit inside [1.35, 3.20] R_p",
                ring.inner_radius_rp,
                ring.outer_radius_rp
            );
        }
        assert!(
            ring0.outer_radius_rp < ring1.inner_radius_rp,
            "R0 and R1 bands must not overlap (R0 outer {} !< R1 inner {})",
            ring0.outer_radius_rp,
            ring1.inner_radius_rp
        );

        // --- Strictly monotonic outward moon spacing across ranks. ---
        let ranks = [0u32, 1, 2, 3, 4, 5];
        let axes: Vec<f64> = ranks.iter().map(|&r| moon_semi_major_axis_rp(&moon_genome, r)).collect();
        for w in axes.windows(2) {
            assert!(w[1] > w[0], "moon semi-major axes must strictly increase with rank: {axes:?}");
        }
        // Every moon strictly outside the ring Roche zone:
        assert!(axes.iter().all(|&a| a >= MOON_MIN_SEMI_MAJOR_AXIS_RP));

        // --- Zero-mass parent clamp: no NaN/Inf, finite positive period. ---
        // Derivation: max(0.0, 0.0005) = 0.0005 →
        // T = 0.0585745 * (3.8 * 1.0)^1.5 / sqrt(0.0005) = 19.404344789 d.
        let zero_mass_period = moon_orbital_period_days(MOON_MIN_SEMI_MAJOR_AXIS_RP, 1.0, 0.0);
        assert!(zero_mass_period.is_finite() && zero_mass_period > 0.0, "zero-mass parent must clamp, not NaN");
        close(zero_mass_period, 19.404344789, 1e-6, "zero-mass clamped period");
        let tiny_mass_period = moon_orbital_period_days(MOON_MIN_SEMI_MAJOR_AXIS_RP, 1.0, 0.0001);
        close(tiny_mass_period, zero_mass_period, 1e-12, "0.0001 M also clamps to the 0.0005 floor");

        // --- Astrophysical sanity: Earth's Moon and Io. ---
        // Derivation: Earth's Moon a = 60.3 R_p, R_p = 1.0, M_p = 1.0 →
        // 0.0585745 * 60.3^1.5 = 27.4274 d (real value 27.32 d);
        // Io a = 5.9 R_p, R_p = 11.2 (Jupiter), M_p = 317.8 →
        // 0.0585745 * (5.9*11.2)^1.5 / sqrt(317.8) = 1.7650 d (real 1.769 d).
        let earth_moon = moon_orbital_period_days(60.3, 1.0, 1.0);
        close(earth_moon, 27.427394821, 1e-6, "Earth's Moon period");
        assert!((earth_moon - 27.4).abs() < 0.5, "Earth's Moon must land near 27.4 d");
        let io = moon_orbital_period_days(5.9, 11.2, 317.8);
        close(io, 1.764967428, 1e-6, "Io period");
        assert!((io - 1.766).abs() < 0.05, "Io must land near 1.77 d");
    }

    // -------------------------------------------------------------------------
    // Supplemental: negative-epoch Euclidean wrap consistency across
    // mean_anomaly_at inputs (guards the rem_euclid contract used by the
    // JS mirror in Chunk 4).
    // -------------------------------------------------------------------------
    #[test]
    fn negative_epoch_mean_anomaly_is_positive_and_wrapped() {
        // Same orbit sampled 3 periods apart (+/-) must agree mod 2*pi.
        let period = 100.0; // days
        let m0 = 1.0;
        let t_a: i64 = 123_456;
        let t_shifted = t_a + (100.0 * MS_PER_DAY) as i64; // exactly one period later
        let m_a = mean_anomaly_at(m0, t_a, period);
        let m_b = mean_anomaly_at(m0, t_shifted, period);
        // WHY within 1e-9: t_shifted is exactly one period on; both wrap to
        // the identical phase (float division noise only).
        assert!((m_a - m_b).abs() < 1e-9, "one full period later must wrap to the same phase");
        // Negative timestamps produce angles in [0, 2*pi), never NaN.
        let m_neg = mean_anomaly_at(m0, -987_654_321_098, period);
        assert!(m_neg.is_finite() && m_neg >= 0.0 && m_neg < TAU, "negative t must wrap into [0, 2pi)");
    }
}