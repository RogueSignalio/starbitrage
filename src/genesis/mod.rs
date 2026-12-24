pub mod star;
pub mod planet;
pub mod moon;
pub mod coordinates;

pub use star::*;
pub use planet::*;
pub use moon::*;
pub use coordinates::*;

use crate::crypto::{generate_entropy_pool, generate_keypair};

/// A complete star system.
#[derive(Clone, Debug, PartialEq)]
pub struct System {
    pub name: String,
    pub star: Star,
    pub planets: Vec<Planet>,
    pub node_pubkey: Vec<u8>,
    pub entropy_pool: Vec<u8>,
    pub nonce: Vec<u8>,
    pub position: GalacticPosition,
}

/// Generate a complete fallow star system with locally-generated entropy.
pub fn generate_system(name: &str) -> System {
    let entropy_pool = generate_entropy_pool();
    let (_privkey, pubkey) = generate_keypair();
    let nonce = b"auto_nonce_v1".to_vec();
    generate_system_from_inputs(name, &entropy_pool, &pubkey, &nonce)
}

/// Generate a system from explicit inputs.
pub fn generate_system_from_inputs(name: &str, entropy_pool: &[u8], pubkey: &[u8], nonce: &[u8]) -> System {
    let star_genome = star::generate_star_genome(entropy_pool, pubkey, nonce);
    let star = star::parse_star(&star_genome);

    let mut planets = Vec::new();
    let mut belt_count = 0u8;

    for i in 0..star.orbital_slots {
        let planet_raw = planet::derive_planet_genome(&star_genome, i);
        let mut planet = planet::parse_planet(&planet_raw, i, &star);

        // Apply max_belts cap
        if planet.body_type == BodyType::AsteroidBelt {
            if belt_count >= star.max_belts {
                planet.body_type = BodyType::DwarfPlanet;
            } else {
                belt_count += 1;
            }
        }

        planets.push(planet);
    }

    let position = coordinates::derive_galactic_position(&star_genome, pubkey);

    System {
        name: name.to_string(),
        star,
        planets,
        node_pubkey: pubkey.to_vec(),
        entropy_pool: entropy_pool.to_vec(),
        nonce: nonce.to_vec(),
        position,
    }
}

/// Re-derive a system from stored inputs for verification.
/// Also compares re-derived planet (and moon) genomes against stored values.
pub fn verify_system(
    entropy_pool: &[u8],
    pubkey: &[u8],
    nonce: &[u8],
    stored_star_genome: &[u8],
    stored_planet_genomes: &[(u8, Vec<u8>)],
) -> Result<System, String> {
    let derived_star_genome = star::generate_star_genome(entropy_pool, pubkey, nonce);
    if derived_star_genome != stored_star_genome {
        return Err(format!(
            "Star genome mismatch: derived {} bytes vs stored {} bytes",
            derived_star_genome.len(),
            stored_star_genome.len()
        ));
    }
    let star = star::parse_star(&derived_star_genome);

    let mut planets = Vec::new();
    let mut belt_count = 0u8;

    for i in 0..star.orbital_slots {
        let planet_raw = planet::derive_planet_genome(&derived_star_genome, i);

        // Compare derived planet genome against stored.
        // Treating a missing stored genome as a mismatch prevents undetected
        // deletion of planet rows from passing verification.
        match stored_planet_genomes.iter().find(|(idx, _)| *idx == i) {
            Some((_, stored_planet_raw)) => {
                if *stored_planet_raw != planet_raw {
                    return Err(format!(
                        "Planet genome mismatch at orbital slot {}: derived {} bytes vs stored {} bytes",
                        i,
                        planet_raw.len(),
                        stored_planet_raw.len()
                    ));
                }
            }
            None => {
                return Err(format!(
                    "Missing stored planet genome at orbital slot {}: expected {} bytes, none found in database",
                    i,
                    planet_raw.len()
                ));
            }
        }

        let mut planet = planet::parse_planet(&planet_raw, i, &star);
        if planet.body_type == BodyType::AsteroidBelt {
            if belt_count >= star.max_belts {
                planet.body_type = BodyType::DwarfPlanet;
            } else {
                belt_count += 1;
            }
        }
        planets.push(planet);
    }

    let position = coordinates::derive_galactic_position(&derived_star_genome, pubkey);

    Ok(System {
        name: String::new(),
        star,
        planets,
        node_pubkey: pubkey.to_vec(),
        entropy_pool: entropy_pool.to_vec(),
        nonce: nonce.to_vec(),
        position,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};

    #[test]
    fn test_full_system_determinism() {
        let sys1 = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let sys2 = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        assert_eq!(sys1.star.raw_genome, sys2.star.raw_genome);
        assert_eq!(sys1.planets.len(), sys2.planets.len());
        for (p1, p2) in sys1.planets.iter().zip(sys2.planets.iter()) {
            assert_eq!(p1.raw_genome, p2.raw_genome);
        }
    }

    #[test]
    fn test_verify_success() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let planet_genomes: Vec<(u8, Vec<u8>)> = sys.planets.iter().map(|p| (p.orbital_index, p.raw_genome.clone())).collect();
        let verified = verify_system(&test_entropy_pool(), &test_pubkey(), TEST_NONCE, &sys.star.raw_genome, &planet_genomes);
        assert!(verified.is_ok());
    }

    #[test]
    fn test_verify_failure() {
        let sys = generate_system_from_inputs("test", &test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let mut tampered = sys.star.raw_genome.clone();
        tampered[0] ^= 0xFF;
        let planet_genomes: Vec<(u8, Vec<u8>)> = sys.planets.iter().map(|p| (p.orbital_index, p.raw_genome.clone())).collect();
        let verified = verify_system(&test_entropy_pool(), &test_pubkey(), TEST_NONCE, &tampered, &planet_genomes);
        assert!(verified.is_err());
    }
}

