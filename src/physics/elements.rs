pub const ELEMENT_COUNT: usize = 160;
pub const MOON_ELEMENT_COUNT: usize = 54;

/// Curated list of 54 element IDs available on moons (28 real + 26 exotic).
/// Previously this list accidentally included a 55th entry (Nx / 160) that
/// fell outside the iterated slot count; see issue #5.1.
const MOON_IDS: &[u16] = &[
    1, 2, 6, 7, 8, 11, 12, 13, 14, 15,   // H, He, C, N, O, Na, Mg, Al, Si, P
    16, 17, 18, 19, 20, 22, 26, 27, 28, 29, // S, Cl, Ar, K, Ca, Ti, Fe, Co, Ni, Cu
    30, 47, 50, 54, 79, 82, 90, 92,       // Zn, Ag, Sn, Xe, Au, Pb, Th, U
    119, 120, 122, 124, 126, 128, 129, 130, // Dt, Nq, Vb, Mh, Tr, Lt, Qz (Quantium), Zt
    131, 132, 134, 135, 138, 139, 140, 144, // To, Pl, Dm, An, Nm, Xt, Bp, Hy
    146, 148, 149, 150, 152, 154, 156, 157, // Sh, So, Rp, Me, Ai, Pg, En, Sy
    158, 159,                               // Rx, Ub
];

/// Element data for the periodic table.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub number: u16,
    pub symbol: &'static str,
    pub name: &'static str,
    pub melting_point: Option<f64>,  // Kelvin, None = exotic/no phase transition
    pub boiling_point: Option<f64>,  // Kelvin, None = exotic/no phase transition
    pub rarity: u8,
    pub category: &'static str,
    pub description: &'static str,
    pub density: Option<f64>,       // g/cm³, None for exotic
}

impl Element {
    pub fn density_capped(&self) -> f64 {
        match self.density {
            Some(d) => d.min(100.0),
            None => 100.0,
        }
    }
}

/// Get element by ID (1-160).
pub fn get_element(id: u16) -> Option<&'static Element> {
    PERIODIC_TABLE.get(id as usize - 1)
}

/// Get state of matter for an element given temperature (K) and pressure (atm).
pub fn get_state_of_matter(element_id: u16, temp_kelvin: f64, pressure_atm: f64) -> &'static str {
    let elem = match get_element(element_id) {
        Some(e) => e,
        None => return "unknown",
    };

    // Exotic elements with no conventional phase transitions
    if elem.melting_point.is_none() || elem.boiling_point.is_none() {
        return "exotic";
    }

    let p = pressure_atm.max(0.001);

    let mp = elem.melting_point.unwrap() * p.powf(0.1);
    let bp = elem.boiling_point.unwrap() * p.powf(0.2);
    let plasma_point = bp * 3.0;

    if temp_kelvin < mp {
        "solid"
    } else if temp_kelvin < bp {
        "liquid"
    } else if temp_kelvin < plasma_point {
        "gas"
    } else {
        "plasma"
    }
}

/// Convert abundance value (0-127) to label.
pub fn abundance_label(abundance: u8) -> &'static str {
    match abundance {
        0 => "trace",
        1..=20 => "rare",
        21..=50 => "uncommon",
        51..=80 => "common",
        81..=110 => "abundant",
        _ => "dominant",
    }
}

/// Convert accessibility value (0-15) to label.
pub fn accessibility_label(accessibility: u8) -> &'static str {
    match accessibility {
        0..=3 => "deep/difficult",
        4..=7 => "underground mining",
        8..=11 => "surface mining",
        _ => "easy extraction",
    }
}

/// Element presence on a body.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementPresence {
    pub element_id: u16,
    pub present: bool,
    pub abundance: u8,         // 0-127
    pub accessibility: u8,     // 0-15
    pub isotope_variant: u8,   // 0-15
    pub state: String,
}

/// Parse 320 bytes into 160 element presences (planet/belt).
/// `metallicity` in dex range [-2.0, +0.5].
/// `temp_kelvin` and `pressure_atm` for state-of-matter calculation.
pub fn parse_planet_elements(
    bytes: &[u8],
    metallicity: f64,
    temp_kelvin: f64,
    pressure_atm: f64,
) -> Vec<ElementPresence> {
    let mut elements = Vec::with_capacity(ELEMENT_COUNT);
    let metal_factor = 10f64.powf(metallicity);

    for i in 0..ELEMENT_COUNT {
        let offset = i * 2;
        if offset + 1 >= bytes.len() {
            break;
        }
        let high = bytes[offset];
        let low = bytes[offset + 1];

        let mut present_bit = (high >> 7) & 1;
        let abundance = high & 0x7F;
        let accessibility = (low >> 4) & 0x0F;
        let isotope = low & 0x0F;
        let elem_id = (i + 1) as u16;

        // Heavy elements (>26) less likely in low-metallicity systems
        if elem_id > 26 && present_bit == 1 {
            let metal_roll = abundance as f64 / 127.0;
            if metal_roll > metal_factor {
                present_bit = 0;
            }
        }

        // Exotic elements (>118) need higher abundance roll
        if elem_id > 118 && present_bit == 1 {
            if abundance < 40 {
                present_bit = 0;
            }
        }

        let present = present_bit == 1;
        let state = if present {
            get_state_of_matter(elem_id, temp_kelvin, pressure_atm).to_string()
        } else {
            String::new()
        };

        elements.push(ElementPresence {
            element_id: elem_id,
            present,
            abundance: if present { abundance } else { 0 },
            accessibility: if present { accessibility } else { 0 },
            isotope_variant: isotope,
            state,
        });
    }

    elements
}

/// Parse 108 bytes into 54 element presences for a moon.
/// The moon can only have elements its parent planet has.
pub fn parse_moon_elements(
    bytes: &[u8],
    parent_present: &std::collections::HashSet<u16>,
    temp_kelvin: f64,
    pressure_atm: f64,
) -> Vec<ElementPresence> {
    let mut elements = Vec::with_capacity(MOON_ELEMENT_COUNT);

    for i in 0..MOON_ELEMENT_COUNT {
        let offset = i * 2;
        if offset + 1 >= bytes.len() {
            break;
        }
        let high = bytes[offset];
        let low = bytes[offset + 1];

        let mut present_bit = (high >> 7) & 1;
        let abundance = high & 0x7F;
        let accessibility = (low >> 4) & 0x0F;
        let isotope = low & 0x0F;
        let elem_id = MOON_IDS.get(i).copied().unwrap_or((i + 1) as u16);

        // Moon can only have elements its parent has
        if !parent_present.contains(&elem_id) {
            present_bit = 0;
        }

        let present = present_bit == 1;
        let state = if present {
            get_state_of_matter(elem_id, temp_kelvin, pressure_atm).to_string()
        } else {
            String::new()
        };

        elements.push(ElementPresence {
            element_id: elem_id,
            present,
            abundance: if present { abundance } else { 0 },
            accessibility: if present { accessibility } else { 0 },
            isotope_variant: isotope,
            state,
        });
    }

    elements
}

/// Full periodic table: 118 real + 42 exotic elements.
static PERIODIC_TABLE: &[Element] = &[
    // Period 1
    Element { number: 1,   symbol: "H",  name: "Hydrogen",      melting_point: Some(14.0),    boiling_point: Some(20.0),    rarity: 1,  category: "nonmetal",    description: "Fusion fuel, most abundant",             density: Some(0.00009) },
    Element { number: 2,   symbol: "He", name: "Helium",        melting_point: Some(1.0),     boiling_point: Some(4.0),     rarity: 1,  category: "noble_gas",   description: "Fusion fuel, coolant",                     density: Some(0.00018) },
    // Period 2
    Element { number: 3,   symbol: "Li", name: "Lithium",       melting_point: Some(454.0),   boiling_point: Some(1603.0),  rarity: 3,  category: "metal",         description: "Batteries, fusion catalyst",              density: Some(0.534) },
    Element { number: 4,   symbol: "Be", name: "Beryllium",     melting_point: Some(1560.0),  boiling_point: Some(2744.0),  rarity: 5,  category: "metal",         description: "Aerospace alloys",                        density: Some(1.848) },
    Element { number: 5,   symbol: "B",  name: "Boron",         melting_point: Some(2349.0),  boiling_point: Some(4200.0),  rarity: 4,  category: "metalloid",     description: "Shielding, ceramics",                     density: Some(2.34) },
    Element { number: 6,   symbol: "C",  name: "Carbon",        melting_point: Some(3823.0),  boiling_point: Some(4098.0),  rarity: 1,  category: "nonmetal",    description: "Life, materials, fuel",                   density: Some(2.27) },
    Element { number: 7,   symbol: "N",  name: "Nitrogen",      melting_point: Some(63.0),    boiling_point: Some(77.0),    rarity: 1,  category: "nonmetal",    description: "Atmosphere, fertilizer",                    density: Some(0.00125) },
    Element { number: 8,   symbol: "O",  name: "Oxygen",        melting_point: Some(54.0),    boiling_point: Some(90.0),    rarity: 1,  category: "nonmetal",    description: "Life support, oxidizer",                  density: Some(0.00143) },
    Element { number: 9,   symbol: "F",  name: "Fluorine",      melting_point: Some(53.0),    boiling_point: Some(85.0),    rarity: 3,  category: "nonmetal",    description: "Chemical processing",                     density: Some(0.0017) },
    Element { number: 10,  symbol: "Ne", name: "Neon",          melting_point: Some(25.0),    boiling_point: Some(27.0),    rarity: 2,  category: "noble_gas",   description: "Lighting, lasers",                        density: Some(0.0009) },
    // Period 3
    Element { number: 11,  symbol: "Na", name: "Sodium",        melting_point: Some(371.0),   boiling_point: Some(1156.0),  rarity: 1,  category: "metal",         description: "Chemical industry",                       density: Some(0.97) },
    Element { number: 12,  symbol: "Mg", name: "Magnesium",     melting_point: Some(923.0),   boiling_point: Some(1363.0),  rarity: 2,  category: "metal",         description: "Lightweight alloys",                      density: Some(1.74) },
    Element { number: 13,  symbol: "Al", name: "Aluminum",      melting_point: Some(933.0),   boiling_point: Some(2792.0),  rarity: 2,  category: "metal",         description: "Construction, lightweight",               density: Some(2.7) },
    Element { number: 14,  symbol: "Si", name: "Silicon",       melting_point: Some(1687.0),  boiling_point: Some(3538.0),  rarity: 1,  category: "metalloid",     description: "Electronics, solar",                      density: Some(2.33) },
    Element { number: 15,  symbol: "P",  name: "Phosphorus",    melting_point: Some(317.0),   boiling_point: Some(554.0),   rarity: 2,  category: "nonmetal",    description: "Fertilizer, life",                        density: Some(1.82) },
    Element { number: 16,  symbol: "S",  name: "Sulfur",        melting_point: Some(388.0),   boiling_point: Some(718.0),   rarity: 2,  category: "nonmetal",    description: "Chemical processing",                     density: Some(2.07) },
    Element { number: 17,  symbol: "Cl", name: "Chlorine",      melting_point: Some(172.0),   boiling_point: Some(239.0),   rarity: 2,  category: "nonmetal",    description: "Chemical industry",                       density: Some(0.0032) },
    Element { number: 18,  symbol: "Ar", name: "Argon",         melting_point: Some(84.0),    boiling_point: Some(87.0),    rarity: 1,  category: "noble_gas",   description: "Atmosphere filler",                       density: Some(0.0018) },
    // Period 4
    Element { number: 19,  symbol: "K",  name: "Potassium",     melting_point: Some(337.0),   boiling_point: Some(1032.0),  rarity: 2,  category: "metal",         description: "Fertilizer",                              density: Some(0.86) },
    Element { number: 20,  symbol: "Ca", name: "Calcium",       melting_point: Some(1115.0),  boiling_point: Some(1757.0),  rarity: 2,  category: "metal",         description: "Construction",                            density: Some(1.55) },
    Element { number: 21,  symbol: "Sc", name: "Scandium",      melting_point: Some(1814.0),  boiling_point: Some(3109.0),  rarity: 6,  category: "metal",         description: "High-performance alloys",               density: Some(2.99) },
    Element { number: 22,  symbol: "Ti", name: "Titanium",      melting_point: Some(1941.0),  boiling_point: Some(3560.0),  rarity: 4,  category: "metal",         description: "High-strength alloys",                  density: Some(4.51) },
    Element { number: 23,  symbol: "V",  name: "Vanadium",      melting_point: Some(2183.0),  boiling_point: Some(3680.0),  rarity: 5,  category: "metal",         description: "Steel alloys",                            density: Some(6.11) },
    Element { number: 24,  symbol: "Cr", name: "Chromium",      melting_point: Some(2180.0),  boiling_point: Some(2944.0),  rarity: 3,  category: "metal",         description: "Corrosion resistance",                    density: Some(7.19) },
    Element { number: 25,  symbol: "Mn", name: "Manganese",     melting_point: Some(1519.0),  boiling_point: Some(2334.0),  rarity: 3,  category: "metal",         description: "Steel production",                        density: Some(7.33) },
    Element { number: 26,  symbol: "Fe", name: "Iron",          melting_point: Some(1811.0),  boiling_point: Some(3134.0),  rarity: 1,  category: "metal",         description: "Construction, steel",                     density: Some(7.87) },
    Element { number: 27,  symbol: "Co", name: "Cobalt",        melting_point: Some(1768.0),  boiling_point: Some(3200.0),  rarity: 5,  category: "metal",         description: "Batteries, alloys",                       density: Some(8.86) },
    Element { number: 28,  symbol: "Ni", name: "Nickel",        melting_point: Some(1728.0),  boiling_point: Some(3186.0),  rarity: 3,  category: "metal",         description: "Alloys, plating",                         density: Some(8.91) },
    Element { number: 29,  symbol: "Cu", name: "Copper",        melting_point: Some(1358.0),  boiling_point: Some(2835.0),  rarity: 2,  category: "metal",         description: "Electronics, wiring",                     density: Some(8.96) },
    Element { number: 30,  symbol: "Zn", name: "Zinc",          melting_point: Some(693.0),   boiling_point: Some(1180.0),  rarity: 2,  category: "metal",         description: "Galvanizing",                             density: Some(7.13) },
    Element { number: 31,  symbol: "Ga", name: "Gallium",       melting_point: Some(303.0),   boiling_point: Some(2477.0),  rarity: 5,  category: "metal",         description: "Semiconductors",                          density: Some(5.91) },
    Element { number: 32,  symbol: "Ge", name: "Germanium",     melting_point: Some(1211.0),  boiling_point: Some(3106.0),  rarity: 5,  category: "metalloid",     description: "Electronics",                             density: Some(5.32) },
    Element { number: 33,  symbol: "As", name: "Arsenic",       melting_point: Some(1090.0),  boiling_point: Some(887.0),   rarity: 4,  category: "metalloid",     description: "Semiconductors",                          density: Some(5.78) },
    Element { number: 34,  symbol: "Se", name: "Selenium",      melting_point: Some(494.0),   boiling_point: Some(958.0),   rarity: 4,  category: "nonmetal",    description: "Electronics",                             density: Some(4.81) },
    Element { number: 35,  symbol: "Br", name: "Bromine",       melting_point: Some(266.0),   boiling_point: Some(332.0),   rarity: 3,  category: "nonmetal",    description: "Chemical industry",                       density: Some(3.12) },
    Element { number: 36,  symbol: "Kr", name: "Krypton",       melting_point: Some(116.0),   boiling_point: Some(120.0),   rarity: 4,  category: "noble_gas",   description: "Lighting",                                density: Some(0.0037) },
    // Period 5 (key elements only for brevity in generated code)
    Element { number: 37,  symbol: "Rb", name: "Rubidium",      melting_point: Some(312.0),   boiling_point: Some(961.0),   rarity: 5,  category: "metal",         description: "Atomic clocks",                           density: Some(1.53) },
    Element { number: 38,  symbol: "Sr", name: "Strontium",     melting_point: Some(1050.0),  boiling_point: Some(1655.0),  rarity: 4,  category: "metal",         description: "Pyrotechnics",                            density: Some(2.64) },
    Element { number: 39,  symbol: "Y",  name: "Yttrium",       melting_point: Some(1799.0),  boiling_point: Some(3618.0),  rarity: 5,  category: "metal",         description: "Superconductors",                         density: Some(4.47) },
    Element { number: 40,  symbol: "Zr", name: "Zirconium",     melting_point: Some(2128.0),  boiling_point: Some(4682.0),  rarity: 4,  category: "metal",         description: "Nuclear, ceramics",                       density: Some(6.52) },
    Element { number: 41,  symbol: "Nb", name: "Niobium",       melting_point: Some(2750.0),  boiling_point: Some(5017.0),  rarity: 6,  category: "metal",         description: "Superconductors",                         density: Some(8.57) },
    Element { number: 42,  symbol: "Mo", name: "Molybdenum",    melting_point: Some(2896.0),  boiling_point: Some(4912.0),  rarity: 5,  category: "metal",         description: "High-temp alloys",                        density: Some(10.28) },
    Element { number: 43,  symbol: "Tc", name: "Technetium",    melting_point: Some(2430.0),  boiling_point: Some(4538.0),  rarity: 8,  category: "metal",         description: "Nuclear medicine",                        density: Some(11.0) },
    Element { number: 44,  symbol: "Ru", name: "Ruthenium",     melting_point: Some(2607.0),  boiling_point: Some(4423.0),  rarity: 7,  category: "metal",         description: "Catalysts",                               density: Some(12.37) },
    Element { number: 45,  symbol: "Rh", name: "Rhodium",       melting_point: Some(2237.0),  boiling_point: Some(3968.0),  rarity: 8,  category: "metal",         description: "Catalysts, rare",                         density: Some(12.41) },
    Element { number: 46,  symbol: "Pd", name: "Palladium",     melting_point: Some(1828.0),  boiling_point: Some(3236.0),  rarity: 7,  category: "metal",         description: "Catalysts, electronics",                    density: Some(12.02) },
    Element { number: 47,  symbol: "Ag", name: "Silver",        melting_point: Some(1235.0),  boiling_point: Some(2435.0),  rarity: 5,  category: "metal",         description: "Currency, electronics",                   density: Some(10.49) },
    Element { number: 48,  symbol: "Cd", name: "Cadmium",       melting_point: Some(594.0),   boiling_point: Some(1040.0),  rarity: 5,  category: "metal",         description: "Batteries",                               density: Some(8.69) },
    Element { number: 49,  symbol: "In", name: "Indium",        melting_point: Some(430.0),   boiling_point: Some(2345.0),  rarity: 6,  category: "metal",         description: "Displays, solder",                        density: Some(7.31) },
    Element { number: 50,  symbol: "Sn", name: "Tin",           melting_point: Some(505.0),   boiling_point: Some(2875.0),  rarity: 3,  category: "metal",         description: "Solder, plating",                         density: Some(7.29) },
    Element { number: 51,  symbol: "Sb", name: "Antimony",      melting_point: Some(904.0),   boiling_point: Some(1860.0),  rarity: 5,  category: "metalloid",     description: "Flame retardant",                         density: Some(6.68) },
    Element { number: 52,  symbol: "Te", name: "Tellurium",     melting_point: Some(723.0),   boiling_point: Some(1261.0),  rarity: 6,  category: "metalloid",     description: "Thermoelectrics",                         density: Some(6.24) },
    Element { number: 53,  symbol: "I",  name: "Iodine",        melting_point: Some(387.0),   boiling_point: Some(457.0),   rarity: 4,  category: "nonmetal",    description: "Medicine",                                density: Some(4.93) },
    Element { number: 54,  symbol: "Xe", name: "Xenon",         melting_point: Some(161.0),   boiling_point: Some(165.0),   rarity: 5,  category: "noble_gas",   description: "Ion propulsion",                          density: Some(0.0059) },
    // Period 6
    Element { number: 55,  symbol: "Cs", name: "Cesium",        melting_point: Some(302.0),   boiling_point: Some(944.0),   rarity: 6,  category: "metal",         description: "Atomic clocks",                           density: Some(1.93) },
    Element { number: 56,  symbol: "Ba", name: "Barium",        melting_point: Some(1000.0),  boiling_point: Some(2170.0),  rarity: 4,  category: "metal",         description: "Drilling",                                density: Some(3.62) },
    Element { number: 57,  symbol: "La", name: "Lanthanum",     melting_point: Some(1193.0),  boiling_point: Some(3737.0),  rarity: 5,  category: "metal",         description: "Optics, catalysts",                       density: Some(6.15) },
    Element { number: 58,  symbol: "Ce", name: "Cerium",        melting_point: Some(1068.0),  boiling_point: Some(3716.0),  rarity: 4,  category: "metal",         description: "Catalysts, glass",                        density: Some(6.77) },
    Element { number: 59,  symbol: "Pr", name: "Praseodymium",  melting_point: Some(1208.0),  boiling_point: Some(3793.0),  rarity: 6,  category: "metal",         description: "Magnets",                                 density: Some(6.77) },
    Element { number: 60,  symbol: "Nd", name: "Neodymium",     melting_point: Some(1297.0),  boiling_point: Some(3347.0),  rarity: 6,  category: "metal",         description: "Magnets, lasers",                         density: Some(7.01) },
    Element { number: 61,  symbol: "Pm", name: "Promethium",    melting_point: Some(1315.0),  boiling_point: Some(3273.0),  rarity: 9,  category: "metal",         description: "Nuclear batteries",                       density: Some(7.26) },
    Element { number: 62,  symbol: "Sm", name: "Samarium",      melting_point: Some(1345.0),  boiling_point: Some(2067.0),  rarity: 6,  category: "metal",         description: "Magnets",                                 density: Some(7.52) },
    Element { number: 63,  symbol: "Eu", name: "Europium",      melting_point: Some(1099.0),  boiling_point: Some(1802.0),  rarity: 7,  category: "metal",         description: "Displays",                                density: Some(5.24) },
    Element { number: 64,  symbol: "Gd", name: "Gadolinium",    melting_point: Some(1585.0),  boiling_point: Some(3546.0),  rarity: 6,  category: "metal",         description: "MRI, neutron capture",                    density: Some(7.90) },
    Element { number: 65,  symbol: "Tb", name: "Terbium",       melting_point: Some(1629.0),  boiling_point: Some(3503.0),  rarity: 7,  category: "metal",         description: "Magnets",                                 density: Some(8.23) },
    Element { number: 66,  symbol: "Dy", name: "Dysprosium",    melting_point: Some(1680.0),  boiling_point: Some(2840.0),  rarity: 7,  category: "metal",         description: "Magnets, nuclear",                        density: Some(8.55) },
    Element { number: 67,  symbol: "Ho", name: "Holmium",       melting_point: Some(1734.0),  boiling_point: Some(2993.0),  rarity: 7,  category: "metal",         description: "Magnets",                                 density: Some(8.80) },
    Element { number: 68,  symbol: "Er", name: "Erbium",        melting_point: Some(1802.0),  boiling_point: Some(3141.0),  rarity: 7,  category: "metal",         description: "Fiber optics",                            density: Some(9.07) },
    Element { number: 69,  symbol: "Tm", name: "Thulium",       melting_point: Some(1818.0),  boiling_point: Some(2223.0),  rarity: 8,  category: "metal",         description: "X-ray source",                            density: Some(9.32) },
    Element { number: 70,  symbol: "Yb", name: "Ytterbium",     melting_point: Some(1097.0),  boiling_point: Some(1469.0),  rarity: 7,  category: "metal",         description: "Atomic clocks",                           density: Some(6.90) },
    Element { number: 71,  symbol: "Lu", name: "Lutetium",      melting_point: Some(1925.0),  boiling_point: Some(3675.0),  rarity: 8,  category: "metal",         description: "Catalysts",                               density: Some(9.84) },
    Element { number: 72,  symbol: "Hf", name: "Hafnium",       melting_point: Some(2506.0),  boiling_point: Some(4876.0),  rarity: 6,  category: "metal",         description: "Nuclear control",                         density: Some(13.31) },
    Element { number: 73,  symbol: "Ta", name: "Tantalum",      melting_point: Some(3290.0),  boiling_point: Some(5731.0),  rarity: 6,  category: "metal",         description: "Capacitors",                              density: Some(16.65) },
    Element { number: 74,  symbol: "W",  name: "Tungsten",      melting_point: Some(3695.0),  boiling_point: Some(5828.0),  rarity: 5,  category: "metal",         description: "High-temp applications",                  density: Some(19.25) },
    Element { number: 75,  symbol: "Re", name: "Rhenium",       melting_point: Some(3459.0),  boiling_point: Some(5869.0),  rarity: 8,  category: "metal",         description: "Jet engines",                             density: Some(21.02) },
    Element { number: 76,  symbol: "Os", name: "Osmium",        melting_point: Some(3306.0),  boiling_point: Some(5285.0),  rarity: 8,  category: "metal",         description: "Hardest natural metal",                   density: Some(22.59) },
    Element { number: 77,  symbol: "Ir", name: "Iridium",       melting_point: Some(2719.0),  boiling_point: Some(4701.0),  rarity: 8,  category: "metal",         description: "Hardness, density",                       density: Some(22.56) },
    Element { number: 78,  symbol: "Pt", name: "Platinum",      melting_point: Some(2041.0),  boiling_point: Some(4098.0),  rarity: 7,  category: "metal",         description: "Catalysts, luxury",                       density: Some(21.45) },
    Element { number: 79,  symbol: "Au", name: "Gold",          melting_point: Some(1337.0),  boiling_point: Some(3129.0),  rarity: 6,  category: "metal",         description: "Currency, electronics",                   density: Some(19.32) },
    Element { number: 80,  symbol: "Hg", name: "Mercury",       melting_point: Some(234.0),   boiling_point: Some(630.0),   rarity: 5,  category: "metal",         description: "Instruments",                             density: Some(13.53) },
    Element { number: 81,  symbol: "Tl", name: "Thallium",      melting_point: Some(577.0),   boiling_point: Some(1746.0),  rarity: 6,  category: "metal",         description: "Electronics",                             density: Some(11.85) },
    Element { number: 82,  symbol: "Pb", name: "Lead",          melting_point: Some(601.0),   boiling_point: Some(2022.0),  rarity: 3,  category: "metal",         description: "Radiation shielding",                     density: Some(11.34) },
    Element { number: 83,  symbol: "Bi", name: "Bismuth",       melting_point: Some(545.0),   boiling_point: Some(1837.0),  rarity: 5,  category: "metal",         description: "Pharmaceuticals",                         density: Some(9.81) },
    Element { number: 84,  symbol: "Po", name: "Polonium",      melting_point: Some(527.0),   boiling_point: Some(1235.0),  rarity: 9,  category: "metal",         description: "Nuclear (dangerous)",                     density: Some(9.20) },
    Element { number: 85,  symbol: "At", name: "Astatine",      melting_point: Some(575.0),   boiling_point: Some(610.0),   rarity: 10, category: "metalloid",     description: "Extremely rare",                          density: Some(7.0) },
    Element { number: 86,  symbol: "Rn", name: "Radon",         melting_point: Some(202.0),   boiling_point: Some(211.0),   rarity: 8,  category: "noble_gas",   description: "Radioactive gas",                         density: Some(0.0097) },
    // Period 7
    Element { number: 87,  symbol: "Fr", name: "Francium",      melting_point: Some(300.0),   boiling_point: Some(950.0),   rarity: 10, category: "metal",         description: "Most unstable natural",                   density: Some(1.87) },
    Element { number: 88,  symbol: "Ra", name: "Radium",        melting_point: Some(973.0),   boiling_point: Some(2010.0),  rarity: 9,  category: "metal",         description: "Radioactive",                             density: Some(5.50) },
    Element { number: 89,  symbol: "Ac", name: "Actinium",      melting_point: Some(1323.0),  boiling_point: Some(3471.0),  rarity: 9,  category: "metal",         description: "Neutron source",                          density: Some(10.07) },
    Element { number: 90,  symbol: "Th", name: "Thorium",       melting_point: Some(2115.0),  boiling_point: Some(5061.0),  rarity: 5,  category: "metal",         description: "Nuclear fuel",                            density: Some(11.72) },
    Element { number: 91,  symbol: "Pa", name: "Protactinium",  melting_point: Some(1841.0),  boiling_point: Some(4300.0),  rarity: 9,  category: "metal",         description: "Nuclear",                                 density: Some(15.37) },
    Element { number: 92,  symbol: "U",  name: "Uranium",       melting_point: Some(1405.0),  boiling_point: Some(4404.0),  rarity: 5,  category: "metal",         description: "Fission fuel",                            density: Some(18.95) },
    Element { number: 93,  symbol: "Np", name: "Neptunium",     melting_point: Some(917.0),   boiling_point: Some(4273.0),  rarity: 8,  category: "metal",         description: "Nuclear",                                 density: Some(20.45) },
    Element { number: 94,  symbol: "Pu", name: "Plutonium",     melting_point: Some(913.0),   boiling_point: Some(3501.0),  rarity: 7,  category: "metal",         description: "Fission fuel, weapons",                   density: Some(19.84) },
    Element { number: 95,  symbol: "Am", name: "Americium",     melting_point: Some(1449.0),  boiling_point: Some(2880.0),  rarity: 8,  category: "metal",         description: "Smoke detectors",                         density: Some(13.67) },
    Element { number: 96,  symbol: "Cm", name: "Curium",        melting_point: Some(1613.0),  boiling_point: Some(3383.0),  rarity: 9,  category: "metal",         description: "Nuclear",                                 density: Some(13.51) },
    Element { number: 97,  symbol: "Bk", name: "Berkelium",     melting_point: Some(1259.0),  boiling_point: Some(2900.0),  rarity: 10, category: "metal",         description: "Research only",                           density: Some(14.79) },
    Element { number: 98,  symbol: "Cf", name: "Californium",   melting_point: Some(1173.0),  boiling_point: Some(1743.0),  rarity: 10, category: "metal",         description: "Neutron source",                          density: Some(15.10) },
    Element { number: 99,  symbol: "Es", name: "Einsteinium",   melting_point: Some(1133.0),  boiling_point: Some(1269.0),  rarity: 10, category: "metal",         description: "Research only",                           density: Some(8.84) },
    Element { number: 100, symbol: "Fm", name: "Fermium",       melting_point: Some(1800.0),  boiling_point: None,          rarity: 10, category: "metal",         description: "Research only",                           density: Some(9.7) },
    Element { number: 101, symbol: "Md", name: "Mendelevium",   melting_point: Some(1100.0),  boiling_point: None,          rarity: 10, category: "metal",         description: "Research only",                           density: Some(10.3) },
    Element { number: 102, symbol: "No", name: "Nobelium",      melting_point: Some(1100.0),  boiling_point: None,          rarity: 10, category: "metal",         description: "Research only",                           density: Some(9.9) },
    Element { number: 103, symbol: "Lr", name: "Lawrencium",    melting_point: Some(1900.0),  boiling_point: None,          rarity: 10, category: "metal",         description: "Research only",                           density: Some(15.6) },
    Element { number: 104, symbol: "Rf", name: "Rutherfordium", melting_point: Some(2400.0),  boiling_point: Some(5800.0),  rarity: 10, category: "metal",         description: "Synthetic",                               density: Some(23.0) },
    Element { number: 105, symbol: "Db", name: "Dubnium",       melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 106, symbol: "Sg", name: "Seaborgium",    melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 107, symbol: "Bh", name: "Bohrium",       melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 108, symbol: "Hs", name: "Hassium",       melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 109, symbol: "Mt", name: "Meitnerium",    melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 110, symbol: "Ds", name: "Darmstadtium",  melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 111, symbol: "Rg", name: "Roentgenium",   melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 112, symbol: "Cn", name: "Copernicium",   melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 113, symbol: "Nh", name: "Nihonium",      melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 114, symbol: "Fl", name: "Flerovium",     melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 115, symbol: "Mc", name: "Moscovium",     melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 116, symbol: "Lv", name: "Livermorium",   melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 117, symbol: "Ts", name: "Tennessine",    melting_point: None,          boiling_point: None,          rarity: 10, category: "metal",         description: "Synthetic",                               density: None },
    Element { number: 118, symbol: "Og", name: "Oganesson",     melting_point: None,          boiling_point: None,          rarity: 10, category: "noble_gas",   description: "Synthetic",                               density: None },
    // === EXOTIC ELEMENTS (119-160) ===
    Element { number: 119, symbol: "Dt", name: "Dilithium",     melting_point: Some(4500.0),  boiling_point: Some(12000.0), rarity: 8,  category: "exotic",      description: "FTL fuel, power regulation",              density: Some(3.5) },
    Element { number: 120, symbol: "Nq", name: "Naquadah",      melting_point: Some(5200.0),  boiling_point: Some(15000.0), rarity: 8,  category: "exotic",      description: "Extreme energy density",                    density: Some(8.0) },
    Element { number: 121, symbol: "Nq+",name: "Naquadria",     melting_point: Some(4800.0),  boiling_point: Some(11000.0), rarity: 9,  category: "exotic",      description: "Unstable naquadah variant",                 density: Some(7.5) },
    Element { number: 122, symbol: "Cp", name: "Copium",        melting_point: Some(85.0),    boiling_point: Some(210.0),    rarity: 9,  category: "exotic",      description: "Ultra-dense inert gas, kinetic energy absorption", density: Some(42.0) },
    Element { number: 123, symbol: "Hp", name: "Hopium",        melting_point: Some(12.0),    boiling_point: Some(28.0),     rarity: 10, category: "exotic",      description: "Ultra-light reactive gas, extreme specific impulse", density: Some(0.08) },
    Element { number: 124, symbol: "Mh", name: "Mithril",       melting_point: Some(3200.0),  boiling_point: Some(8500.0),  rarity: 8,  category: "exotic",      description: "Lightweight super-strength",                density: Some(4.5) },
    Element { number: 125, symbol: "Or", name: "Orichalcum",    melting_point: Some(2800.0),  boiling_point: Some(7200.0),  rarity: 7,  category: "exotic",      description: "Energy-conductive metal",                   density: Some(7.8) },
    Element { number: 126, symbol: "Tr", name: "Tritanium",     melting_point: Some(3500.0),  boiling_point: Some(9000.0),  rarity: 4,  category: "exotic",      description: "Standard starship hull",                    density: Some(6.0) },
    Element { number: 127, symbol: "Du", name: "Duranium",      melting_point: Some(4200.0),  boiling_point: Some(11000.0), rarity: 5,  category: "exotic",      description: "Heavy starship armor",                      density: Some(8.5) },
    Element { number: 128, symbol: "Lt", name: "Latinum",       melting_point: Some(1800.0),  boiling_point: Some(5500.0),  rarity: 7,  category: "exotic",      description: "Unreplicable currency",                     density: Some(12.0) },
    Element { number: 129, symbol: "Qz", name: "Quantium",      melting_point: None,          boiling_point: None,          rarity: 9,  category: "exotic",      description: "Quantum-entangled matter",                  density: Some(0.1) },
    Element { number: 130, symbol: "Zt", name: "Zortrium",      melting_point: Some(3800.0),  boiling_point: Some(10000.0), rarity: 6,  category: "exotic",      description: "Radiation shielding",                       density: Some(7.2) },
    Element { number: 131, symbol: "To", name: "Thorilium",     melting_point: Some(2500.0),  boiling_point: Some(6000.0),  rarity: 5,  category: "exotic",      description: "Clean fission fuel",                        density: Some(11.5) },
    Element { number: 132, symbol: "Pl", name: "Plasmium",      melting_point: Some(6000.0),  boiling_point: Some(18000.0), rarity: 7,  category: "exotic",      description: "Plasma containment crystal",                density: Some(5.5) },
    Element { number: 133, symbol: "Dr", name: "Druidium",      melting_point: Some(450.0),   boiling_point: Some(900.0),   rarity: 3,  category: "exotic",      description: "Energy-storing detonation crystal",         density: Some(2.0) },
    Element { number: 134, symbol: "Dm", name: "Darkmatter",    melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Negative mass material",                    density: Some(0.01) },
    Element { number: 135, symbol: "An", name: "Antimatter",    melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Matter annihilation fuel",                  density: Some(0.01) },
    Element { number: 136, symbol: "St", name: "Strangelet",    melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Strange quark matter",                      density: Some(100.0) },
    Element { number: 137, symbol: "Ty", name: "Tachyonite",    melting_point: None,          boiling_point: None,          rarity: 9,  category: "exotic",      description: "FTL particle lattice",                        density: Some(0.5) },
    Element { number: 138, symbol: "Nm", name: "Neutronium",    melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Degenerate neutron matter",                 density: Some(100.0) },
    Element { number: 139, symbol: "Xt", name: "Xentrium",      melting_point: Some(7000.0),  boiling_point: Some(20000.0), rarity: 9,  category: "exotic",      description: "Alien alloy (unknown origin)",              density: Some(18.0) },
    Element { number: 140, symbol: "Bp", name: "Bioplasm",      melting_point: Some(310.0),   boiling_point: Some(380.0),   rarity: 7,  category: "exotic",      description: "Living crystal matrix",                     density: Some(1.2) },
    Element { number: 141, symbol: "Ps", name: "Psionium",      melting_point: Some(1500.0),  boiling_point: Some(4000.0),  rarity: 8,  category: "exotic",      description: "Psionic resonance crystal",                 density: Some(3.0) },
    Element { number: 142, symbol: "Ch", name: "Chronoton",     melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Time-affecting particles",                  density: Some(0.05) },
    Element { number: 143, symbol: "Gv", name: "Gravitonium",   melting_point: None,          boiling_point: None,          rarity: 9,  category: "exotic",      description: "Gravity manipulation",                      density: Some(50.0) },
    Element { number: 144, symbol: "Hy", name: "Hyperium",      melting_point: Some(2200.0),  boiling_point: Some(7800.0),  rarity: 7,  category: "exotic",      description: "Hyperspace transition fuel",                density: Some(2.5) },
    Element { number: 145, symbol: "Wp", name: "Warpium",       melting_point: None,          boiling_point: None,          rarity: 8,  category: "exotic",      description: "Space-warping material",                    density: Some(0.2) },
    Element { number: 146, symbol: "Sh", name: "Shieldite",     melting_point: Some(4000.0),  boiling_point: Some(13000.0), rarity: 6,  category: "exotic",      description: "Energy barrier crystal",                    density: Some(4.0) },
    Element { number: 147, symbol: "Ck", name: "Cloakium",      melting_point: None,          boiling_point: None,          rarity: 8,  category: "exotic",      description: "Light-bending material",                    density: Some(0.8) },
    Element { number: 148, symbol: "So", name: "Sensorium",     melting_point: Some(2000.0),  boiling_point: Some(6500.0),  rarity: 6,  category: "exotic",      description: "Detection enhancement",                     density: Some(3.5) },
    Element { number: 149, symbol: "Rp", name: "Replicite",     melting_point: Some(3000.0),  boiling_point: Some(9500.0),  rarity: 8,  category: "exotic",      description: "Molecular template matter",                   density: Some(5.0) },
    Element { number: 150, symbol: "Me", name: "Medichine",     melting_point: Some(320.0),   boiling_point: Some(500.0),   rarity: 6,  category: "exotic",      description: "Medical nanomaterial",                      density: Some(1.5) },
    Element { number: 151, symbol: "Cb", name: "Cybrium",       melting_point: Some(1800.0),  boiling_point: Some(5000.0),  rarity: 7,  category: "exotic",      description: "Cybernetic interface",                      density: Some(4.8) },
    Element { number: 152, symbol: "Ai", name: "Aionium",       melting_point: Some(2500.0),  boiling_point: Some(8000.0),  rarity: 8,  category: "exotic",      description: "AI substrate crystal",                      density: Some(3.8) },
    Element { number: 153, symbol: "Vo", name: "Voidstone",     melting_point: None,          boiling_point: None,          rarity: 9,  category: "exotic",      description: "Null-space material",                       density: Some(0.001) },
    Element { number: 154, symbol: "Pg", name: "Progenium",     melting_point: Some(6500.0),  boiling_point: Some(16000.0), rarity: 9,  category: "exotic",      description: "Precursor alloy",                           density: Some(22.0) },
    Element { number: 155, symbol: "Ae", name: "Ascendite",     melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Transcendence catalyst",                    density: Some(0.01) },
    Element { number: 156, symbol: "En", name: "Entropium",     melting_point: None,          boiling_point: None,          rarity: 9,  category: "exotic",      description: "Decay-inducing matter",                     density: Some(0.1) },
    Element { number: 157, symbol: "Sy", name: "Synthesium",    melting_point: Some(3500.0),  boiling_point: Some(9000.0),  rarity: 7,  category: "exotic",      description: "Universal catalyst",                        density: Some(6.5) },
    Element { number: 158, symbol: "Rx", name: "Residium",      melting_point: Some(800.0),   boiling_point: Some(2000.0),  rarity: 2,  category: "exotic",      description: "Processing byproduct",                      density: Some(2.0) },
    Element { number: 159, symbol: "Ub", name: "Unobtainium",   melting_point: None,          boiling_point: None,          rarity: 10, category: "exotic",      description: "Ultra-rare quest material",                 density: Some(0.001) },
    Element { number: 160, symbol: "Nx", name: "Nexium",        melting_point: Some(1500.0),  boiling_point: Some(5000.0),  rarity: 8,  category: "exotic",      description: "Network-binding crystal",                   density: Some(2.8) },
];

#[cfg(test)]
mod tests {
    use super::*;

    // TC-MOON-101: moon_ids has exactly 54 entries matching MOON_ELEMENT_COUNT.
    #[test]
    fn tc_moon_101_moon_ids_length_matches_element_count() {
        assert_eq!(MOON_IDS.len(), MOON_ELEMENT_COUNT);
        assert_eq!(MOON_IDS.len(), 54);
    }

    // TC-MOON-102: 160 (Nx) no longer appears in moon_ids.
    #[test]
    fn tc_moon_102_nx_absent_from_moon_ids() {
        assert!(!MOON_IDS.contains(&160), "Nx (160) should not be moon-eligible");
    }

    // TC-MOON-103: last iterated slot (i = 53) resolves to the last real entry (159 / Ub).
    #[test]
    fn tc_moon_103_last_slot_resolves_to_expected_element_after_trim() {
        let bytes = vec![0u8; 108]; // 54 slots × 2 bytes, presence bits unset
        let parent_present: std::collections::HashSet<u16> = (1..=160).collect();
        let elements = parse_moon_elements(&bytes, &parent_present, 250.0, 1.0);
        assert_eq!(elements.len(), 54);
        assert_eq!(elements[53].element_id, 159); // Ub, last entry after trimming 160
    }

    // TC-MOON-104: parse_moon_elements still returns exactly 54 entries.
    #[test]
    fn tc_moon_104_output_length_unchanged() {
        let bytes = vec![0u8; 108];
        let parent_present: std::collections::HashSet<u16> = (1..=160).collect();
        let elements = parse_moon_elements(&bytes, &parent_present, 250.0, 1.0);
        assert_eq!(elements.len(), 54);
    }

    // TC-MOON-105: Nx (160) never appears in moon output even when parent has it.
    #[test]
    fn tc_moon_105_nx_never_appears_in_moon_output() {
        let bytes = vec![0xFFu8; 108]; // all presence bits set
        let parent_present: std::collections::HashSet<u16> = (1..=160).collect();
        let elements = parse_moon_elements(&bytes, &parent_present, 250.0, 1.0);
        assert!(!elements.iter().any(|e| e.element_id == 160));
    }

    // TC-MOON-106: parent_present filtering still works after the trim.
    #[test]
    fn tc_moon_106_parent_filter_still_works_post_trim() {
        let bytes = vec![0xFFu8; 108]; // all presence bits set
        let parent_present: std::collections::HashSet<u16> = std::collections::HashSet::new();
        let elements = parse_moon_elements(&bytes, &parent_present, 250.0, 1.0);
        assert!(elements.iter().all(|e| !e.present));
    }
}
