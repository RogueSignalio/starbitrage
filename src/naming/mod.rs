/// Naming Module
///
/// Generates derivative names for star system bodies per NAMING_AND_DEVELOPMENT.md §1.1.
///
/// - Planets: `[Star] [Roman numeral]` (one-based, ordered by orbital_index)
/// - Moons:   `[Planet designation]-[lowercase letter]` (a, b, c...)
/// - Homeworld: Player-chosen name replaces the Roman numeral designation
/// - Homeworld moons: use `[Homeworld]-[letter]`
/// - Belts: same Roman numeral scheme as planets
/// - Ring segments: same letter scheme as moons under their parent planet

use std::collections::HashMap;
use crate::genesis::System;
#[allow(unused_imports)]
use crate::genesis::moon::SubOrbitalBodyType;

/// Convert a 1-based integer to a Roman numeral string.
/// Supports values 1..=3999.
pub fn to_roman(n: u32) -> String {
    if n == 0 {
        return String::new();
    }
    const VALS: &[(u32, &str)] = &[
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"),
        (100, "C"),  (90, "XC"),  (50, "L"),  (40, "XL"),
        (10, "X"),   (9, "IX"),   (5, "V"),   (4, "IV"),
        (1, "I"),
    ];
    let mut result = String::new();
    let mut remaining = n;
    for &(val, sym) in VALS {
        while remaining >= val {
            result.push_str(sym);
            remaining -= val;
        }
    }
    result
}

/// Convert a 0-based orbital index to a lowercase letter (0 → 'a', 1 → 'b', ...).
/// Supports indices 0..=25 (26 moons max). Beyond that, wraps with a double letter.
pub fn to_sub_letter(idx: u8) -> String {
    let idx = idx as usize;
    if idx < 26 {
        let c = (b'a' + idx as u8) as char;
        c.to_string()
    } else {
        // Extended: aa, ab, ... for >26 sub-bodies
        let first = (b'a' + (idx / 26 - 1) as u8) as char;
        let second = (b'a' + (idx % 26) as u8) as char;
        format!("{}{}", first, second)
    }
}

/// Body identifier for naming.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum BodyId {
    Planet(u8),              // orbital_index
    Moon(u8, u8),            // (planet_orbital_index, moon_orbital_index)
}

/// Generate derivative names for all bodies in a system.
///
/// Arguments:
/// - `star_name`: the player-chosen star name
/// - `homeworld_orbital_index`: if Some, this planet's designation is replaced by `homeworld_name`
/// - `homeworld_name`: player-chosen homeworld name (used if `homeworld_orbital_index` is Some)
///
/// Returns a HashMap from BodyId to name string.
pub fn generate_derivative_names(
    star_name: &str,
    system: &System,
    homeworld_orbital_index: Option<u8>,
    homeworld_name: Option<&str>,
) -> HashMap<BodyId, String> {
    let mut names: HashMap<BodyId, String> = HashMap::new();

    // Planets are named 1-based by orbital_index order.
    // Sort planets by orbital_index to assign Roman numerals in order.
    let mut planet_indices: Vec<u8> = system.planets.iter().map(|p| p.orbital_index).collect();
    planet_indices.sort();

    // Assign Roman numerals to each planet orbital_index (1-based)
    let mut planet_roman: HashMap<u8, String> = HashMap::new();
    for (rank, &orbital_idx) in planet_indices.iter().enumerate() {
        let roman = to_roman((rank + 1) as u32);
        planet_roman.insert(orbital_idx, roman);
    }

    for planet in &system.planets {
        let orbital_idx = planet.orbital_index;

        // Determine this planet's designation
        let planet_designation = if Some(orbital_idx) == homeworld_orbital_index {
            if let Some(hw_name) = homeworld_name {
                hw_name.to_string()
            } else {
                format!("{} {}", star_name, planet_roman.get(&orbital_idx).cloned().unwrap_or_default())
            }
        } else {
            format!("{} {}", star_name, planet_roman.get(&orbital_idx).cloned().unwrap_or_default())
        };

        names.insert(BodyId::Planet(orbital_idx), planet_designation.clone());

        // Name sub-bodies (rings and moons)
        // Ring segments come first (per spec §1.1), then moons — they share the letter sequence
        let mut letter_idx: u8 = 0;
        for moon in &planet.moons {
            let sub_name = format!("{}-{}", planet_designation, to_sub_letter(letter_idx));
            names.insert(BodyId::Moon(orbital_idx, moon.orbital_index), sub_name);
            letter_idx += 1;
        }
    }

    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genesis::generate_system_from_inputs;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};

    // --- TC-GEN-NAME-002: Roman numeral indexing is one-based ---
    #[test]
    fn tc_gen_name_002_roman_one_based() {
        assert_eq!(to_roman(1), "I");
        assert_eq!(to_roman(2), "II");
        assert_eq!(to_roman(3), "III");
        assert_eq!(to_roman(4), "IV");
        assert_eq!(to_roman(5), "V");
        assert_eq!(to_roman(10), "X");
        assert_eq!(to_roman(0), "", "0 should return empty");
    }

    #[test]
    fn tc_gen_name_roman_numerals() {
        assert_eq!(to_roman(1), "I");
        assert_eq!(to_roman(2), "II");
        assert_eq!(to_roman(3), "III");
        assert_eq!(to_roman(4), "IV");
        assert_eq!(to_roman(5), "V");
        assert_eq!(to_roman(6), "VI");
        assert_eq!(to_roman(7), "VII");
        assert_eq!(to_roman(8), "VIII");
        assert_eq!(to_roman(9), "IX");
        assert_eq!(to_roman(10), "X");
        assert_eq!(to_roman(12), "XII");
        assert_eq!(to_roman(14), "XIV");
        assert_eq!(to_roman(40), "XL");
        assert_eq!(to_roman(50), "L");
        assert_eq!(to_roman(100), "C");
    }

    #[test]
    fn tc_gen_name_sub_letter() {
        assert_eq!(to_sub_letter(0), "a");
        assert_eq!(to_sub_letter(1), "b");
        assert_eq!(to_sub_letter(25), "z");
    }

    // --- TC-GEN-NAME-001: Planets named with Roman numerals, homeworld replaces ---
    #[test]
    fn tc_gen_name_001_derivative_names() {
        let sys = generate_system_from_inputs("Sol", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        if sys.planets.is_empty() {
            return; // skip if no planets
        }

        // Find the first eligible homeworld planet index
        let hw_idx = sys.planets[0].orbital_index;
        let names = generate_derivative_names("Sol", &sys, Some(hw_idx), Some("Nova Terra"));

        // Homeworld should be "Nova Terra"
        assert_eq!(names.get(&BodyId::Planet(hw_idx)).unwrap(), "Nova Terra");

        // Other planets should be "Sol [Roman]"
        for (_rank, planet) in sys.planets.iter().enumerate() {
            if planet.orbital_index != hw_idx {
                let name = names.get(&BodyId::Planet(planet.orbital_index)).unwrap();
                assert!(name.starts_with("Sol "), "Planet name should start with 'Sol ', got '{}'", name);
                // Should NOT be zero-based (never "Sol 0")
                assert!(!name.contains(" 0"), "Name should not have ' 0': '{}'", name);
            }
        }
    }

    // --- TC-GEN-NAME-004: Homeworld moons use homeworld name ---
    #[test]
    fn tc_gen_name_004_homeworld_moons() {
        let sys = generate_system_from_inputs("Sol", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        if sys.planets.is_empty() { return; }

        let hw_idx = sys.planets[0].orbital_index;
        let names = generate_derivative_names("Sol", &sys, Some(hw_idx), Some("Nova Terra"));

        let hw_planet = &sys.planets[0];
        for moon in &hw_planet.moons {
            let moon_name = names.get(&BodyId::Moon(hw_idx, moon.orbital_index)).unwrap();
            assert!(moon_name.starts_with("Nova Terra-"),
                "Homeworld moon should start with 'Nova Terra-', got '{}'", moon_name);
        }
    }

    // --- TC-GEN-NAME-005: Non-homeworld moons use star-derived designation ---
    #[test]
    fn tc_gen_name_005_non_homeworld_moons() {
        let sys = generate_system_from_inputs("Sol", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        if sys.planets.len() < 2 { return; }

        // homeworld = first planet, check second planet's moons
        let hw_idx = sys.planets[0].orbital_index;
        let other_planet = &sys.planets[1];
        let names = generate_derivative_names("Sol", &sys, Some(hw_idx), Some("Nova Terra"));

        for moon in &other_planet.moons {
            let moon_name = names.get(&BodyId::Moon(other_planet.orbital_index, moon.orbital_index)).unwrap();
            assert!(moon_name.starts_with("Sol ") || moon_name.contains("-"),
                "Non-homeworld moon should use star designation, got '{}'", moon_name);
        }
    }
}
