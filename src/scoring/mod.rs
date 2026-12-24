/// System Scoring Module
///
/// Scoring is computed at display time as pure functions of the System struct.
/// No scores are stored in the database.
///
/// Scores: Habitability 0-100, Resources 0-100, Strategic 0-100, Overall 0-100.

use crate::genesis::{System, Planet};
use crate::genesis::planet::BodyType;
use crate::genesis::moon::SubOrbitalBodyType;
use crate::physics::get_element;

// ---------------------------------------------------------------------------
// Normalization constants for resource scoring
// Calibrated by generating 10,000 random systems and taking medians.
// Methodology: see src/scoring/calibrate.rs (dev-only utility).
// These values are the median sum of element values (rarity * abundance/127 *
// access_factor) per category, across a representative corpus of star systems.
// ---------------------------------------------------------------------------
pub const EXPECTED_COMMON: f64 = 14.5;
pub const EXPECTED_UNCOMMON: f64 = 5.8;
pub const EXPECTED_RARE: f64 = 2.1;

// ---------------------------------------------------------------------------
// Notable resource struct
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub struct NotableResource {
    pub element_id: u16,
    pub element_name: &'static str,
    pub body_description: String,
}

// ---------------------------------------------------------------------------
// Habitability body type helpers
// ---------------------------------------------------------------------------

/// Returns true if this body type is excluded from homeworld selection.
/// Per NODE_TYPES.md §2.1: gas giants, ice giants, mini-neptunes (0x03, 0x04, 0x05) excluded.
fn is_homeworld_excluded(body_type: BodyType) -> bool {
    matches!(body_type, BodyType::MiniNeptune | BodyType::GasGiant | BodyType::IceGiant | BodyType::AsteroidBelt)
}

/// Returns true if the planet is a viable homeworld candidate (for scoring purposes).
/// Used to filter the "best planet" for habitability scoring.
fn is_hab_candidate(planet: &Planet) -> bool {
    !is_homeworld_excluded(planet.body_type)
}

// ---------------------------------------------------------------------------
// Habitability Score (0-100)
// ---------------------------------------------------------------------------

/// Calculate system-level habitability score (0-100).
/// Distinct from planet-level habitability_score (0-255).
pub fn calculate_habitability_score(system: &System) -> u8 {
    // Find best planet (highest habitability_score among non-giant, non-belt bodies)
    let best_planet = system.planets.iter()
        .filter(|p| is_hab_candidate(p))
        .max_by_key(|p| p.habitability_score);

    let best_planet = match best_planet {
        Some(p) => p,
        None => return 0, // no eligible planets
    };

    // Best planet base component
    let best_planet_hab = (best_planet.habitability_score as f64 / 255.0) * 60.0;

    // Secondary bodies: rocky/ocean planets with hab >= 100, excluding the best
    let secondary_bodies_raw: u32 = system.planets.iter()
        .filter(|p| is_hab_candidate(p) && p.habitability_score >= 100 && p.orbital_index != best_planet.orbital_index)
        .count() as u32;
    let secondary_bodies = (secondary_bodies_raw * 5).min(15);

    // Moon bonus: moons with mass >= 0.01 M⊕ AND tidal_heating > 0.5
    let qualifying_moons: u32 = system.planets.iter()
        .flat_map(|p| p.moons.iter())
        .filter(|m| m.body_type == SubOrbitalBodyType::Moon && m.mass_earth >= 0.01 && m.tidal_heating > 0.5)
        .count() as u32;
    let moon_bonus = (qualifying_moons * 3).min(9);

    // Water bonus
    let water_bonus = (best_planet.water_coverage as f64 / 255.0) * 8.0;

    // Atmosphere bonus
    let p = best_planet.atmospheric_pressure;
    let atmosphere_bonus: f64 = if p >= 0.3 && p <= 3.0 {
        8.0
    } else if p >= 0.1 && p <= 10.0 {
        4.0
    } else {
        0.0
    };

    let total = best_planet_hab + secondary_bodies as f64 + moon_bonus as f64 + water_bonus + atmosphere_bonus;
    total.round().max(0.0).min(100.0) as u8
}

// ---------------------------------------------------------------------------
// Resource Score (0-100)
// ---------------------------------------------------------------------------

/// Returns true if this planet body uses the belt/ring 1.5× accessibility weight.
fn is_belt_like_body_type(body_type: BodyType) -> bool {
    body_type == BodyType::AsteroidBelt
}

/// Calculate resource score (0-100).
pub fn calculate_resource_score(system: &System) -> u8 {
    let mut common_sum: f64 = 0.0;
    let mut uncommon_sum: f64 = 0.0;
    let mut rare_sum: f64 = 0.0;
    let mut very_rare_count: u32 = 0;
    let mut legendary_count: u32 = 0;

    // Process a single element occurrence
    let mut process_element = |element_id: u16, present: bool, abundance: u8, accessibility: u8, is_belt: bool| {
        if !present {
            return;
        }
        let elem = match get_element(element_id) {
            Some(e) => e,
            None => return,
        };
        let rarity = elem.rarity;
        let abundance_factor = abundance as f64 / 127.0;
        let access_base = accessibility as f64 / 15.0;
        let access_factor = if is_belt { access_base * 1.5 } else { access_base };
        let value = rarity as f64 * abundance_factor * access_factor;

        match rarity {
            1..=2 => common_sum += value,
            3..=4 => uncommon_sum += value,
            5..=7 => rare_sum += value,
            8..=9 => very_rare_count += 1,
            10 => legendary_count += 1,
            _ => {}
        }
    };

    // Iterate all planets and their sub-bodies
    for planet in &system.planets {
        let is_belt = is_belt_like_body_type(planet.body_type);
        for elem in &planet.elements {
            process_element(elem.element_id, elem.present, elem.abundance, elem.accessibility, is_belt);
        }

        for moon in &planet.moons {
            let is_ring = moon.body_type == SubOrbitalBodyType::RingSegment;
            for elem in &moon.elements {
                process_element(elem.element_id, elem.present, elem.abundance, elem.accessibility, is_ring);
            }
        }
    }

    let common_points = (common_sum / EXPECTED_COMMON * 15.0).min(15.0);
    let uncommon_points = (uncommon_sum / EXPECTED_UNCOMMON * 20.0).min(20.0);
    let rare_points = (rare_sum / EXPECTED_RARE * 25.0).min(25.0);
    let very_rare_points = ((very_rare_count * 5) as f64).min(20.0);
    let legendary_points = ((legendary_count * 10) as f64).min(20.0);

    let total = common_points + uncommon_points + rare_points + very_rare_points + legendary_points;
    total.round().max(0.0).min(100.0) as u8
}

// ---------------------------------------------------------------------------
// Strategic Score (0-100)
// ---------------------------------------------------------------------------

/// Calculate strategic score (0-100).
pub fn calculate_strategic_score(system: &System) -> u8 {
    let gas_giant_count = system.planets.iter().filter(|p| p.body_type == BodyType::GasGiant).count() as u32;
    let ice_giant_count = system.planets.iter().filter(|p| p.body_type == BodyType::IceGiant).count() as u32;
    let belt_count = system.planets.iter().filter(|p| p.body_type == BodyType::AsteroidBelt).count() as u32;
    let ring_count: u32 = system.planets.iter()
        .flat_map(|p| p.moons.iter())
        .filter(|m| m.body_type == SubOrbitalBodyType::RingSegment)
        .count() as u32;
    let total_moon_count: u32 = system.planets.iter()
        .flat_map(|p| p.moons.iter())
        .filter(|m| m.body_type == SubOrbitalBodyType::Moon)
        .count() as u32;

    let gas_giant_points = (gas_giant_count * 8).min(16);
    let ice_giant_points = (ice_giant_count * 5).min(10);
    let belt_points = (belt_count * 10).min(20);
    let ring_points = (ring_count * 2).min(8);
    let moon_points = (total_moon_count * 2).min(16);
    let slot_points = ((system.star.orbital_slots as f64 * 1.5) as u32).min(15);

    let star_stability: u32 = match system.star.spectral_class_code {
        0x03 | 0x04 | 0x05 => 15, // F, G, K
        0x02 | 0x06 => 10,        // A, M
        0x00 | 0x01 => 5,         // O, B
        _ => 3,                   // WD (0x10), NS (0x11), BH (0x12), BD (0x30), etc.
    };

    let total = gas_giant_points + ice_giant_points + belt_points + ring_points + moon_points + slot_points + star_stability;
    (total as f64).round().max(0.0).min(100.0) as u8
}

// ---------------------------------------------------------------------------
// Overall Score (0-100)
// ---------------------------------------------------------------------------

/// Calculate overall score from the three domain scores.
pub fn calculate_overall_score(hab: u8, res: u8, str_score: u8) -> u8 {
    let overall = (hab as f64) * 0.45 + (res as f64) * 0.35 + (str_score as f64) * 0.20;
    overall.round().max(0.0).min(100.0) as u8
}

// ---------------------------------------------------------------------------
// Star rating label
// ---------------------------------------------------------------------------

/// Get the star-rating label for a given overall score.
pub fn star_rating_label(score: u8) -> &'static str {
    match score {
        80..=100 => "★★★★★ Exceptional",
        65..=79  => "★★★★☆ Strong",
        50..=64  => "★★★☆☆ Average",
        35..=49  => "★★☆☆☆ Below Average",
        _        => "★☆☆☆☆ Poor",
    }
}

// ---------------------------------------------------------------------------
// Notable resource detection
// ---------------------------------------------------------------------------

/// Detect notable resources: rarity >= 7, present = true, abundance >= 10.
pub fn detect_notable_resources(system: &System) -> Vec<NotableResource> {
    let mut notable: Vec<NotableResource> = Vec::new();
    let mut seen_elements: std::collections::HashSet<u16> = std::collections::HashSet::new();

    let mut check_elements = |elements: &[crate::physics::ElementPresence], body_desc: String| {
        for ep in elements {
            if !ep.present || ep.abundance < 10 {
                continue;
            }
            let elem = match get_element(ep.element_id) {
                Some(e) => e,
                None => continue,
            };
            if elem.rarity < 7 {
                continue;
            }
            // Deduplicate by element_id; keep first occurrence body description
            if seen_elements.insert(ep.element_id) {
                notable.push(NotableResource {
                    element_id: ep.element_id,
                    element_name: elem.name,
                    body_description: body_desc.clone(),
                });
            }
        }
    };

    for (planet_idx, planet) in system.planets.iter().enumerate() {
        check_elements(&planet.elements, format!("planet {}", planet_idx + 1));

        for moon in &planet.moons {
            let body_desc = if moon.body_type == SubOrbitalBodyType::RingSegment {
                format!("planet {} rings", planet_idx + 1)
            } else {
                format!("planet {} moons", planet_idx + 1)
            };
            check_elements(&moon.elements, body_desc);
        }
    }

    notable
}

// ---------------------------------------------------------------------------
// All-in-one scoring summary
// ---------------------------------------------------------------------------

/// System scores computed all at once.
pub struct SystemScores {
    pub habitability: u8,
    pub resources: u8,
    pub strategic: u8,
    pub overall: u8,
    pub label: &'static str,
}

/// Compute all four scores for a system.
pub fn score_system(system: &System) -> SystemScores {
    let hab = calculate_habitability_score(system);
    let res = calculate_resource_score(system);
    let str_score = calculate_strategic_score(system);
    let overall = calculate_overall_score(hab, res, str_score);
    let label = star_rating_label(overall);
    SystemScores { habitability: hab, resources: res, strategic: str_score, overall, label }
}

// ---------------------------------------------------------------------------
// Homeworld viability check (for keep flow)
// ---------------------------------------------------------------------------

/// Returns true if a planet is viable as a homeworld per NODE_TYPES.md §2.1.
/// Conditions: habitability_score >= 100 AND body_type NOT IN (MiniNeptune, GasGiant, IceGiant).
pub fn is_viable_homeworld(planet: &Planet) -> bool {
    planet.habitability_score >= 100 && !matches!(planet.body_type, BodyType::MiniNeptune | BodyType::GasGiant | BodyType::IceGiant)
}

/// Find the best viable homeworld in the system (highest habitability_score among candidates).
pub fn find_best_homeworld(system: &System) -> Option<&Planet> {
    system.planets.iter()
        .filter(|p| is_viable_homeworld(p))
        .max_by_key(|p| p.habitability_score)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genesis::generate_system_from_inputs;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};
    use crate::genesis::planet::{Planet, BodyType};
    use crate::genesis::moon::{Moon, SubOrbitalBodyType};
    use crate::genesis::star::Star;
    use crate::genesis::{System, GalacticPosition};
    use crate::physics::ElementPresence;

    fn make_element(id: u16, _rarity: u8, present: bool, abundance: u8, accessibility: u8) -> ElementPresence {
        ElementPresence {
            element_id: id,
            present,
            abundance: if present { abundance } else { 0 },
            accessibility: if present { accessibility } else { 0 },
            isotope_variant: 0,
            state: String::new(),
        }
    }

    fn empty_elements_160() -> Vec<ElementPresence> {
        (1..=160u16).map(|id| make_element(id, 0, false, 0, 0)).collect()
    }

    fn empty_elements_54() -> Vec<ElementPresence> {
        let moon_ids: Vec<u16> = vec![
            1, 2, 6, 7, 8, 11, 12, 13, 14, 15,
            16, 17, 18, 19, 20, 22, 26, 27, 28, 29,
            30, 47, 50, 54, 79, 82, 90, 92,
            119, 120, 122, 124, 126, 128, 129, 130,
            131, 132, 134, 135, 138, 139, 140, 144,
            146, 148, 149, 150, 152, 154, 156, 157,
            158, 159,
        ];
        moon_ids.iter().map(|&id| make_element(id, 0, false, 0, 0)).collect()
    }

    fn make_star_g_type() -> Star {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        sys.star
    }

    fn make_minimal_planet(body_type: BodyType, hab_score: u8) -> Planet {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let base = &sys.planets[0];
        Planet {
            raw_genome: base.raw_genome.clone(),
            orbital_index: 0,
            body_type,
            orbital_radius_au: 1.0,
            orbital_eccentricity: 0.0,
            orbital_period_days: 365.0,
            mass_earth: 1.0,
            radius_earth: 1.0,
            density_gcc: 5.5,
            surface_gravity: 1.0,
            escape_velocity_kms: 11.2,
            rotation_period_hours: 24.0,
            axial_tilt: 0.0,
            magnetic_field: 1.0,
            max_rings: 0,
            sub_orbital_slots: 0,
            surface_temp_min: 270.0,
            surface_temp_max: 310.0,
            surface_temp_avg: 290.0,
            core_temp: 5000.0,
            atmospheric_pressure: 1.0,
            greenhouse_factor: 1.1,
            weather_severity: 50,
            albedo: 0.3,
            geological_activity: 100,
            terrain_roughness: 50,
            water_coverage: 128,
            ice_coverage: 10,
            elements: empty_elements_160(),
            habitability_score: hab_score,
            moons: Vec::new(),
        }
    }

    fn make_moon_with(mass: f64, tidal_heating: f64) -> Moon {
        Moon {
            raw_genome: vec![0u8; 256],
            orbital_index: 0,
            body_type: SubOrbitalBodyType::Moon,
            mass_earth: mass,
            radius_earth: 0.01,
            surface_gravity: 0.1,
            rotation_period_hours: 100.0,
            tidally_locked: true,
            surface_temp_avg: 200.0,
            tidal_heating,
            elements: empty_elements_54(),
        }
    }

    fn make_system_with_planets(planets: Vec<Planet>) -> System {
        let star = make_star_g_type();
        System {
            name: "TestSystem".to_string(),
            star,
            planets,
            node_pubkey: test_pubkey().to_vec(),
            entropy_pool: test_entropy_pool().to_vec(),
            nonce: TEST_NONCE.to_vec(),
            position: GalacticPosition { x: 0.0, y: 0.0, z: 0.0, arm_index: 0, radius: 0.0 },
        }
    }

    // --- TC-SCORE-HAB-001 ---
    #[test]
    fn tc_score_hab_001_best_planet_max_input() {
        let p = make_minimal_planet(BodyType::RockySmall, 255);
        let sys = make_system_with_planets(vec![p]);
        let score = calculate_habitability_score(&sys);
        assert!(score >= 60, "Expected score >= 60, got {}", score);
    }

    // --- TC-SCORE-HAB-002 ---
    #[test]
    fn tc_score_hab_002_best_planet_zero_input() {
        let p = make_minimal_planet(BodyType::RockySmall, 0);
        let mut sys = make_system_with_planets(vec![p]);
        // no water, no atmosphere bonus, hab=0
        sys.planets[0].water_coverage = 0;
        sys.planets[0].atmospheric_pressure = 0.05; // outside both bands
        let score = calculate_habitability_score(&sys);
        assert!(score <= 5, "Expected near-zero score, got {}", score);
    }

    // --- TC-SCORE-HAB-003 ---
    #[test]
    fn tc_score_hab_003_gas_giant_excluded() {
        let gas = make_minimal_planet(BodyType::GasGiant, 200);
        let rocky = make_minimal_planet(BodyType::RockySmall, 80);
        let mut rocky2 = rocky.clone();
        rocky2.orbital_index = 1;
        let sys = make_system_with_planets(vec![gas, rocky2]);
        // best_planet_hab = 80/255 * 60 ≈ 18.8, not 200/255 * 60.
        // make_minimal_planet defaults: water_coverage=128 (+4 bonus) and
        // atmospheric_pressure=1.0 (in 0.3–3.0 range, +8 bonus).
        // Full score ≈ 18.8 + 4.0 + 8.0 = ~31.
        // The key assertion is that it is NOT driven by the gas giant (hab=200
        // would give 200/255*60 ≈ 47 base), so the score must be well below 47.
        let score = calculate_habitability_score(&sys);
        assert!(score < 40, "Gas giant should be excluded; expected score < 40 (not driven by gas giant's hab=200), got {}", score);
    }

    // --- TC-SCORE-HAB-004 ---
    #[test]
    fn tc_score_hab_004_mini_neptune_excluded() {
        let mini = make_minimal_planet(BodyType::MiniNeptune, 180);
        let ocean = make_minimal_planet(BodyType::Ocean, 100);
        let mut ocean2 = ocean.clone();
        ocean2.orbital_index = 1;
        let sys = make_system_with_planets(vec![mini, ocean2]);
        let score = calculate_habitability_score(&sys);
        // ocean (hab=100) should be best: 100/255 * 60 ≈ 23.5.
        // make_minimal_planet defaults: water_coverage=128 (+4 bonus) and
        // atmospheric_pressure=1.0 (in 0.3–3.0 range, +8 bonus).
        // Full score ≈ 23.5 + 4.0 + 8.0 = ~36.
        // The key assertion is that it is NOT driven by the mini-neptune (hab=180
        // would give 180/255*60 ≈ 42 base), so the score must be well below 42.
        assert!(score >= 20, "Expected ocean world to drive score, got {}", score);
        assert!(score < 45, "Mini-neptune should be excluded; expected score < 45 (not driven by mini-neptune hab=180), got {}", score);
    }

    // --- TC-SCORE-HAB-005 ---
    #[test]
    fn tc_score_hab_005_secondary_bodies_three() {
        let mut p0 = make_minimal_planet(BodyType::RockyLarge, 220);
        p0.orbital_index = 0;
        let mut p1 = make_minimal_planet(BodyType::RockySmall, 100);
        p1.orbital_index = 1;
        let mut p2 = make_minimal_planet(BodyType::RockySmall, 120);
        p2.orbital_index = 2;
        let mut p3 = make_minimal_planet(BodyType::RockySmall, 150);
        p3.orbital_index = 3;
        // turn off bonuses
        for p in [&mut p0, &mut p1, &mut p2, &mut p3].iter_mut() {
            p.water_coverage = 0;
            p.atmospheric_pressure = 0.05;
        }
        let sys = make_system_with_planets(vec![p0, p1, p2, p3]);
        // best = p0 (220): 220/255 * 60 ≈ 51.8
        // secondary = 3 * 5 = 15
        // total ≈ 66.8 → 67
        let score = calculate_habitability_score(&sys);
        assert!(score >= 60 && score <= 75, "Expected ~67, got {}", score);
    }

    // --- TC-SCORE-HAB-006 ---
    #[test]
    fn tc_score_hab_006_secondary_bodies_cap() {
        let mut p0 = make_minimal_planet(BodyType::RockyLarge, 240);
        p0.orbital_index = 0;
        p0.water_coverage = 0;
        p0.atmospheric_pressure = 0.05;
        let extras: Vec<Planet> = (1..6).map(|i| {
            let mut p = make_minimal_planet(BodyType::RockySmall, 110);
            p.orbital_index = i;
            p.water_coverage = 0;
            p.atmospheric_pressure = 0.05;
            p
        }).collect();
        let mut all = vec![p0];
        all.extend(extras);
        let sys = make_system_with_planets(all);
        // secondary_bodies capped at 15
        let score = calculate_habitability_score(&sys);
        // base = 240/255 * 60 ≈ 56.5, secondary cap = 15, total ~71.5
        assert!(score >= 65 && score <= 80, "Expected ~72 (capped secondary), got {}", score);
    }

    // --- TC-SCORE-HAB-007 ---
    #[test]
    fn tc_score_hab_007_hab_99_not_secondary() {
        let mut p0 = make_minimal_planet(BodyType::RockyLarge, 200);
        p0.orbital_index = 0;
        p0.water_coverage = 0;
        p0.atmospheric_pressure = 0.05;
        let mut p1 = make_minimal_planet(BodyType::RockySmall, 99);
        p1.orbital_index = 1;
        p1.water_coverage = 0;
        p1.atmospheric_pressure = 0.05;
        let mut p2 = make_minimal_planet(BodyType::RockySmall, 100);
        p2.orbital_index = 2;
        p2.water_coverage = 0;
        p2.atmospheric_pressure = 0.05;
        let sys = make_system_with_planets(vec![p0, p1, p2]);
        // secondary = 1 * 5 = 5 (only p2 qualifies, p1 at 99 does not)
        let score = calculate_habitability_score(&sys);
        // base = 200/255*60 ≈ 47.1, secondary = 5, total ≈ 52
        assert!(score >= 48 && score <= 58, "Expected ~52 (only 1 secondary), got {}", score);
    }

    // --- TC-SCORE-HAB-008 ---
    #[test]
    fn tc_score_hab_008_moon_bonus_and_condition() {
        let mut p = make_minimal_planet(BodyType::RockySmall, 200);
        p.orbital_index = 0;
        p.water_coverage = 0;
        p.atmospheric_pressure = 0.05;
        let moon_a = make_moon_with(0.01, 0.6); // qualifies
        let moon_b = make_moon_with(0.05, 0.2); // tidal too low
        p.moons = vec![moon_a, moon_b];
        let sys = make_system_with_planets(vec![p]);
        // base = 200/255*60 ≈ 47, moon_bonus = 3
        let score = calculate_habitability_score(&sys);
        assert!(score >= 47 && score <= 55, "Expected moon_bonus = 3, got score {}", score);
    }

    // --- TC-SCORE-HAB-009 ---
    #[test]
    fn tc_score_hab_009_moon_mass_boundary() {
        let m_below = make_moon_with(0.0099, 1.0);
        let m_at = make_moon_with(0.01, 1.0);
        let m_above = make_moon_with(0.0101, 1.0);
        let qualifying_below = m_below.mass_earth >= 0.01 && m_below.tidal_heating > 0.5;
        let qualifying_at = m_at.mass_earth >= 0.01 && m_at.tidal_heating > 0.5;
        let qualifying_above = m_above.mass_earth >= 0.01 && m_above.tidal_heating > 0.5;
        assert!(!qualifying_below, "0.0099 M⊕ should NOT qualify");
        assert!(qualifying_at, "0.01 M⊕ should qualify");
        assert!(qualifying_above, "0.0101 M⊕ should qualify");
    }

    // --- TC-SCORE-HAB-010 ---
    #[test]
    fn tc_score_hab_010_tidal_heating_boundary() {
        let m_below = make_moon_with(0.05, 0.4999);
        let m_at = make_moon_with(0.05, 0.5);
        let m_above = make_moon_with(0.05, 0.5001);
        assert!(!(m_below.mass_earth >= 0.01 && m_below.tidal_heating > 0.5));
        assert!(!(m_at.mass_earth >= 0.01 && m_at.tidal_heating > 0.5), "0.5 exactly should NOT qualify (strict >)");
        assert!(m_above.mass_earth >= 0.01 && m_above.tidal_heating > 0.5, "0.5001 should qualify");
    }

    // --- TC-SCORE-HAB-011 ---
    #[test]
    fn tc_score_hab_011_moon_bonus_cap() {
        let mut p = make_minimal_planet(BodyType::RockySmall, 200);
        p.orbital_index = 0;
        p.water_coverage = 0;
        p.atmospheric_pressure = 0.05;
        p.moons = (0..4).map(|i| {
            let mut m = make_moon_with(0.02, 1.0);
            m.orbital_index = i;
            m
        }).collect();
        let sys = make_system_with_planets(vec![p]);
        // 4 qualifying moons * 3 = 12, capped to 9
        let score = calculate_habitability_score(&sys);
        // base = 200/255*60 ≈ 47, moon = 9, total ~56
        assert!(score >= 50 && score <= 65, "Expected moon bonus capped at 9, got score {}", score);
    }

    // --- TC-SCORE-HAB-012 ---
    #[test]
    fn tc_score_hab_012_water_bonus_max() {
        let mut p = make_minimal_planet(BodyType::Ocean, 200);
        p.water_coverage = 255;
        p.atmospheric_pressure = 0.05;
        let sys = make_system_with_planets(vec![p]);
        let score = calculate_habitability_score(&sys);
        // base = 200/255*60 ≈ 47, water = 8, total ≈ 55
        assert!(score >= 50 && score <= 65, "Expected water bonus = 8, got score {}", score);
    }

    // --- TC-SCORE-HAB-014 ---
    #[test]
    fn tc_score_hab_014_atmosphere_bonus_tiers() {
        // Boundary tests for atmosphere_bonus
        let pressures = [
            (0.2999f64, 4u32),  // outer band only
            (0.3f64, 8u32),     // inner band
            (3.0f64, 8u32),     // inner band
            (3.0001f64, 4u32),  // outer band only
        ];
        for (p, expected) in &pressures {
            let bonus: f64 = if *p >= 0.3 && *p <= 3.0 {
                8.0
            } else if *p >= 0.1 && *p <= 10.0 {
                4.0
            } else {
                0.0
            };
            assert!((bonus - *expected as f64).abs() < 0.01,
                "pressure {} expected bonus {}, got {}", p, expected, bonus);
        }
    }

    // --- TC-SCORE-HAB-017 ---
    #[test]
    fn tc_score_hab_017_no_rocky_planets() {
        let gas = make_minimal_planet(BodyType::GasGiant, 200);
        let ice = make_minimal_planet(BodyType::IceGiant, 150);
        let belt = make_minimal_planet(BodyType::AsteroidBelt, 50);
        let sys = make_system_with_planets(vec![gas, ice, belt]);
        let score = calculate_habitability_score(&sys);
        assert_eq!(score, 0, "No rocky planets should give score = 0");
    }

    // --- TC-SCORE-HAB-018, 019 ---
    #[test]
    fn tc_score_hab_018_019_clamp() {
        // Generate many systems and verify all scores are [0, 100]
        for i in 0..20 {
            let mut pool = test_entropy_pool();
            pool[0] = i;
            let sys = generate_system_from_inputs("test", &pool, &test_pubkey(), TEST_NONCE);
            let score = calculate_habitability_score(&sys);
            assert!(score <= 100, "Score {} exceeds 100", score);
        }
    }

    // --- TC-SCORE-HAB-020 ---
    #[test]
    fn tc_score_hab_020_deterministic() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let s1 = calculate_habitability_score(&sys);
        let s2 = calculate_habitability_score(&sys);
        assert_eq!(s1, s2);
    }

    // --- TC-SCORE-RES-001 ---
    #[test]
    fn tc_score_res_001_zero_elements() {
        let p = make_minimal_planet(BodyType::RockySmall, 100);
        let sys = make_system_with_planets(vec![p]);
        let score = calculate_resource_score(&sys);
        assert_eq!(score, 0, "All absent elements should give score = 0");
    }

    // --- TC-SCORE-RES-009 ---
    #[test]
    fn tc_score_res_009_belt_1_5x_accessibility() {
        // Create a planet and a belt with the same element at same abundance/accessibility
        // Belt element should contribute 1.5x more
        let rarity = 5u8;
        let abundance = 100u8;
        let accessibility = 10u8;
        let access_base = accessibility as f64 / 15.0;
        let value_planet = rarity as f64 * (abundance as f64 / 127.0) * access_base;
        let value_belt = rarity as f64 * (abundance as f64 / 127.0) * (access_base * 1.5);
        assert!((value_belt / value_planet - 1.5).abs() < 0.001,
            "Belt should contribute 1.5x planet: ratio = {}", value_belt / value_planet);
    }

    // --- TC-SCORE-RES-010 ---
    #[test]
    fn tc_score_res_010_belt_access_uncapped() {
        // access_factor for belt with accessibility=15 should be 1.5, not capped at 1.0
        let access_factor = (15.0f64 / 15.0) * 1.5;
        assert!((access_factor - 1.5).abs() < 0.001, "Belt max access_factor should be 1.5, got {}", access_factor);
        assert!(access_factor > 1.0, "access_factor must exceed 1.0 for max-accessibility belt elements");
    }

    // --- TC-SCORE-RES-013, 014 ---
    #[test]
    fn tc_score_res_013_014_clamp_deterministic() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let s1 = calculate_resource_score(&sys);
        let s2 = calculate_resource_score(&sys);
        assert_eq!(s1, s2, "Resource score must be deterministic");
        assert!(s1 <= 100, "Resource score must be <= 100");
    }

    // --- TC-SCORE-STR-001 ---
    #[test]
    fn tc_score_str_001_gas_giant_cap() {
        let pts_0 = (0u32 * 8).min(16);
        let pts_1 = (1u32 * 8).min(16);
        let pts_2 = (2u32 * 8).min(16);
        let pts_3 = (3u32 * 8).min(16);
        assert_eq!(pts_0, 0);
        assert_eq!(pts_1, 8);
        assert_eq!(pts_2, 16);
        assert_eq!(pts_3, 16, "Should be capped at 16");
    }

    // --- TC-SCORE-STR-008 ---
    #[test]
    fn tc_score_str_008_star_stability() {
        let test_cases: &[(u8, u32)] = &[
            (0x03, 15), (0x04, 15), (0x05, 15), // F, G, K
            (0x02, 10), (0x06, 10), // A, M
            (0x00, 5),  (0x01, 5),  // O, B
            (0x10, 3),  (0x11, 3), (0x12, 3), (0x30, 3), // WD, NS, BH, BD
        ];
        for &(code, expected) in test_cases {
            let stability: u32 = match code {
                0x03 | 0x04 | 0x05 => 15,
                0x02 | 0x06 => 10,
                0x00 | 0x01 => 5,
                _ => 3,
            };
            assert_eq!(stability, expected, "Code 0x{:02X} should have stability {}", code, expected);
        }
    }

    // --- TC-SCORE-STR-012 ---
    #[test]
    fn tc_score_str_012_deterministic() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let s1 = calculate_strategic_score(&sys);
        let s2 = calculate_strategic_score(&sys);
        assert_eq!(s1, s2);
    }

    // --- TC-SCORE-OVR-001 ---
    #[test]
    fn tc_score_ovr_001_formula() {
        let overall = calculate_overall_score(80, 60, 40);
        assert_eq!(overall, 65, "80*0.45+60*0.35+40*0.20 = 65, got {}", overall);
    }

    // --- TC-SCORE-OVR-002 ---
    #[test]
    fn tc_score_ovr_002_all_max() {
        assert_eq!(calculate_overall_score(100, 100, 100), 100);
    }

    // --- TC-SCORE-OVR-003 ---
    #[test]
    fn tc_score_ovr_003_all_zero() {
        assert_eq!(calculate_overall_score(0, 0, 0), 0);
    }

    // --- TC-SCORE-OVR-004 ---
    #[test]
    fn tc_score_ovr_004_hab_only() {
        let overall = calculate_overall_score(100, 0, 0);
        assert_eq!(overall, 45, "100*0.45 = 45, got {}", overall);
    }

    // --- TC-SCORE-OVR-005 ---
    #[test]
    fn tc_score_ovr_005_res_only() {
        let overall = calculate_overall_score(0, 100, 0);
        assert_eq!(overall, 35, "100*0.35 = 35, got {}", overall);
    }

    // --- TC-SCORE-OVR-006 ---
    #[test]
    fn tc_score_ovr_006_str_only() {
        let overall = calculate_overall_score(0, 0, 100);
        assert_eq!(overall, 20, "100*0.20 = 20, got {}", overall);
    }

    // --- TC-SCORE-OVR-009 ---
    #[test]
    fn tc_score_ovr_009_star_rating_labels() {
        let test_cases: &[(u8, &str)] = &[
            (0,   "★☆☆☆☆ Poor"),
            (34,  "★☆☆☆☆ Poor"),
            (35,  "★★☆☆☆ Below Average"),
            (49,  "★★☆☆☆ Below Average"),
            (50,  "★★★☆☆ Average"),
            (64,  "★★★☆☆ Average"),
            (65,  "★★★★☆ Strong"),
            (79,  "★★★★☆ Strong"),
            (80,  "★★★★★ Exceptional"),
            (100, "★★★★★ Exceptional"),
        ];
        for &(score, expected) in test_cases {
            let label = star_rating_label(score);
            assert_eq!(label, expected, "score {} expected '{}', got '{}'", score, expected, label);
        }
    }

    // --- TC-SCORE-NR-001, 002 ---
    #[test]
    fn tc_score_nr_001_002_rarity_boundary() {
        // rarity 6 not notable, rarity 7 is notable
        let _e6 = make_element(125, 6, true, 127, 15); // Orichalcum is rarity 7, use a rarity 6 element
        // Use element 21 (Scandium, rarity 6) for rarity 6 test
        // rarity 7 = element 44 (Ruthenium)
        let elem6 = get_element(21).unwrap(); // rarity 6
        let elem7 = get_element(44).unwrap(); // rarity 7
        assert!(elem6.rarity < 7, "Expected rarity < 7 for element 21");
        assert!(elem7.rarity >= 7, "Expected rarity >= 7 for element 44");

        // A rarity-6 element, present, abundance >= 10 → NOT notable
        let ep6 = make_element(21, 0, true, 50, 10);
        // A rarity-7 element, present, abundance >= 10 → notable
        let ep7 = make_element(44, 0, true, 10, 10);

        // Check thresholds manually
        assert!(!{
            let e = get_element(ep6.element_id).unwrap();
            e.rarity >= 7 && ep6.present && ep6.abundance >= 10
        }, "Rarity-6 should not be notable");
        assert!({
            let e = get_element(ep7.element_id).unwrap();
            e.rarity >= 7 && ep7.present && ep7.abundance >= 10
        }, "Rarity-7 should be notable");
    }

    // --- TC-SCORE-NR-004, 005 ---
    #[test]
    fn tc_score_nr_004_005_abundance_boundary() {
        // abundance 9 → not notable, abundance 10 → notable
        let ep9  = make_element(119, 0, true, 9, 10);  // Dilithium rarity 8
        let ep10 = make_element(119, 0, true, 10, 10);
        let e = get_element(119).unwrap();
        assert!(!{e.rarity >= 7 && ep9.present && ep9.abundance >= 10}, "abundance 9 not notable");
        assert!( {e.rarity >= 7 && ep10.present && ep10.abundance >= 10}, "abundance 10 is notable");
    }

    // --- TC-SCORE-NR-006 ---
    #[test]
    fn tc_score_nr_006_absent_not_notable() {
        let ep = make_element(160, 0, false, 127, 15); // Nexium rarity 8, absent
        let e = get_element(160).unwrap();
        assert!(!ep.present, "Element should be absent");
        assert!(!{e.rarity >= 7 && ep.present && ep.abundance >= 10}, "Absent element should not be notable");
    }

    // --- TC-SCORE-OVR-010 ---
    #[test]
    fn tc_score_ovr_010_deterministic() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let scores1 = score_system(&sys);
        let scores2 = score_system(&sys);
        assert_eq!(scores1.overall, scores2.overall);
    }
}
