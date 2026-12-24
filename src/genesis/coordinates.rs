use crate::crypto::shake256;

// Galaxy parameters
pub const GALAXY_RADIUS: f64 = 50000.0;
pub const GALAXY_ARMS: usize = 4;
pub const GALAXY_PITCH_DEG: f64 = 12.0;
pub const RADIUS_SCALE: f64 = 15000.0;
pub const DISK_THICKNESS: f64 = 1000.0;
pub const CORE_BULGE: f64 = 3000.0;
pub const ARM_WIDTH: f64 = 3000.0;
pub const MICRO_OFFSET_MAX: f64 = 50.0;

/// 3D galactic position.
#[derive(Clone, Debug, PartialEq)]
pub struct GalacticPosition {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub arm_index: usize,
    pub radius: f64,
}

impl GalacticPosition {
    pub fn distance_to(&self, other: &GalacticPosition) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Derive galactic coordinates from star genome + node pubkey.
pub fn derive_galactic_position(star_genome: &[u8], node_pubkey: &[u8]) -> GalacticPosition {
    let pos_bytes = &star_genome[48..64];

    let u_radius = u32::from_be_bytes([pos_bytes[0], pos_bytes[1], pos_bytes[2], pos_bytes[3]]) as f64 / u32::MAX as f64;
    let u_angle = u32::from_be_bytes([pos_bytes[4], pos_bytes[5], pos_bytes[6], pos_bytes[7]]) as f64 / u32::MAX as f64;
    let u_arm = u16::from_be_bytes([pos_bytes[8], pos_bytes[9]]) as f64 / u16::MAX as f64;
    let u_height = u32::from_be_bytes([pos_bytes[10], pos_bytes[11], pos_bytes[12], pos_bytes[13]]) as f64 / u32::MAX as f64;
    let u_jitter = u16::from_be_bytes([pos_bytes[14], pos_bytes[15]]) as f64 / u16::MAX as f64;

    // Radius: exponential falloff
    let radius = (-RADIUS_SCALE * (1.0 - u_radius * 0.999f64).ln()).min(GALAXY_RADIUS);

    // Spiral arm
    let arm_index = (u_arm * GALAXY_ARMS as f64) as usize % GALAXY_ARMS;
    let arm_base_angle = (2.0 * std::f64::consts::PI / GALAXY_ARMS as f64) * arm_index as f64;

    // Logarithmic spiral
    let pitch_rad = GALAXY_PITCH_DEG.to_radians();
    let spiral_angle = arm_base_angle + (radius / GALAXY_RADIUS) * (2.0 * std::f64::consts::PI / pitch_rad.tan());

    // Arm spread
    let spread = ARM_WIDTH * (0.5 + 0.5 * radius / GALAXY_RADIUS);
    let angle_jitter = if radius > 100.0 {
        spread * (u_jitter - 0.5) * 2.0 / radius
    } else {
        0.0
    };

    let theta = spiral_angle + angle_jitter + (u_angle * 0.3 - 0.15);

    let macro_x = radius * theta.cos();
    let macro_y = radius * theta.sin();

    // Height
    let thickness = DISK_THICKNESS + (CORE_BULGE - DISK_THICKNESS) * (-radius / 8000.0).exp();
    let macro_z = thickness * (u_height - 0.5);

    // Micro-offset from pubkey
    let offset_hash = shake256(node_pubkey, 24);
    let dx = (u64::from_be_bytes([
        offset_hash[0], offset_hash[1], offset_hash[2], offset_hash[3],
        offset_hash[4], offset_hash[5], offset_hash[6], offset_hash[7],
    ]) as f64 / u64::MAX as f64 - 0.5) * 2.0 * MICRO_OFFSET_MAX;
    let dy = (u64::from_be_bytes([
        offset_hash[8], offset_hash[9], offset_hash[10], offset_hash[11],
        offset_hash[12], offset_hash[13], offset_hash[14], offset_hash[15],
    ]) as f64 / u64::MAX as f64 - 0.5) * 2.0 * MICRO_OFFSET_MAX;
    let dz = (u64::from_be_bytes([
        offset_hash[16], offset_hash[17], offset_hash[18], offset_hash[19],
        offset_hash[20], offset_hash[21], offset_hash[22], offset_hash[23],
    ]) as f64 / u64::MAX as f64 - 0.5) * 2.0 * MICRO_OFFSET_MAX;

    GalacticPosition {
        x: macro_x + dx,
        y: macro_y + dy,
        z: macro_z + dz,
        arm_index,
        radius,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{test_entropy_pool, test_pubkey, TEST_NONCE};
    use crate::genesis::star::generate_star_genome;

    #[test]
    fn test_coordinates_determinism() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let pos1 = derive_galactic_position(&star_genome, &test_pubkey());
        let pos2 = derive_galactic_position(&star_genome, &test_pubkey());
        assert_eq!(pos1, pos2);
    }

    #[test]
    fn test_coordinates_bounds() {
        let star_genome = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let pos = derive_galactic_position(&star_genome, &test_pubkey());
        let r = (pos.x * pos.x + pos.y * pos.y).sqrt();
        assert!(r <= GALAXY_RADIUS + MICRO_OFFSET_MAX);
        assert!(pos.z.abs() <= CORE_BULGE + MICRO_OFFSET_MAX);
    }

    #[test]
    fn test_distance_euclidean() {
        let star1 = generate_star_genome(&test_entropy_pool(), &test_pubkey(), TEST_NONCE);
        let pos1 = derive_galactic_position(&star1, &test_pubkey());
        let mut pubkey2 = test_pubkey();
        pubkey2[0] ^= 0xFF;
        let pos2 = derive_galactic_position(&star1, &pubkey2);
        let d = pos1.distance_to(&pos2);
        let manual = ((pos1.x - pos2.x).powi(2) + (pos1.y - pos2.y).powi(2) + (pos1.z - pos2.z).powi(2)).sqrt();
        assert!((d - manual).abs() < 0.001);
    }
}
