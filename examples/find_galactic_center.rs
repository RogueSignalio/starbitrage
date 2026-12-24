//! # find_galactic_center
//!
//! Brute-force star system generator that hunts for the ideal Galactic Center
//! bootstrap node — a high-scoring, resource-rich, habitable, fallow system
//! physically located very close to the galactic origin (0, 0, 0).
//!
//! ## Usage
//!
//! ```
//! cargo run --release --example find_galactic_center -- [OPTIONS]
//! ```
//!
//! ## Options
//!
//! ```
//! --radius <ly>       Max galactic radius from origin  [default: 500.0]
//! --overall <score>   Min overall score                [default: 85]
//! --resources <score> Min resources score              [default: 75]
//! --habitability <s>  Min habitability score           [default: 70]
//! --strategic <score> Min strategic score              [default: 60]
//! --count <n>         How many qualifying candidates to find [default: 10]
//! --max-iter <n>      Hard cap on iterations           [default: 1_000_000]
//! ```

use std::time::Instant;

use clap::Parser;

use starbitrage::display::format_system_full;
use starbitrage::genesis::{generate_system, System};
use starbitrage::scoring::{detect_notable_resources, score_system, SystemScores};

// ─────────────────────────────────────────────────────────────────────────────
// CLI args
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Parser, Debug)]
#[command(
    name = "find_galactic_center",
    about = "Brute-force hunt for the perfect Galactic Center bootstrap node"
)]
struct Args {
    /// Maximum galactic radius from origin (light-years)
    #[arg(long, default_value_t = 500.0)]
    radius: f64,

    /// Minimum overall score (0–100)
    #[arg(long, default_value_t = 85)]
    overall: u8,

    /// Minimum resources score (0–100)
    #[arg(long, default_value_t = 75)]
    resources: u8,

    /// Minimum habitability score (0–100)
    #[arg(long, default_value_t = 70)]
    habitability: u8,

    /// Minimum strategic score (0–100)
    #[arg(long, default_value_t = 60)]
    strategic: u8,

    /// Number of qualifying candidates to collect before stopping
    #[arg(long, default_value_t = 10)]
    count: usize,

    /// Hard cap on total iterations
    #[arg(long, default_value_t = 1_000_000)]
    max_iter: u64,
}

// ─────────────────────────────────────────────────────────────────────────────
// Candidate record
// ─────────────────────────────────────────────────────────────────────────────

struct Candidate {
    system: System,
    scores: SystemScores,
}

// ─────────────────────────────────────────────────────────────────────────────
// Helpers
// ─────────────────────────────────────────────────────────────────────────────

/// True if the system meets all thresholds.
fn qualifies(scores: &SystemScores, radius: f64, args: &Args) -> bool {
    radius < args.radius
        && scores.overall >= args.overall
        && scores.resources >= args.resources
        && scores.habitability >= args.habitability
        && scores.strategic >= args.strategic
}

/// Insert into the top-N list (sorted descending by overall score, capped at 10).
fn insert_top(top: &mut Vec<Candidate>, candidate: Candidate, cap: usize) {
    top.push(candidate);
    top.sort_by(|a, b| b.scores.overall.cmp(&a.scores.overall));
    top.truncate(cap);
}

/// Print a compact one-liner about the current best candidate.
fn print_best_short(best: &Candidate) {
    let s = &best.system;
    println!(
        "    best so far: overall={}/100 [{} hab={} res={} str={}]  radius={:.1} ly  star={}",
        best.scores.overall,
        best.scores.label,
        best.scores.habitability,
        best.scores.resources,
        best.scores.strategic,
        s.position.radius,
        s.star.spectral_symbol,
    );
}

/// Print the hex reconstruction block for a candidate.
fn print_reconstruction_hex(system: &System) {
    println!("  entropy_pool : {}", hex::encode(&system.entropy_pool));
    println!("  node_pubkey  : {}", hex::encode(&system.node_pubkey));
    println!("  nonce        : {}", hex::encode(&system.nonce));
}

/// Print notable resources for a system.
fn print_notable(system: &System) {
    let notable = detect_notable_resources(system);
    if notable.is_empty() {
        println!("  Notable resources: (none above rarity-7 threshold)");
    } else {
        println!("  Notable resources ({}):", notable.len());
        for nr in &notable {
            println!("    • {} (id={})  on {}", nr.element_name, nr.element_id, nr.body_description);
        }
    }
}

/// Print planet summary rows.
fn print_planet_summary(system: &System) {
    println!("  Planet summary ({} orbital slots):", system.star.orbital_slots);
    for p in &system.planets {
        println!(
            "    [{:>2}] {:<16}  hab={:>3}/255  temp={:>7.1} K  orb={:.2} AU  moons={}",
            p.orbital_index,
            format!("{:?}", p.body_type),
            p.habitability_score,
            p.surface_temp_avg,
            p.orbital_radius_au,
            p.moons.len(),
        );
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Main
// ─────────────────────────────────────────────────────────────────────────────

fn main() {
    let args = Args::parse();

    println!("╔══════════════════════════════════════════════════════════════╗");
    println!("║         GALACTIC CENTER BOOTSTRAP NODE FINDER               ║");
    println!("╚══════════════════════════════════════════════════════════════╝");
    println!();
    println!("Thresholds:");
    println!("  radius       < {:.0} ly from origin", args.radius);
    println!("  overall      ≥ {}/100", args.overall);
    println!("  resources    ≥ {}/100", args.resources);
    println!("  habitability ≥ {}/100", args.habitability);
    println!("  strategic    ≥ {}/100", args.strategic);
    println!("  target count  = {} qualifying candidates", args.count);
    println!("  max iterations= {}", args.max_iter);
    println!();
    println!("Searching … (progress every 10,000 iterations)");
    println!();

    let start = Instant::now();

    // Top-10 candidates by overall score (across ALL center-zone systems).
    let mut top_candidates: Vec<Candidate> = Vec::with_capacity(11);
    // Quick-exit list: first `args.count` qualifying candidates found.
    let mut qualifying_count: usize = 0;

    let mut total_center_zone: u64 = 0; // radius < args.radius
    let mut total_qualified: u64 = 0;   // passed all thresholds

    for iteration in 1u64..=args.max_iter {
        let system = generate_system("candidate");
        let scores = score_system(&system);
        let radius = system.position.radius;

        // Progress report every 10,000 iterations
        if iteration % 10_000 == 0 {
            let elapsed = start.elapsed();
            println!(
                "[{:>8}]  elapsed={:.1}s  center-zone={} qualified={}",
                iteration,
                elapsed.as_secs_f64(),
                total_center_zone,
                total_qualified,
            );
            if let Some(best) = top_candidates.first() {
                print_best_short(best);
            } else {
                println!("    (no qualifying candidate yet)");
            }
            println!();
        }

        // Check center-zone first (cheap gate)
        if radius >= args.radius {
            continue;
        }
        total_center_zone += 1;

        // Check all score thresholds
        if !qualifies(&scores, radius, &args) {
            continue;
        }
        total_qualified += 1;
        qualifying_count += 1;

        println!(
            "  ✓ Qualifying #{:>3} found at iteration {:>8}  overall={}/100  radius={:.1} ly",
            qualifying_count, iteration, scores.overall, radius
        );

        // Track top 10 by overall score
        let candidate = Candidate { system, scores };
        insert_top(&mut top_candidates, candidate, 10);

        // Stop when we have enough qualifying candidates
        if qualifying_count >= args.count {
            println!();
            println!(
                "  ✓ Collected {} qualifying candidates — stopping early.",
                args.count
            );
            break;
        }
    }

    let elapsed = start.elapsed();

    // ── Summary ───────────────────────────────────────────────────────────────
    println!();
    println!("════════════════════════════════════════════════════════════════");
    println!("SEARCH COMPLETE");
    println!("════════════════════════════════════════════════════════════════");
    println!(
        "  Total iterations  : {}",
        {
            // Recompute — we may have exited early
            // (just report what we know from qualifying_count + iteration loop)
            // We use the loop counter from the last progress print as an approximation;
            // for the exact count we'd need to capture the break point.
            // Print a note instead.
            "see last progress line above"
        }
    );
    println!("  Systems in center zone (<{:.0} ly): {}", args.radius, total_center_zone);
    println!("  Qualifying systems    : {}", total_qualified);
    println!("  Elapsed time          : {:.2}s", elapsed.as_secs_f64());
    println!();

    if top_candidates.is_empty() {
        println!("No qualifying systems found. Try relaxing the thresholds or increasing --max-iter.");
        return;
    }

    // ── Top-5 full detail ─────────────────────────────────────────────────────
    let display_count = top_candidates.len().min(5);
    println!("TOP {} CANDIDATES (by overall score):", display_count);
    println!("════════════════════════════════════════════════════════════════");

    for (rank, candidate) in top_candidates.iter().take(display_count).enumerate() {
        let s = &candidate.system;
        let sc = &candidate.scores;

        println!();
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!("RANK #{} — Overall {}/100  [{}]", rank + 1, sc.overall, sc.label);
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

        // Scores
        println!("Scores:");
        println!(
            "  habitability={}/100  resources={}/100  strategic={}/100  overall={}/100",
            sc.habitability, sc.resources, sc.strategic, sc.overall
        );
        println!("  rating: {}", sc.label);

        // Position
        println!("Position:");
        println!(
            "  x={:.2} ly  y={:.2} ly  z={:.2} ly",
            s.position.x, s.position.y, s.position.z
        );
        println!(
            "  radius={:.2} ly  arm_index={}",
            s.position.radius, s.position.arm_index
        );

        // Star
        println!("Star:");
        println!(
            "  type={} ({})  temp={} K  mass={} M☉",
            s.star.spectral_symbol, s.star.spectral_name,
            s.star.temperature_kelvin, s.star.mass_solar
        );
        println!(
            "  orbital_slots={}  habitable_zone={:.3}–{:.3} AU",
            s.star.orbital_slots,
            s.star.habitable_zone_inner_au,
            s.star.habitable_zone_outer_au
        );

        // Notable resources
        print_notable(s);

        // Planet summary
        print_planet_summary(s);

        // Reconstruction hex
        println!("Reconstruction keys:");
        print_reconstruction_hex(s);

        // Full display via display module
        println!();
        println!("─── Full system display (format_system_full) ───");
        print!("{}", format_system_full(s));
    }

    println!();
    println!("════════════════════════════════════════════════════════════════");
    println!("Search finished. Use the entropy_pool + node_pubkey + nonce");
    println!("hex values above with generate_system_from_inputs() to");
    println!("reconstruct the chosen system deterministically.");
    println!("════════════════════════════════════════════════════════════════");
}
