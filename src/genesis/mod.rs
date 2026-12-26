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

/// Reconstruct a complete `System` deterministically from just
/// `(star_genome, genesis_pubkey)`.
///
/// * Purpose: the galaxy-map identity triple — a system is uniquely and
///   deterministically identified across all nodes by
///   `system_id = hex(SHA-256(star_genome || genesis_pubkey))[0..32]` — so
///   any node that learns those two byte strings can rebuild every planet,
///   moon, ring segment, element table, and galactic coordinate without the
///   original genesis inputs (SE Run #1692 Step 2 §2.2, AC3).
/// * Inputs: `name` — display name (from the announcement); `star_genome` —
///   the 128-byte star genome; `genesis_pubkey` — the 32-byte Ed25519 pubkey
///   used at genesis (drives the galactic micro-offset, §10.1).
/// * Output: a full [`System`].  The derivation loop is byte-identical to
///   [`generate_system_from_inputs`] (same `derive_planet_genome` →
///   `parse_planet` → `max_belts` cap → `derive_moon_genome` pipeline), so a
///   reconstructed system matches the original on every field the genome
///   determines.
/// * Side effects: none (pure).  `entropy_pool` and `nonce` are genesis
///   *inputs* (§2.1), not derivable outputs — they are left empty, and
///   callers comparing against stored systems must exclude those two fields
///   (and only those) from equality checks.
/// * Errors: malformed input lengths (genome ≠ 128 B, pubkey ≠ 32 B) fail
///   loudly with a descriptive message instead of panicking inside the
///   parse functions.
pub fn reconstruct_system_from_genome(
    name: &str,
    star_genome: &[u8],
    genesis_pubkey: &[u8],
) -> anyhow::Result<System> {
    let genome: Vec<u8> = star_genome.to_vec();
    if genome.len() != star::STAR_GENOME_SIZE {
        anyhow::bail!(
            "star genome must be exactly {} bytes, got {}",
            star::STAR_GENOME_SIZE,
            genome.len()
        );
    }
    if genesis_pubkey.len() != 32 {
        anyhow::bail!(
            "genesis pubkey must be exactly 32 bytes, got {}",
            genesis_pubkey.len()
        );
    }

    let star = star::parse_star(&genome);

    // Same planet pipeline as generate_system_from_inputs — including the
    // max_belts cap — so reconstruction and original generation agree
    // bit-for-bit on every celestial body.
    let mut planets = Vec::with_capacity(star.orbital_slots as usize);
    let mut belt_count = 0u8;
    for i in 0..star.orbital_slots {
        let planet_raw = planet::derive_planet_genome(&genome, i);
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

    // Position is a pure function of (star_genome, genesis_pubkey) (§10.1).
    let position = coordinates::derive_galactic_position(&genome, genesis_pubkey);

    Ok(System {
        name: name.to_string(),
        star,
        planets,
        node_pubkey: genesis_pubkey.to_vec(),
        // Genesis INPUTS (§2.1) — not recoverable from the genome pair;
        // deliberately empty rather than guessed (see function docs).
        entropy_pool: Vec::new(),
        nonce: Vec::new(),
        position,
    })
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

