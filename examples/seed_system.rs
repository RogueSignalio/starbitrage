//! # seed_system
//!
//! Reconstruct a star system from its hex-encoded `entropy_pool`,
//! `node_pubkey`, and `nonce`, then store it in a **pre-initialized** SQLite
//! database.
//!
//! The database must already have the Starbitrage schema (tables created).
//! Use `sb init --data-dir <path>` to create and initialise a data directory
//! before running this example:
//!
//! ```text
//! sb init --data-dir /path/to/data-dir
//! ```
//!
//! This creates `/path/to/data-dir/starbitrage.db` with the full schema.
//! Then pass that database path to this example with `--db`.
//!
//! ## Usage
//!
//! ```text
//! cargo run --release --example seed_system -- \
//!     --db     /path/to/data-dir/starbitrage.db \
//!     --name   "Sol" \
//!     --entropy <hex> \
//!     --pubkey  <hex> \
//!     --nonce   <hex> \
//!     [--status fallow]   # default: fallow
//! ```
//!
//! ## Quick example
//!
//! Grab the hex values from `find_galactic_center` output, then:
//!
//! ```text
//! # Initialise the database (once):
//! sb init --data-dir ./starbitrage-data
//!
//! # Seed the system:
//! cargo run --release --example seed_system -- \
//!     --db ./starbitrage-data/starbitrage.db \
//!     --name "Sol" \
//!     --entropy $(cat entropy.hex) \
//!     --pubkey  $(cat pubkey.hex) \
//!     --nonce   6175746f5f6e6f6e63655f7631
//! ```

use clap::Parser;
use rusqlite::Connection;
use starbitrage::genesis::generate_system_from_inputs;
use starbitrage::scoring::{score_system, detect_notable_resources};
use starbitrage::storage::store_system_with_status;

// ─────────────────────────────────────────────────────────────────────────────
// CLI args
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(
    name = "seed_system",
    about = "Reconstruct a star system from hex-encoded genesis inputs and store it in a SQLite database",
    long_about = None,
)]
struct Args {
    /// Path to the pre-initialized SQLite database
    #[arg(long)]
    db: String,

    /// Human-readable name for the system
    #[arg(long)]
    name: String,

    /// Hex-encoded entropy pool bytes
    #[arg(long)]
    entropy: String,

    /// Hex-encoded node public key bytes
    #[arg(long)]
    pubkey: String,

    /// Hex-encoded nonce bytes
    #[arg(long)]
    nonce: String,

    /// System status to record [fallow | candidate | homestar | discarded]
    #[arg(long, default_value = "fallow")]
    status: String,
}

// ─────────────────────────────────────────────────────────────────────────────
// Main
// ─────────────────────────────────────────────────────────────────────────────

fn main() {
    let args = Args::parse();

    // ── 1. Decode hex inputs ─────────────────────────────────────────────────

    let entropy = hex::decode(&args.entropy).unwrap_or_else(|e| {
        eprintln!("error: --entropy is not valid hex: {}", e);
        std::process::exit(1);
    });

    let pubkey = hex::decode(&args.pubkey).unwrap_or_else(|e| {
        eprintln!("error: --pubkey is not valid hex: {}", e);
        std::process::exit(1);
    });

    let nonce = hex::decode(&args.nonce).unwrap_or_else(|e| {
        eprintln!("error: --nonce is not valid hex: {}", e);
        std::process::exit(1);
    });

    // Validate status value before doing any work.
    let valid_statuses = ["fallow", "candidate", "homestar", "discarded", "galactic_seed"];
    if !valid_statuses.contains(&args.status.as_str()) {
        eprintln!(
            "error: --status '{}' is not valid; choose one of: {}",
            args.status,
            valid_statuses.join(", ")
        );
        std::process::exit(1);
    }

    // ── 2. Reconstruct the system ────────────────────────────────────────────

    println!("Reconstructing system \"{}\" …", args.name);
    let system = generate_system_from_inputs(&args.name, &entropy, &pubkey, &nonce);

    // ── 3. Open the pre-initialized database ────────────────────────────────

    let conn = Connection::open(&args.db).unwrap_or_else(|e| {
        eprintln!("error: cannot open database '{}': {}", args.db, e);
        std::process::exit(1);
    });

    // ── 4. Store the system ──────────────────────────────────────────────────

    let system_id = store_system_with_status(&conn, &system, &args.status).unwrap_or_else(|e| {
        eprintln!("error: failed to store system '{}': {}", args.name, e);
        std::process::exit(1);
    });

    // ── 5. Score the system ──────────────────────────────────────────────────

    let scores = score_system(&system);
    let notable = detect_notable_resources(&system);

    // ── 6. Print confirmation ────────────────────────────────────────────────

    println!();
    println!("╔══════════════════════════════════════════════════════════════╗");
    println!("║                   SYSTEM SEEDED                             ║");
    println!("╚══════════════════════════════════════════════════════════════╝");
    println!();
    println!("  Name          : {}", system.name);
    println!("  Database ID   : {}", system_id);
    println!("  Status        : {}", args.status);
    println!("  Database      : {}", args.db);
    println!();

    // Star details
    let binary_note = if system.star.is_binary {
        format!("  [binary — companion {:.3} M☉]", system.star.companion_mass_solar)
    } else {
        String::new()
    };
    println!("Star:");
    println!(
        "  Type          : {} ({}){}",
        system.star.spectral_symbol, system.star.spectral_name, binary_note
    );
    println!("  Temperature   : {} K", system.star.temperature_kelvin);
    println!("  Mass          : {} M☉", system.star.mass_solar);
    println!("  Metallicity   : {:.3}", system.star.metallicity);
    println!("  Orbital slots : {}", system.star.orbital_slots);
    println!(
        "  Habitable zone: {:.3}–{:.3} AU",
        system.star.habitable_zone_inner_au, system.star.habitable_zone_outer_au
    );
    println!();

    // Galactic position
    println!("Position:");
    println!(
        "  x={:.4} ly   y={:.4} ly   z={:.4} ly",
        system.position.x, system.position.y, system.position.z
    );
    println!(
        "  radius={:.4} ly   arm_index={}",
        system.position.radius, system.position.arm_index
    );
    println!();

    // Scores
    println!("Scores:");
    println!("  Habitability  : {}/100", scores.habitability);
    println!("  Resources     : {}/100", scores.resources);
    println!("  Strategic     : {}/100", scores.strategic);
    println!("  Overall       : {}/100  {}", scores.overall, scores.label);
    println!();

    // Notable resources
    if notable.is_empty() {
        println!("Notable resources: (none above rarity-7 threshold)");
    } else {
        println!("Notable resources ({}):", notable.len());
        for nr in &notable {
            println!(
                "  • {} (element_id={})  on {}",
                nr.element_name, nr.element_id, nr.body_description
            );
        }
    }
    println!();

    // Planet summary
    println!("Planets ({} orbital slots):", system.star.orbital_slots);
    for p in &system.planets {
        println!(
            "  [{:>2}] {:<16}  hab={:>3}/255  temp={:>7.1} K  orb={:.3} AU  moons={}",
            p.orbital_index,
            format!("{:?}", p.body_type),
            p.habitability_score,
            p.surface_temp_avg,
            p.orbital_radius_au,
            p.moons.len(),
        );
    }
    println!();

    // Reconstruction inputs (for audit / future reconstruction)
    println!("Reconstruction inputs:");
    println!("  entropy_pool : {}", hex::encode(&system.entropy_pool));
    println!("  node_pubkey  : {}", hex::encode(&system.node_pubkey));
    println!("  nonce        : {}", hex::encode(&system.nonce));
    println!();
    println!("✓ System \"{}\" stored as row id={} (status={}).", system.name, system_id, args.status);
}
