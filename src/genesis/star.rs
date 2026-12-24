use crate::crypto::shake256;

pub const STAR_GENOME_SIZE: usize = 128;

/// Spectral class data: (code, symbol, name, min_planets, max_planets, typical_mass, temp_k, luminosity)
pub const SPECTRAL_CLASSES: &[(u8, &str, &str, u8, u8, f64, u32, f64)] = &[
    (0x00, "O", "Blue giant",      1, 3,  16.0, 30000, 10000.0),
    (0x01, "B", "Blue-white",      2, 4,  6.0,  15000, 1000.0),
    (0x02, "A", "White",           3, 6,  2.5,  8500,  40.0),
    (0x03, "F", "Yellow-white",    4, 8,  1.5,  6500,  5.0),
    (0x04, "G", "Sun-like",        5, 10, 1.0,  5500,  1.0),
    (0x05, "K", "Orange",          4, 8,  0.7,  4500,  0.3),
    (0x06, "M", "Red dwarf",       2, 5,  0.3,  3200,  0.04),
    (0x10, "WD","White dwarf",     0, 2,  0.6,  15000, 0.01),
    (0x11, "NS","Neutron star",    0, 2,  1.4,  600000,0.001),
    (0x12, "BH","Black hole",      0, 1,  10.0, 0,     0.0),
    (0x20, "RG","Red giant",       2, 6,  1.2,  3500,  200.0),
    (0x21, "SG","Supergiant",      0, 4,  20.0, 4000,  50000.0),
    (0x30, "BD","Brown dwarf",     0, 3,  0.05, 1500,  0.0001),
];

pub fn spectral_class_by_code(code: u8) -> Option<&'static (u8, &'static str, &'static str, u8, u8, f64, u32, f64)> {
    SPECTRAL_CLASSES.iter().find(|(c, _, _, _, _, _, _, _)| *c == code)
}

pub fn spectral_class_info(code: u8) -> &'static (u8, &'static str, &'static str, u8, u8, f64, u32, f64) {
    spectral_class_by_code(code).unwrap_or(&SPECTRAL_CLASSES[SPECTRAL_CLASSES.len() - 1])
}

/// Generate 128-byte star genome from entropy + pubkey + nonce.
pub fn generate_star_genome(entropy_pool: &[u8], node_pubkey: &[u8], nonce: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(entropy_pool.len() + node_pubkey.len() + nonce.len());
    input.extend_from_slice(entropy_pool);
    input.extend_from_slice(node_pubkey);
    input.extend_from_slice(nonce);
    shake256(&input, STAR_GENOME_SIZE)
}

/// Star data structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Star {
    pub raw_genome: Vec<u8>,
    pub spectral_class_code: u8,
    pub spectral_symbol: String,
    pub spectral_name: String,
    pub subclass: u8,
    pub mass_solar: f64,
    pub luminosity_solar: f64,
    pub age_myr: u32,
    pub metallicity: f64,
    pub stellar_activity: u16,
    pub orbital_slots: u8,
    pub habitable_zone_inner_au: f64,
    pub habitable_zone_outer_au: f64,
    pub is_binary: bool,
    pub companion_mass_solar: f64,
    pub temperature_kelvin: u32,
    pub max_belts: u8,
}

/// Map a raw genome byte to a spectral class code using weighted distribution.
/// Every byte value 0-255 maps to a valid class — no fallback needed.
pub fn spectral_class_from_byte(byte: u8) -> u8 {
    match byte {
        0..=3 => 0x00,     // O  Blue giant      (1.6%)
        4..=11 => 0x01,    // B  Blue-white      (3.1%)
        12..=31 => 0x02,   // A  White           (7.8%)
        32..=63 => 0x03,   // F  Yellow-white   (12.5%)
        64..=107 => 0x04,  // G  Sun-like       (17.2%)
        108..=159 => 0x05, // K  Orange         (20.3%)
        160..=211 => 0x06, // M  Red dwarf      (20.3%)
        212..=221 => 0x10, // WD White dwarf     (3.9%)
        222..=227 => 0x11, // NS Neutron star    (2.3%)
        228..=231 => 0x12, // BH Black hole      (1.6%)
        232..=243 => 0x20, // RG Red giant       (4.7%)
        244..=249 => 0x21, // SG Supergiant      (2.3%)
        250..=255 => 0x30, // BD Brown dwarf     (2.3%)
    }
}

/// Parse a 128-byte star genome.
pub fn parse_star(genome: &[u8]) -> Star {
    assert_eq!(genome.len(), STAR_GENOME_SIZE);

    let code = spectral_class_from_byte(genome[0]);
    let info = spectral_class_info(code);

    let subclass = genome[1] % 10;

    let raw_mass = u32::from_be_bytes([genome[2], genome[3], genome[4], genome[5]]);
    let mass_variance = (raw_mass as f64 / u32::MAX as f64) * 0.6 + 0.7;
    let mass_solar = round(info.5 * mass_variance, 4);

    let raw_lum = u32::from_be_bytes([genome[6], genome[7], genome[8], genome[9]]);
    let lum_variance = (raw_lum as f64 / u32::MAX as f64) * 0.8 + 0.6;
    let luminosity_solar = round(info.7 * lum_variance, 6);

    let raw_age = u32::from_be_bytes([genome[10], genome[11], genome[12], genome[13]]);
    let max_age = (10000.0 / mass_solar.max(0.1)) as u32;
    let age_myr = ((raw_age as f64 / u32::MAX as f64) * max_age as f64) as u32;

    let raw_met = u16::from_be_bytes([genome[14], genome[15]]);
    let metallicity = round((raw_met as f64 / u16::MAX as f64) * 2.5 - 2.0, 3);

    let stellar_activity = u16::from_be_bytes([genome[16], genome[17]]);

    let min_p = info.3;
    let max_p = info.4;
    let raw_slots = genome[18];
    let orbital_slots = min_p + (raw_slots % (max_p - min_p + 1));

    let (hz_inner, hz_outer) = crate::physics::habitable_zone(luminosity_solar);

    let is_binary = (genome[23] & 0x80) != 0;

    let companion_mass_solar = if is_binary {
        let raw_comp = u32::from_be_bytes([genome[24], genome[25], genome[26], genome[27]]);
        round((raw_comp as f64 / u32::MAX as f64) * mass_solar * 0.8, 4)
    } else {
        0.0
    };

    let max_belts = genome[30];

    Star {
        raw_genome: genome.to_vec(),
        spectral_class_code: code,
        spectral_symbol: info.1.to_string(),
        spectral_name: info.2.to_string(),
        subclass,
        mass_solar,
        luminosity_solar,
        age_myr,
        metallicity,
        stellar_activity,
        orbital_slots,
        habitable_zone_inner_au: round(hz_inner, 4),
        habitable_zone_outer_au: round(hz_outer, 4),
        is_binary,
        companion_mass_solar,
        temperature_kelvin: info.6,
        max_belts,
    }
}

fn round(val: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (val * factor).round() / factor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};

    #[test]
    fn test_star_genome_size() {
        let genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        assert_eq!(genome.len(), 128);
    }

    #[test]
    fn test_star_determinism() {
        let g1 = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let g2 = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        assert_eq!(g1, g2);
    }

    #[test]
    fn test_star_parsing() {
        let genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let star = parse_star(&genome);
        assert!(star.orbital_slots >= 1 && star.orbital_slots <= 15);
        assert!(star.mass_solar > 0.0);
    }

    #[test]
    fn test_orbital_slots_by_class() {
        // Craft a genome with specific spectral class
        let mut genome = vec![0u8; 128];
        genome[0] = 64; // G-type: byte 64 maps to code 0x04 via spectral_class_from_byte
        genome[18] = 0; // min slots
        let star = parse_star(&genome);
        assert_eq!(star.orbital_slots, 5);

        genome[18] = 5;
        let star2 = parse_star(&genome);
        assert_eq!(star2.orbital_slots, 10);
    }
}
