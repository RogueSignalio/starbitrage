use crate::genesis::{System, Planet};
use crate::genesis::planet::BodyType;
use crate::physics::{get_element, abundance_label, accessibility_label, get_state_of_matter};
use crate::scoring::{score_system, is_viable_homeworld, detect_notable_resources};

/// Habitability threshold per NODE_TYPES.md §2.1
pub const HABITABILITY_THRESHOLD: u8 = 100;

// ─────────────────────────────────────────────────────────────────────────────
// Private helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Five-dot resource bar.  abundance is 0-127.
///
/// ○○○○○ → ●●●●● as abundance increases.
fn resource_bar(abundance: u8) -> String {
    let filled: usize = match abundance {
        0       => 0,
        1..=25  => 1,
        26..=50 => 2,
        51..=75 => 3,
        76..=100 => 4,
        _       => 5,
    };
    let empty = 5 - filled;
    format!("{}{}", "●".repeat(filled), "○".repeat(empty))
}

/// Format Kelvin as "NNN.N K (NN.N°C)"
fn fmt_kelvin_celsius(k: f64) -> String {
    format!("{:.1} K ({:.1}°C)", k, k - 273.15)
}

/// Pad/truncate a string to exactly `width` chars (ASCII-safe).
fn padded(s: &str, width: usize) -> String {
    let char_count = s.chars().count();
    if char_count >= width {
        s.chars().take(width).collect()
    } else {
        format!("{:<width$}", s, width = width)
    }
}

/// Build a section header line: "Label ────────..." filling to 80 visible columns.
/// Uses thin box-drawing hyphens (─) to match the style.
fn section_header(label: &str) -> String {
    let label_visible = label.chars().count() + 1; // +1 for trailing space
    let fill = 80usize.saturating_sub(label_visible);
    let sep: String = std::iter::repeat('\u{2500}').take(fill).collect();
    format!("{} {}\n", label, sep)
}

/// Collect top gaseous elements for a planet (present, state == "gas" or "plasma").
fn atmosphere_gases(planet: &Planet) -> Vec<String> {
    let mut gases: Vec<(u8, String)> = planet.elements.iter()
        .filter(|ep| ep.present)
        .filter_map(|ep| {
            let state = get_state_of_matter(
                ep.element_id,
                planet.surface_temp_avg,
                planet.atmospheric_pressure,
            );
            if state == "gas" || state == "plasma" {
                if let Some(elem) = get_element(ep.element_id) {
                    return Some((ep.abundance, elem.symbol.to_string()));
                }
            }
            None
        })
        .collect();
    gases.sort_by(|a, b| b.0.cmp(&a.0));
    gases.into_iter().take(5).map(|(_, s)| s).collect()
}

/// Collect top N present resources for a planet, sorted by abundance (desc).
/// Excludes purely gaseous elements to focus on mineable resources.
struct ResourceEntry {
    symbol: &'static str,
    name: &'static str,
    abundance: u8,
    accessibility: u8,
}

fn top_planet_resources(planet: &Planet, n: usize) -> Vec<ResourceEntry> {
    let mut resources: Vec<ResourceEntry> = planet.elements.iter()
        .filter(|ep| ep.present && ep.abundance > 0)
        .filter_map(|ep| {
            let elem = get_element(ep.element_id)?;
            // Skip purely gaseous under standard conditions (density < 0.01 g/cm³)
            // to surface mineable/solid resources first — but include all if needed
            Some(ResourceEntry {
                symbol: elem.symbol,
                name: elem.name,
                abundance: ep.abundance,
                accessibility: ep.accessibility,
            })
        })
        .collect();
    resources.sort_by(|a, b| b.abundance.cmp(&a.abundance));
    resources.truncate(n);
    resources
}

/// Collect system-wide resource aggregate: for each element, max abundance
/// across all planets + moons and count of bodies it appears on.
struct AggregateResource {
    _element_id: u16,
    symbol: &'static str,
    name: &'static str,
    max_abundance: u8,
    body_count: usize,
}

fn system_aggregate_resources(system: &System, n: usize) -> Vec<AggregateResource> {
    use std::collections::HashMap;
    // element_id → (max_abundance, body_count)
    let mut map: HashMap<u16, (u8, usize)> = HashMap::new();

    let process = |elements: &[crate::physics::ElementPresence], map: &mut HashMap<u16, (u8, usize)>| {
        for ep in elements {
            if !ep.present || ep.abundance == 0 { continue; }
            let entry = map.entry(ep.element_id).or_insert((0, 0));
            if ep.abundance > entry.0 { entry.0 = ep.abundance; }
            entry.1 += 1;
        }
    };

    for planet in &system.planets {
        process(&planet.elements, &mut map);
        for moon in &planet.moons {
            process(&moon.elements, &mut map);
        }
    }

    let mut entries: Vec<AggregateResource> = map.into_iter()
        .filter_map(|(id, (max_ab, cnt))| {
            let elem = get_element(id)?;
            Some(AggregateResource {
                _element_id: id,
                symbol: elem.symbol,
                name: elem.name,
                max_abundance: max_ab,
                body_count: cnt,
            })
        })
        .collect();
    entries.sort_by(|a, b| b.max_abundance.cmp(&a.max_abundance)
        .then(a._element_id.cmp(&b._element_id)));
    entries.truncate(n);
    entries
}

/// Count habitable planets in a system (hab_score >= HABITABILITY_THRESHOLD,
/// not a gas/ice giant or asteroid belt).
fn hab_planet_count(system: &System) -> usize {
    system.planets.iter().filter(|p| is_viable_homeworld(p)).count()
}

/// Find best temperature of a habitable planet (closest to 293 K = 20°C).
fn best_hab_temp(system: &System) -> Option<f64> {
    system.planets.iter()
        .filter(|p| is_viable_homeworld(p))
        .map(|p| p.surface_temp_avg)
        .min_by(|a, b| {
            let da = (a - 293.0).abs();
            let db = (b - 293.0).abs();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
}

// ─────────────────────────────────────────────────────────────────────────────
// Public legacy helpers (unchanged API)
// ─────────────────────────────────────────────────────────────────────────────

pub fn format_system_summary(system: &System) -> String {
    let mut out = String::new();
    out.push_str(&format!("System: {}\n", system.name));
    out.push_str(&format!("  Spectral Class: {} ({}\n", system.star.spectral_symbol, system.star.spectral_name));
    out.push_str(&format!("  Mass: {} M☉\n", system.star.mass_solar));
    out.push_str(&format!("  Luminosity: {} L☉\n", system.star.luminosity_solar));
    out.push_str(&format!("  Age: {} Myr\n", system.star.age_myr));
    out.push_str(&format!("  Metallicity: {} dex\n", system.star.metallicity));
    out.push_str(&format!("  Orbital Slots: {}\n", system.star.orbital_slots));
    out.push_str(&format!("  Habitable Zone: {:.2} - {:.2} AU\n", system.star.habitable_zone_inner_au, system.star.habitable_zone_outer_au));
    out.push_str(&format!("  Position: ({:.1}, {:.1}, {:.1}) LY\n", system.position.x, system.position.y, system.position.z));
    out
}

pub fn format_planet(planet: &Planet) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "  [{}] {} — {}\n",
        planet.orbital_index,
        planet.body_type.name(),
        if planet.orbital_radius_au > 0.0 { format!("{:.2} AU", planet.orbital_radius_au) } else { "N/A".to_string() }
    ));
    out.push_str(&format!("      Mass: {} M⊕\n", planet.mass_earth));
    out.push_str(&format!("      Radius: {} R⊕\n", planet.radius_earth));
    out.push_str(&format!("      Surface Temp: {} K ({} - {})\n", planet.surface_temp_avg, planet.surface_temp_min, planet.surface_temp_max));
    out.push_str(&format!("      Gravity: {} g\n", planet.surface_gravity));
    out.push_str(&format!("      Pressure: {} atm\n", planet.atmospheric_pressure));
    out.push_str(&format!("      Habitability: {}/255\n", planet.habitability_score));
    out.push_str(&format!("      Moons: {}\n", planet.moons.len()));
    for moon in &planet.moons {
        out.push_str(&format!(
            "        [{}] {:.6} M⊕, {:.1} K\n",
            moon.orbital_index, moon.mass_earth, moon.surface_temp_avg
        ));
    }
    out
}

pub fn format_planet_detail(planet: &Planet) -> String {
    format_planet(planet)
}

pub fn format_galaxy(systems: &[(String, f64, f64, f64)]) -> String {
    let mut out = String::from("Galaxy Map\n==========\n\n");
    for (name, x, y, z) in systems {
        out.push_str(&format!("{}: ({:.1}, {:.1}, {:.1}) LY\n", name, x, y, z));
    }
    if systems.len() > 1 {
        out.push_str("\nDistances:\n");
        for i in 0..systems.len() {
            for j in (i + 1)..systems.len() {
                let (n1, x1, y1, z1) = &systems[i];
                let (n2, x2, y2, z2) = &systems[j];
                let dx = x1 - x2;
                let dy = y1 - y2;
                let dz = z1 - z2;
                let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                out.push_str(&format!("  {} ↔ {}: {:.1} LY\n", n1, n2, dist));
            }
        }
    }
    out
}

pub fn format_system_list(systems: &[(String, String, u8)]) -> String {
    let mut out = String::from("Systems\n=======\n\n");
    if systems.is_empty() {
        out.push_str("No systems found.\n");
        return out;
    }
    for (name, spectral, slots) in systems {
        out.push_str(&format!("{} — Class {} ({} planets)\n", name, spectral, slots));
    }
    out
}

pub fn format_verify_result(name: &str, ok: bool, details: Option<&str>) -> String {
    if ok {
        format!("System '{}' — VERIFIED ✓\n", name)
    } else {
        format!("System '{}' — VERIFICATION FAILED ✗\n{}", name, details.unwrap_or(""))
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Enriched system display (issue #15)
// ─────────────────────────────────────────────────────────────────────────────

const DIVIDER: &str = "════════════════════════════════════════════════════════════════════════════════";

/// Enriched `sb system show` output.
pub fn format_system_full(system: &System) -> String {
    let mut out = String::new();

    // ── Header ────────────────────────────────────────────────────────────────
    out.push_str(&format!("{}\n", DIVIDER));
    out.push_str(&format!("System: {}\n", system.name));
    out.push_str(&format!("{}\n\n", DIVIDER));

    // ── Star block ────────────────────────────────────────────────────────────
    out.push_str(&format!(
        "Star: {} {}  Temp: {} K\n",
        system.star.spectral_symbol,
        system.star.spectral_name,
        system.star.temperature_kelvin
    ));
    out.push_str(&format!(
        "  Mass:        {:<12} Luminosity:   {} L☉\n",
        format!("{} M☉", system.star.mass_solar),
        system.star.luminosity_solar
    ));
    out.push_str(&format!(
        "  Age:         {:<12} Metallicity:  {} dex\n",
        format!("{} Myr", system.star.age_myr),
        system.star.metallicity
    ));
    out.push_str(&format!(
        "  HZ:          {:.4} – {:.4} AU\n",
        system.star.habitable_zone_inner_au,
        system.star.habitable_zone_outer_au
    ));
    out.push_str(&format!(
        "  Orbital Slots: {:<12} Binary:     {}\n",
        system.star.orbital_slots,
        if system.star.is_binary { format!("Yes (companion: {:.4} M☉)", system.star.companion_mass_solar) } else { "No".to_string() }
    ));
    out.push_str(&format!(
        "  Position:    ({:.1}, {:.1}, {:.1}) LY\n",
        system.position.x, system.position.y, system.position.z
    ));
    out.push('\n');

    // ── Planet table ──────────────────────────────────────────────────────────
    out.push_str(&section_header("Planets"));
    // Column header — Hab is 4 chars wide to fit ★NNN marker
    out.push_str("   #  Type              Orbit      Temp K   Atm(atm)    Hab  Moons\n");
    out.push_str("  ──  ────────────────  ─────────  ───────  ─────────  ────  ─────\n");

    // Pre-compute best homeworld index for ★ marker — exactly one ★ per system.
    let best_homeworld_idx: Option<u8> = system.planets.iter()
        .filter(|p| is_viable_homeworld(p))
        .max_by_key(|p| p.habitability_score)
        .map(|p| p.orbital_index);

    for planet in &system.planets {
        // Non-rocky/non-habitable bodies show — in the Hab column.
        let is_non_hab_body = matches!(planet.body_type,
            BodyType::GasGiant | BodyType::IceGiant | BodyType::AsteroidBelt | BodyType::MiniNeptune);

        // ★ goes only in the Hab column of the single best homeworld candidate.
        let hab_display = if is_non_hab_body {
            "\u{2014}".to_string() // em dash —
        } else if best_homeworld_idx == Some(planet.orbital_index) {
            format!("\u{2605}{}", planet.habitability_score) // ★NNN
        } else {
            planet.habitability_score.to_string()
        };

        let type_str = padded(planet.body_type.name(), 16);
        let orbit_str = if planet.orbital_radius_au > 0.0 {
            format!("{:.2} AU", planet.orbital_radius_au)
        } else {
            "N/A".to_string()
        };
        out.push_str(&format!(
            "  {:>2}  {}  {:>9}  {:>7.1}  {:>9.4}  {:>4}  {:>5}\n",
            planet.orbital_index,
            type_str,
            orbit_str,
            planet.surface_temp_avg,
            planet.atmospheric_pressure,
            hab_display,
            planet.moons.len()
        ));
    }
    out.push('\n');

    // ── Habitable planet detail blocks ────────────────────────────────────────
    let hab_planets: Vec<&Planet> = system.planets.iter()
        .filter(|p| is_viable_homeworld(p))
        .collect();

    if !hab_planets.is_empty() {
        out.push_str(&section_header(&format!(
            "★ Habitable  (score ≥ {}/255)",
            HABITABILITY_THRESHOLD
        )));
        for planet in &hab_planets {
            out.push('\n');
            out.push_str(&format!(
                "Slot {} — {}  @  {:.2} AU  [Hab: {}/255]\n",
                planet.orbital_index,
                planet.body_type.name(),
                planet.orbital_radius_au,
                planet.habitability_score
            ));

            // Temperature
            out.push_str(&format!(
                "  Temp:      {}  Range: {:.1} – {:.1} K\n",
                fmt_kelvin_celsius(planet.surface_temp_avg),
                planet.surface_temp_min,
                planet.surface_temp_max
            ));

            // Atmosphere
            let gases = atmosphere_gases(planet);
            let gas_str = if gases.is_empty() { "—".to_string() } else { gases.join(", ") };
            out.push_str(&format!(
                "  Atmo:      {:.4} atm  Greenhouse: {:.3}×  Gases: {}\n",
                planet.atmospheric_pressure,
                planet.greenhouse_factor,
                gas_str
            ));

            // Surface
            let water_pct = planet.water_coverage as f64 / 255.0 * 100.0;
            let ice_pct = planet.ice_coverage as f64 / 255.0 * 100.0;
            out.push_str(&format!(
                "  Surface:   Water {:.0}%  Ice {:.0}%  Terrain roughness {}/255\n",
                water_pct, ice_pct, planet.terrain_roughness
            ));

            // Physical
            out.push_str(&format!(
                "  Gravity:   {:.3} g  Magnetic: {:.3}  Escape: {:.1} km/s\n",
                planet.surface_gravity,
                planet.magnetic_field,
                planet.escape_velocity_kms
            ));

            // Moons summary
            let moon_count = planet.moons.len();
            let ring_count = planet.moons.iter()
                .filter(|m| m.body_type == crate::genesis::moon::SubOrbitalBodyType::RingSegment)
                .count();
            let true_moon_count = moon_count - ring_count;
            if moon_count > 0 {
                out.push_str(&format!(
                    "  Moons:     {}  ({} moon{}, {} ring{})\n",
                    moon_count,
                    true_moon_count,
                    if true_moon_count == 1 { "" } else { "s" },
                    ring_count,
                    if ring_count == 1 { "" } else { "s" }
                ));
            } else {
                out.push_str("  Moons:     0\n");
            }

            // Per-planet resources
            let resources = top_planet_resources(planet, 8);
            if !resources.is_empty() {
                out.push_str(&format!("\n{}", section_header("  Resources")));
                for r in &resources {
                    out.push_str(&format!(
                        "  {:<8} ({:<4})  {}  {:<12}  {}\n",
                        r.name,
                        r.symbol,
                        resource_bar(r.abundance),
                        abundance_label(r.abundance),
                        accessibility_label(r.accessibility)
                    ));
                }
            }
        }
        out.push('\n');
    } else {
        out.push_str("No habitable planets in this system.\n\n");
    }

    // ── System resource aggregate ─────────────────────────────────────────────
    let agg = system_aggregate_resources(system, 10);
    if !agg.is_empty() {
        out.push_str(&section_header("System Resources"));
        for r in &agg {
            out.push_str(&format!(
                "  {:<8} ({:<4})  {}  {:<12}  {} bod{}\n",
                r.name,
                r.symbol,
                resource_bar(r.max_abundance),
                abundance_label(r.max_abundance),
                r.body_count,
                if r.body_count == 1 { "y" } else { "ies" }
            ));
        }
        out.push('\n');
    }

    // ── Scores ────────────────────────────────────────────────────────────────
    let scores = score_system(system);
    out.push_str(&section_header("Scores"));
    out.push_str(&format!(
        "  Habitability: {:>3}/100    Resources: {:>3}/100    Strategic: {:>3}/100\n",
        scores.habitability, scores.resources, scores.strategic
    ));
    out.push_str(&format!(
        "  Overall: {:>3}/100  {}\n",
        scores.overall, scores.label
    ));
    out.push_str(&format!("{}\n", DIVIDER));
    out.push_str(&format!("Run 'sb system show {} --detail' for full report\n", system.name));

    out
}

// ─────────────────────────────────────────────────────────────────────────────
// `sb system candidates` — summary comparison table
// ─────────────────────────────────────────────────────────────────────────────

/// Format a candidates summary table from a list of (name, System) pairs.
pub fn format_system_candidates(systems: &[(&str, &System)]) -> String {
    let mut out = String::new();

    out.push_str("System Candidates\n");
    out.push_str(&format!("{}\n\n", DIVIDER));

    if systems.is_empty() {
        out.push_str("No systems found.\n");
        return out;
    }

    // Header
    out.push_str(&format!(
        "  {:<16}  {:<5}  {:>7}  {:>4}  {:>11}  {:>8}  {:>7}  {}\n",
        "Name", "Star", "Planets", "Hab", "Best Temp K", "Res Qual", "Overall", "Notable"
    ));
    out.push_str(&format!(
        "  {:<16}  {:<5}  {:>7}  {:>4}  {:>11}  {:>8}  {:>7}  {}\n",
        "────────────────", "─────", "───────", "────", "───────────", "────────", "───────", "──────────────────────────────"
    ));

    for (name, system) in systems {
        let hab_count = hab_planet_count(system);
        let best_temp = best_hab_temp(system);
        let temp_str = match best_temp {
            Some(t) => format!("{:.1} K", t),
            None    => "—".to_string(),
        };
        let scores = score_system(system);
        // Resource quality bar based on resource score (0-100 → 0-127 for bar)
        let res_abundance = (scores.resources as u32 * 127 / 100) as u8;
        let res_bar = resource_bar(res_abundance);
        let name_str = if name.len() > 16 { &name[..16] } else { name };
        let notable_list = detect_notable_resources(system);
        let notable_str = if notable_list.is_empty() {
            "\u{2014}".to_string() // em-dash
        } else {
            notable_list.iter().take(3).map(|n| n.element_name).collect::<Vec<_>>().join(", ")
        };
        out.push_str(&format!(
            "  {:<16}  {:<5}  {:>7}  {:>4}  {:>11}  {}  {:>3}/100  {}\n",
            name_str,
            system.star.spectral_symbol,
            system.star.orbital_slots,
            hab_count,
            temp_str,
            res_bar,
            scores.overall,
            notable_str
        ));
    }

    out.push('\n');
    out.push_str(&format!("{}\n", DIVIDER));
    out.push_str("Run `sb system show <name>` for details on a specific system.\n");
    out
}

// ─────────────────────────────────────────────────────────────────────────────
// `sb system compare <a> <b>` — side-by-side comparison
// ─────────────────────────────────────────────────────────────────────────────

/// Format a side-by-side comparison of two systems.
pub fn format_system_compare(name_a: &str, sys_a: &System, name_b: &str, sys_b: &System) -> String {
    let mut out = String::new();

    let col_w = 19usize; // width for each system column

    let row = |label: &str, a: &str, b: &str| -> String {
        format!(
            "  {:<20}  {:<col_w$}  {:<col_w$}\n",
            label, a, b,
            col_w = col_w
        )
    };

    out.push_str(&format!("{}\n", DIVIDER));
    out.push_str(&format!(
        "System Comparison: {} vs {}\n",
        name_a, name_b
    ));
    out.push_str(&format!("{}\n\n", DIVIDER));

    // Separator string for column width (col_w × ─)
    let col_sep: String = std::iter::repeat('─').take(col_w).collect();

    // Column header
    out.push_str(&format!(
        "  {:<20}  {:<col_w$}  {:<col_w$}\n",
        "Property", name_a, name_b,
        col_w = col_w
    ));
    out.push_str(&format!(
        "  {:<20}  {}  {}\n",
        "────────────────────", col_sep, col_sep
    ));

    // Star
    out.push_str(&row("Star Type",
        &format!("{} ({})", sys_a.star.spectral_symbol, sys_a.star.spectral_name),
        &format!("{} ({})", sys_b.star.spectral_symbol, sys_b.star.spectral_name)
    ));
    out.push_str(&row("Star Temp",
        &format!("{} K", sys_a.star.temperature_kelvin),
        &format!("{} K", sys_b.star.temperature_kelvin)
    ));
    out.push_str(&row("Mass",
        &format!("{} M☉", sys_a.star.mass_solar),
        &format!("{} M☉", sys_b.star.mass_solar)
    ));
    out.push_str(&row("Luminosity",
        &format!("{} L☉", sys_a.star.luminosity_solar),
        &format!("{} L☉", sys_b.star.luminosity_solar)
    ));
    out.push_str(&row("Metallicity",
        &format!("{} dex", sys_a.star.metallicity),
        &format!("{} dex", sys_b.star.metallicity)
    ));
    out.push_str(&row("HZ",
        &format!("{:.2}–{:.2} AU", sys_a.star.habitable_zone_inner_au, sys_a.star.habitable_zone_outer_au),
        &format!("{:.2}–{:.2} AU", sys_b.star.habitable_zone_inner_au, sys_b.star.habitable_zone_outer_au)
    ));
    out.push_str(&row("Binary",
        if sys_a.star.is_binary { "Yes" } else { "No" },
        if sys_b.star.is_binary { "Yes" } else { "No" }
    ));

    // Planets
    out.push_str(&row("Planets",
        &sys_a.star.orbital_slots.to_string(),
        &sys_b.star.orbital_slots.to_string()
    ));
    out.push_str(&row("Habitable",
        &hab_planet_count(sys_a).to_string(),
        &hab_planet_count(sys_b).to_string()
    ));

    // Best habitable temp
    let best_temp_a = best_hab_temp(sys_a)
        .map(|t| fmt_kelvin_celsius(t))
        .unwrap_or_else(|| "—".to_string());
    let best_temp_b = best_hab_temp(sys_b)
        .map(|t| fmt_kelvin_celsius(t))
        .unwrap_or_else(|| "—".to_string());
    out.push_str(&row("Best Temp", &best_temp_a, &best_temp_b));

    // Scores
    let scores_a = score_system(sys_a);
    let scores_b = score_system(sys_b);

    out.push_str(&row("Habitability",
        &format!("{}/100", scores_a.habitability),
        &format!("{}/100", scores_b.habitability)
    ));
    out.push_str(&row("Resources",
        &format!("{}/100", scores_a.resources),
        &format!("{}/100", scores_b.resources)
    ));
    out.push_str(&row("Strategic",
        &format!("{}/100", scores_a.strategic),
        &format!("{}/100", scores_b.strategic)
    ));
    out.push_str(&row("Overall",
        &format!("{}/100", scores_a.overall),
        &format!("{}/100", scores_b.overall)
    ));
    out.push_str(&row("Rating", scores_a.label, scores_b.label));
    out.push_str(&row("Position",
        &format!("({:.0},{:.0},{:.0}) LY", sys_a.position.x, sys_a.position.y, sys_a.position.z),
        &format!("({:.0},{:.0},{:.0}) LY", sys_b.position.x, sys_b.position.y, sys_b.position.z)
    ));

    out.push_str(&format!(
        "  {:<20}  {}  {}\n",
        "────────────────────", col_sep, col_sep
    ));

    // Habitable planet summaries
    out.push('\n');
    for (name, system) in &[(name_a, sys_a), (name_b, sys_b)] {
        let habs: Vec<&Planet> = system.planets.iter()
            .filter(|p| is_viable_homeworld(p))
            .collect();
        if habs.is_empty() {
            out.push_str(&format!("{}: No habitable planets\n", name));
        } else {
            out.push_str(&format!("{}: {} habitable planet{}\n",
                name, habs.len(), if habs.len() == 1 { "" } else { "s" }));
            for p in habs {
                out.push_str(&format!(
                    "  Slot {:>2} — {:<14}  {}  Hab {}/255\n",
                    p.orbital_index,
                    p.body_type.name(),
                    fmt_kelvin_celsius(p.surface_temp_avg),
                    p.habitability_score
                ));
            }
        }
    }

    out.push('\n');
    out.push_str(&format!("{}\n", DIVIDER));
    out
}

// ─────────────────────────────────────────────────────────────────────────────
// `sb system show <name> --detail` — full per-body data dump
// ─────────────────────────────────────────────────────────────────────────────

/// Full detail view: star block + planet overview table + per-body detail
/// (all bodies, element tables sorted by rarity desc, moon/ring sub-sections)
/// + system aggregate resources + scores.
pub fn format_system_detail(system: &System) -> String {
    let mut out = String::new();

    // ── Header ────────────────────────────────────────────────────────────────
    out.push_str(&format!("{}\n", DIVIDER));
    out.push_str(&format!("System: {} [DETAIL]\n", system.name));
    out.push_str(&format!("{}\n\n", DIVIDER));

    // ── Star block ────────────────────────────────────────────────────────────
    out.push_str(&format!(
        "Star: {} {}  Temp: {} K\n",
        system.star.spectral_symbol,
        system.star.spectral_name,
        system.star.temperature_kelvin
    ));
    out.push_str(&format!(
        "  Mass:        {:<12} Luminosity:   {} L☉\n",
        format!("{} M☉", system.star.mass_solar),
        system.star.luminosity_solar
    ));
    out.push_str(&format!(
        "  Age:         {:<12} Metallicity:  {} dex\n",
        format!("{} Myr", system.star.age_myr),
        system.star.metallicity
    ));
    out.push_str(&format!(
        "  HZ:          {:.4} – {:.4} AU\n",
        system.star.habitable_zone_inner_au,
        system.star.habitable_zone_outer_au
    ));
    out.push_str(&format!(
        "  Orbital Slots: {:<12} Binary:     {}\n",
        system.star.orbital_slots,
        if system.star.is_binary {
            format!("Yes (companion: {:.4} M☉)", system.star.companion_mass_solar)
        } else {
            "No".to_string()
        }
    ));
    out.push_str(&format!(
        "  Position:    ({:.1}, {:.1}, {:.1}) LY\n",
        system.position.x, system.position.y, system.position.z
    ));
    out.push('\n');

    // ── Planet overview table ─────────────────────────────────────────────────
    out.push_str(&section_header("Planets"));
    out.push_str("   #  Type              Orbit      Temp K   Atm(atm)    Hab  Moons\n");
    out.push_str("  ──  ────────────────  ─────────  ───────  ─────────  ────  ─────\n");

    let best_homeworld_idx: Option<u8> = system.planets.iter()
        .filter(|p| is_viable_homeworld(p))
        .max_by_key(|p| p.habitability_score)
        .map(|p| p.orbital_index);

    for planet in &system.planets {
        let is_non_hab_body = matches!(planet.body_type,
            BodyType::GasGiant | BodyType::IceGiant | BodyType::AsteroidBelt | BodyType::MiniNeptune);
        let hab_display = if is_non_hab_body {
            "\u{2014}".to_string()
        } else if best_homeworld_idx == Some(planet.orbital_index) {
            format!("\u{2605}{}", planet.habitability_score)
        } else {
            planet.habitability_score.to_string()
        };
        let type_str = padded(planet.body_type.name(), 16);
        let orbit_str = if planet.orbital_radius_au > 0.0 {
            format!("{:.2} AU", planet.orbital_radius_au)
        } else {
            "N/A".to_string()
        };
        out.push_str(&format!(
            "  {:>2}  {}  {:>9}  {:>7.1}  {:>9.4}  {:>4}  {:>5}\n",
            planet.orbital_index,
            type_str,
            orbit_str,
            planet.surface_temp_avg,
            planet.atmospheric_pressure,
            hab_display,
            planet.moons.len()
        ));
    }
    out.push('\n');

    // ── Per-body detail (all bodies) ──────────────────────────────────────────
    out.push_str(&section_header("Body Details"));

    for planet in &system.planets {
        let is_homeworld = best_homeworld_idx == Some(planet.orbital_index);
        let hw_marker = if is_homeworld { " ★" } else { "" };
        let is_non_rocky = matches!(planet.body_type,
            BodyType::GasGiant | BodyType::IceGiant | BodyType::AsteroidBelt | BodyType::MiniNeptune);

        out.push('\n');
        out.push_str(&format!(
            "── Slot {:>2}: {}{}  @  {}\n",
            planet.orbital_index,
            planet.body_type.name(),
            hw_marker,
            if planet.orbital_radius_au > 0.0 {
                format!("{:.4} AU", planet.orbital_radius_au)
            } else {
                "N/A".to_string()
            }
        ));

        // Orbital properties
        out.push_str(&format!(
            "  Orbit:     {:.4} AU  e={:.4}  Period: {:.2} days\n",
            planet.orbital_radius_au,
            planet.orbital_eccentricity,
            planet.orbital_period_days
        ));
        // Physical properties
        out.push_str(&format!(
            "  Mass:      {:.4} M⊕   Radius: {:.4} R⊕   Density: {:.3} g/cm³\n",
            planet.mass_earth,
            planet.radius_earth,
            planet.density_gcc
        ));
        out.push_str(&format!(
            "  Gravity:   {:.3} g    Escape: {:.2} km/s  Mag: {:.3}\n",
            planet.surface_gravity,
            planet.escape_velocity_kms,
            planet.magnetic_field
        ));
        // Temperature
        out.push_str(&format!(
            "  Temp:      {:.1} K ({:.1}°C)  Range: {:.1}–{:.1} K\n",
            planet.surface_temp_avg,
            planet.surface_temp_avg - 273.15,
            planet.surface_temp_min,
            planet.surface_temp_max
        ));
        // Atmosphere
        out.push_str(&format!(
            "  Atm:       {:.4} atm  Greenhouse: {:.3}×\n",
            planet.atmospheric_pressure,
            planet.greenhouse_factor
        ));
        // Surface
        out.push_str(&format!(
            "  Surface:   Water {:.0}%  Ice {:.0}%  Terrain: {}/255\n",
            planet.water_coverage as f64 / 255.0 * 100.0,
            planet.ice_coverage as f64 / 255.0 * 100.0,
            planet.terrain_roughness
        ));
        out.push_str(&format!(
            "  Geology:   Activity {}/255  Albedo: {:.3}  Weather: {}/255\n",
            planet.geological_activity,
            planet.albedo,
            planet.weather_severity
        ));
        // Habitability score (planet-level, 0-255) — only for rocky/ocean bodies
        if !is_non_rocky {
            out.push_str(&format!("  Hab Score: {}/255\n", planet.habitability_score));
        }

        // Element table: present elements only, sorted by rarity desc then element number
        let mut present_elems: Vec<_> = planet.elements.iter()
            .filter(|ep| ep.present)
            .filter_map(|ep| get_element(ep.element_id).map(|e| (e, ep)))
            .collect();
        present_elems.sort_by(|(ea, _), (eb, _)| {
            eb.rarity.cmp(&ea.rarity).then(ea.number.cmp(&eb.number))
        });
        if !present_elems.is_empty() {
            out.push_str(&format!("  Elements ({} present):\n", present_elems.len()));
            for (elem, ep) in &present_elems {
                out.push_str(&format!(
                    "    {:<3} {:<16} r{:<2}  {}  {}\n",
                    elem.symbol,
                    elem.name,
                    elem.rarity,
                    resource_bar(ep.abundance),
                    accessibility_label(ep.accessibility)
                ));
            }
        } else {
            out.push_str("  Elements: none present\n");
        }

        // Sub-bodies: moons and ring segments with their element tables
        for moon in &planet.moons {
            let body_label = if moon.body_type == crate::genesis::moon::SubOrbitalBodyType::RingSegment {
                "Ring"
            } else {
                "Moon"
            };
            out.push_str(&format!(
                "  {} [{}]  Mass: {:.5} M⊕  Temp: {:.1} K  TidalHeat: {:.3}\n",
                body_label,
                moon.orbital_index,
                moon.mass_earth,
                moon.surface_temp_avg,
                moon.tidal_heating
            ));
            let mut moon_elems: Vec<_> = moon.elements.iter()
                .filter(|ep| ep.present)
                .filter_map(|ep| get_element(ep.element_id).map(|e| (e, ep)))
                .collect();
            moon_elems.sort_by(|(ea, _), (eb, _)| {
                eb.rarity.cmp(&ea.rarity).then(ea.number.cmp(&eb.number))
            });
            if !moon_elems.is_empty() {
                out.push_str(&format!("    Elements ({} present):\n", moon_elems.len()));
                for (elem, ep) in &moon_elems {
                    out.push_str(&format!(
                        "      {:<3} {:<16} r{:<2}  {}  {}\n",
                        elem.symbol,
                        elem.name,
                        elem.rarity,
                        resource_bar(ep.abundance),
                        accessibility_label(ep.accessibility)
                    ));
                }
            }
        }
    }
    out.push('\n');

    // ── System resource aggregate ─────────────────────────────────────────────
    let agg = system_aggregate_resources(system, 10);
    if !agg.is_empty() {
        out.push_str(&section_header("System Resources"));
        for r in &agg {
            out.push_str(&format!(
                "  {:<8} ({:<4})  {}  {:<12}  {} bod{}\n",
                r.name,
                r.symbol,
                resource_bar(r.max_abundance),
                abundance_label(r.max_abundance),
                r.body_count,
                if r.body_count == 1 { "y" } else { "ies" }
            ));
        }
        out.push('\n');
    }

    // ── Scores ────────────────────────────────────────────────────────────────
    let scores = score_system(system);
    out.push_str(&section_header("Scores"));
    out.push_str(&format!(
        "  Habitability: {:>3}/100    Resources: {:>3}/100    Strategic: {:>3}/100\n",
        scores.habitability, scores.resources, scores.strategic
    ));
    out.push_str(&format!(
        "  Overall: {:>3}/100  {}\n",
        scores.overall, scores.label
    ));
    out.push_str(&format!("{}\n", DIVIDER));

    out
}
