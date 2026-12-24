/// Stefan-Boltzmann constant (W/m²K⁴)
pub const SIGMA: f64 = 5.67e-8;
/// Solar luminosity in watts
pub const L_SUN: f64 = 3.828e26;
/// 1 AU in meters
pub const AU_METERS: f64 = 1.496e11;

/// Calculate equilibrium temperature (K) from stellar luminosity, albedo, and orbital radius.
/// Formula: T_eq = (L * (1 - albedo) / (16 * pi * sigma * a^2))^0.25
/// L in solar luminosities, a in AU.
pub fn equilibrium_temperature(luminosity_solar: f64, albedo: f64, orbital_radius_au: f64) -> f64 {
    if luminosity_solar <= 0.0 || orbital_radius_au <= 0.0 {
        return 0.0;
    }
    let l_watts = luminosity_solar * L_SUN;
    let a_meters = orbital_radius_au * AU_METERS;
    let t4 = l_watts * (1.0 - albedo) / (16.0 * std::f64::consts::PI * SIGMA * a_meters * a_meters);
    t4.max(0.0).powf(0.25)
}

/// Surface temperature = T_eq * greenhouse_factor.
pub fn surface_temperature(t_eq: f64, greenhouse_factor: f64) -> f64 {
    t_eq * greenhouse_factor
}

/// Calculate habitability score (0-255) for a planet.
pub fn calculate_habitability(
    surface_temp_avg: f64,
    atmospheric_pressure: f64,
    surface_gravity: f64,
    water_coverage: u8,
    magnetic_field: f64,
) -> u8 {
    let mut score: i32 = 128;

    // Temperature (optimal: 250-320K)
    if 273.0 <= surface_temp_avg && surface_temp_avg <= 310.0 {
        score += 40;
    } else if 250.0 <= surface_temp_avg && surface_temp_avg <= 320.0 {
        score += 20;
    } else if surface_temp_avg < 200.0 || surface_temp_avg > 400.0 {
        score -= 40;
    }

    // Pressure (optimal: 0.5-2.0 atm)
    if 0.5 <= atmospheric_pressure && atmospheric_pressure <= 2.0 {
        score += 30;
    } else if 0.1 <= atmospheric_pressure && atmospheric_pressure <= 5.0 {
        score += 10;
    } else if atmospheric_pressure < 0.01 || atmospheric_pressure > 100.0 {
        score -= 50;
    }

    // Gravity (optimal: 0.5-1.5g)
    if 0.5 <= surface_gravity && surface_gravity <= 1.5 {
        score += 20;
    } else if 0.1 <= surface_gravity && surface_gravity <= 3.0 {
        score += 5;
    } else {
        score -= 30;
    }

    // Water presence
    if water_coverage > 0 {
        score += std::cmp::min((water_coverage / 10) as i32, 20);
    }

    // Magnetic field (radiation protection)
    if magnetic_field > 0.5 {
        score += 15;
    } else if magnetic_field < 0.1 {
        score -= 20;
    }

    score.max(0).min(255) as u8
}

/// Orbital period from Kepler's third law.
/// T_days = 365.25 * (a_AU)^1.5 / sqrt(M_solar)
pub fn orbital_period_days(orbital_radius_au: f64, star_mass_solar: f64) -> f64 {
    if star_mass_solar <= 0.0 || orbital_radius_au <= 0.0 {
        return 0.0;
    }
    365.25 * orbital_radius_au.powf(1.5) / star_mass_solar.sqrt()
}

/// Habitable zone boundaries from luminosity.
/// hz_inner = sqrt(L) * 0.75 AU, hz_outer = sqrt(L) * 1.77 AU
pub fn habitable_zone(luminosity_solar: f64) -> (f64, f64) {
    if luminosity_solar <= 0.0 {
        return (0.0, 0.0);
    }
    let sqrt_l = luminosity_solar.sqrt();
    (sqrt_l * 0.75, sqrt_l * 1.77)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_equilibrium_temperature_earth() {
        // Earth: L=1.0, a=1.0 AU, albedo=0.3 → T_eq ≈ 255 K
        let t_eq = equilibrium_temperature(1.0, 0.3, 1.0);
        assert!((t_eq - 255.0).abs() < 2.0, "Earth T_eq was {}", t_eq);
    }

    #[test]
    fn test_equilibrium_temperature_venus() {
        // Venus: L=1.0, a=0.723 AU, albedo=0.77 → T_eq ≈ 231 K
        let t_eq = equilibrium_temperature(1.0, 0.77, 0.723);
        assert!((t_eq - 231.0).abs() < 5.0, "Venus T_eq was {}", t_eq);
    }

    #[test]
    fn test_equilibrium_temperature_mars() {
        // Mars: L=1.0, a=1.524 AU, albedo=0.25 → T_eq ≈ 210 K
        let t_eq = equilibrium_temperature(1.0, 0.25, 1.524);
        assert!((t_eq - 210.0).abs() < 2.0, "Mars T_eq was {}", t_eq);
    }

    #[test]
    fn test_surface_temp_identity() {
        let t = surface_temperature(255.0, 1.0);
        assert!((t - 255.0).abs() < 0.1);
    }

    #[test]
    fn test_surface_temp_scaling() {
        let t = surface_temperature(255.0, 1.33);
        assert!((t - 339.0).abs() < 2.0, "Scaled temp was {}", t);
    }

    #[test]
    fn test_black_hole_temp() {
        let t_eq = equilibrium_temperature(0.0, 0.0, 1.0);
        assert_eq!(t_eq, 0.0);
    }

    #[test]
    fn test_habitability_bounds() {
        let s = calculate_habitability(290.0, 1.0, 1.0, 150, 1.0);
        assert!(s >= 200, "Earth-like habitability was {}", s);
        let s2 = calculate_habitability(800.0, 100.0, 0.01, 0, 0.0);
        assert!(s2 <= 40, "Hostile habitability was {}", s2);
    }

    // TC-MAG-102: boundary values around the 0.1 magnetic_field threshold.
    #[test]
    fn tc_mag_102_boundary_below_point_one() {
        let score_below = calculate_habitability(290.0, 1.0, 1.0, 50, 0.099);
        let score_at = calculate_habitability(290.0, 1.0, 1.0, 50, 0.1);
        let score_above = calculate_habitability(290.0, 1.0, 1.0, 50, 0.101);
        // magnetic_field < 0.1 → score -= 20; 0.1 exactly is NOT < 0.1.
        assert_eq!(score_at as i32 - score_below as i32, 20);
        // 0.1 and 0.101 behave identically (both outside penalty and bonus bands).
        assert_eq!(score_at, score_above);
    }

    // TC-MAG-103: boundary values around the 0.5 magnetic_field threshold.
    #[test]
    fn tc_mag_103_boundary_above_point_five() {
        let score_below = calculate_habitability(290.0, 1.0, 1.0, 50, 0.5);
        let score_at_501 = calculate_habitability(290.0, 1.0, 1.0, 50, 0.501);
        // magnetic_field > 0.5 → score += 15; 0.5 exactly is NOT > 0.5.
        assert_eq!(score_at_501 as i32 - score_below as i32, 15);
    }

    #[test]
    fn test_orbital_period_earth() {
        let p = orbital_period_days(1.0, 1.0);
        assert!((p - 365.25).abs() < 5.0);
    }

    #[test]
    fn test_orbital_period_jupiter() {
        let p = orbital_period_days(5.2, 1.0);
        assert!((p - 4332.0).abs() < 50.0);
    }

    #[test]
    fn test_orbital_period_mercury() {
        let p = orbital_period_days(0.387, 1.0);
        assert!((p - 88.0).abs() < 5.0);
    }

    #[test]
    fn test_habitable_zone_sun() {
        let (inner, outer) = habitable_zone(1.0);
        assert!((inner - 0.75).abs() < 0.01);
        assert!((outer - 1.77).abs() < 0.01);
    }

    #[test]
    fn test_habitable_zone_red_dwarf() {
        let (inner, outer) = habitable_zone(0.0016);
        assert!((inner - 0.03).abs() < 0.01);
        assert!((outer - 0.071).abs() < 0.01);
    }
}
