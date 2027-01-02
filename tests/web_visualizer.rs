//! SE Run #1692 Chunk 4 — cross-runtime & frontend test suite (issue #16).
//!
//! Executes `node` against the PURE `web/math.js` module and asserts
//! IEEE-754 `f64` parity with the Rust reference implementation
//! (`src/physics/orbits.rs`) across the TC-016-004/005/006 fixtures plus 10
//! seeded random bodies at 5 timestamps (TC-016-007), then audits DESIGN.md
//! + `web/*` for the design-token and zero-plumbing contracts
//! (TC-016-029..034).

use std::path::Path;
use std::process::Command;

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn node() -> Command {
    let mut cmd = Command::new("node");
    cmd.current_dir(repo_root());
    cmd
}

/// Run `node` on a small driver that imports web/math.js, computes the
/// fixture cases, and prints one JSON object.  Returns the parsed JSON.
fn run_math_driver(fixture: &serde_json::Value) -> serde_json::Value {
    // The driver is written to a private temp dir (mode 700 via mktemp
    // semantics — no secrets here, but keep the hygiene).
    let math_path = repo_root().join("web/math.js");
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("driver.mjs");
    let fixture_path = tmp.path().join("fixture.json");
    std::fs::write(
        &fixture_path,
        serde_json::to_vec(fixture).expect("serialize fixture"),
    )
    .expect("write fixture");
    std::fs::write(
        &driver,
        r#"
const fs = await import("node:fs");
const fixture = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const mathUrl = "file://" + process.argv[3];
const m = await import(mathUrl);
const out = [];
for (const c of fixture.cases) {
  switch (c.kind) {
    case "planet": {
      const angles = m.extractPlanetAngles(c.genome);
      const s = m.planetPositionAt(c.genome, c.a, c.e, c.periodDays, c.tMs);
      out.push({
        name: c.name,
        m0: angles.m0, omega: angles.omega,
        M: s.meanAnomalyRad, E: s.eccentricAnomalyRad, nu: s.trueAnomalyRad,
        r: s.radius, theta: s.polarAngleRad, x: s.x, y: s.y,
      });
      break;
    }
    case "moon": {
      const s = m.moonOrbitAt(c.genome, c.rank, c.parentMassEarth, c.parentRadiusEarth, c.tMs);
      out.push({
        name: c.name,
        aMRp: s.aMRp, e: s.e, m0: s.m0, omega: s.omega, periodDays: s.periodDays,
        M: s.meanAnomalyRad, E: s.eccentricAnomalyRad, nu: s.trueAnomalyRad,
        r: s.radius, theta: s.polarAngleRad, x: s.x, y: s.y,
      });
      break;
    }
    case "ring": {
      const g = m.ringBandGeometry(c.genome, c.rank, c.parentMassEarth, c.parentRadiusEarth);
      out.push({
        name: c.name,
        innerRp: g.innerRadiusRp, outerRp: g.outerRadiusRp,
        tau: g.opticalDepth, innerEdgePeriodDays: g.innerEdgePeriodDays,
      });
      break;
    }
    case "binary": {
      const orbit = m.binaryStarOrbit(c.primaryMass, c.companionMass, c.separation);
      const pos = m.binaryStarPositionsAt(orbit, c.tMs);
      out.push({
        name: c.name,
        q: orbit.massRatio, periodDays: orbit.periodDays,
        primaryR: orbit.primaryOrbitRadiusAU, companionR: orbit.companionOrbitRadiusAU,
        px: pos.primary[0], py: pos.primary[1], cx2: pos.companion[0], cy: pos.companion[1],
      });
      break;
    }
    case "belt": {
      const g = m.asteroidBeltGeometry(c.a, c.rawM0, c.periodDays);
      out.push({
        name: c.name,
        halfWidthAU: g.radialHalfWidthAU, angularVelocity: g.angularVelocityRadPerMs,
      });
      break;
    }
  }
}
console.log(JSON.stringify(out));
"#,
    )
    .expect("write driver");

    let output = node()
        .arg(driver.to_str().expect("driver path"))
        .arg(fixture_path.to_str().expect("fixture path"))
        .arg(math_path.to_str().expect("math path"))
        .output()
        .expect("spawn node");
    assert!(
        output.status.success(),
        "node driver failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout).expect("parse driver output JSON")
}

// ---------------------------------------------------------------------------
// Fixtures (TC-016-004/005/006 literals — identical to the Rust unit tests)
// ---------------------------------------------------------------------------

fn planet_genome_with(bytes: [u8; 4]) -> Vec<u8> {
    let mut g = vec![0u8; 512];
    g[48..52].copy_from_slice(&bytes);
    g
}

fn moon_genome_with(bytes: [u8; 8]) -> Vec<u8> {
    let mut g = vec![0u8; 256];
    g[16..24].copy_from_slice(&bytes);
    g
}

/// Build the full parity fixture: the hand-derived TC fixtures plus 10
/// seeded random eccentric planets + moons across 5 timestamps.
fn parity_fixture() -> serde_json::Value {
    // Timestamps: negative pre-epoch, zero, near-epoch, 2026, 2099.
    let timestamps: [i64; 5] = [-43_219_876_543, 0, 1_798_301_234, 1_798_301_234_567, 4_102_444_800_000];
    let mut cases = Vec::new();

    // P1 (TC-016-004): genome[48..52] = 5A 3C B4 19, a=1.68, e=0.23,
    // T=714.35 d, t=1_798_301_234_567 ms.
    cases.push(serde_json::json!({
        "kind": "planet", "name": "P1",
        "genome": planet_genome_with([0x5A, 0x3C, 0xB4, 0x19]),
        "a": 1.68, "e": 0.23, "periodDays": 714.35,
        "tMs": 1_798_301_234_567i64,
    }));
    // P2 (TC-016-005): high-eccentricity negative pre-epoch.
    cases.push(serde_json::json!({
        "kind": "planet", "name": "P2",
        "genome": planet_genome_with([0xC1, 0x07, 0x3E, 0x8A]),
        "a": 4.35, "e": 0.27, "periodDays": 2912.6,
        "tMs": -43_219_876_543i64,
    }));
    // Binary star (TC-016-005).
    cases.push(serde_json::json!({
        "kind": "binary", "name": "BIN",
        "primaryMass": 1.35, "companionMass": 0.65, "separation": 0.04,
        "tMs": 1_798_301_234_567i64,
    }));
    // Asteroid belt (TC-016-005).
    cases.push(serde_json::json!({
        "kind": "belt", "name": "BELT",
        "a": 2.85, "rawM0": 23_100, "periodDays": 1756.2,
    }));
    // M1 (TC-016-006): lunar Keplerian fixture.
    cases.push(serde_json::json!({
        "kind": "moon", "name": "M1",
        "genome": moon_genome_with([0x92, 0x49, 0xD5, 0x55, 0x4C, 0xCC, 0xA8, 0x11]),
        "rank": 2, "parentMassEarth": 14.6, "parentRadiusEarth": 3.85,
        "tMs": 1_798_301_234_567i64,
    }));
    // R0 / R1 (TC-016-006): ring band fixtures.
    cases.push(serde_json::json!({
        "kind": "ring", "name": "R0",
        "genome": moon_genome_with([0x80, 0x00, 0xC0, 0x00, 0x40, 0x00, 0x10, 0x00]),
        "rank": 0, "parentMassEarth": 14.6, "parentRadiusEarth": 3.85,
    }));
    cases.push(serde_json::json!({
        "kind": "ring", "name": "R1",
        "genome": moon_genome_with([0x60, 0x00, 0xA0, 0x00, 0xB0, 0x00, 0x20, 0x00]),
        "rank": 1, "parentMassEarth": 14.6, "parentRadiusEarth": 3.85,
    }));

    // 10 seeded random eccentric bodies (SHAKE256 seed labels, matching the
    // Rust side's identical derivation) x the 5 timestamps.
    for i in 0..10u32 {
        let seed = format!("tc-16-007-parity-genome-{i}");
        let genome = starbitrage::crypto::shake256(seed.as_bytes(), 512);
        // Deterministic eccentric elements per index (matches Rust side).
        let a = 0.3 + (i as f64) * 0.55;
        let e = 0.03 * (i as f64) / 10.0;
        let period_days = 200.0 + (i as f64) * 111.0;
        for (j, t) in timestamps.iter().enumerate() {
            cases.push(serde_json::json!({
                "kind": "planet", "name": format!("RND-{i}-{j}"),
                "genome": genome,
                "a": a, "e": e, "periodDays": period_days,
                "tMs": t,
            }));
        }
        // Same body as a moon (rank = i % 5) for lunar parity.
        let mgenome = starbitrage::crypto::shake256(seed.as_bytes(), 256);
        for (j, t) in timestamps.iter().enumerate() {
            cases.push(serde_json::json!({
                "kind": "moon", "name": format!("RNDM-{i}-{j}"),
                "genome": mgenome,
                "rank": i % 5,
                "parentMassEarth": 1.0 + (i as f64) * 13.7,
                "parentRadiusEarth": 0.8 + (i as f64) * 2.1,
                "tMs": t,
            }));
        }
    }

    serde_json::json!({ "cases": cases })
}

/// Close-to comparison helper with a derivation label.
fn close(actual: f64, expected: f64, tol: f64, label: &str) {
    let delta = (actual - expected).abs();
    assert!(
        delta < tol,
        "{label}: rust={expected} js={actual} |d|={delta} >= {tol}"
    );
}

// ===========================================================================
// TC-016-007 — Rust <-> Node.js orbital math parity (< 1e-9)
// ===========================================================================
#[test]
fn tc_016_007_rust_js_orbital_math_parity() {
    use starbitrage::physics::orbits as rust;

    let fixture = parity_fixture();
    let js = run_math_driver(&fixture);
    let js_cases = js.as_array().expect("array output");

    // The driver preserves fixture order per kind; index maps:
    // build a lookup by name.
    let by_name: std::collections::HashMap<String, &serde_json::Value> = js_cases
        .iter()
        .map(|c| (c["name"].as_str().expect("name").to_string(), c))
        .collect();

    for case in fixture["cases"].as_array().expect("cases array") {
        let name = case["name"].as_str().expect("name").to_string();
        let js = by_name[&name];
        match case["kind"].as_str().expect("kind") {
            "planet" => {
                let genome: Vec<u8> = case["genome"]
                    .as_array()
                    .expect("genome array")
                    .iter()
                    .map(|b| b.as_u64().expect("byte") as u8)
                    .collect();
                let a = case["a"].as_f64().expect("a");
                let e = case["e"].as_f64().expect("e");
                let period = case["periodDays"].as_f64().expect("period");
                let t = case["tMs"].as_i64().expect("t");
                let rust_state =
                    rust::planet_orbital_position(&genome, a, e, period, t);
                let m0 = rust::planet_epoch_mean_anomaly(&genome);
                let omega = rust::planet_arg_of_periapsis(&genome);
                close(js["m0"].as_f64().expect("m0"), m0, 1e-9, &format!("{name} m0"));
                close(js["omega"].as_f64().expect("omega"), omega, 1e-9, &format!("{name} omega"));
                close(js["M"].as_f64().expect("M"), rust_state.mean_anomaly_rad, 1e-9, &format!("{name} M"));
                close(js["E"].as_f64().expect("E"), rust_state.eccentric_anomaly_rad, 1e-9, &format!("{name} E"));
                close(js["r"].as_f64().expect("r"), rust_state.radius, 1e-9, &format!("{name} r"));
                close(js["x"].as_f64().expect("x"), rust_state.x, 1e-9, &format!("{name} x"));
                close(js["y"].as_f64().expect("y"), rust_state.y, 1e-9, &format!("{name} y"));
                // Zero NaN / Inf on either side (TC-016-007 step 3).
                for key in ["M", "E", "nu", "r", "x", "y"] {
                    let v = js[key].as_f64().expect(key);
                    assert!(v.is_finite(), "{name} {key} is not finite: {v}");
                }
            }
            "moon" => {
                let genome: Vec<u8> = case["genome"]
                    .as_array()
                    .expect("genome array")
                    .iter()
                    .map(|b| b.as_u64().expect("byte") as u8)
                    .collect();
                let rank = case["rank"].as_u64().expect("rank") as u32;
                let mp = case["parentMassEarth"].as_f64().expect("mp");
                let rp = case["parentRadiusEarth"].as_f64().expect("rp");
                let t = case["tMs"].as_i64().expect("t");
                let a_m = rust::moon_semi_major_axis_rp(&genome, rank);
                let period = rust::moon_orbital_period_days(a_m, rp, mp);
                let rust_state = rust::moon_orbital_position_2d(&genome, rank, mp, rp, t);
                close(js["aMRp"].as_f64().expect("aMRp"), a_m, 1e-10, &format!("{name} aMRp"));
                close(js["periodDays"].as_f64().expect("period"), period, 1e-10, &format!("{name} period"));
                close(js["x"].as_f64().expect("x"), rust_state.x, 1e-9, &format!("{name} x"));
                close(js["y"].as_f64().expect("y"), rust_state.y, 1e-9, &format!("{name} y"));
            }
            "ring" => {
                let genome: Vec<u8> = case["genome"]
                    .as_array()
                    .expect("genome array")
                    .iter()
                    .map(|b| b.as_u64().expect("byte") as u8)
                    .collect();
                let rank = case["rank"].as_u64().expect("rank") as u32;
                let mp = case["parentMassEarth"].as_f64().expect("mp");
                let rp = case["parentRadiusEarth"].as_f64().expect("rp");
                let rust_g = rust::ring_band_geometry(&genome, rank, mp, rp);
                close(js["innerRp"].as_f64().expect("inner"), rust_g.inner_radius_rp, 1e-9, &format!("{name} inner"));
                close(js["outerRp"].as_f64().expect("outer"), rust_g.outer_radius_rp, 1e-9, &format!("{name} outer"));
                close(js["tau"].as_f64().expect("tau"), rust_g.optical_depth, 1e-9, &format!("{name} tau"));
            }
            "binary" => {
                let mpri = case["primaryMass"].as_f64().expect("mpri");
                let mcomp = case["companionMass"].as_f64().expect("mcomp");
                let sep = case["separation"].as_f64().expect("sep");
                let t = case["tMs"].as_i64().expect("t");
                let orbit = rust::binary_star_orbit(mpri, mcomp, sep);
                let ((px, py), (cx, cy)) = rust::binary_star_positions_2d(&orbit, t);
                close(js["q"].as_f64().expect("q"), orbit.mass_ratio, 1e-12, &format!("{name} q"));
                close(js["periodDays"].as_f64().expect("period"), orbit.period_days, 1e-9, &format!("{name} period"));
                close(js["px"].as_f64().expect("px"), px, 1e-12, &format!("{name} px"));
                close(js["py"].as_f64().expect("py"), py, 1e-12, &format!("{name} py"));
                close(js["cx2"].as_f64().expect("cx"), cx, 1e-12, &format!("{name} cx"));
                close(js["cy"].as_f64().expect("cy"), cy, 1e-12, &format!("{name} cy"));
            }
            "belt" => {
                let a = case["a"].as_f64().expect("a");
                let raw = case["rawM0"].as_u64().expect("raw") as u16;
                let period = case["periodDays"].as_f64().expect("period");
                let rust_g = rust::asteroid_belt_geometry(a, raw, period);
                close(js["halfWidthAU"].as_f64().expect("half"), rust_g.radial_half_width_au, 1e-12, &format!("{name} half"));
                close(
                    js["angularVelocity"].as_f64().expect("angvel"),
                    rust_g.angular_velocity_rad_per_ms,
                    1e-18,
                    &format!("{name} angvel"),
                );
            }
            other => panic!("unknown case kind {other}"),
        }
    }
}

// ===========================================================================
// TC-016-029 — DESIGN.md token compliance + backend URL resolver
// ===========================================================================
#[test]
fn tc_016_029_design_md_tokens_and_backend_url_resolver() {
    let design = std::fs::read_to_string(repo_root().join("DESIGN.md")).expect("DESIGN.md");
    // All 13 spectral tokens + base palette + anomaly slate.
    for (token, hex) in [
        ("--sb-spec-o", "#6fa8ff"),
        ("--sb-spec-b", "#9bbcff"),
        ("--sb-spec-a", "#dce5ff"),
        ("--sb-spec-f", "#fbf8e8"),
        ("--sb-spec-g", "#ffe39f"),
        ("--sb-spec-k", "#ffb56b"),
        ("--sb-spec-m", "#ff6f52"),
        ("--sb-spec-wd", "#c7e4ff"),
        ("--sb-spec-ns", "#5ef2ff"),
        ("--sb-spec-bh", "#b388ff"),
        ("--sb-spec-rg", "#ff7b47"),
        ("--sb-spec-sg", "#ff9e5e"),
        ("--sb-spec-bd", "#9e4758"),
        ("--sb-void", "#03050a"),
        ("--sb-starlight", "#f0f2fa"),
        ("--sb-glass", "0.12"),
        ("--sb-anomaly", "#6e7688"),
    ] {
        assert!(
            design.contains(token) && design.contains(hex),
            "DESIGN.md must document {token} = {hex}"
        );
    }
    // styles.css defines matching custom properties (TC-016-029 step 2).
    let styles = std::fs::read_to_string(repo_root().join("web/styles.css")).expect("styles.css");
    for token in ["--sb-void", "--sb-starlight"] {
        assert!(styles.contains(token), "styles.css must define {token}");
    }
    // The resolver contract is asserted through the node driver below.
    let script = r#"
const fs = await import("node:fs");
const m = await import("file://" + process.argv[2]);
const results = [];
function check(label, got, want) {
  results.push({ label, ok: JSON.stringify(got) === JSON.stringify(want), got });
}
// Default: no query, no global -> same-origin.
check("default", m.resolveBackendConfig(new URLSearchParams(), undefined, "http://127.0.0.1:8080"),
  { origin: "http://127.0.0.1:8080", scheme: "http" });
// ?backend=https://host (with and without trailing slash) -> https.
check("query", m.resolveBackendConfig(new URLSearchParams("backend=https://starbitrage.roguesignal.io/"), undefined, "http://x"),
  { origin: "https://starbitrage.roguesignal.io", scheme: "https" });
// Global override -> http mapped to ws://.
check("global", m.resolveBackendConfig(new URLSearchParams(), "http://127.0.0.1:9999", "http://x"),
  { origin: "http://127.0.0.1:9999", scheme: "http" });
// Invalid scheme falls back to the page origin (never javascript:).
check("invalid", m.resolveBackendConfig(new URLSearchParams("backend=javascript:alert(1)"), undefined, "http://page"),
  { origin: "http://page", scheme: "http" });
// WS URL mapping: http->ws, https->wss.
check("ws", m.eventSocketUrl({ origin: "http://h", scheme: "http" }), "ws://h/ws/v1/events");
check("wss", m.eventSocketUrl({ origin: "https://h", scheme: "https" }), "wss://h/ws/v1/events");
console.log(JSON.stringify(results));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("resolver.mjs");
    std::fs::write(&driver, script).expect("write");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "resolver driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "resolver case {} failed: got {:?}",
            r["label"],
            r["got"]
        );
    }
}

// ===========================================================================
// TC-016-030/031/032/033 — frontend model contracts (node-driven)
// ===========================================================================
#[test]
fn tc_016_030_031_032_033_frontend_model_contracts() {
    let script = r#"
const m = await import("file://" + process.argv[2]);
const results = [];
function check(label, ok, detail) {
  results.push({ label, ok, detail: detail ?? "" });
}

// TC-016-030: galaxy constants match src/genesis/coordinates.rs.
check("radius", m.GALAXY_RADIUS === 50000.0);
check("arms", m.GALAXY_ARMS === 4);
check("pitch", m.GALAXY_PITCH_DEG === 12.0);
check("core", m.CORE_BULGE === 3000.0);
check("armwidth", m.ARM_WIDTH === 3000.0);
check("disk", m.DISK_THICKNESS === 1000.0);

// Ceremony beams: two provider arcs + expiry (TC-016-030 step 4).
let beams = [
  m.createCeremonyBeam([100, 100, 0], [200, 200, 0], "ab", "NewStar"),
  m.createCeremonyBeam([300, 50, 0], [200, 200, 0], "ab", "NewStar"),
];
beams[0].startAtMs = 0;
beams[1].startAtMs = 0;
let stepped = m.stepCeremonyBeams(beams, 1000, 16);
check("beams-live", stepped.length === 2 && stepped[0].progress > 0 && stepped[0].progress < 1);
stepped = m.stepCeremonyBeams(stepped, 3000, 16);
check("beams-expire", stepped.length === 0, "expired beams dropped");

// TC-016-031: recursive 4-tier zoom state machine.
let nav = m.createNavState();
check("t0", nav.tier === 0 && nav.watchedSystemId === null && nav.breadcrumb.length === 1);
nav = m.selectStar(nav, "ab", "Alpha");
check("t1", nav.tier === 1 && nav.watchedSystemId === "ab" && nav.breadcrumb.length === 2);
// Satellite-free planet: direct bypass to Tier 3 (breadcrumb length 3).
let bypass = m.selectOrbitalBody({ ...nav }, { name: "Alpha III", hasSubOrbital: false });
check("t1-leaf-bypass", bypass.tier === 3 && bypass.breadcrumb.length === 3);
// Satellite-bearing planet: Tier 2 then leaf.
let t2 = m.selectOrbitalBody({ ...nav }, { name: "Alpha II", hasSubOrbital: true });
check("t2", t2.tier === 2 && t2.breadcrumb.length === 3);
let t3 = m.selectSubOrbitalBody({ ...t2 }, "Alpha II-a");
check("t2-leaf", t3.tier === 3 && t3.breadcrumb.length === 4);
// Belt from Tier 1 bypasses Tier 2 (hasSubOrbital false).
let belt = m.selectOrbitalBody({ ...nav }, { name: "Main Belt", hasSubOrbital: false });
check("belt-bypass", belt.tier === 3 && belt.breadcrumb.length === 3);
// Upward unwinds the exact stack; Tier 0 releases the watch.
let up = m.stepUp({ ...t3 });
check("up-t2", up.tier === 2);
up = m.stepUp(up);
check("up-t1", up.tier === 1);
up = m.stepUp(up);
check("up-t0", up.tier === 0 && up.watchedSystemId === null && up.breadcrumb.length === 1);
// Breadcrumb jump truncates the stack at the hop.
let jumped = m.jumpToBreadcrumb({ ...t3 }, 1);
check("jump", jumped.tier === 1 && jumped.breadcrumb.length === 2);

// TC-016-032: exponential clock slew (16ms alpha, 2000ms convergence).
let slew = m.createClockSlew(-1850.0);
const alpha16 = 1 - Math.exp(-16 / 600.0);
let step1 = m.stepClockSlew({ ...slew }, 16);
check("slew-alpha", Math.abs((step1.displayOffsetMs - (alpha16 * -1850.0))) < 0.01,
  "step1=" + step1.displayOffsetMs);
// After ~600ms: ~63.21% converged.
let state = m.createClockSlew(-1850.0);
for (let i = 0; i < 37.5; i++) m.stepClockSlew(state, 16); // 600ms
const conv600 = state.displayOffsetMs / -1850.0;
check("slew-600", conv600 > 0.60 && conv600 < 0.66, "conv=" + conv600);
// After 2000ms: ~96.43% converged, monotonic, zero overshoot.
let state2 = m.createClockSlew(-1850.0);
let prev = 0;
let monotonic = true;
for (let i = 0; i < 125; i++) {
  m.stepClockSlew(state2, 16);
  if (state2.displayOffsetMs > prev + 1e-12) monotonic = false;
  prev = state2.displayOffsetMs;
}
const conv2000 = state2.displayOffsetMs / -1850.0;
check("slew-2000", conv2000 > 0.94 && conv2000 < 0.98 && monotonic && state2.displayOffsetMs > -1850.0,
  "conv=" + conv2000);

// TC-016-033: offline anomaly overlay is a pure UI state keyed on liveness;
// the Event Log formatter narrates in-universe only (checked fully in the
// next test's negative audit — here we assert the positive strings).
check("log-ceremony", m.formatUniverseEvent({ type: "genesis_ceremony", name: "Alpha" })
  === "Genesis synthesis complete — Alpha ignited");
check("log-online", m.formatUniverseEvent({ type: "system_online", system_id: "ab" })
  .includes("telemetry lock restored"));
check("log-offline", m.formatUniverseEvent({ type: "system_offline", system_id: "ab" })
  .includes("Signal anomaly"));

console.log(JSON.stringify(results));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("model.mjs");
    std::fs::write(&driver, script).expect("write");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "model driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "model case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

// ===========================================================================
// TC-016-034 — strict in-universe negative plumbing audit across web/* + DESIGN.md
// ===========================================================================
#[test]
fn tc_016_034_strict_in_universe_negative_plumbing_audit() {
    // Case-insensitive substring needles (TC-016-034 banned list).
    let needles: [(&str, &str); 12] = [
        ("relay-only", "UI banned"),
        ("hole-punched", "UI banned"),
        ("derived_cap", "UI banned"),
        ("peer_id", "UI banned"),
        ("peerid", "UI banned"),
        ("12d3koow", "UI banned"),
        ("/p2p-circuit", "UI banned"),
        ("/ip4/", "UI banned"),
        ("/ip6/", "UI banned"),
        ("libp2p", "UI banned"),
        ("kademlia", "UI banned"),
        ("multiaddr", "UI banned"),
    ];
    // RE-BASELINED (SE #1715, #29/TC-029-005): the file list now covers
    // the two new embedded assets — `web/galaxy.html` (the dedicated
    // visualizer route) and `web/landing.js` (the landing controller).
    let files = [
        "DESIGN.md",
        "web/index.html",
        "web/galaxy.html",
        "web/landing.js",
        "web/styles.css",
        "web/math.js",
        "web/app.js",
    ];
    for file in files {
        let content =
            std::fs::read_to_string(repo_root().join(file)).unwrap_or_else(|e| {
                panic!("read {file}: {e} — the tracked file must exist")
            });
        let lower = content.to_lowercase();
        for (needle, _) in needles {
            assert!(
                !lower.contains(needle),
                "AC8/TC-016-034: {file} contains banned plumbing term {needle:?}"
            );
        }
    }
    // The favicon is binary-ish but tracked SVG — audit it too.
    let favicon = std::fs::read_to_string(repo_root().join("web/favicon.svg"))
        .expect("favicon.svg");
    let lower = favicon.to_lowercase();
    for (needle, _) in needles {
        assert!(
            !lower.contains(needle),
            "favicon.svg contains banned term {needle:?}"
        );
    }
    // The Event Log formatter templates must be plumbing-free even when
    // exercised (TC-016-034 step 2): drive it via node.
    let script = r#"
const fs = await import("node:fs");
const m = await import("file://" + process.argv[2]);
const events = [
  { type: "genesis_ceremony", name: "Alpha", system_id: "ab" },
  { type: "system_online", system_id: "ab" },
  { type: "system_offline", system_id: "ab" },
  { type: "clock_sync", system_id: "ab", clock_offset_ms: -42, offset_sample_valid: true },
];
const lines = events.map((e) => m.formatUniverseEvent(e)).filter((l) => l !== null);
console.log(JSON.stringify(lines));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("loglines.mjs");
    std::fs::write(&driver, script).expect("write");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("node");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<String> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    let lower_all: String = lines
        .iter()
        .map(|l| l.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    for (needle, _) in needles {
        assert!(
            !lower_all.contains(needle),
            "formatted event log leaks plumbing term {needle:?}: {lines:?}"
        );
    }
    // And the WS payloads from src/daemon/web.rs's ui_event_json are
    // structurally in-universe: no key or value may carry a needle
    // (checked in the lib tests via the recursive scan; here we assert the
    // formatter's positive narration exists).
    assert!(
        lines.iter().any(|l| l.contains("Genesis synthesis complete")),
        "the ceremony narration must exist: {lines:?}"
    );
}
// ===========================================================================
// Step 6 R2 remediation seam test (R2-Blockers #1/#2): spawn the REAL
// `web::spawn_server`, fetch its REAL HTTP payloads, and drive the REAL
// `web/app.js` controller (via node) through the full 4-tier round trip.
// Kills M13a (hitTest), M13b (jumpTo wipe), and the M11/M12 seam legs.
// ===========================================================================
#[test]
fn tc_16_028_fix_api_ui_seam_end_to_end() {
    use starbitrage::daemon::galaxy::{
        self, DiscoveredSystemRecord, SystemLegitimacyProof, GALAXY_ANNOUNCE_DOMAIN,
    };
    use starbitrage::daemon::identity::NodeIdentity;
    use starbitrage::daemon::config::WebConfig;
    use starbitrage::daemon::web;

    // ---- 1. Real server on an ephemeral port backed by a seeded v7 DB ----
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("seam.db");
    {
        let conn = starbitrage::storage::init_db(db_path.to_str().unwrap()).expect("v7 db");
        drop(conn);
    }

    let identity = NodeIdentity::generate().expect("identity");
    let host_secret =
        starbitrage::daemon::entropy::secret_from_identity(&identity).expect("secret");
    let host_pk = starbitrage::daemon::entropy::pubkey_from_identity(&identity).expect("pk");

    // Deterministic seed scan: a system with BOTH a ring+moon planet AND
    // a satellite-free planet (the Tier-1 -> Tier-3 bypass shape).
    let mut seed_label = String::new();
    let mut target_system_id = String::new();
    for i in 0..64u32 {
        let label = format!("r2-seam-genome-{i}");
        let star_genome = starbitrage::crypto::shake256(label.as_bytes(), 128);
        let sys = starbitrage::genesis::reconstruct_system_from_genome(
            "ProbeStar", &star_genome, &host_pk,
        )
        .expect("reconstruct");
        let has_sub = sys.planets.iter().any(|p| {
            p.moons.iter().any(|m| {
                m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::RingSegment
            }) && p
                .moons
                .iter()
                .any(|m| m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::Moon)
        });
        let has_bare = sys.planets.iter().any(|p| p.moons.is_empty());
        if has_sub && has_bare {
            seed_label = label;
            target_system_id = galaxy::derive_system_id(&star_genome, &host_pk);
            break;
        }
    }
    assert!(!seed_label.is_empty(), "found a qualifying seed within 64 tries");

    // Seed the discovered row through the production announcement path.
    {
        let conn = rusqlite::Connection::open(&db_path).expect("reopen seed");
        let star_genome = starbitrage::crypto::shake256(seed_label.as_bytes(), 128);
        let mut announcement = galaxy::GalaxySystemAnnouncement {
            system_id: target_system_id.clone(),
            name: "ProbeStar".to_string(),
            status: "homestar".to_string(),
            host_peer_id: galaxy::peer_id_from_ed25519_pubkey(&host_pk).expect("peer"),
            host_node_pubkey: host_pk,
            genesis_pubkey: host_pk,
            star_genome,
            homeworld_name: None,
            homeworld_orbital_index: None,
            species_name: None,
            created_at: 1_798_300_000,
            announce_timestamp: 1_798_300_000,
            is_live_ceremony: false,
            proof: SystemLegitimacyProof::BootstrapSeed {
                entropy_pool: starbitrage::crypto::shake256(b"r2-seam-pool", 48),
                seed_pubkey: host_pk,
                nonce: vec![0x77u8; 16],
            },
            host_signature: Vec::new(),
        };
        let payload = galaxy::galaxy_announce_payload(&announcement);
        announcement.host_signature =
            starbitrage::crypto::sign(&host_secret, GALAXY_ANNOUNCE_DOMAIN, &payload).to_vec();
        let record =
            DiscoveredSystemRecord::from_verified_announcement(&announcement, "galactic_seed", 0)
                .expect("record");
        galaxy::upsert_discovered_system(&conn, &record).expect("upsert");
    }

    // Spawn the REAL server (tokio current-thread runtime for the test).
    let db = std::sync::Arc::new(std::sync::Mutex::new(
        rusqlite::Connection::open(&db_path).expect("server db"),
    ));
    let bus = galaxy::galaxy_event_bus();
    let web_cfg = WebConfig {
        enabled: true,
        listen_addr: "127.0.0.1:0".to_string(),
        cors_origins: vec![],
    };
    // WHY multi_thread (not current_thread): axum::serve runs in a tokio
    // task on this runtime; once block_on returns, a current-thread
    // runtime never polls it again and the node driver's fetch hangs.
    // A multi-thread runtime keeps the server task alive on a worker
    // thread while the main thread blocks on the node subprocess.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("rt");
    // RE-BASELINED (SE #1715, #32): spawn_server takes the local PeerId
    // for the WebState defense-in-depth rule — here it is the seeded
    // system's own host identity, so the row projects `online: true`.
    let local_peer_id = identity.peer_id.to_string();
    let mut handle = rt
        .block_on(web::spawn_server(&web_cfg, db, bus, local_peer_id))
        .expect("spawn");
    let addr = handle.local_addr;
    drop(handle.take_probe_rx());

    // ---- 2. The node driver: load REAL web/app.js against REAL HTTP ----
    let driver = r#"
globalThis.__STARBITRAGE_NO_BOOT__ = true;
// Minimal DOM/browser stubs so app.js loads under Node (R2-B2).
const elements = new Map();
function stubEl(id) {
  if (!elements.has(id)) {
    elements.set(id, {
      id, hidden: false, innerHTML: "", textContent: "", value: "",
      style: {}, classList: { add() {}, remove() {}, toggle() {}, contains() { return false; } },
      addEventListener() {}, append() {},
    });
  }
  return elements.get(id);
}
const canvasStub = {
  width: 1280, height: 800,
  getContext: () => ({
    setTransform() {}, fillRect() {}, beginPath() {}, arc() {}, fill() {},
    stroke() {}, moveTo() {}, lineTo() {}, closePath() {}, save() {}, restore() {},
    clip() {}, ellipse() {}, quadraticCurveTo() {}, translate() {}, rotate() {},
    scale() {}, createRadialGradient() {
      return { addColorStop() {} };
    }, createLinearGradient() {
      return { addColorStop() {} };
    },
    fillText() {}, globalAlpha: 1, font: "", fillStyle: "", strokeStyle: "", lineWidth: 1,
  }),
  addEventListener() {}, setPointerCapture() {},
};
globalThis.window = {
  innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
  location: { origin: "http://127.0.0.1:PORT", search: "" },
  addEventListener() {}, STARBITRAGE_BACKEND_URL: undefined,
};
globalThis.document = {
  getElementById: (id) => (id === "orrery" ? canvasStub : stubEl(id)),
  createElement: () => stubEl("tmp-" + Math.random()),
  body: { classList: { add() {}, remove() {}, toggle() {} } },
  readyState: "complete",
  addEventListener() {},
};
globalThis.requestAnimationFrame = () => {};

const { pathToFileURL } = await import("node:url");
const app = await import(pathToFileURL(process.argv[2]).href);
const m = await import(pathToFileURL(process.argv[3]).href);
const results = [];
function check(label, ok, detail) { results.push({ label, ok, detail: detail ?? "" }); }
const fetchJson = async (p) => {
  const r = await fetch("http://127.0.0.1:PORT" + p);
  if (!r.ok) throw new Error(p + " -> " + r.status);
  return r.json();
};

(async () => {
  // ---- loadAll consumes the REAL /api/v1/galaxy ----
  await app.loadAll();
  const s0 = app.state.systems[0];
  check("loadAll-count", app.state.systems.length === 1);
  check("loadAll-arm_index", Number.isFinite(s0.position.arm_index));
  check("loadAll-scores-object", typeof s0.scores.overall === "number" && typeof s0.scores.label === "string");

  // ---- Tier 0 -> drawGalaxy -> hover -> click star -> Tier 1 ----
  app.drawGalaxy(1_798_301_234_567);
  const sys = app.state.systemsById.get(s0.system_id);
  // Compute the same projection app.js uses (camera defaults: scale=fit).
  const scale = (Math.min(1280, 800) * 0.4) / m.GALAXY_RADIUS;
  const ct = Math.cos(0.45), st_ = Math.sin(0.45);
  const yP = sys.position.y * ct - sys.position.z * st_;
  const px = 1280 / 2 + sys.position.x * scale;
  const py = 800 / 2 + yP * scale;
  const starHit = app.hitTest(px, py);
  check("tier0-star-hit", starHit?.kind === "system", JSON.stringify(starHit));
  app.hover({ clientX: px, clientY: py });
  check("tier0-hover-tooltip", !stubEl("tooltip").hidden && stubEl("tooltip").innerHTML.includes("ProbeStar"));
  await app.click({ clientX: px, clientY: py });
  check("tier1", app.state.nav.tier === m.TIER.STAR_SYSTEM && app.state.selectedSystem === s0.system_id);

  // ---- Tier 1 -> drawStarSystem -> broad hover sweep (zero TypeError) ----
  let hoverErr = null;
  try {
    await app.drawStarSystem(1_798_301_234_567);
    for (let i = 0; i < 60; i++) {
      app.hover({ clientX: 40 + i * 20, clientY: 400 });
    }
  } catch (e) { hoverErr = String(e); }
  check("tier1-hover-no-throw", hoverErr === null, hoverErr);

  // Real detail payload: find the ring+moon planet.
  const detail = await fetchJson("/api/v1/systems/" + s0.system_id);
  const withSubIdx = detail.planets.findIndex(
    (p2) => (p2.sub_orbital_bodies || []).some((b) => b.body_type === "Moon") &&
             (p2.sub_orbital_bodies || []).some((b) => b.body_type === "Ring segment")
  );
  check("detail-has-ring-moon-planet", withSubIdx >= 0);
  const planet = detail.planets[withSubIdx];
  const moonSub = planet.sub_orbital_bodies.find((b) => b.body_type === "Moon");
  check("detail-moon-a-m-rp", Number.isFinite(moonSub.a_m_rp), JSON.stringify(moonSub));
  const ring = planet.sub_orbital_bodies.find((b) => b.body_type === "Ring segment");
  check("detail-ring-bounds", Number.isFinite(ring.r_inner_rp) && ring.r_outer_rp > ring.r_inner_rp && ring.r_outer_rp <= 3.21, JSON.stringify(ring));
  check("detail-lineage", detail.genesis_lineage && typeof detail.genesis_lineage.cert_strength === "string");

  // ---- Click the ring+moon planet -> Tier 2 ----
  // (scan the live hit registry for the orbital-body shape)
  const reg = app.hitRegistryEntries();
  const planetShape = reg.find(
    (e) => e.dispatch?.kind === "orbital-body" && e.dispatch.idx === withSubIdx
  );
  check("tier1-planet-registered", !!planetShape, JSON.stringify(reg.map((e) => e.dispatch)));
  await app.click({ clientX: planetShape.mx, clientY: planetShape.my });
  check("tier2", app.state.nav.tier === m.TIER.PLANETARY_SYSTEM, "tier=" + app.state.nav.tier);

  // ---- Tier 2: moon NOT shadowed by ring; center = central-planet-leaf ----
  await app.drawPlanetarySystem(1_798_301_234_567);
  const reg2 = app.hitRegistryEntries();
  const centerHit = app.hitTest(1280 / 2, 800 / 2);
  check("tier2-center-hit", centerHit?.kind === "central-planet-leaf", JSON.stringify(centerHit));
  const moonShape = reg2.find(
    (e) => e.dispatch?.kind === "sub-orbital-body" &&
      planet.sub_orbital_bodies[e.dispatch.subIdx]?.body_type === "Moon"
  );
  check("tier2-moon-registered", !!moonShape);
  const moonHit = app.hitTest(moonShape.mx, moonShape.my);
  check("tier2-moon-not-shadowed",
    moonHit?.kind === "sub-orbital-body" &&
      planet.sub_orbital_bodies[moonHit.subIdx]?.body_type === "Moon",
    JSON.stringify(moonHit));

  // ---- Click the moon -> Tier 3 Leaf + survey ----
  await app.click({ clientX: moonShape.mx, clientY: moonShape.my });
  check("tier3-moon-leaf", app.state.nav.tier === m.TIER.LEAF, "tier=" + app.state.nav.tier);
  await app.renderSurvey();
  const surveyHtml = stubEl("survey").innerHTML;
  check("tier3-survey-sub-elements", surveyHtml.includes("SUB-ORBITAL"), surveyHtml.slice(0, 120));
  check("tier3-survey-lineage", surveyHtml.includes("GENESIS LINEAGE"));

  // ---- M13b kill: unwind Tier 3 -> Tier 2 PRESERVES selectedPlanetIdx ----
  app.jumpTo(2);
  check("m13b-unwind-keeps-planet",
    app.state.nav.tier === m.TIER.PLANETARY_SYSTEM &&
      app.state.selectedPlanetIdx !== null && app.state.selectedPlanetIdx !== undefined,
    "planetIdx=" + app.state.selectedPlanetIdx);

  // ---- Central planet -> Tier 3 leaf (R2-B1 click arm) ----
  await app.drawPlanetarySystem(1_798_301_234_567);
  const c2 = app.hitTest(1280 / 2, 800 / 2);
  check("center-leaf-arm-reachable", c2?.kind === "central-planet-leaf");
  await app.click({ clientX: 1280 / 2, clientY: 800 / 2 });
  check("central-planet-leaf-arm", app.state.nav.tier === m.TIER.LEAF, "tier=" + app.state.nav.tier);

  // ---- Unwind to Tier 1 (keeps selectedSystem) then Tier 0 ----
  app.jumpTo(1);
  check("unwind-t1-keeps-system",
    app.state.nav.tier === m.TIER.STAR_SYSTEM && app.state.selectedSystem !== null,
    "sys=" + app.state.selectedSystem);
  app.jumpTo(0);
  check("unwind-t0", app.state.nav.tier === m.TIER.GALAXY && app.state.nav.watchedSystemId === null);

  // ---- Zero NaN across BOTH real payloads ----
  const gal = await fetchJson("/api/v1/galaxy");
  const bad = JSON.stringify([gal, detail]).match(/NaN|Infinity/g) ?? [];
  check("zero-nan", bad.length === 0, String(bad));
  console.log(JSON.stringify(results));
})().catch((e) => { console.error(e); process.exit(1); });
"#
        .replace("PORT", &addr.port().to_string());

    let driver_path = tmp.path().join("r2seam.mjs");
    std::fs::write(&driver_path, driver).expect("write driver");

    let out = node()
        .arg(driver_path.to_str().unwrap())
        .arg(repo_root().join("web/app.js").to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "r2 seam driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "r2 seam case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

// ===========================================================================
// SE Run #1715 Chunk 3 (#29 & #33): TC-029-005..016 Frontend & Seam Tests
// ===========================================================================

/// TC-029-005, TC-029-006, TC-029-007: Landing-page HTML/CSS shell, OpenGraph
/// metadata, 3 observatory pillars, v0.10.1 quick-start install strip, live
/// `/api/v1/meta` status pill + unreachable fallback, and `?backend=` link
/// forwarding.
#[test]
fn tc_029_005_006_007_landing_page_shell_meta_pillars_and_quickstart() {
    let index_html = std::fs::read_to_string(repo_root().join("web/index.html"))
        .expect("read web/index.html");
    let galaxy_html = std::fs::read_to_string(repo_root().join("web/galaxy.html"))
        .expect("read web/galaxy.html");
    let styles_css = std::fs::read_to_string(repo_root().join("web/styles.css"))
        .expect("read web/styles.css");

    // TC-029-005: semantic landmarks, OpenGraph metadata, and shell separation.
    for needle in [
        "class=\"landing-body\"",
        "<header",
        "<main",
        "<footer",
        "property=\"og:title\"",
        "property=\"og:description\"",
        "property=\"og:type\" content=\"website\"",
        "src=\"/landing.js\"",
        "aria-live=\"polite\"",
    ] {
        assert!(
            index_html.contains(needle),
            "web/index.html must contain {needle}"
        );
    }
    assert!(
        !index_html.contains("id=\"orrery\""),
        "web/index.html must not embed #orrery"
    );
    assert!(
        galaxy_html.contains("class=\"visualizer-body\"")
            && galaxy_html.contains("id=\"orrery\"")
            && galaxy_html.contains("id=\"hud-header\"")
            && galaxy_html.contains("id=\"hud-bottom\""),
        "web/galaxy.html must carry the anti-collision visualizer HUD shell"
    );

    // TC-029-007: three .glass-card pillars + v0.10.1 quick-start install strip.
    for needle in [
        "Multi-Peer Genesis Ceremonies",
        "Living Keplerian Universe",
        "Sovereign Player Nodes",
        "v0.10.1.tar.gz",
        "starbitrage-0.10.1",
        "./install.sh -y",
        "INSTALL.md",
        "/releases",
    ] {
        assert!(
            index_html.contains(needle),
            "web/index.html must document {needle}"
        );
    }

    // TC-029-005 & TC-029-017/019 CSS surface invariants.
    for css_needle in [
        "body.landing-body",
        "min-height: 100dvh",
        "overflow-x: hidden",
        "overflow-y: auto",
        "touch-action: none",
        "overscroll-behavior: contain",
        "white-space: normal",
        "tabular-nums",
    ] {
        assert!(
            styles_css.contains(css_needle),
            "web/styles.css must define {css_needle}"
        );
    }

    // TC-029-006 & TC-029-007 Node ESM controller checks (`landing.js` + `math.js`).
    let script = r#"
globalThis.__STARBITRAGE_NO_BOOT__ = true;
const http = await import('node:http');
const { pathToFileURL } = await import('node:url');

const srv = http.createServer((req, res) => {
  if (req.url === '/api/v1/meta') {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ version: '0.10.1', committed_system_count: 7 }));
  } else {
    res.writeHead(404);
    res.end();
  }
});
await new Promise((resolve) => srv.listen(0, '127.0.0.1', resolve));
const port = srv.address().port;

const links = [
  { href: '/galaxy', setAttribute(k, v) { this[k] = v; } },
  { href: '/galaxy', setAttribute(k, v) { this[k] = v; } },
];
const pill = {
  textContent: '',
  live: false,
  classList: {
    toggle(cls, on) { if (cls === 'is-live') pill.live = Boolean(on); },
    remove(cls) { if (cls === 'is-live') pill.live = false; },
  },
};
globalThis.window = {
  location: {
    origin: 'http://127.0.0.1:' + port,
    pathname: '/',
    search: '?backend=' + encodeURIComponent('http://127.0.0.1:' + port),
  },
  addEventListener() {},
  matchMedia: () => ({ matches: true }),
};
globalThis.document = {
  getElementById: (id) => (id === 'galaxy-status-pill' ? pill : null),
  querySelectorAll: () => links,
};

const landing = await import(pathToFileURL(process.argv[2]).href);
const math = await import(pathToFileURL(process.argv[3]).href);
const results = [];
const check = (label, ok, detail = '') => results.push({ label, ok, detail });

check('pill-plural', landing.formatLiveGalaxyPill({ committed_system_count: 7, version: '0.10.1' }) ===
  '● LIVE GALAXY · 7 CHARTED SYSTEMS · v0.10.1');
check('pill-singular', landing.formatLiveGalaxyPill({ committed_system_count: 1, version: '0.10.1' }) ===
  '● LIVE GALAXY · 1 CHARTED SYSTEM · v0.10.1');
check('pill-null-fallback', landing.formatLiveGalaxyPill(null) ===
  '● DEEP-SPACE OBSERVATORY · DECENTRALIZED GALAXY');

await landing.refreshStatusPill();
check('live-fetch-pill', pill.textContent === '● LIVE GALAXY · 7 CHARTED SYSTEMS · v0.10.1' && pill.live, pill.textContent);

landing.syncGalaxyLinks();
check('backend-forwarded-to-galaxy', links[0].href.startsWith('/galaxy?backend='), links[0].href);
check('static-html-galaxy-href', math.buildPageHref('galaxy', '/preview/index.html', '?backend=http://x') ===
  '/preview/galaxy.html?backend=http://x');
check('static-html-home-href', math.buildPageHref('home', '/preview/galaxy.html', '?backend=http://x') ===
  '/preview/index.html?backend=http://x');

await new Promise((resolve) => srv.close(resolve));
globalThis.window.location.search = '?backend=http%3A%2F%2F127.0.0.1%3A1';
await landing.refreshStatusPill();
check('offline-fallback-pill', pill.textContent === '● DEEP-SPACE OBSERVATORY · DECENTRALIZED GALAXY' && !pill.live, pill.textContent);

console.log(JSON.stringify(results));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("landing_test.mjs");
    std::fs::write(&driver, script).expect("write driver");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/landing.js").to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "landing test driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "landing case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

/// TC-029-008: Pure `parseDeepLinkHash` and `formatDeepLinkHash` BVA,
/// adversarial sanitization, and round-trip parity matrix (`web/math.js`).
#[test]
fn tc_029_008_deep_link_hash_parser_and_formatter_bva_matrix() {
    let script = r#"
const { pathToFileURL } = await import('node:url');
const m = await import(pathToFileURL(process.argv[2]).href);
const results = [];
const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const check = (label, got, want) =>
  results.push({ label, ok: eq(got, want), detail: JSON.stringify({ got, want }) });

const HEX = '0123456789abcdef0123456789abcdef';
const EMPTY = { systemId: null, planetIdx: null, subIdx: null, leaf: null };

check('empty-str', m.parseDeepLinkHash(''), EMPTY);
check('bare-hash', m.parseDeepLinkHash('#'), EMPTY);
check('sys-only', m.parseDeepLinkHash('#system=' + HEX),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: null });
check('bva-planet-0', m.parseDeepLinkHash('#system=' + HEX + '&planet=0'),
  { systemId: HEX, planetIdx: 0, subIdx: null, leaf: null });
check('planet-and-sub', m.parseDeepLinkHash('#system=' + HEX + '&planet=2&sub=1'),
  { systemId: HEX, planetIdx: 2, subIdx: 1, leaf: null });
check('leaf-star', m.parseDeepLinkHash('#system=' + HEX + '&leaf=star'),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: 'star' });
check('leaf-planet', m.parseDeepLinkHash('#system=' + HEX + '&planet=2&leaf=planet'),
  { systemId: HEX, planetIdx: 2, subIdx: null, leaf: 'planet' });

// Adversarial & boundary rejections.
check('uppercase-rejected', m.parseDeepLinkHash('#system=ABCDEF0123456789abcdef0123456789'), EMPTY);
check('31-chars-rejected', m.parseDeepLinkHash('#system=0123456789abcdef0123456789abcde'), EMPTY);
check('33-chars-rejected', m.parseDeepLinkHash('#system=0123456789abcdef0123456789abcdef0'), EMPTY);
check('neg-planet', m.parseDeepLinkHash('#system=' + HEX + '&planet=-1'),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: null });
check('float-and-nan', m.parseDeepLinkHash('#system=' + HEX + '&planet=1.5&sub=NaN'),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: null });
check('orphan-sub', m.parseDeepLinkHash('#system=' + HEX + '&sub=0'),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: null });
check('xss-leaf', m.parseDeepLinkHash('#system=' + HEX + '&leaf=xss<script>'),
  { systemId: HEX, planetIdx: null, subIdx: null, leaf: null });

// Formatter & round-trip parity.
const sysObj = { system_id: HEX };
check('fmt-t0', m.formatDeepLinkHash(0, sysObj, null, null), '');
check('fmt-t1', m.formatDeepLinkHash(1, sysObj, null, null), '#system=' + HEX);
check('fmt-t2', m.formatDeepLinkHash(2, sysObj, 2, null), '#system=' + HEX + '&planet=2');
check('fmt-t3-star', m.formatDeepLinkHash(3, sysObj, null, null, 'star'), '#system=' + HEX + '&leaf=star');
check('fmt-t3-planet', m.formatDeepLinkHash(3, sysObj, 2, null, 'planet'), '#system=' + HEX + '&planet=2&leaf=planet');
check('fmt-t3-sub', m.formatDeepLinkHash(3, sysObj, 2, 1), '#system=' + HEX + '&planet=2&sub=1');

for (const [label, h, want] of [
  ['rt-t1', m.formatDeepLinkHash(1, HEX), { systemId: HEX, planetIdx: null, subIdx: null, leaf: null }],
  ['rt-t2', m.formatDeepLinkHash(2, HEX, 4, null), { systemId: HEX, planetIdx: 4, subIdx: null, leaf: null }],
  ['rt-t3-star', m.formatDeepLinkHash(3, HEX, null, null, 'star'), { systemId: HEX, planetIdx: null, subIdx: null, leaf: 'star' }],
  ['rt-t3-planet', m.formatDeepLinkHash(3, HEX, 3, null, 'planet'), { systemId: HEX, planetIdx: 3, subIdx: null, leaf: 'planet' }],
  ['rt-t3-sub', m.formatDeepLinkHash(3, HEX, 3, 0), { systemId: HEX, planetIdx: 3, subIdx: 0, leaf: null }],
]) {
  check(label, m.parseDeepLinkHash(h), want);
}

console.log(JSON.stringify(results));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("deeplink_bva.mjs");
    std::fs::write(&driver, script).expect("write driver");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "deeplink driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "TC-029-008 case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

/// TC-029-010 & TC-029-011 (pure math leg): off-center cursor & pinch-midpoint
/// focal-point zoom invariant (`<= 1e-6 px` drift) and BVA zoom clamping across
/// Tier 0 (`[0.2, 40]`), Tier 1 (`[0.35, 10]`), and Tier 2 (`[0.4, 8]`).
#[test]
fn tc_029_010_011_focal_zoom_and_camera_bounds_unit_matrix() {
    let script = r#"
const { pathToFileURL } = await import('node:url');
const m = await import(pathToFileURL(process.argv[2]).href);
const results = [];
const check = (label, ok, detail = '') => results.push({ label, ok, detail });

const tiers = [
  { name: 'tier0', w: 1440, h: 900, base: (900 * 0.4) / m.GALAXY_RADIUS, min: 0.2, max: 40.0, fx: 320, fy: 260 },
  { name: 'tier1', w: 1440, h: 900, base: 1.0, min: 0.35, max: 10.0, fx: 320, fy: 260 },
  { name: 'tier2', w: 1440, h: 900, base: 1.0, min: 0.4, max: 8.0, fx: 320, fy: 260 },
  { name: 'pinch-mobile', w: 375, h: 812, base: 375 / 540, min: 0.35, max: 10.0, fx: 170, fy: 320 },
];

for (const t of tiers) {
  const cam0 = { cx: 18.5, cy: -12.25, zoom: 1.0, scale: t.base, tilt: 0.45 };
  // World point under (fx, fy) BEFORE zoom:
  const s0 = t.base * cam0.zoom;
  const wx = (t.fx - t.w / 2) / s0 - cam0.cx;
  const wy = (t.fy - t.h / 2) / s0 - cam0.cy;
  const cam1 = m.zoomAroundPoint(cam0, 2.0, t.fx, t.fy, t.w, t.h, t.base, t.min, t.max);
  const pxAfter = t.w / 2 + (wx + cam1.cx) * cam1.scale;
  const pyAfter = t.h / 2 + (wy + cam1.cy) * cam1.scale;
  const drift = Math.hypot(pxAfter - t.fx, pyAfter - t.fy);
  check(t.name + '-focal-drift', drift <= 1e-6 && Math.abs(cam1.zoom - 2.0) < 1e-9, 'drift=' + drift);

  // Simultaneous 2-finger pinch + pan from (fx, fy) -> (fx + 24, fy - 18):
  const camPan = m.zoomAroundPoint(cam0, 1.8, t.fx, t.fy, t.w, t.h, t.base, t.min, t.max, t.fx + 24, t.fy - 18);
  const pxPan = t.w / 2 + (wx + camPan.cx) * camPan.scale;
  const pyPan = t.h / 2 + (wy + camPan.cy) * camPan.scale;
  check(t.name + '-pinch-pan-track', Math.hypot(pxPan - (t.fx + 24), pyPan - (t.fy - 18)) <= 1e-6);

  // BVA min / max / adversarial NaN clamps:
  const hi = m.zoomAroundPoint(cam0, 1e9, t.fx, t.fy, t.w, t.h, t.base, t.min, t.max);
  const lo = m.zoomAroundPoint(cam0, 1e-9, t.fx, t.fy, t.w, t.h, t.base, t.min, t.max);
  const bad = m.zoomAroundPoint(cam0, NaN, t.fx, t.fy, t.w, t.h, t.base, t.min, t.max);
  check(t.name + '-clamp-hi', hi.zoom === t.max && Number.isFinite(hi.cx) && Number.isFinite(hi.cy));
  check(t.name + '-clamp-lo', lo.zoom === t.min && Number.isFinite(lo.cx) && Number.isFinite(lo.cy));
  check(t.name + '-clamp-nan', bad.zoom === 1.0 && Number.isFinite(bad.cx) && Number.isFinite(bad.cy));
}

console.log(JSON.stringify(results));
"#;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let driver = tmp.path().join("focal_zoom.mjs");
    std::fs::write(&driver, script).expect("write driver");
    let out = node()
        .arg(driver.to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("run node");
    assert!(
        out.status.success(),
        "focal zoom driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "TC-029-010/011 case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

/// TC-029-009, TC-029-013, TC-029-014, TC-029-015, TC-029-016:
/// End-to-end controller seam test driving REAL `web/app.js` against a REAL
/// `web::spawn_server` seeded with 3-state liveness (`true`, `null`, `false`):
///   * 3-state spectral vs `--sb-anomaly` (`#6e7688`) canvas draw & tooltip labels,
///   * `18 px` touch halo (`>= 22 px` radius) vs `14 px` mouse precision hit-test,
///   * `#system=` deep-link restoration, out-of-range ancestor stop, and invalid-hash reset,
///   * unprobed entry (`anomaly == false`) -> offline probe transition + continuous Kepler motion.
#[test]
fn tc_029_009_013_014_015_016_controller_deep_link_touch_and_liveness_seam() {
    use starbitrage::daemon::config::WebConfig;
    use starbitrage::daemon::galaxy::{
        self, DiscoveredSystemRecord, SystemLegitimacyProof, GALAXY_ANNOUNCE_DOMAIN,
    };
    use starbitrage::daemon::identity::NodeIdentity;
    use starbitrage::daemon::web;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("chunk3_seam.db");
    {
        let conn = starbitrage::storage::init_db(db_path.to_str().unwrap()).expect("init v8 db");
        drop(conn);
    }

    let id_local = NodeIdentity::generate().expect("local id");
    let id_unprobed = NodeIdentity::generate().expect("unprobed id");
    let id_offline = NodeIdentity::generate().expect("offline id");

    // Find a deterministic genome for `id_local` that has a planet with a Moon.
    let pk_local = starbitrage::daemon::entropy::pubkey_from_identity(&id_local).expect("pk");
    let mut local_genome = Vec::new();
    for i in 0..64u32 {
        let g = starbitrage::crypto::shake256(format!("tc029-local-{i}").as_bytes(), 128);
        let sys = starbitrage::genesis::reconstruct_system_from_genome("OnlineStar", &g, &pk_local)
            .expect("reconstruct");
        if sys.planets.iter().any(|p| {
            p.moons
                .iter()
                .any(|m| m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::Moon)
        }) {
            local_genome = g;
            break;
        }
    }
    assert!(!local_genome.is_empty(), "found moon-bearing genome");

    let seed_row = |conn: &rusqlite::Connection,
                    ident: &NodeIdentity,
                    name: &str,
                    genome: Vec<u8>| -> String {
        let secret = starbitrage::daemon::entropy::secret_from_identity(ident).expect("sec");
        let pk = starbitrage::daemon::entropy::pubkey_from_identity(ident).expect("pk");
        let sid = galaxy::derive_system_id(&genome, &pk);
        let mut ann = galaxy::GalaxySystemAnnouncement {
            system_id: sid.clone(),
            name: name.to_string(),
            status: "fallow".to_string(),
            host_peer_id: galaxy::peer_id_from_ed25519_pubkey(&pk).expect("peer"),
            host_node_pubkey: pk,
            genesis_pubkey: pk,
            star_genome: genome,
            homeworld_name: None,
            homeworld_orbital_index: None,
            species_name: None,
            created_at: 1_798_300_000,
            announce_timestamp: 1_798_300_000,
            is_live_ceremony: false,
            proof: SystemLegitimacyProof::BootstrapSeed {
                entropy_pool: starbitrage::crypto::shake256(name.as_bytes(), 48),
                seed_pubkey: pk,
                nonce: vec![0x42u8; 16],
            },
            host_signature: Vec::new(),
        };
        let payload = galaxy::galaxy_announce_payload(&ann);
        ann.host_signature =
            starbitrage::crypto::sign(&secret, GALAXY_ANNOUNCE_DOMAIN, &payload).to_vec();
        let rec = DiscoveredSystemRecord::from_verified_announcement(&ann, "galactic_seed", 1_798_300_100)
            .expect("rec");
        galaxy::upsert_discovered_system(conn, &rec).expect("upsert");
        sid
    };

    let (sid_online, sid_unprobed, sid_offline) = {
        let conn = rusqlite::Connection::open(&db_path).expect("open db");
        let s_on = seed_row(&conn, &id_local, "OnlineStar", local_genome);
        galaxy::touch_discovered_liveness(&conn, &s_on, true, 1_798_300_500_000).expect("stamp on");
        let s_un = seed_row(
            &conn,
            &id_unprobed,
            "UnprobedStar",
            starbitrage::crypto::shake256(b"tc029-unprobed-star", 128),
        );
        let s_off = seed_row(
            &conn,
            &id_offline,
            "OfflineStar",
            starbitrage::crypto::shake256(b"tc029-offline-star", 128),
        );
        galaxy::touch_discovered_liveness(&conn, &s_off, false, 1_798_300_500_000).expect("stamp off");
        (s_on, s_un, s_off)
    };

    let db = std::sync::Arc::new(std::sync::Mutex::new(
        rusqlite::Connection::open(&db_path).expect("server db"),
    ));
    let bus = galaxy::galaxy_event_bus();
    let web_cfg = WebConfig {
        enabled: true,
        listen_addr: "127.0.0.1:0".to_string(),
        cors_origins: vec![],
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("rt");
    let mut handle = rt
        .block_on(web::spawn_server(&web_cfg, db, bus, id_local.peer_id.to_string()))
        .expect("spawn");
    let addr = handle.local_addr;
    let mut probe_rx = handle.take_probe_rx();
    // Answer any `/clock` probe immediately as offline (`online: false`) so
    // TC-029-016 verifies `null -> false` without waiting for the 5 s backstop.
    let sid_on_clone = sid_online.clone();
    rt.spawn(async move {
        while let Some(cmd) = probe_rx.recv().await {
            let is_local_on = cmd.system_id == sid_on_clone;
            let _ = cmd.reply.send(web::ClockProbeAnswer {
                online: is_local_on,
                host_unix_ms: if is_local_on { Some(1_798_300_500_000) } else { None },
                rtt_ms: if is_local_on { Some(2) } else { None },
                clock_offset_ms: 0,
                checked_at_ms: 1_798_300_500_000,
            });
        }
    });

    let driver = format!(
        r#"
globalThis.__STARBITRAGE_NO_BOOT__ = true;
const SID_ON = {sid_on:?};
const SID_UN = {sid_un:?};
const SID_OFF = {sid_off:?};

const elements = new Map();
function stubEl(id) {{
  if (!elements.has(id)) {{
    elements.set(id, {{
      id, hidden: false, innerHTML: '', textContent: '', value: '',
      style: {{}},
      setAttribute() {{}},
      classList: {{
        set: new Set(),
        add(c) {{ this.set.add(c); }},
        remove(c) {{ this.set.delete(c); }},
        toggle(c, on) {{
          const next = on === undefined ? !this.set.has(c) : Boolean(on);
          if (next) this.set.add(c); else this.set.delete(c);
          return next;
        }},
        contains(c) {{ return this.set.has(c); }},
      }},
      addEventListener() {{}},
      append() {{}},
    }});
  }}
  return elements.get(id);
}}

const drawnCircles = [];
let lastArc = null;
const ctxStub = {{
  fillStyle: '', strokeStyle: '', lineWidth: 1, globalAlpha: 1, font: '',
  setTransform() {{}}, fillRect() {{}}, beginPath() {{ lastArc = null; }},
  arc(x, y, r) {{ lastArc = {{ x, y, r }}; }},
  fill() {{
    if (lastArc && typeof this.fillStyle === 'string') {{
      drawnCircles.push({{ ...lastArc, color: this.fillStyle.toLowerCase() }});
    }}
  }},
  stroke() {{}}, moveTo() {{}}, lineTo() {{}}, closePath() {{}},
  save() {{}}, restore() {{}}, clip() {{}}, ellipse() {{}},
  quadraticCurveTo() {{}}, translate() {{}}, rotate() {{}}, scale() {{}},
  createRadialGradient() {{ return {{ addColorStop() {{}} }}; }},
  createLinearGradient() {{ return {{ addColorStop() {{}} }}; }},
  fillText() {{}},
}};
const canvasListeners = new Map();
const canvasStub = {{
  width: 1280, height: 800,
  getContext: () => ctxStub,
  addEventListener(type, fn) {{
    if (!canvasListeners.has(type)) canvasListeners.set(type, []);
    canvasListeners.get(type).push(fn);
  }},
  setPointerCapture() {{}}, releasePointerCapture() {{}},
}};
// TC-029-014 BVA driver: dispatch synthetic pointer gestures into the REAL
// app.js pointer state machine registered on the canvas stub.
const firePointer = (type, ev) => {{
  for (const fn of canvasListeners.get(type) || []) fn(ev);
}};

globalThis.window = {{
  innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
  location: {{ origin: 'http://127.0.0.1:{port}', pathname: '/galaxy', search: '', hash: '' }},
  history: {{
    replaceState(_s, _t, url) {{
      const idx = String(url).indexOf('#');
      globalThis.window.location.hash = idx >= 0 ? String(url).slice(idx) : '';
    }},
  }},
  addEventListener() {{}},
}};
globalThis.document = {{
  getElementById: (id) => (id === 'orrery' ? canvasStub : stubEl(id)),
  createElement: () => stubEl('tmp-' + Math.random()),
  body: stubEl('body'),
  readyState: 'complete',
  addEventListener() {{}},
}};
globalThis.requestAnimationFrame = () => {{}};

const {{ pathToFileURL }} = await import('node:url');
const app = await import(pathToFileURL(process.argv[2]).href);
const m = await import(pathToFileURL(process.argv[3]).href);
const results = [];
const check = (label, ok, detail = '') => results.push({{ label, ok, detail }});

await app.loadAll();
const sOn = app.state.systemsById.get(SID_ON);
const sUn = app.state.systemsById.get(SID_UN);
const sOff = app.state.systemsById.get(SID_OFF);
check('3state-api-values', sOn.online === true && sUn.online === null && sOff.online === false,
  JSON.stringify([sOn.online, sUn.online, sOff.online]));

// TC-029-015: Tier-0 spectral colors vs --sb-anomaly (#6e7688) & tooltip labels.
drawnCircles.length = 0;
app.state.systems.length = 0;
app.state.systems.push(sOn, sUn, sOff);
app.drawGalaxy(1_798_301_000_000);

const findCoreColor = (sys) => {{
  const pt = app.worldToScreen(sys.position.x, sys.position.y, sys.position.z);
  const hit = drawnCircles.find((c) => Math.abs(c.r - 2.6) < 0.05 && Math.hypot(c.x - pt.px, c.y - pt.py) < 0.5);
  return hit ? hit.color : null;
}};
const cOn = findCoreColor(sOn);
const cUn = findCoreColor(sUn);
const cOff = findCoreColor(sOff);
check('tc029-015-online-spectral', cOn !== null && cOn !== '#6e7688', String(cOn));
check('tc029-015-unprobed-not-dimmed', cUn !== null && cUn !== '#6e7688', String(cUn));
check('tc029-015-offline-anomaly-slate', cOff === '#6e7688', String(cOff));

const pOn = app.worldToScreen(sOn.position.x, sOn.position.y, sOn.position.z);
const pUn = app.worldToScreen(sUn.position.x, sUn.position.y, sUn.position.z);
const pOff = app.worldToScreen(sOff.position.x, sOff.position.y, sOff.position.z);
app.hover({{ clientX: pOn.px, clientY: pOn.py }});
check('tooltip-locked', stubEl('tooltip').innerHTML.includes('>LOCKED<'), stubEl('tooltip').innerHTML);
app.hover({{ clientX: pUn.px, clientY: pUn.py }});
check('tooltip-unprobed', stubEl('tooltip').innerHTML.includes('>UNPROBED<') && !stubEl('tooltip').innerHTML.includes('ANOMALY'), stubEl('tooltip').innerHTML);
app.hover({{ clientX: pOff.px, clientY: pOff.py }});
check('tooltip-offline', stubEl('tooltip').innerHTML.includes('OFFLINE (ANOMALY)'), stubEl('tooltip').innerHTML);

// TC-029-013 & TC-029-014: 18 px offset misses 14 px mouse hit but hits 22 px touch halo.
const mouseMiss = app.hitTest(pOn.px + 18, pOn.py, 'mouse');
const touchHit = app.hitTest(pOn.px + 18, pOn.py, 'touch');
check('touch-halo-vs-mouse', mouseMiss === null && touchHit?.sys?.system_id === SID_ON,
  JSON.stringify({{ mouseMiss, touchHit: touchHit?.sys?.system_id }}));

// TC-029-009: Deep-link restoration (Tier 3 moon leaf, out-of-range planet, unknown hex).
const detailRes = await (await fetch('http://127.0.0.1:{port}/api/v1/systems/' + SID_ON)).json();
const pIdx = detailRes.planets.findIndex((p) => (p.sub_orbital_bodies || []).some((b) => b.body_type === 'Moon'));
const mIdx = detailRes.planets[pIdx].sub_orbital_bodies.findIndex((b) => b.body_type === 'Moon');
const targetHash = '#system=' + SID_ON + '&planet=' + pIdx + '&sub=' + mIdx;
await app.restoreDeepLink(targetHash);
check('deeplink-cold-tier3',
  app.state.nav.tier === m.TIER.LEAF &&
  app.state.nav.breadcrumb.length === 4 &&
  globalThis.window.location.hash === targetHash,
  globalThis.window.location.hash);

await app.restoreDeepLink('#system=' + SID_ON + '&planet=999');
check('deeplink-out-of-range-stops-t1',
  app.state.nav.tier === m.TIER.STAR_SYSTEM &&
  globalThis.window.location.hash === '#system=' + SID_ON,
  globalThis.window.location.hash);

await app.restoreDeepLink('#system=ffffffffffffffffffffffffffffffff');
check('deeplink-unknown-clears-hash',
  app.state.nav.tier === m.TIER.GALAXY &&
  globalThis.window.location.hash === '',
  globalThis.window.location.hash);

// TC-029-014 BVA (AC4 / Step 6 QA Blocker 3): touch short-tap slop boundary.
// An 11px-drift tap is still a TAP (drift < TOUCH_TAP_SLOP_PX = 12px) and
// drills down to Tier 1, while a 12.5px move arms the pan anchor
// (drift >= TOUCH_TAP_SLOP_PX) and pans WITHOUT drilling down.
app.fitActiveTier();
app.hitRegistryEntries().length = 0;
app.drawGalaxy(1_798_301_000_000);
const pTap = app.worldToScreen(sOn.position.x, sOn.position.y, sOn.position.z);
firePointer('pointerdown', {{ pointerId: 41, pointerType: 'touch', clientX: pTap.px, clientY: pTap.py, button: 0 }});
firePointer('pointermove', {{ pointerId: 41, pointerType: 'touch', clientX: pTap.px + 11, clientY: pTap.py }});
firePointer('pointerup', {{ pointerId: 41, pointerType: 'touch', clientX: pTap.px + 11, clientY: pTap.py }});
check('tc029-014-tap-11px-drills-down',
  app.state.nav.tier === m.TIER.STAR_SYSTEM,
  'tier=' + app.state.nav.tier);

app.jumpTo(0);
app.fitActiveTier();
const cxBeforePan = app.state.camera.cx;
const pPan = app.worldToScreen(sOn.position.x, sOn.position.y, sOn.position.z);
firePointer('pointerdown', {{ pointerId: 42, pointerType: 'touch', clientX: pPan.px, clientY: pPan.py, button: 0 }});
firePointer('pointermove', {{ pointerId: 42, pointerType: 'touch', clientX: pPan.px + 12.5, clientY: pPan.py }});
firePointer('pointerup', {{ pointerId: 42, pointerType: 'touch', clientX: pPan.px + 12.5, clientY: pPan.py }});
const panDxCx = Math.abs(app.state.camera.cx - cxBeforePan);
check('tc029-014-move-12.5px-pans-not-drills',
  app.state.nav.tier === m.TIER.GALAXY && panDxCx > 0,
  'tier=' + app.state.nav.tier + ' panDx=' + panDxCx);

// TC-029-016: Unprobed entry stays non-anomaly initially, transitions to anomaly
// after offline `/clock`, and keeps Keplerian planets moving smoothly.
sUn.online = null;
app.selectStarSystem(SID_UN);
check('unprobed-entry-no-false-flash', app.state.anomaly === false);
await app.probeClockOnce(SID_UN);
check('offline-probe-activates-anomaly', app.state.anomaly === true && sUn.online === false && !stubEl('anomaly-banner').hidden);

app.hitRegistryEntries().length = 0;
await app.drawStarSystem(1_798_301_000_000);
const pos1 = app.hitRegistryEntries().find((e) => e.dispatch?.kind === 'orbital-body');
app.hitRegistryEntries().length = 0;
await app.drawStarSystem(1_798_301_000_000 + 86_400_000 * 15);
const pos2 = app.hitRegistryEntries().find((e) => e.dispatch?.kind === 'orbital-body');
check('kepler-moves-while-offline',
  pos1 && pos2 && Math.hypot(pos2.mx - pos1.mx, pos2.my - pos1.my) > 0.5,
  JSON.stringify([pos1, pos2]));

app.jumpTo(0);
check('unwind-t0-clears-anomaly-and-hash', app.state.anomaly === false && globalThis.window.location.hash === '');

console.log(JSON.stringify(results));
"#,
        sid_on = sid_online,
        sid_un = sid_unprobed,
        sid_off = sid_offline,
        port = addr.port(),
    );

    let driver_path = tmp.path().join("chunk3_seam.mjs");
    std::fs::write(&driver_path, driver).expect("write driver");
    let out = node()
        .arg(driver_path.to_str().unwrap())
        .arg(repo_root().join("web/app.js").to_str().unwrap())
        .arg(repo_root().join("web/math.js").to_str().unwrap())
        .output()
        .expect("run node");
    handle.shutdown();
    assert!(
        out.status.success(),
        "chunk3 seam driver failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    for r in &results {
        assert!(
            r["ok"].as_bool().expect("ok"),
            "chunk3 seam case {} failed: {}",
            r["label"],
            r["detail"]
        );
    }
}

/// Helper & test for the 5-system multi-viewport Playwright fixture (`TC-029-017..020`).
///
/// Always validates 5 signed systems (3 `online: true` including a ring+moon
/// planet, 1 `online: null` unprobed, and 1 `online: false` offline anomaly)
/// in a sandboxed `TempDir`; when `STARBITRAGE_PLAYWRIGHT_SEED_DB` is set by
/// `verify_playwright_hud.py`, populates that target `starbitrage.db` and writes
/// `<db>.manifest.json` for live `sbd --web` browser verification.
#[test]
fn tc_029_playwright_seed_fixture_validates_five_system_catalog() {
    use starbitrage::daemon::galaxy::{
        self, DiscoveredSystemRecord, SystemLegitimacyProof, GALAXY_ANNOUNCE_DOMAIN,
    };
    use starbitrage::daemon::identity::NodeIdentity;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let target_db = match std::env::var("STARBITRAGE_PLAYWRIGHT_SEED_DB") {
        Ok(raw) if !raw.trim().is_empty() => std::path::PathBuf::from(raw),
        _ => tmp.path().join("fixture.db"),
    };
    let conn = starbitrage::storage::init_db(target_db.to_str().unwrap()).expect("open/init v8 db");

    // Deterministically pick a rich genome with BOTH a RingSegment and a Moon.
    let id_primary = NodeIdentity::generate().expect("id primary");
    let pk_primary = starbitrage::daemon::entropy::pubkey_from_identity(&id_primary).expect("pk");
    let mut rich_genome = Vec::new();
    let mut moon_planet_idx = 0usize;
    let mut moon_sub_idx = 0usize;
    for i in 0..96u32 {
        let g = starbitrage::crypto::shake256(format!("pw-aurelia-{i}").as_bytes(), 128);
        let sys = starbitrage::genesis::reconstruct_system_from_genome(
            "Aurelia Prime", &g, &pk_primary,
        ).expect("reconstruct");
        if let Some((p_idx, planet)) = sys.planets.iter().enumerate().find(|(_, p)| {
            p.moons.iter().any(|m| m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::RingSegment)
                && p.moons.iter().any(|m| m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::Moon)
        }) {
            let s_idx = planet.moons.iter().position(|m| {
                m.body_type == starbitrage::genesis::moon::SubOrbitalBodyType::Moon
            }).expect("moon idx");
            rich_genome = g;
            moon_planet_idx = p_idx;
            moon_sub_idx = s_idx;
            break;
        }
    }
    assert!(!rich_genome.is_empty(), "found rich ring+moon genome");

    let insert_signed = |ident: &NodeIdentity, name: &str, genome: Vec<u8>, state: Option<bool>| -> String {
        let secret = starbitrage::daemon::entropy::secret_from_identity(ident).expect("sec");
        let pk = starbitrage::daemon::entropy::pubkey_from_identity(ident).expect("pk");
        let sid = galaxy::derive_system_id(&genome, &pk);
        let mut ann = galaxy::GalaxySystemAnnouncement {
            system_id: sid.clone(),
            name: name.to_string(),
            status: "galactic_seed".to_string(),
            host_peer_id: galaxy::peer_id_from_ed25519_pubkey(&pk).expect("peer"),
            host_node_pubkey: pk,
            genesis_pubkey: pk,
            star_genome: genome,
            homeworld_name: None,
            homeworld_orbital_index: None,
            species_name: None,
            created_at: 1_798_300_000,
            announce_timestamp: 1_798_300_000,
            is_live_ceremony: false,
            proof: SystemLegitimacyProof::BootstrapSeed {
                entropy_pool: starbitrage::crypto::shake256(name.as_bytes(), 48),
                seed_pubkey: pk,
                nonce: vec![0x55u8; 16],
            },
            host_signature: Vec::new(),
        };
        let payload = galaxy::galaxy_announce_payload(&ann);
        ann.host_signature =
            starbitrage::crypto::sign(&secret, GALAXY_ANNOUNCE_DOMAIN, &payload).to_vec();
        let rec = DiscoveredSystemRecord::from_verified_announcement(&ann, "galactic_seed", 1_798_300_120)
            .expect("rec");
        galaxy::upsert_discovered_system(&conn, &rec).expect("upsert");
        if let Some(is_on) = state {
            galaxy::touch_discovered_liveness(&conn, &sid, is_on, 1_798_300_500_000).expect("touch");
        }
        sid
    };

    let sid_aurelia = insert_signed(&id_primary, "Aurelia Prime", rich_genome, Some(true));
    let sid_vega = insert_signed(
        &NodeIdentity::generate().expect("id2"),
        "Vega Meridian",
        starbitrage::crypto::shake256(b"pw-vega-meridian-seed", 128),
        Some(true),
    );
    let sid_rigel = insert_signed(
        &NodeIdentity::generate().expect("id3"),
        "Rigel Outpost",
        starbitrage::crypto::shake256(b"pw-rigel-outpost-seed", 128),
        Some(true),
    );
    let sid_unprobed = insert_signed(
        &NodeIdentity::generate().expect("id4"),
        "Cygnus Unprobed",
        starbitrage::crypto::shake256(b"pw-cygnus-unprobed-seed", 128),
        None,
    );
    let sid_offline = insert_signed(
        &NodeIdentity::generate().expect("id5"),
        "Erebus Anomaly",
        starbitrage::crypto::shake256(b"pw-erebus-anomaly-seed", 128),
        Some(false),
    );

    let all = galaxy::catalog_announcements(&conn).expect("catalog");
    assert!(all.len() >= 5, "expected >= 5 catalog announcements");
    for a in &all {
        let payload = galaxy::galaxy_announce_payload(a);
        let sig: [u8; 64] = a.host_signature.as_slice().try_into().expect("64-byte sig");
        assert!(
            starbitrage::crypto::verify(&a.host_node_pubkey, GALAXY_ANNOUNCE_DOMAIN, &payload, &sig),
            "catalog announcement signature must verify"
        );
    }

    if std::env::var("STARBITRAGE_PLAYWRIGHT_SEED_DB").is_ok() {
        let manifest_path = format!("{}.manifest.json", target_db.display());
        let manifest = serde_json::json!({
            "online_system_id": sid_aurelia,
            "vega_system_id": sid_vega,
            "rigel_system_id": sid_rigel,
            "unprobed_system_id": sid_unprobed,
            "offline_system_id": sid_offline,
            "moon_planet_idx": moon_planet_idx,
            "moon_sub_idx": moon_sub_idx,
        });
        std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest).unwrap())
            .expect("write manifest");
    }
}
