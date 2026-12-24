use crate::crypto::shake256;
use crate::physics::{parse_planet_elements, equilibrium_temperature, calculate_habitability, orbital_period_days};
use crate::genesis::star::Star;
use crate::genesis::moon::{Moon, SubOrbitalBodyType, derive_moon_genome, parse_moon};

pub const PLANET_GENOME_SIZE: usize = 512;

/// Body type classification per spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyType {
    RockySmall = 0x00,
    RockyLarge = 0x01,
    Ocean = 0x02,
    MiniNeptune = 0x03,
    GasGiant = 0x04,
    IceGiant = 0x05,
    AsteroidBelt = 0x06,
    DwarfPlanet = 0x07,
}

impl BodyType {
    pub fn from_u8(v: u8) -> BodyType {
        match v {
            0x00 => BodyType::RockySmall,
            0x01 => BodyType::RockyLarge,
            0x02 => BodyType::Ocean,
            0x03 => BodyType::MiniNeptune,
            0x04 => BodyType::GasGiant,
            0x05 => BodyType::IceGiant,
            0x06 => BodyType::AsteroidBelt,
            _ => BodyType::DwarfPlanet,
        }
    }

    pub fn as_u8(&self) -> u8 {
        *self as u8
    }

    pub fn name(&self) -> &'static str {
        match self {
            BodyType::RockySmall => "Rocky (small)",
            BodyType::RockyLarge => "Rocky (large)",
            BodyType::Ocean => "Ocean world",
            BodyType::MiniNeptune => "Mini-Neptune",
            BodyType::GasGiant => "Gas giant",
            BodyType::IceGiant => "Ice giant",
            BodyType::AsteroidBelt => "Asteroid belt",
            BodyType::DwarfPlanet => "Dwarf planet",
        }
    }
}

/// Planet data structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Planet {
    pub raw_genome: Vec<u8>,
    pub orbital_index: u8,
    pub body_type: BodyType,
    pub orbital_radius_au: f64,
    pub orbital_eccentricity: f64,
    pub orbital_period_days: f64,
    pub mass_earth: f64,
    pub radius_earth: f64,
    pub density_gcc: f64,
    pub surface_gravity: f64,
    pub escape_velocity_kms: f64,
    pub rotation_period_hours: f64,
    pub axial_tilt: f64,
    pub magnetic_field: f64,
    pub max_rings: u8,
    pub sub_orbital_slots: u8,
    pub surface_temp_min: f64,
    pub surface_temp_max: f64,
    pub surface_temp_avg: f64,
    pub core_temp: f64,
    pub atmospheric_pressure: f64,
    pub greenhouse_factor: f64,
    pub weather_severity: u8,
    pub albedo: f64,
    pub geological_activity: u16,
    pub terrain_roughness: u8,
    pub water_coverage: u8,
    pub ice_coverage: u8,
    pub elements: Vec<crate::physics::ElementPresence>,
    pub habitability_score: u8,
    pub moons: Vec<Moon>,
}

/// Derive 512-byte planet genome from star genome + orbital index.
pub fn derive_planet_genome(star_genome: &[u8], orbital_index: u8) -> Vec<u8> {
    let mut input = Vec::with_capacity(star_genome.len() + 1);
    input.extend_from_slice(star_genome);
    input.push(orbital_index);
    shake256(&input, PLANET_GENOME_SIZE)
}

/// Parse a 512-byte planet genome.
pub fn parse_planet(genome: &[u8], orbital_index: u8, star: &Star) -> Planet {
    assert_eq!(genome.len(), PLANET_GENOME_SIZE);

    let raw_type = genome[0];
    let preliminary_type = classify_body_type(raw_type, orbital_index, star);

    // Orbital radius
    let raw_radius = u32::from_be_bytes([genome[2], genome[3], genome[4], genome[5]]);
    let base_au = 0.1 + (orbital_index as f64 * 0.3) + (orbital_index as f64).powf(1.7) * 0.15;
    let variance = (raw_radius as f64 / u32::MAX as f64) * 0.4 + 0.8;
    let orbital_radius_au = round(base_au * variance, 4);

    // Eccentricity
    let raw_ecc = u16::from_be_bytes([genome[6], genome[7]]);
    let orbital_eccentricity = round((raw_ecc as f64 / u16::MAX as f64) * 0.3, 4);

    // Orbital period
    let orbital_period_days = orbital_period_days(orbital_radius_au, star.mass_solar);

    // Mass (preliminary type used for mass range)
    let raw_mass = u32::from_be_bytes([genome[14], genome[15], genome[16], genome[17]]);
    let (mmin, mmax) = mass_range(preliminary_type);
    let mass_earth = round(mmin + (raw_mass as f64 / u32::MAX as f64) * (mmax - mmin), 4);

    // Radius
    let radius_earth = if is_giant(preliminary_type) {
        round(mass_earth.powf(0.06) * 3.5 + ((genome[18] as u32 % 50) as f64) / 50.0, 3)
    } else {
        round(mass_earth.powf(0.27), 3)
    };

    // Density
    let earth_density = 5.51;
    let density_gcc = round(mass_earth / radius_earth.powi(3) * earth_density, 3);

    // Surface gravity
    let surface_gravity = round(mass_earth / radius_earth.powi(2), 3);

    // Escape velocity (Earth = 11.2 km/s)
    let escape_velocity_kms = round(11.2 * (mass_earth / radius_earth).powf(0.5), 2);

    // Rotation period
    let raw_rot = u32::from_be_bytes([genome[34], genome[35], genome[36], genome[37]]);
    let rotation_period_hours = round(4.0 + (raw_rot as f64 / u32::MAX as f64) * 200.0, 2);

    // Axial tilt
    let raw_tilt = i16::from_be_bytes([genome[38], genome[39]]);
    let axial_tilt = round((raw_tilt as f64 / 32767.0) * 90.0, 2);

    // Magnetic field
    let raw_mag = u16::from_be_bytes([genome[40], genome[41]]);
    let magnetic_field = round((raw_mag as f64 / u16::MAX as f64) * 3.0, 3);

    // Max rings
    let max_rings = genome[42];

    // Sub-orbital slots (constrained by planet type)
    let raw_moons = genome[43];
    let max_sub = max_sub_orbital_slots(preliminary_type);
    let sub_orbital_slots = raw_moons % (max_sub + 1);

    // Temperature
    let t_eff = if star.luminosity_solar > 0.0 && orbital_radius_au > 0.0 {
        equilibrium_temperature(star.luminosity_solar, 0.3, orbital_radius_au)
    } else {
        50.0
    };

    let raw_gh = u32::from_be_bytes([genome[84], genome[85], genome[86], genome[87]]);
    let greenhouse_factor = round(1.0 + (raw_gh as f64 / u32::MAX as f64) * 2.0, 3);
    let surface_temp_avg = round(t_eff * greenhouse_factor, 1);
    let temp_var = surface_temp_avg * 0.15;
    let surface_temp_min = round(surface_temp_avg - temp_var, 1);
    let surface_temp_max = round(surface_temp_avg + temp_var, 1);

    // Temperature-based reclassification
    let body_type = if !is_giant(preliminary_type) {
        if surface_temp_avg > 1200.0 {
            BodyType::DwarfPlanet // Lava world maps to dwarf in our enum; but per spec 0x07 = Dwarf
        } else if surface_temp_avg > 600.0 {
            preliminary_type
        } else if surface_temp_avg < 170.0 && genome[103] > 100 {
            BodyType::DwarfPlanet // Ice world also maps to dwarf for now; spec is complex
        } else if genome[103] > 180 && (200.0..500.0).contains(&surface_temp_avg) {
            BodyType::Ocean
        } else {
            preliminary_type
        }
    } else {
        preliminary_type
    };

    // Core temp
    let raw_core = u32::from_be_bytes([genome[76], genome[77], genome[78], genome[79]]);
    let core_temp = round(1000.0 + (raw_core as f64 / u32::MAX as f64) * 6000.0 * mass_earth.powf(0.3), 1);

    // Atmospheric pressure
    let raw_atm = u32::from_be_bytes([genome[80], genome[81], genome[82], genome[83]]);
    let atm_roll = raw_atm as f64 / u32::MAX as f64;
    let atmospheric_pressure = match preliminary_type {
        BodyType::GasGiant | BodyType::IceGiant | BodyType::MiniNeptune => round(100.0 + atm_roll * 9900.0, 3),
        BodyType::DwarfPlanet => round(atm_roll * 0.01, 6),
        BodyType::RockySmall => round(atm_roll * 3.0, 4),
        BodyType::RockyLarge => round(0.01 + atm_roll * 10.0, 4),
        BodyType::Ocean => round(0.5 + atm_roll * 14.5, 4),
        BodyType::AsteroidBelt => round(atm_roll * 0.001, 6),
    };

    // Weather severity
    let weather_severity = genome[89];

    // Albedo
    let raw_alb = u16::from_be_bytes([genome[90], genome[91]]);
    let albedo = round((raw_alb as f64 / u16::MAX as f64) * 0.9 + 0.05, 4);

    // Geological
    let geological_activity = u16::from_be_bytes([genome[96], genome[97]]);
    let terrain_roughness = genome[102];
    let water_coverage = genome[103];
    let ice_coverage = genome[104];

    // Elements
    let elements = parse_planet_elements(&genome[128..448], star.metallicity, surface_temp_avg, atmospheric_pressure);

    // Habitability
    let habitability_score = calculate_habitability(surface_temp_avg, atmospheric_pressure, surface_gravity, water_coverage, magnetic_field);

    // Moons (and rings, if any)
    let mut moons = Vec::new();
    let mut ring_count: u8 = 0;
    for m in 0..sub_orbital_slots {
        let moon_raw = derive_moon_genome(genome, m);
        // Byte 0 of moon genome determines sub-orbital body type
        let raw_moon_type = moon_raw[0];
        let is_ring_type = (raw_moon_type & 0x80) != 0; // high bit set → ring candidate
        let mut moon = parse_moon(&moon_raw, m, &elements, surface_temp_avg);
        if is_ring_type && ring_count < max_rings {
            moon.body_type = SubOrbitalBodyType::RingSegment;
            ring_count += 1;
        } else {
            moon.body_type = SubOrbitalBodyType::Moon;
        }
        moons.push(moon);
    }

    Planet {
        raw_genome: genome.to_vec(),
        orbital_index,
        body_type,
        orbital_radius_au,
        orbital_eccentricity,
        orbital_period_days: round(orbital_period_days, 2),
        mass_earth,
        radius_earth,
        density_gcc,
        surface_gravity,
        escape_velocity_kms,
        rotation_period_hours,
        axial_tilt,
        magnetic_field,
        max_rings,
        sub_orbital_slots,
        surface_temp_min,
        surface_temp_max,
        surface_temp_avg,
        core_temp,
        atmospheric_pressure,
        greenhouse_factor,
        weather_severity,
        albedo,
        geological_activity,
        terrain_roughness,
        water_coverage,
        ice_coverage,
        elements,
        habitability_score,
        moons,
    }
}

fn classify_body_type(raw: u8, orbital_index: u8, star: &Star) -> BodyType {
    // Use probability tables from spec §7.3c
    let slot_type = if orbital_index <= 1 { "inner" }
        else if orbital_index <= 3 { "mid" }
        else { "outer" };

    let type_pool = match (star.spectral_class_code, slot_type) {
        // O/B type
        (0x00 | 0x01, "inner") => vec![BodyType::RockySmall, BodyType::DwarfPlanet, BodyType::AsteroidBelt],
        (0x00 | 0x01, "mid") => vec![BodyType::GasGiant, BodyType::IceGiant, BodyType::AsteroidBelt],
        (0x00 | 0x01, _) => vec![BodyType::GasGiant, BodyType::IceGiant, BodyType::AsteroidBelt],
        // A/F type
        (0x02 | 0x03, "inner") => vec![BodyType::RockySmall, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        (0x02 | 0x03, "mid") => vec![BodyType::RockySmall, BodyType::GasGiant, BodyType::AsteroidBelt, BodyType::IceGiant],
        (0x02 | 0x03, _) => vec![BodyType::GasGiant, BodyType::IceGiant, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        // G type
        (0x04, "inner") => vec![BodyType::RockySmall, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        (0x04, "mid") => vec![BodyType::RockySmall, BodyType::GasGiant, BodyType::AsteroidBelt, BodyType::IceGiant],
        (0x04, _) => vec![BodyType::GasGiant, BodyType::IceGiant, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        // K type
        (0x05, "inner") => vec![BodyType::RockySmall, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        (0x05, "mid") => vec![BodyType::RockySmall, BodyType::GasGiant, BodyType::AsteroidBelt, BodyType::IceGiant],
        (0x05, _) => vec![BodyType::IceGiant, BodyType::GasGiant, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        // M type
        (0x06, "inner") => vec![BodyType::RockySmall, BodyType::DwarfPlanet, BodyType::AsteroidBelt],
        (0x06, "mid") => vec![BodyType::RockySmall, BodyType::IceGiant, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        (0x06, _) => vec![BodyType::IceGiant, BodyType::AsteroidBelt, BodyType::DwarfPlanet],
        // WD/NS/BH
        (0x10 | 0x11 | 0x12, _) => vec![BodyType::DwarfPlanet, BodyType::RockySmall, BodyType::AsteroidBelt],
        // Brown dwarf
        (0x30, "inner") => vec![BodyType::DwarfPlanet, BodyType::RockySmall, BodyType::AsteroidBelt],
        (0x30, "mid") => vec![BodyType::DwarfPlanet, BodyType::RockySmall, BodyType::AsteroidBelt],
        (0x30, _) => vec![BodyType::DwarfPlanet, BodyType::RockySmall, BodyType::AsteroidBelt],
        // RG/SG (and any future exotic codes)
        _ => vec![BodyType::DwarfPlanet, BodyType::RockySmall, BodyType::AsteroidBelt],
    };

    let idx = (raw as usize) % type_pool.len();
    type_pool[idx]
}

fn mass_range(body_type: BodyType) -> (f64, f64) {
    match body_type {
        BodyType::RockySmall => (0.01, 0.5),
        BodyType::RockyLarge => (0.5, 2.0),
        BodyType::Ocean => (0.5, 5.0),
        BodyType::MiniNeptune => (10.0, 50.0),
        BodyType::GasGiant => (50.0, 5000.0),
        BodyType::IceGiant => (10.0, 100.0),
        BodyType::AsteroidBelt => (0.001, 0.05),
        BodyType::DwarfPlanet => (0.001, 0.05),
    }
}

fn is_giant(body_type: BodyType) -> bool {
    matches!(body_type, BodyType::GasGiant | BodyType::IceGiant | BodyType::MiniNeptune)
}

fn max_sub_orbital_slots(body_type: BodyType) -> u8 {
    match body_type {
        BodyType::RockySmall => 3,
        BodyType::RockyLarge => 5,
        BodyType::GasGiant => 45,
        BodyType::IceGiant => 25,
        BodyType::DwarfPlanet => 2,
        BodyType::AsteroidBelt => 0,
        BodyType::Ocean => 4,
        BodyType::MiniNeptune => 20,
    }
}

fn round(val: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (val * factor).round() / factor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genesis::star::{generate_star_genome, parse_star};
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};

    #[test]
    fn test_planet_genome_size() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let planet_genome = derive_planet_genome(&star_genome, 0);
        assert_eq!(planet_genome.len(), 512);
    }

    #[test]
    fn test_planet_determinism() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let p1 = derive_planet_genome(&star_genome, 0);
        let p2 = derive_planet_genome(&star_genome, 0);
        assert_eq!(p1, p2);
    }

    #[test]
    fn test_unique_orbital_slots() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let star = parse_star(&star_genome);
        let mut genomes = Vec::new();
        for i in 0..star.orbital_slots {
            genomes.push(derive_planet_genome(&star_genome, i));
        }
        // Check pairwise distinct
        for i in 0..genomes.len() {
            for j in (i+1)..genomes.len() {
                assert_ne!(genomes[i], genomes[j], "Slots {} and {} produced same genome", i, j);
            }
        }
    }
}
