// Starbitrage — deterministic orbital math (scaffold).
//
// Mirrors src/physics/orbits.rs exactly (issue #16, AC6): every formula in
// this module is byte-identical to the Rust reference implementation, which
// is the verification authority. The full cross-language parity fixture
// suite lands with issue #16 Chunk 4.
//
// Angles are radians (IEEE-754 double, same as Rust f64). Reference epoch:
// the Unix epoch (t_ms = 0 = 1970-01-01T00:00:00.000Z).

export const TAU = 2 * Math.PI;
export const MS_PER_DAY = 86_400_000.0;

/// Euclidean modulo: the result carries the sign of the divisor, matching
/// Rust's rem_euclid for positive modulus (used by mean_anomaly_at).
export function remEuclid(x, m) {
  const r = x % m;
  return r < 0 ? r + m : r;
}

/// Mean anomaly M(t) at Unix-milliseconds t for an orbit of periodDays.
/// Matches physics::orbits::mean_anomaly_at.
export function meanAnomalyAt(m0, tMs, periodDays) {
  const periodMs = periodDays * MS_PER_DAY;
  if (!Number.isFinite(periodMs) || periodMs <= 0) {
    return remEuclid(m0, TAU);
  }
  const frac = remEuclid(tMs, periodMs) / periodMs;
  return remEuclid(m0 + TAU * frac, TAU);
}

/// Fixed 6-iteration Newton-Raphson Kepler solver (E0 = M + e*sin(M)).
/// Matches physics::orbits::solve_eccentric_anomaly.
export function solveEccentricAnomaly(m, e) {
  let ecc = m + e * Math.sin(m);
  for (let i = 0; i < 6; i++) {
    const f = ecc - e * Math.sin(ecc) - m;
    const fp = 1.0 - e * Math.cos(ecc);
    if (Math.abs(fp) < Number.MIN_VALUE) break;
    ecc -= f / fp;
  }
  return ecc;
}

/// True anomaly from the eccentric anomaly.
/// Matches physics::orbits::true_anomaly.
export function trueAnomaly(e, ecc) {
  const half = ecc / 2;
  return 2 * Math.atan2(Math.sqrt(1 + e) * Math.sin(half), Math.sqrt(1 - e) * Math.cos(half));
}

/// Full 2D Keplerian orbital state at Unix-milliseconds t.
/// Matches physics::orbits::kepler_orbit_position_2d.
export function keplerOrbitPosition2d(a, e, periodDays, m0, omega, tMs) {
  const meanAnomaly = meanAnomalyAt(m0, tMs, periodDays);
  const eccentricAnomaly = solveEccentricAnomaly(meanAnomaly, e);
  const trueAnom = trueAnomaly(e, eccentricAnomaly);
  const radius = a * (1 - e * Math.cos(eccentricAnomaly));
  const polarAngle = trueAnom + omega;
  return {
    meanAnomaly,
    eccentricAnomaly,
    trueAnomaly: trueAnom,
    radius,
    polarAngle,
    x: radius * Math.cos(polarAngle),
    y: radius * Math.sin(polarAngle),
  };
}