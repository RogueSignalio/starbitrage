use crate::crypto::shake256;
use crate::physics::{parse_moon_elements, ElementPresence};

pub const MOON_GENOME_SIZE: usize = 256;

/// Body type classification for sub-orbital objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubOrbitalBodyType {
    Moon = 0x00,
    RingSegment = 0x01,
}

impl SubOrbitalBodyType {
    pub fn name(&self) -> &'static str {
        match self {
            SubOrbitalBodyType::Moon => "Moon",
            SubOrbitalBodyType::RingSegment => "Ring segment",
        }
    }
}

/// Moon data structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Moon {
    pub raw_genome: Vec<u8>,
    pub orbital_index: u8,
    pub body_type: SubOrbitalBodyType,
    pub mass_earth: f64,
    pub radius_earth: f64,
    pub surface_gravity: f64,
    pub rotation_period_hours: f64,
    pub tidally_locked: bool,
    pub surface_temp_avg: f64,
    pub tidal_heating: f64,
    pub elements: Vec<ElementPresence>,
}

/// Derive 256-byte moon genome from planet genome + moon index (no separator).
pub fn derive_moon_genome(planet_genome: &[u8], moon_index: u8) -> Vec<u8> {
    let mut input = Vec::with_capacity(planet_genome.len() + 1);
    input.extend_from_slice(planet_genome);
    input.push(moon_index);
    shake256(&input, MOON_GENOME_SIZE)
}

/// Parse a 256-byte moon genome.
pub fn parse_moon(genome: &[u8], moon_index: u8, parent_elements: &[ElementPresence], parent_surface_temp: f64) -> Moon {
    assert_eq!(genome.len(), MOON_GENOME_SIZE);

    let raw_mass = u32::from_be_bytes([genome[0], genome[1], genome[2], genome[3]]);
    let max_moon_mass = 0.05; // Moon up to 5% of parent (simplified)
    let mass_earth = round((raw_mass as f64 / u32::MAX as f64) * max_moon_mass, 6);

    let radius_earth = if mass_earth > 0.0 {
        round(mass_earth.powf(0.27), 4)
    } else {
        0.01
    };

    let surface_gravity = if radius_earth > 0.0 {
        round(mass_earth / radius_earth.powi(2), 4)
    } else {
        0.0
    };

    let raw_rot = u32::from_be_bytes([genome[8], genome[9], genome[10], genome[11]]);
    let tidally_locked = (genome[12] & 0x80) != 0 || moon_index == 0;
    let rotation_period_hours = round(10.0 + (raw_rot as f64 / u32::MAX as f64) * 500.0, 2);

    let raw_tidal = u16::from_be_bytes([genome[64], genome[65]]);
    let tidal_heating = round((raw_tidal as f64 / u16::MAX as f64) * 200.0, 1);
    let surface_temp_avg = round(parent_surface_temp * 0.7 + tidal_heating * 0.5, 1);

    let parent_present: std::collections::HashSet<u16> = parent_elements
        .iter()
        .filter(|e| e.present)
        .map(|e| e.element_id)
        .collect();

    let elements = parse_moon_elements(&genome[96..204], &parent_present, surface_temp_avg, 0.0);

    Moon {
        raw_genome: genome.to_vec(),
        orbital_index: moon_index,
        body_type: SubOrbitalBodyType::Moon,
        mass_earth,
        radius_earth,
        surface_gravity,
        rotation_period_hours,
        tidally_locked,
        surface_temp_avg,
        tidal_heating,
        elements,
    }
}

fn round(val: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (val * factor).round() / factor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genesis::star::{generate_star_genome};
    use crate::genesis::planet::{derive_planet_genome};
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};

    #[test]
    fn test_moon_genome_size() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let planet_genome = derive_planet_genome(&star_genome, 0);
        let moon_genome = derive_moon_genome(&planet_genome, 0);
        assert_eq!(moon_genome.len(), 256);
    }

    #[test]
    fn test_moon_determinism() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let planet_genome = derive_planet_genome(&star_genome, 0);
        let m1 = derive_moon_genome(&planet_genome, 0);
        let m2 = derive_moon_genome(&planet_genome, 0);
        assert_eq!(m1, m2);
    }

    #[test]
    fn test_moon_no_separator() {
        // Verify moon derivation matches SHAKE256(planet_genome || [index], 256)
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let planet_genome = derive_planet_genome(&star_genome, 0);
        let moon_genome = derive_moon_genome(&planet_genome, 0);
        let expected = shake256(&[&planet_genome[..], &[0u8][..]].concat(), 256);
        assert_eq!(moon_genome, expected);
    }
}
