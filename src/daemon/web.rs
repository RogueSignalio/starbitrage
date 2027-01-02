//! Read-only HTTP + WebSocket visualizer server (issue #16 / AC1+AC2+AC4+AC8,
//! SE Run #1692 Chunk 3).
//!
//! # Security boundary
//!
//! STRICTLY READ-ONLY: only `GET` (and `OPTIONS` preflight when
//! `cors_origins` is non-empty) routes exist.  Zero `POST`/`PUT`/`DELETE`
//! routes — axum's method router answers `405 Method Not Allowed` for a
//! matched path with a non-registered method (TC-016-027).  Zero access to
//! `NodeIdentity` secret bytes, the keystore, or admin RPCs.  `PeerId`s,
//! IP multiaddrs, relay counts, and peer-capacity metrics are NEVER
//! serialized in any `/api/v1/*` or `/ws/v1/events` payload (Ruling 2A /
//! AC8 / TC-016-034).
//!
//! # Wiring
//!
//! `spawn_server` returns a `WebHandle` carrying the probe command channel.
//! `sbd`'s event loop drains [`ClockProbeCmd`]s from the matching receiver
//! in a `tokio::select!` arm and executes REAL `t0..t3` P2P
//! `/starbitrage/system` probes (local fast-path / direct `>= 1.1.0` /
//! bounded 1-hop mutual-peer forwarding), answering each command's one-shot
//! reply channel.  On-demand `/api/v1/systems/:id/clock` requests (behind a
//! 5 s per-system coalescing window) and the shared 30 s periodic probe for
//! any `system_id` watched by `>= 1` WebSocket client both ride that path
//! (TC-016-026 / TC-016-028).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Json;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::daemon::config::WebConfig;
use crate::daemon::galaxy::{GalaxyEventBus, GalaxyUiEvent};

/// Galaxy shape constants shared by `/api/v1/meta` and the frontend
/// (Step 2 §5.2; must match `src/genesis/coordinates.rs`).
const META_GALAXY_RADIUS_LY: f64 = 50_000.0;
const META_GALAXY_ARMS: u64 = 4;
const META_GALAXY_PITCH_DEG: f64 = 12.0;
const META_CORE_BULGE_LY: f64 = 3_000.0;
const META_DISK_THICKNESS_LY: f64 = 1_000.0;
const META_ARM_WIDTH_LY: f64 = 3_000.0;
const META_ORIGIN_LANDMARK: &str = "Supermassive Black Hole";

/// Server-side per-system clock-probe cache coalescing window (TC-016-026
/// step 4: concurrent `/clock` requests share one outbound P2P probe).
pub const CLOCK_PROBE_COALESCE: Duration = Duration::from_secs(5);

/// Period between the shared per-watched-system periodic liveness probes.
pub const WATCHED_SYSTEM_PROBE_INTERVAL: Duration = Duration::from_secs(30);

/// Maximum inbound WebSocket message size (TC-016-028 step 4: oversized
/// frames are rejected/closed cleanly per client — never a panic, never a
/// disruption of sibling clients).
pub const WS_MAX_MESSAGE_SIZE: usize = 16 * 1024;

// =============================================================================
// Probe command plumbing
// =============================================================================

/// The one-shot answer to a [`ClockProbeCmd`] — the payload shape of
/// `/api/v1/systems/:system_id/clock` (TC-016-026).
#[derive(Debug, Clone)]
pub struct ClockProbeAnswer {
    pub online: bool,
    pub host_unix_ms: Option<i64>,
    pub rtt_ms: Option<u64>,
    pub clock_offset_ms: i64,
    pub checked_at_ms: i64,
}

/// A command from the web server to the daemon event loop: probe
/// `system_id`'s hosting node over the REAL P2P `/starbitrage/system`
/// protocol and answer on `reply`.
#[derive(Debug)]
pub struct ClockProbeCmd {
    pub system_id: String,
    pub reply: oneshot::Sender<ClockProbeAnswer>,
}

// =============================================================================
// Shared state
// =============================================================================

/// Shared web-server state.
pub struct WebState {
    /// The daemon's SQLite database (systems + discovered_systems).
    pub db: Arc<std::sync::Mutex<rusqlite::Connection>>,
    /// The galaxy event bus (the SAME sender the daemon event loop holds):
    /// WS clients subscribe to a receiver of this broadcast channel.
    pub galaxy_events: GalaxyEventBus,
    /// Outbound probe command channel drained by the daemon event loop.
    pub probe_tx: mpsc::UnboundedSender<ClockProbeCmd>,
    /// `web/*` CORS allowlist (from `Config.web.cors_origins`).
    pub cors_origins: Vec<String>,
    /// #32 (SE Run #1715): the local daemon's libp2p `PeerId`.  Rows whose
    /// `host_peer_id` equals this value are hosted by THIS daemon and
    /// therefore resolve `online: Some(true)` regardless of probe state —
    /// defense-in-depth so the local node's own systems are never rendered
    /// as offline or unprobed anomalies even before the startup liveness
    /// stamp lands (TC-032-002).
    ///
    /// STRICTLY server-side: this field is NEVER serialized into any
    /// `/api/v1/*` or WS JSON payload (zero-plumbing rule, TC-016-034) —
    /// it is only COMPARED against stored `host_peer_id` values.
    pub local_peer_id: String,
    /// Watched-system bookkeeping (WS subscription coalescing,
    /// TC-016-028): system_id -> (refcount, generation).
    ///
    /// WHY per-system generation (Blocker #5 fix): a single process-wide
    /// counter let unsubscribing system_B terminate system_A's active
    /// 30 s periodic probe.  Each system carries its OWN generation so a
    /// stale task for one system can never cancel another's.
    watched: std::sync::Mutex<HashMap<String, (usize, u64)>>,
    /// Per-system single-flight probe locks (TC-016-026 step 4).
    probe_locks: std::sync::Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// Per-system latest answer + settle time (the 5 s coalescing window).
    probe_cache: std::sync::Mutex<HashMap<String, (Instant, ClockProbeAnswer)>>,
}

impl WebState {
    /// Increment the watch refcount for `system_id`; returns `true` when
    /// this call transitions it 0 -> 1 (the caller spawns the shared
    /// periodic probe task for THIS system only).
    fn watch_inc(&self, system_id: &str) -> bool {
        let mut watched = self.watched.lock().expect("watched lock");
        let (count, generation) = watched
            .entry(system_id.to_string())
            .or_insert((0, 0));
        *count += 1;
        if *count == 1 {
            // New watch: bump THIS system's generation so any stale task
            // for the same id exits.
            *generation += 1;
        }
        *count == 1
    }

    /// Decrement the watch refcount; returns `true` when it hit 0 (the
    /// caller stops the shared periodic probe task — ONLY this system's;
    /// other systems' generations are untouched).
    fn watch_dec(&self, system_id: &str) -> bool {
        let mut watched = self.watched.lock().expect("watched lock");
        match watched.get_mut(system_id) {
            Some((count, _)) => {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    watched.remove(system_id);
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    /// Current watch refcount (tests + the periodic task's stop check).
    fn watch_count(&self, system_id: &str) -> usize {
        self.watched
            .lock()
            .expect("watched lock")
            .get(system_id)
            .map(|(count, _)| *count)
            .unwrap_or(0)
    }

    /// The generation snapshot a freshly spawned periodic task compares
    /// against (per-system, Blocker #5).
    fn watch_generation_of(&self, system_id: &str) -> u64 {
        self.watched
            .lock()
            .expect("watched lock")
            .get(system_id)
            .map(|(_, generation)| *generation)
            .unwrap_or(0)
    }

    /// Bump THIS system's watch generation (a stale periodic task for this
    /// system compares and exits; other systems are never affected).
    fn bump_watch_generation(&self, system_id: &str) {
        let mut watched = self.watched.lock().expect("watched lock");
        if let Some((_, generation)) = watched.get_mut(system_id) {
            *generation += 1;
        }
    }

    /// The per-system single-flight async lock (clone the Arc, drop the
    /// std lock, then await).
    fn probe_lock(&self, system_id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.probe_locks.lock().expect("probe locks lock");
        locks
            .entry(system_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn cached_probe(&self, system_id: &str) -> Option<ClockProbeAnswer> {
        let cache = self.probe_cache.lock().expect("probe cache lock");
        cache
            .get(system_id)
            .filter(|(at, _)| at.elapsed() < CLOCK_PROBE_COALESCE)
            .map(|(_, answer)| answer.clone())
    }

    fn store_probe(&self, system_id: &str, answer: ClockProbeAnswer) {
        self.probe_cache
            .lock()
            .expect("probe cache lock")
            .insert(system_id.to_string(), (Instant::now(), answer));
    }
}

// =============================================================================
// Static scaffold assets (include_bytes! — served from an empty cwd)
// =============================================================================

/// WHY `concat!(env!("CARGO_MANIFEST_DIR"), ...)`: the packager includes
/// `web/` in the crate tarball (no `include`/`exclude` filters on the root
/// manifest), so the embedded bytes resolve identically from a workspace
/// checkout AND a packaged crate tarball (tc_112_004).
macro_rules! web_asset {
    ($file:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/web/", $file))
    };
}

const INDEX_HTML: &[u8] = web_asset!("index.html");
const GALAXY_HTML: &[u8] = web_asset!("galaxy.html");
const LANDING_JS: &[u8] = web_asset!("landing.js");
const STYLES_CSS: &[u8] = web_asset!("styles.css");
const APP_JS: &[u8] = web_asset!("app.js");
const MATH_JS: &[u8] = web_asset!("math.js");
const FAVICON_SVG: &[u8] = web_asset!("favicon.svg");

/// Exact MIME types (TC-016-025): matches the staging E2E script's
/// `Content-Type` assertions verbatim.
fn asset_response(name: &str) -> Response {
    let (bytes, content_type, no_cache): (&[u8], &str, bool) = match name {
        "index.html" => (INDEX_HTML, "text/html; charset=utf-8", true),
        // #29 (SE Run #1715): the dedicated 4-tier visualizer route + the
        // shared landing-page controller.  HTML routes are no-cache so a
        // cached shell can never pin an outdated asset set across releases
        // (TC-029-004).
        "galaxy.html" => (GALAXY_HTML, "text/html; charset=utf-8", true),
        "landing.js" => (LANDING_JS, "application/javascript; charset=utf-8", false),
        "styles.css" => (STYLES_CSS, "text/css; charset=utf-8", false),
        "app.js" => (APP_JS, "application/javascript; charset=utf-8", false),
        "math.js" => (MATH_JS, "application/javascript; charset=utf-8", false),
        "favicon.svg" => (FAVICON_SVG, "image/svg+xml", false),
        // Fixed allowlist miss: `name` is only ever COMPARED, never joined
        // onto a filesystem path, so traversal strings cannot escape the
        // embedded set (TC-016-025 adversarial paths).
        _ => return (StatusCode::NOT_FOUND, "not found").into_response(),
    };
    let mut resp = Response::new(bytes.to_vec().into());
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type),
    );
    if no_cache {
        // `GET /` (and the index asset) carry no-cache so the scaffold never
        // pins an outdated visualizer (TC-016-025).
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
    }
    resp
}

// =============================================================================
// API projections
// =============================================================================

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Strict `system_id` shape: exactly 32 lowercase hex chars
/// (`^[0-9a-f]{32}$`, TC-016-027).  Rejects SQLi/traversal/uppercase/short
/// shapes before any storage touch.
fn is_valid_system_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `/api/v1/meta` payload (Step 2 §5.2).  `version` uses
/// `env!("CARGO_PKG_VERSION")` so it follows the workspace version bump
/// automatically (SE Run #1692 Chunk 3 instruction).
#[derive(Serialize)]
struct MetaResponse {
    version: &'static str,
    galaxy: MetaGalaxy,
    server_unix_ms: i64,
    committed_system_count: i64,
}

#[derive(Serialize)]
struct MetaGalaxy {
    radius_ly: f64,
    arms: u64,
    pitch_deg: f64,
    core_bulge_ly: f64,
    disk_thickness_ly: f64,
    arm_width_ly: f64,
    origin_landmark: &'static str,
}

async fn api_meta(State(state): State<Arc<WebState>>) -> Json<MetaResponse> {
    // Count of verified committed systems in the local catalog.
    let committed = match state.db.lock() {
        Ok(conn) => crate::daemon::galaxy::count_discovered_systems(&conn).unwrap_or(0),
        Err(_) => 0,
    };
    Json(MetaResponse {
        version: env!("CARGO_PKG_VERSION"),
        galaxy: MetaGalaxy {
            radius_ly: META_GALAXY_RADIUS_LY,
            arms: META_GALAXY_ARMS,
            pitch_deg: META_GALAXY_PITCH_DEG,
            core_bulge_ly: META_CORE_BULGE_LY,
            disk_thickness_ly: META_DISK_THICKNESS_LY,
            arm_width_ly: META_ARM_WIDTH_LY,
            origin_landmark: META_ORIGIN_LANDMARK,
        },
        server_unix_ms: now_unix_ms(),
        committed_system_count: committed,
    })
}

/// `/api/v1/galaxy` row projection — zero P2P plumbing (AC8 / TC-016-034):
/// no `host_peer_id`, no `PeerId`, no multiaddrs, no relay/capacity fields.
#[derive(Serialize)]
struct GalaxyRow {
    system_id: String,
    name: String,
    status: String,
    spectral_class: String,
    spectral_name: String,
    subclass: u8,
    temperature_kelvin: u32,
    luminosity_solar: f64,
    is_binary: bool,
    orbital_slots: u64,
    /// Object form (Step 2 §5.2 / TC-016-026): x, y, z, arm_index, radius.
    position: GalaxyRowPosition,
    /// Object form (Step 2 §5.2): habitability, resources, strategic,
    /// overall, label.
    scores: GalaxyRowScores,
    cert_strength: String,
    /// #33 (SE Run #1715): 3-state liveness — `true` (probed/known online),
    /// `false` (probed offline), `null` (never probed).  Serialized as an
    /// explicit JSON `null` (NEVER skipped): the frontend distinguishes
    /// "unprobed" from "offline anomaly" strictly (TC-032-003).
    online: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen_online_at: Option<i64>,
    created_at: i64,
}

/// Resolve a stored row's 3-state liveness for API projection (#32/#33).
///
/// * Inputs: `is_local` — the row is hosted by THIS daemon
///   (`host_peer_id == state.local_peer_id`); `last_seen_online_at` /
///   `last_probed_at` — the stored liveness columns.
/// * Returns: `Some(true)` when locally hosted or last seen online;
///   `Some(false)` when probed but never seen online; `None` when never
///   probed (the strict epistemic "unknown" state).
/// * Side effects: none (pure).
fn resolve_online_state(
    is_local: bool,
    last_seen_online_at: Option<i64>,
    last_probed_at: Option<i64>,
) -> Option<bool> {
    if is_local || last_seen_online_at.is_some() {
        Some(true)
    } else if last_probed_at.is_some() {
        Some(false)
    } else {
        None
    }
}

/// Position sub-object (Step 2 §5.2 verbatim — arm_index included).
#[derive(Serialize)]
struct GalaxyRowPosition {
    x: f64,
    y: f64,
    z: f64,
    arm_index: i64,
    radius: f64,
}

/// Scores sub-object (Step 2 §5.2 verbatim — label included).
#[derive(Serialize)]
struct GalaxyRowScores {
    habitability: u8,
    resources: u8,
    strategic: u8,
    overall: u8,
    label: &'static str,
}

/// `/api/v1/galaxy` wrapper (Step 2 §5.2 / TC-V0100-E2E-03):
/// `{ "server_unix_ms": i64, "systems": [GalaxyRow] }`.
#[derive(Serialize)]
struct GalaxyResponse {
    server_unix_ms: i64,
    systems: Vec<GalaxyRow>,
}

async fn api_galaxy(State(state): State<Arc<WebState>>) -> Json<GalaxyResponse> {
    // `candidate`/`discarded` rolls are absent by construction: only
    // verified committed systems are ever announced or upserted (Ruling 4A).
    let mut rows: Vec<GalaxyRow> = Vec::new();
    if let Ok(conn) = state.db.lock() {
        let announcements = crate::daemon::galaxy::catalog_announcements(&conn)
            .unwrap_or_default();
        for ann in announcements {
            // Reconstruct scores/star fields deterministically from the
            // genome pair (all pure functions, §2.2).
            let star = crate::genesis::star::parse_star(&ann.star_genome);
            let record = crate::daemon::galaxy::DiscoveredSystemRecord::from_verified_announcement(
                &ann,
                "weak",
                now_unix_ms() / 1000,
            );
            let position = match record {
                Ok(r) => GalaxyRowPosition {
                    x: r.x,
                    y: r.y,
                    z: r.z,
                    arm_index: r.arm_index,
                    radius: r.galactic_radius,
                },
                Err(_) => GalaxyRowPosition {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    arm_index: 0,
                    radius: 0.0,
                },
            };
            let scores = crate::genesis::reconstruct_system_from_genome(
                &ann.name,
                &ann.star_genome,
                &ann.genesis_pubkey,
            )
            .map(|sys| crate::scoring::score_system(&sys))
            .unwrap_or_else(|_| crate::scoring::score_system(&empty_system()));
            let system_id = ann.system_id.clone();
            let stored = crate::daemon::galaxy::load_discovered_system(&conn, &system_id)
                .ok()
                .flatten();
            let last_seen = stored.as_ref().and_then(|r| r.last_seen_online_at);
            let last_probed = stored.as_ref().and_then(|r| r.last_probed_at);
            // #32: rows hosted by THIS daemon are online by definition
            // (defense-in-depth — the startup stamp usually already
            // proves it; this covers the pre-stamp race, TC-032-002).
            let is_local = stored
                .as_ref()
                .map(|r| r.host_peer_id == state.local_peer_id)
                .unwrap_or(false);
            let online = resolve_online_state(is_local, last_seen, last_probed);
            let cert_strength = stored
                .as_ref()
                .map(|r| r.cert_strength.clone())
                .unwrap_or_else(|| "unknown".to_string());
            rows.push(GalaxyRow {
                system_id,
                name: ann.name.clone(),
                status: ann.status.clone(),
                spectral_class: star.spectral_symbol.clone(),
                spectral_name: star.spectral_name.clone(),
                subclass: star.subclass,
                temperature_kelvin: star.temperature_kelvin,
                luminosity_solar: star.luminosity_solar,
                is_binary: star.is_binary,
                orbital_slots: star.orbital_slots as u64,
                position,
                scores: GalaxyRowScores {
                    habitability: scores.habitability,
                    resources: scores.resources,
                    strategic: scores.strategic,
                    overall: scores.overall,
                    label: scores.label,
                },
                cert_strength,
                online,
                last_seen_online_at: last_seen,
                // #30: catalog_announcements now restores the SIGNED
                // origin commit time verbatim (no more discovery-time
                // proxy).
                created_at: ann.created_at,
            });
        }
    }
    Json(GalaxyResponse {
        server_unix_ms: now_unix_ms(),
        systems: rows,
    })
}

/// A minimal empty system for score fallback (reconstruction failure only).
fn empty_system() -> crate::genesis::System {
    crate::genesis::generate_system_from_inputs("", &[], &[0u8; 32], &[])
}

/// `/api/v1/systems/{system_id}` (TC-016-026 step 3): strict format
/// validation, then full deterministic reconstruction with derivative
/// names + scores + liveness.
async fn api_system(
    State(state): State<Arc<WebState>>,
    Path(system_id): Path<String>,
) -> Response {
    if !is_valid_system_id(&system_id) {
        // 400 on invalid format / SQLi / traversal (TC-016-027).
        return (StatusCode::BAD_REQUEST, "invalid system_id format").into_response();
    }
    let conn = match state.db.lock() {
        Ok(conn) => conn,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "storage").into_response(),
    };
    let record = match crate::daemon::galaxy::load_discovered_system(&conn, &system_id) {
        Ok(Some(record)) => record,
        Ok(None) => {
            // Valid 32-hex shape but unknown to this node (TC-016-027).
            return (StatusCode::NOT_FOUND, "system not known").into_response();
        }
        Err(e) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("storage: {e}"))
                .into_response()
        }
    };
    let system = match crate::genesis::reconstruct_system_from_genome(
        &record.name,
        &record.star_genome,
        &record.genesis_pubkey,
    ) {
        Ok(system) => system,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("reconstruction failed: {e}"),
            )
                .into_response()
        }
    };
    let scores = crate::scoring::score_system(&system);
    let names = crate::naming::generate_derivative_names(&record.name, &system, None, None);
    // #32 (SE Run #1715): a system hosted by THIS daemon is online by
    // definition — the `local_peer_id` defense-in-depth rule resolves it
    // `Some(true)` even before the startup liveness stamp lands (and
    // `probed: true` for the same reason, TC-032-002).
    let is_local = record.host_peer_id == state.local_peer_id;
    let online =
        resolve_online_state(is_local, record.last_seen_online_at, record.last_probed_at);
    let probed = record.last_probed_at.is_some() || is_local;
    // Blocker #3 fix (AC5 / TC-016-026): genesis_lineage carries the
    // cert strength, commit time, and the resolved provider star systems
    // (provider_pubkeys -> known host coordinates) so the browser can
    // render ceremony beams without any P2P plumbing.
    let genesis_lineage = {
        // The stored legitimacy proof names the providers.
        let proof_providers: Vec<Vec<u8>> = match &record.certificate_json {
            // WHY re-derive from the stored record: the DiscoveredSystemRecord
            // already loaded provider_pubkeys_json at load time.
            _ => serde_json::from_str::<Vec<String>>(&record.provider_pubkeys_json)
                .unwrap_or_default()
                .iter()
                .filter_map(|hex_pk| hex::decode(hex_pk).ok())
                .collect(),
        };
        let provider_systems = crate::daemon::galaxy::provider_system_positions(
            &conn,
            &proof_providers,
        )
        .unwrap_or_default()
        .into_iter()
        .map(|p| serde_json::json!({
            "system_id": p.system_id,
            "name": p.name,
            "position": p.position,
        }))
        .collect::<Vec<_>>();
        serde_json::json!({
            "cert_strength": record.cert_strength,
            // #30 (SE Run #1715): the authoritative SIGNED commit time —
            // `origin_created_at` (preserved verbatim by the v8 schema),
            // never the local discovery-time proxy.
            "created_at": record.origin_created_at,
            "provider_systems": provider_systems,
        })
    };
    let payload = serde_json::json!({
        "system_id": record.system_id,
        "name": record.name,
        "status": record.status,
        "star": star_json(&system),
        "planets": planets_json(&system),
        "scores": {
            "habitability": scores.habitability,
            "resources": scores.resources,
            "strategic": scores.strategic,
            "overall": scores.overall,
            "label": scores.label,
        },
        "genesis_lineage": genesis_lineage,
        "derivative_names": names_json(&names),
        // #32/#33 (SE Run #1715): the 3-state liveness projection —
        // `online` is `true` / `false` / `null` (null = never probed,
        // NEVER conflated with offline), `probed` distinguishes a local
        // system (probed by definition) from an unprobed remote.
        "liveness": {
            "online": online,
            "probed": probed,
            "last_seen_online_at": record.last_seen_online_at,
            "last_probed_at": record.last_probed_at,
        },
    });
    Json(payload).into_response()
}

/// `/api/v1/systems/{system_id}/clock` (TC-016-026 step 4): on-demand REAL
/// P2P probe behind a 5 s per-system coalescing window (concurrent requests
/// share one probe / one reply).
async fn api_system_clock(
    State(state): State<Arc<WebState>>,
    Path(system_id): Path<String>,
) -> Response {
    if !is_valid_system_id(&system_id) {
        return (StatusCode::BAD_REQUEST, "invalid system_id format").into_response();
    }
    match probe_coalesced(&state, &system_id).await {
        Ok(answer) => Json(serde_json::json!({
            "system_id": system_id,
            "online": answer.online,
            "server_unix_ms": now_unix_ms(),
            "host_unix_ms": answer.host_unix_ms,
            "rtt_ms": answer.rtt_ms,
            "clock_offset_ms": answer.clock_offset_ms,
            "checked_at_ms": answer.checked_at_ms,
        }))
        .into_response(),
        Err(status) => (status, "probe unavailable").into_response(),
    }
}

/// Per-system single-flight probe (TC-016-026 step 4).
///
/// * Fresh cached answer (< 5 s old) → reused, zero new probes.
/// * In-flight probe for the system → concurrent callers queue on the
///   per-system async lock, then observe the just-settled fresh answer.
/// * Otherwise → issue ONE real probe via the daemon event loop.
async fn probe_coalesced(
    state: &Arc<WebState>,
    system_id: &str,
) -> std::result::Result<ClockProbeAnswer, StatusCode> {
    // Fast path: a fresh answer serves immediately.
    if let Some(answer) = state.cached_probe(system_id) {
        return Ok(answer);
    }
    // Single-flight: serialize per system (never globally).  The lock is an
    // async mutex — no std lock is ever held across an await.
    let lock = state.probe_lock(system_id);
    let _guard = lock.lock().await;
    // Re-check under the lock: the in-flight caller may have just settled.
    if let Some(answer) = state.cached_probe(system_id) {
        return Ok(answer);
    }
    // Issue the real probe through the daemon event loop.
    let (tx, rx) = oneshot::channel::<ClockProbeAnswer>();
    let cmd = ClockProbeCmd {
        system_id: system_id.to_string(),
        reply: tx,
    };
    state
        .probe_tx
        .send(cmd)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    // 5 s server-side backstop (Step 2 §5.2 / #16 Chunk 4 fix): a stalled
    // or un-answerable probe NEVER 504s the HTTP task — the endpoint always
    // returns 200 OK with `online: false` for an offline system (the
    // staging E2E asserts exactly that with `curl -fsS`).  The backstop
    // synthesizes the offline answer, stamps discovered_systems liveness
    // offline, and emits SystemOffline on a true -> false transition.
    // 503 SERVICE_UNAVAILABLE stays reserved for a CLOSED daemon channel.
    let answer = match tokio::time::timeout(Duration::from_secs(5), rx).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) | Err(_) => {
            let now_ms = now_unix_ms();
            // Stamp liveness offline + emit the transition event (the
            // daemon-side arms do the same on OutboundFailure/Unreachable).
            // R2-B3 fix: shared transition-only helper (web backstop).
            if let Ok(conn) = state.db.lock() {
                let _ = crate::daemon::galaxy::apply_liveness_transition(
                    &conn,
                    &state.galaxy_events,
                    system_id,
                    false,
                    now_ms,
                );
            }
            ClockProbeAnswer {
                online: false,
                host_unix_ms: None,
                rtt_ms: None,
                clock_offset_ms: 0,
                checked_at_ms: now_ms,
            }
        }
    };
    state.store_probe(system_id, answer.clone());
    Ok(answer)
}

// =============================================================================
// system detail JSON helpers (strictly in-universe payloads)
// =============================================================================

fn star_json(system: &crate::genesis::System) -> serde_json::Value {
    let s = &system.star;
    serde_json::json!({
        "spectral_class": s.spectral_symbol,
        "spectral_name": s.spectral_name,
        "subclass": s.subclass,
        "mass_solar": s.mass_solar,
        "luminosity_solar": s.luminosity_solar,
        "age_myr": s.age_myr,
        "metallicity": s.metallicity,
        "temperature_kelvin": s.temperature_kelvin,
        "is_binary": s.is_binary,
        "companion_mass_solar": s.companion_mass_solar,
        "orbital_slots": s.orbital_slots,
        "habitable_zone_inner_au": s.habitable_zone_inner_au,
        "habitable_zone_outer_au": s.habitable_zone_outer_au,
        "max_belts": s.max_belts,
    })
}

fn elements_json(elements: &[crate::physics::ElementPresence]) -> Vec<serde_json::Value> {
    elements
        .iter()
        .map(|e| {
            let elem = crate::physics::get_element(e.element_id);
            serde_json::json!({
                "element_id": e.element_id,
                "symbol": elem.map(|x| x.symbol).unwrap_or(""),
                "name": elem.map(|x| x.name).unwrap_or(""),
                // #16 Chunk 5 fix (Blocker #3): category + rarity per Step 2 §5.2.
                "category": elem.map(|x| x.category).unwrap_or(""),
                "rarity": elem.map(|x| x.rarity).unwrap_or(0),
                "present": e.present,
                "abundance": e.abundance,
                "abundance_label": crate::physics::abundance_label(e.abundance),
                "accessibility": e.accessibility,
                "accessibility_label": crate::physics::accessibility_label(e.accessibility),
                "isotope_variant": e.isotope_variant,
                "state": e.state,
            })
        })
        .collect()
}

/// Sub-orbital JSON entry (Blocker #3 fix): carries the AUTHORITATIVE
/// genome-derived lunar Keplerian orbital parameters (`physics::orbits`)
/// on `Moon` entries and Roche-zone ring band geometry on `RingSegment`
/// entries — using `moon_rank` / `ring_rank` exactly as `orbits.rs`
/// defines them (0-based among each body kind on the parent planet).
fn sub_orbital_json(
    planet: &crate::genesis::planet::Planet,
    m: &crate::genesis::moon::Moon,
) -> serde_json::Value {
    use crate::physics::orbits as orb;
    match m.body_type {
        crate::genesis::moon::SubOrbitalBodyType::Moon => {
            // moon_rank = 0-based index among Moon entries on this planet.
            let moon_rank = planet
                .moons
                .iter()
                .filter(|x| x.body_type == crate::genesis::moon::SubOrbitalBodyType::Moon)
                .take_while(|x| x.orbital_index != m.orbital_index || !std::ptr::eq(*x, m))
                .count() as u32;
            let a_m = orb::moon_semi_major_axis_rp(&m.raw_genome, moon_rank);
            let e_m = orb::moon_eccentricity(&m.raw_genome);
            let m0 = orb::moon_epoch_mean_anomaly(&m.raw_genome);
            let omega = orb::moon_arg_of_periapsis(&m.raw_genome);
            let period_days =
                orb::moon_orbital_period_days(a_m, planet.radius_earth, planet.mass_earth);
            serde_json::json!({
                "orbital_index": m.orbital_index,
                "body_type": m.body_type.name(),
                "moon_rank": moon_rank,
                // Authoritative genome-derived lunar Keplerian elements (AC6).
                "a_m_rp": a_m,
                "e_m": e_m,
                "m0_rad": m0,
                "omega_rad": omega,
                "period_days": period_days,
                "mass_earth": m.mass_earth,
                "radius_earth": m.radius_earth,
                "tidally_locked": m.tidally_locked,
                "surface_temp_avg": m.surface_temp_avg,
                "tidal_heating": m.tidal_heating,
                "elements": elements_json(&m.elements),
            })
        }
        crate::genesis::moon::SubOrbitalBodyType::RingSegment => {
            // ring_rank = 0-based index among RingSegment entries on this planet.
            let ring_rank = planet
                .moons
                .iter()
                .filter(|x| x.body_type == crate::genesis::moon::SubOrbitalBodyType::RingSegment)
                .take_while(|x| x.orbital_index != m.orbital_index || !std::ptr::eq(*x, m))
                .count() as u32;
            let band = orb::ring_band_geometry(
                &m.raw_genome,
                ring_rank,
                planet.mass_earth,
                planet.radius_earth,
            );
            serde_json::json!({
                "orbital_index": m.orbital_index,
                "body_type": m.body_type.name(),
                "ring_rank": ring_rank,
                // Authoritative genome-derived Roche-zone band geometry (AC6).
                "r_inner_rp": band.inner_radius_rp,
                "r_outer_rp": band.outer_radius_rp,
                "tau": band.optical_depth,
                "inner_edge_period_days": band.inner_edge_period_days,
                "mass_earth": m.mass_earth,
                "radius_earth": m.radius_earth,
                "elements": elements_json(&m.elements),
            })
        }
    }
}

fn planets_json(system: &crate::genesis::System) -> Vec<serde_json::Value> {
    system
        .planets
        .iter()
        .map(|p| {
            serde_json::json!({
                "orbital_index": p.orbital_index,
                "body_type": p.body_type.name(),
                "orbital_radius_au": p.orbital_radius_au,
                "orbital_eccentricity": p.orbital_eccentricity,
                "orbital_period_days": p.orbital_period_days,
                // #16 (AC6): the genome-derived epoch phase angles for the
                // live orrery (Chunk 4 renders from these).
                "m0_rad": crate::physics::planet_epoch_mean_anomaly(&p.raw_genome),
                "omega_rad": crate::physics::planet_arg_of_periapsis(&p.raw_genome),
                "mass_earth": p.mass_earth,
                "radius_earth": p.radius_earth,
                "surface_gravity": p.surface_gravity,
                "rotation_period_hours": p.rotation_period_hours,
                "axial_tilt": p.axial_tilt,
                "surface_temp_avg": p.surface_temp_avg,
                "atmospheric_pressure": p.atmospheric_pressure,
                "habitability_score": p.habitability_score,
                "max_rings": p.max_rings,
                // Blocker #3 fix: every sub-orbital body carries its
                // authoritative orbital (Moon) or band (RingSegment)
                // parameters so the browser never fabricates geometry.
                "sub_orbital_bodies": p.moons.iter()
                    .map(|m| sub_orbital_json(p, m))
                    .collect::<Vec<_>>(),
                "elements": elements_json(&p.elements),
            })
        })
        .collect()
}

fn names_json(names: &HashMap<crate::naming::BodyId, String>) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for (key, value) in names.iter() {
        let key_str = match key {
            crate::naming::BodyId::Planet(i) => format!("planet:{i}"),
            crate::naming::BodyId::Moon(p, m) => format!("moon:{p}:{m}"),
        };
        out.insert(key_str, serde_json::Value::String(value.clone()));
    }
    serde_json::Value::Object(out)
}

// =============================================================================
// CORS middleware (explicit allowlist — no tower-http)
// =============================================================================

/// Apply the `cors_origins` allowlist to one response for `origin`.
///
/// * `[]` → never emit `Access-Control-Allow-Origin` (TC-016-027 config (a)).
/// * `["*"]` → emit `Access-Control-Allow-Origin: *` (config (c)).
/// * explicit origins → emit ACAO ONLY when `origin` matches exactly (config
///   (b)); non-matching origins get no header.
fn apply_cors(headers: &mut axum::http::HeaderMap, cors_origins: &[String], origin: Option<&str>) {
    if cors_origins.is_empty() {
        return;
    }
    if cors_origins.iter().any(|o| o == "*") {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        return;
    }
    if let Some(origin) = origin {
        if cors_origins.iter().any(|allowed| allowed == origin) {
            if let Ok(value) = HeaderValue::from_str(origin) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
            }
        }
    }
}

// =============================================================================
// Handlers
// =============================================================================

async fn index_handler() -> Response {
    asset_response("index.html")
}

/// #29 (SE Run #1715): the dedicated visualizer route (`/galaxy` and its
/// `/galaxy.html` alias serve the same embedded shell).
async fn galaxy_handler() -> Response {
    asset_response("galaxy.html")
}

/// #29 (SE Run #1715): the landing-page controller asset.
async fn landing_js_handler() -> Response {
    asset_response("landing.js")
}

async fn styles_handler() -> Response {
    asset_response("styles.css")
}

async fn app_js_handler() -> Response {
    asset_response("app.js")
}

async fn math_js_handler() -> Response {
    asset_response("math.js")
}

async fn favicon_handler() -> Response {
    asset_response("favicon.svg")
}

async fn assets_handler(Path(file): Path<String>) -> Response {
    asset_response(&file)
}

/// `OPTIONS` preflight: 204 No Content (CORS headers via the middleware).
async fn options_handler() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// Fallback: unknown paths answer 404.
async fn fallback_404() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

// =============================================================================
// Router + server
// =============================================================================

/// Build the visualizer router.  Every route is `GET`-only; non-GET methods
/// on any defined path answer `405 Method Not Allowed` (TC-016-027).
/// `OPTIONS` preflight routes are registered ONLY when `cors_origins` is
/// non-empty (Step 2 §5.2: same-origin deployments see plain 405s).
pub fn build_router(state: Arc<WebState>) -> axum::Router {
    let allow_preflight = !state.cors_origins.is_empty();
    let cors = state.cors_origins.clone();

    let mut root = get(index_handler);
    let mut index_alias = get(index_handler);
    let mut galaxy_page = get(galaxy_handler);
    let mut galaxy_alias = get(galaxy_handler);
    let mut landing_js = get(landing_js_handler);
    let mut styles = get(styles_handler);
    let mut app_js = get(app_js_handler);
    let mut math_js = get(math_js_handler);
    let mut favicon = get(favicon_handler);
    let mut assets = get(assets_handler);
    let mut meta = get(api_meta);
    let mut galaxy = get(api_galaxy);
    let mut system = get(api_system);
    let mut clock = get(api_system_clock);
    if allow_preflight {
        root = root.options(options_handler);
        index_alias = index_alias.options(options_handler);
        galaxy_page = galaxy_page.options(options_handler);
        galaxy_alias = galaxy_alias.options(options_handler);
        landing_js = landing_js.options(options_handler);
        styles = styles.options(options_handler);
        app_js = app_js.options(options_handler);
        math_js = math_js.options(options_handler);
        favicon = favicon.options(options_handler);
        assets = assets.options(options_handler);
        meta = meta.options(options_handler);
        galaxy = galaxy.options(options_handler);
        system = system.options(options_handler);
        clock = clock.options(options_handler);
    }

    let state_for_middleware = Arc::clone(&state);
    axum::Router::new()
        .route("/", root)
        // #29 (SE Run #1715): explicit aliases so both `sbd --web`
        // deployments and static-file servers work seamlessly; every new
        // route stays GET-only (mutations hit the 405 guard, TC-029-004).
        .route("/index.html", index_alias)
        .route("/galaxy", galaxy_page)
        .route("/galaxy.html", galaxy_alias)
        .route("/landing.js", landing_js)
        .route("/styles.css", styles)
        .route("/app.js", app_js)
        .route("/math.js", math_js)
        .route("/favicon.svg", favicon)
        .route("/assets/{file}", assets)
        .route("/api/v1/meta", meta)
        .route("/api/v1/galaxy", galaxy)
        .route("/api/v1/systems/{system_id}", system)
        .route("/api/v1/systems/{system_id}/clock", clock)
        .route("/ws/v1/events", get(ws_handler))
        .layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
            let cors = cors.clone();
            let state = Arc::clone(&state_for_middleware);
            async move {
                let origin = req
                    .headers()
                    .get(header::ORIGIN)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
                let is_preflight = req.method() == Method::OPTIONS;
                let mut response = next.run(req).await;
                // WHY the preflight gate: with an empty allowlist the
                // options routes are unregistered, so an OPTIONS request
                // lands in the 405 path — and no ACAO header may appear.
                if !state.cors_origins.is_empty() || is_preflight {
                    apply_cors(response.headers_mut(), &cors, origin.as_deref());
                }
                response
            }
        }))
        .with_state(state)
        .fallback(fallback_404)
}

// =============================================================================
// WebSocket (`/ws/v1/events`)
// =============================================================================

async fn ws_handler(
    State(state): State<Arc<WebState>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    // Blocker #5 fix: the state rides axum's State extractor (no
    // process-global registry — coexisting servers/tests never race).
    upgrade
        // TC-016-028: oversized frames are rejected/closed cleanly per client.
        .max_message_size(WS_MAX_MESSAGE_SIZE)
        .on_upgrade(move |socket| ws_client_loop(state, socket))
}

/// Per-client WS loop: sends `welcome`, coalesces `watch_system`
/// subscriptions (max 1 watched system per client, TC-016-028 step 3), and
/// broadcasts galaxy events.
///
/// The `state` needed for watch coalescing is thread-local per spawned task
/// via the WATCHERS registry below (the upgrade callback cannot capture
/// extractors).  In production `spawn_server` installs the state before any
/// upgrade lands.
async fn ws_client_loop(state: Arc<WebState>, mut socket: WebSocket) {
    // 1. Immediately send the welcome frame.
    let welcome = serde_json::json!({
        "type": "welcome",
        "version": env!("CARGO_PKG_VERSION"),
        "server_unix_ms": now_unix_ms(),
    });
    if socket.send(Message::Text(welcome.to_string().into())).await.is_err() {
        return;
    }

    // 3. Subscribe to the shared galaxy event bus.
    let mut events = state.galaxy_events.subscribe();

    // 4. Track THIS client's single watched system.
    let mut watched: Option<String> = None;

    loop {
        tokio::select! {
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                match msg {
                    Message::Text(text) => {
                        match serde_json::from_str::<serde_json::Value>(&text) {
                            Ok(value) => {
                                let kind = value.get("type").and_then(|t| t.as_str());
                                if kind == Some("watch_system") {
                                    // Validate: null releases the watch; a
                                    // 32-hex id replaces it (max 1 per client).
                                    let requested = value
                                        .get("system_id")
                                        .and_then(|s| s.as_str())
                                        .and_then(|s| {
                                            if is_valid_system_id(s) {
                                                Some(s.to_string())
                                            } else {
                                                None
                                            }
                                        });
                                    match (watched.take(), requested) {
                                        (None, None) => {}
                                        (Some(old), None) => {
                                            if state.watch_dec(&old) {
                                                state.bump_watch_generation(&old);
                                            }
                                        }
                                        (old, Some(id)) => {
                                            if let Some(old) = old {
                                                if old == id {
                                                    watched = Some(old);
                                                    continue;
                                                }
                                                if state.watch_dec(&old) {
                                                    state.bump_watch_generation(&old);
                                                }
                                            }
                                            if state.watch_inc(&id) {
                                                spawn_watched_probe_task(
                                                    Arc::clone(&state),
                                                    id.clone(),
                                                );
                                            }
                                            watched = Some(id);
                                        }
                                    }
                                }
                                // Unknown types are ignored cleanly (never a
                                // panic, never a disconnect).
                            }
                            // Malformed JSON: ignore the frame, keep serving.
                            Err(_) => {}
                        }
                    }
                    // Binary garbage: ignored per frame (no panic).
                    Message::Binary(_) => {}
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            event = events.recv() => {
                // Blocker #5 fix: a slow client that Lagged (skipped stale
                // events) CONTINUES serving — the next live event resyncs it.
                let event = match event {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if let Some(json) = ui_event_json(&event) {
                    // Send failure = dead client: end THIS loop only.
                    if socket.send(Message::Text(json.into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    }

    // Cleanup: release this client's watch (the shared periodic task stops
    // when the refcount hits 0).
    if let Some(old) = watched {
        if state.watch_dec(&old) {
            state.bump_watch_generation(&old);
        }
    }
}

/// Spawn the shared 30 s periodic probe task for a newly watched system.
fn spawn_watched_probe_task(state: Arc<WebState>, system_id: String) {
    let generation = state.watch_generation_of(&system_id);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(WATCHED_SYSTEM_PROBE_INTERVAL);
        ticker.tick().await; // prime (fires immediately)
        loop {
            ticker.tick().await;
            // Stop when the generation moved on (a newer task owns the
            // watch) or the refcount hit 0 (last watcher left).
            if state.watch_generation_of(&system_id) != generation
                || state.watch_count(&system_id) == 0
            {
                break;
            }
            // Fire one real probe.  The daemon event loop answers on `reply`
            // AND emits the `clock_sync` GalaxyUiEvent on the shared bus, so
            // every WS client watching this system receives it; the reply
            // channel here is drained purely for task hygiene.
            let (tx, rx) = oneshot::channel::<ClockProbeAnswer>();
            let cmd = ClockProbeCmd {
                system_id: system_id.clone(),
                reply: tx,
            };
            if state.probe_tx.send(cmd).is_err() {
                break;
            }
            let _ = rx.await;
        }
    });
}

/// Project a [`GalaxyUiEvent`] onto its WS JSON frame (strictly in-universe:
/// zero P2P plumbing, TC-016-034).
fn ui_event_json(event: &GalaxyUiEvent) -> Option<String> {
    let value = match event {
        GalaxyUiEvent::GenesisCeremony {
            system_id,
            name,
            newborn_position,
            provider_systems,
        } => serde_json::json!({
            "type": "genesis_ceremony",
            "system_id": system_id,
            "name": name,
            "newborn_position": newborn_position,
            "provider_systems": provider_systems.iter().map(|p| serde_json::json!({
                "system_id": p.system_id,
                "name": p.name,
                "position": p.position,
            })).collect::<Vec<_>>(),
        }),
        GalaxyUiEvent::SystemOnline { system_id } => serde_json::json!({
            "type": "system_online",
            "system_id": system_id,
        }),
        GalaxyUiEvent::SystemOffline { system_id } => serde_json::json!({
            "type": "system_offline",
            "system_id": system_id,
        }),
        GalaxyUiEvent::ClockSync {
            system_id,
            clock_offset_ms,
            offset_sample_valid,
        } => serde_json::json!({
            "type": "clock_sync",
            "system_id": system_id,
            "clock_offset_ms": clock_offset_ms,
            "offset_sample_valid": offset_sample_valid,
        }),
    };
    Some(value.to_string())
}

// =============================================================================
// State registry (upgrade callbacks cannot capture extractors)
// =============================================================================

// =============================================================================
// Spawn + handle
// =============================================================================

/// Handle for a spawned visualizer server: the bound address (port `0`
/// resolved by the OS) and the probe command receiver for the daemon loop.
pub struct WebHandle {
    pub local_addr: SocketAddr,
    probe_rx: mpsc::UnboundedReceiver<ClockProbeCmd>,
    shutdown: Option<oneshot::Sender<()>>,
    /// The server's shared state (tests read watch counters through here).
    state: Arc<WebState>,
}

impl WebHandle {
    /// Take the probe command receiver (once — the daemon event loop owns
    /// it and drains it in a `tokio::select!` arm).
    pub fn take_probe_rx(&mut self) -> mpsc::UnboundedReceiver<ClockProbeCmd> {
        std::mem::replace(&mut self.probe_rx, mpsc::unbounded_channel().1)
    }

    /// The server's shared state (watch counters + event bus; tests).
    pub fn state(&self) -> Arc<WebState> {
        Arc::clone(&self.state)
    }

    /// Signal the server task to stop (graceful drain is the caller's).
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

/// Build the shared [`WebState`] without spawning anything (tests).
///
/// * Inputs: `local_peer_id` — the local daemon's `PeerId` string (#32
///   defense-in-depth; never serialized — see the field docs).
pub fn build_state(
    db: Arc<std::sync::Mutex<rusqlite::Connection>>,
    galaxy_events: GalaxyEventBus,
    cors_origins: Vec<String>,
    local_peer_id: String,
) -> (Arc<WebState>, mpsc::UnboundedReceiver<ClockProbeCmd>) {
    let (probe_tx, probe_rx) = mpsc::unbounded_channel();
    (
        Arc::new(WebState {
            db,
            galaxy_events,
            probe_tx,
            cors_origins,
            local_peer_id,
            watched: std::sync::Mutex::new(HashMap::new()),
            probe_locks: std::sync::Mutex::new(HashMap::new()),
            probe_cache: std::sync::Mutex::new(HashMap::new()),
        }),
        probe_rx,
    )
}

/// Bind + serve the visualizer.  Returns once the listener is bound (the
/// OS-assigned port is in the handle); the server runs in a spawned task
/// until [`WebHandle::shutdown`].
///
/// * Errors: bind failures (address in use / permission) surface immediately.
pub async fn spawn_server(
    web: &WebConfig,
    db: Arc<std::sync::Mutex<rusqlite::Connection>>,
    galaxy_events: GalaxyEventBus,
    local_peer_id: String,
) -> Result<WebHandle> {
    let (state, probe_rx) =
        build_state(db, galaxy_events, web.cors_origins.clone(), local_peer_id);
    let router = build_router(Arc::clone(&state));

    let listener = tokio::net::TcpListener::bind(&web.listen_addr)
        .await
        .with_context(|| format!("web bind {} failed", web.listen_addr))?;
    let local_addr = listener.local_addr().context("web local addr")?;

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let server = axum::serve(listener, router);
        tokio::select! {
            _ = server => {}
            _ = (&mut shutdown_rx) => {}
        }
    });

    Ok(WebHandle {
        local_addr,
        probe_rx,
        shutdown: Some(shutdown_tx),
        state,
    })
}

// =============================================================================
// Tests — SE Run #1692 Chunk 3 (TC-016-025 .. TC-016-028)
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;



    use crate::daemon::config::WebConfig;
    use crate::daemon::galaxy::{self, GalaxyRequest};
    use crate::daemon::identity::NodeIdentity;
    use std::sync::Arc;

    /// Minimal hand-rolled HTTP/1.1 client over a tokio TcpStream — no extra
    /// dependencies; used by TC-016-025/026/027.
    async fn http_request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (u16, Vec<(String, String)>, Vec<u8>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.expect("read");
        // Parse status + headers (case-insensitive keys).
        let text_end = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("header terminator");
        let (head, body) = buf.split_at(text_end + 4);
        let head = String::from_utf8_lossy(head);
        let mut lines = head.lines();
        let status_line = lines.next().expect("status line");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .expect("status code")
            .parse()
            .expect("status");
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| {
                // WHY filter_map: header-less response lines (interim
                // 1xx status lines or folded continuations) are skipped
                // rather than aborting the parser.
                let (k, v) = l.split_once(": ")?;
                Some((k.to_ascii_lowercase(), v.to_string()))
            })
            .collect();
        (status, headers, body.to_vec())
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Test state: in-memory v8 DB, a galaxy event bus, and optional CORS.
    ///
    /// The server's `local_peer_id` is a neutral placeholder — every system
    /// seeded by `seed_system` is hosted by a DIFFERENT throwaway identity,
    /// so the rows are remote (the unprobed `online: null` projection).
    async fn spawn_test_server(cors_origins: Vec<String>) -> (WebHandle, SocketAddr) {
        let conn = crate::storage::init_db(":memory:").expect("v8 db");
        let db = Arc::new(std::sync::Mutex::new(conn));
        let bus = galaxy::galaxy_event_bus();
        let web = WebConfig {
            enabled: true,
            listen_addr: "127.0.0.1:0".to_string(),
            cors_origins,
        };
        let handle = spawn_server(&web, db, bus, "local-test-peer".to_string())
            .await
            .expect("bind");
        let addr = handle.local_addr;
        (handle, addr)
    }

    /// Seed one fully valid committed system (hosted by `identity`) into
    /// the test DB so the API has a row to serve; returns its system_id.
    fn seed_system(db: &Arc<std::sync::Mutex<rusqlite::Connection>>, identity: &NodeIdentity) -> String {
        use crate::daemon::galaxy::{
            DiscoveredSystemRecord, SystemLegitimacyProof, GALAXY_ANNOUNCE_DOMAIN,
        };
        let host_secret = crate::daemon::entropy::secret_from_identity(identity)
            .expect("identity secret");
        let host_pubkey = crate::daemon::entropy::pubkey_from_identity(identity).expect("host key");
        let host_peer_id =
            galaxy::peer_id_from_ed25519_pubkey(&host_pubkey).expect("host peer id");
        let star_genome = crate::crypto::shake256(b"tc-16-web-seed", 128);
        let mut announcement = galaxy::GalaxySystemAnnouncement {
            system_id: galaxy::derive_system_id(&star_genome, &host_pubkey),
            name: "WebTest".to_string(),
            status: "homestar".to_string(),
            host_peer_id: host_peer_id.clone(),
            host_node_pubkey: host_pubkey,
            genesis_pubkey: host_pubkey,
            star_genome: star_genome.clone(),
            homeworld_name: Some("WebTest Prime".to_string()),
            homeworld_orbital_index: None,
            species_name: None,
            created_at: 1_798_300_000,
            announce_timestamp: 1_798_300_000,
            is_live_ceremony: false,
            // 0 providers is fine for API-shape tests (storage rows only).
            proof: SystemLegitimacyProof::BootstrapSeed {
                entropy_pool: crate::crypto::shake256(b"tc-16-web-pool", 48),
                seed_pubkey: host_pubkey,
                nonce: vec![0x77u8; 16],
            },
            host_signature: Vec::new(),
        };
        // Sign under the announce domain so from_verified_announcement
        // round-trips the signature.
        let payload = galaxy::galaxy_announce_payload(&announcement);
        announcement.host_signature =
            crate::crypto::sign(&host_secret, GALAXY_ANNOUNCE_DOMAIN, &payload).to_vec();
        let record =
            DiscoveredSystemRecord::from_verified_announcement(&announcement, "galactic_seed", 0)
                .expect("record");
        let conn = db.lock().expect("db lock");
        galaxy::upsert_discovered_system(&conn, &record).expect("seed upsert");
        record.system_id
    }

    // -------------------------------------------------------------------------
    // TC-016-025 — embedded single-binary asset serving from an EMPTY working
    // directory + path-traversal defense.
    // -------------------------------------------------------------------------
    #[tokio::test]
    async fn tc_016_025_embedded_assets_and_traversal_defense() {
        // WHY the cwd: the staging E2E launches sbd --web from an empty
        // mktemp -d; the embedded bytes must serve with zero disk reads.
        let empty = tempfile::TempDir::new().expect("empty dir");
        std::env::set_current_dir(empty.path()).ok();

        let (mut handle, addr) = spawn_test_server(vec![]).await;
        let _ = &mut handle;

        // Exact MIME types + Cache-Control (TC-V0100-E2E-01 contract).
        // RE-BASELINED (SE #1715, #29): the new embedded routes —
        // /index.html, /galaxy, /galaxy.html, /landing.js — join the
        // served surface (TC-029-003 covers the byte-identity contracts).
        let checks = [
            ("/", "text/html; charset=utf-8"),
            ("/index.html", "text/html; charset=utf-8"),
            ("/galaxy", "text/html; charset=utf-8"),
            ("/galaxy.html", "text/html; charset=utf-8"),
            ("/landing.js", "application/javascript; charset=utf-8"),
            ("/styles.css", "text/css; charset=utf-8"),
            ("/app.js", "application/javascript; charset=utf-8"),
            ("/math.js", "application/javascript; charset=utf-8"),
            ("/favicon.svg", "image/svg+xml"),
        ];
        for (path, mime) in checks {
            let (status, headers, body) = http_request(addr, "GET", path, &[]).await;
            assert_eq!(status, 200, "{path} must serve");
            assert_eq!(
                header(&headers, "content-type"),
                Some(mime),
                "{path} content-type must be exact"
            );
            assert!(!body.is_empty(), "{path} must have a body");
        }
        // Cache-Control: no-cache on every HTML route (TC-016-025 +
        // TC-029-004: a cached shell must never pin stale assets).
        for path in ["/", "/index.html", "/galaxy", "/galaxy.html"] {
            let (_, headers, _) = http_request(addr, "GET", path, &[]).await;
            assert_eq!(
                header(&headers, "cache-control"),
                Some("no-cache"),
                "{path} must carry Cache-Control: no-cache"
            );
        }
        // Assets via the /assets/{file} path.
        for file in [
            "styles.css",
            "app.js",
            "math.js",
            "favicon.svg",
            "index.html",
            "galaxy.html",
            "landing.js",
        ] {
            let path = format!("/assets/{file}");
            let (status, _, body) = http_request(addr, "GET", &path, &[]).await;
            assert_eq!(status, 200, "{path} must serve");
            assert!(!body.is_empty(), "{path} must have a body");
        }
        // Adversarial traversal + unknown paths → 404 (TC-016-025 step 2).
        for path in [
            "/assets/../../etc/passwd",
            "/assets/%2e%2e/%2e%2e/etc/passwd",
            "/assets/nonexistent.js",
            "/../Cargo.toml",
            "/definitely-not-a-route",
        ] {
            let (status, _, _) = http_request(addr, "GET", path, &[]).await;
            assert_eq!(status, 404, "{path} must 404");
        }
        handle.shutdown();
    }

    // -------------------------------------------------------------------------
    // TC-016-026/027 — read-only REST contract: method discipline, strict
    // system_id validation, CORS allowlist matrix, zero plumbing leakage.
    // -------------------------------------------------------------------------
    #[tokio::test]
    async fn tc_016_026_027_readonly_rest_contract() {
        let (mut handle, addr) = spawn_test_server(vec![]).await;
        // Seed a system so the detail/clock endpoints have a real row.
        let identity = NodeIdentity::generate().expect("identity");
        let system_id = {
            // Re-seed by reaching into the handle's state via the DB we
            // passed? spawn_server consumed the Arc — rebuild instead:
            // use the /api route with a fresh db is complex; simplest: the
            // same DB is inside the WebHandle — expose via test registry.
            let state = handle.state();
            seed_system(&state.db, &identity)
        };
        let _ = &mut handle;

        // Second server whose probe channel is DROPPED (daemon closed):
        // its /clock must answer 503 SERVICE_UNAVAILABLE (#16 Chunk 5).
        let (mut handle2, addr2) = spawn_test_server(vec![]).await;
        let identity2 = NodeIdentity::generate().expect("identity 2");
        let system_id2 = {
            let state = handle2.state();
            seed_system(&state.db, &identity2)
        };
        drop(handle2.take_probe_rx());
        let _ = &mut handle2;

        // ---- 405 Method Not Allowed on every defined path (TC-016-027). ----
        for path in ["/", "/api/v1/galaxy", "/api/v1/meta"] {
            for method in ["POST", "PUT", "DELETE", "PATCH"] {
                let (status, _, _) = http_request(addr, method, path, &[]).await;
                assert_eq!(status, 405, "{method} {path} must be 405");
            }
        }
        let detail = format!("/api/v1/systems/{system_id}");
        for method in ["POST", "PUT", "DELETE", "PATCH"] {
            let (status, _, _) = http_request(addr, method, &detail, &[]).await;
            assert_eq!(status, 405, "{method} {detail} must be 405");
        }

        // ---- Invalid system_id shapes → 400 (TC-016-027 step 2). ----
        for bad in [
            "not-hex",
            "0123456789abcdef", // 16 chars, too short
            "0000000000000000000000000000000", // 31 chars
            "'%20OR%201=1--",
            "..%2F..%2Fetc%2Fpasswd",
        ] {
            let path = format!("/api/v1/systems/{bad}");
            let (status, _, _) = http_request(addr, "GET", &path, &[]).await;
            assert_eq!(status, 400, "{path} must be 400");
        }
        // Valid 32-hex but ABSENT → 404 (TC-016-027).
        let (status, _, _) =
            http_request(addr, "GET", "/api/v1/systems/00000000000000000000000000000000", &[])
                .await;
        assert_eq!(status, 404, "valid-but-unknown hex id must be 404");

        // ---- Meta contract (TC-V0100-E2E-01 + TC-016-026 step 1). ----
        let (status, _, body) = http_request(addr, "GET", "/api/v1/meta", &[]).await;
        assert_eq!(status, 200);
        let meta: serde_json::Value = serde_json::from_slice(&body).expect("meta json");
        assert_eq!(meta["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(meta["galaxy"]["radius_ly"], 50_000.0);
        assert_eq!(meta["galaxy"]["arms"], 4);
        assert_eq!(meta["galaxy"]["pitch_deg"], 12.0);
        assert_eq!(
            meta["galaxy"]["origin_landmark"],
            "Supermassive Black Hole"
        );
        assert!(meta["server_unix_ms"].as_i64().unwrap() > 0);
        assert_eq!(meta["committed_system_count"].as_i64(), Some(1));

        // ---- Galaxy schema (Blocker #1 fix): the wrapper object + object
        // position/scores, asserted verbatim per Step 2 §5.2. ----
        let (_, _, body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
        let galaxy: serde_json::Value = serde_json::from_slice(&body).expect("galaxy json");
        assert!(
            galaxy["server_unix_ms"].is_i64(),
            "galaxy must carry server_unix_ms: {galaxy}"
        );
        let rows = galaxy["systems"].as_array().expect("systems array");
        assert_eq!(rows.len(), 1, "seeded system only");
        let row = &rows[0];
        for key in ["x", "y", "z", "arm_index", "radius"] {
            assert!(
                row["position"][key].is_number(),
                "galaxy position must carry {key} (object form): {row}"
            );
        }
        for key in ["habitability", "resources", "strategic", "overall", "label"] {
            assert!(
                row["scores"][key].is_number() || row["scores"][key].is_string(),
                "galaxy scores must carry {key} (object form): {row}"
            );
        }
        // RE-BASELINED (SE #1715, #33, TC-032-003): the seeded system is a
        // REMOTE never-probed host — the 3-state model serializes an
        // EXPLICIT `"online": null` (the key is present, the value is
        // null — never skipped, never `false`).
        assert!(
            row.get("online").is_some_and(|v| v.is_null()),
            "unprobed remote galaxy row must serialize online == null: {row}"
        );
        // ---- System detail: strict schema + zero plumbing leakage. ----
        let (_, _, body) = http_request(addr, "GET", &detail, &[]).await;
        let system: serde_json::Value = serde_json::from_slice(&body).expect("system json");
        assert!(system["star"].is_object(), "detail nests star fields");
        assert!(
            system["genesis_lineage"].is_object(),
            "detail carries genesis_lineage (Blocker #3): {system}"
        );
        assert!(
            system["genesis_lineage"]["cert_strength"].is_string(),
            "genesis_lineage carries cert_strength"
        );
        assert!(
            system["genesis_lineage"]["provider_systems"].is_array(),
            "genesis_lineage carries provider_systems"
        );
        // Sub-orbital bodies carry authoritative orbital params (Blocker #3).
        for planet in system["planets"].as_array().expect("planets array") {
            for sub in planet["sub_orbital_bodies"].as_array().unwrap_or(&Vec::new()) {
                match sub["body_type"].as_str().unwrap_or_default() {
                    "Moon" => {
                        for key in ["a_m_rp", "e_m", "m0_rad", "omega_rad", "period_days"] {
                            assert!(
                                sub[key].is_number(),
                                "Moon sub-bodies must carry {key}: {sub}"
                            );
                        }
                    }
                    "Ring segment" => {
                        for key in [
                            "r_inner_rp",
                            "r_outer_rp",
                            "tau",
                            "inner_edge_period_days",
                        ] {
                            assert!(
                                sub[key].is_number(),
                                "RingSegment sub-bodies must carry {key}: {sub}"
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        // Recursively scan for banned plumbing terms (TC-016-034 list).
        let mut banned_hits = Vec::new();
        scan_banned(&system, &mut banned_hits);
        assert!(
            banned_hits.is_empty(),
            "system detail must carry zero plumbing terms; hit: {banned_hits:?}"
        );
        let mut banned_hits = Vec::new();
        scan_banned(&galaxy, &mut banned_hits);
        assert!(banned_hits.is_empty(), "galaxy rows must be plumbing-free");
        // System detail carries planets + m0/omega + liveness
        // (TC-016-026 step 3).  RE-BASELINED (SE #1715, #32/#33): the
        // unprobed remote seed reports the full 3-state liveness shape —
        // online null, probed false, both timestamps null (TC-032-003).
        assert!(system["planets"].is_array());
        assert!(
            system["liveness"]["online"].is_null(),
            "unprobed remote system must report liveness.online == null: {}",
            system["liveness"]
        );
        assert_eq!(
            system["liveness"]["probed"], false,
            "an unprobed remote system is not probed"
        );
        assert!(system["liveness"]["last_seen_online_at"].is_null());
        assert!(system["liveness"]["last_probed_at"].is_null());
        assert!(system["scores"]["overall"].is_u64() || system["scores"]["overall"].is_null());

        // ---- CORS: empty allowlist → NO ACAO header (config (a)). ----
        let (_, headers, _) =
            http_request(addr, "GET", "/api/v1/meta", &[("Origin", "https://evil.example")]).await;
        assert!(header(&headers, "access-control-allow-origin").is_none());
        // OPTIONS with an empty allowlist → 405 (routes unregistered).
        let (status, _, _) = http_request(addr, "OPTIONS", "/api/v1/meta", &[]).await;
        assert_eq!(status, 405, "preflight must be 405 with an empty allowlist");

        // ---- Clock: local fast-path (the seed's host is a DIFFERENT
        // identity than the test server's probe executor — the executor
        // answers offline when no >= 1.1.0 leg exists; the endpoint shape
        // is what matters here). ----
        let clock = format!("{detail}/clock");
        let (status, _, body) = http_request(addr, "GET", &clock, &[]).await;
        // TIGHTENED (#16 Chunk 5): the exact contract — an open-but-
        // unanswered probe channel (daemon alive, remote dead/stalled)
        // yields 200 OK with online == false via the 5 s offline-synthesis
        // backstop; only a CLOSED daemon channel yields 503. A 504 here
        // would be a defect (curl -fsS requires 200, TC-V0100-E2E-05).
        assert!(
            status == 200,
            "an open unanswered probe channel must answer 200 OK with online=false (got {status})"
        );
        let clock_json: serde_json::Value = serde_json::from_slice(&body).expect("clock json");
        assert!(
            clock_json["online"].as_bool() == Some(false),
            "the synthesized offline answer must carry online == false: {clock_json}"
        );
        assert!(
            clock_json["clock_offset_ms"].is_i64() && clock_json["rtt_ms"].is_null(),
            "the synthesized offline answer carries rtt_ms == null and a 0 offset"
        );
        // Closed-daemon leg: server 2's probe channel is dropped -> 503.
        let clock2 = format!("/api/v1/systems/{system_id2}/clock");
        let (status2, _, _) = http_request(addr2, "GET", &clock2, &[]).await;
        assert_eq!(
            status2, 503,
            "a closed daemon probe channel must answer 503 SERVICE_UNAVAILABLE"
        );
        handle.shutdown();
    }

    /// Recursive banned-plumbing scan (TC-016-034, case-insensitive keys AND
    /// string values).
    fn scan_banned(value: &serde_json::Value, hits: &mut Vec<String>) {
        const BANNED: &[&str] = &[
            "12d3koow",
            "/p2p-circuit",
            "/ip4/",
            "/ip6/",
            "libp2p",
            "kademlia",
            "reputation_score",
            "nat_status",
            "multiaddr",
            "peer_id",
            "peerid",
        ];
        let scan_str = |s: &str, hits: &mut Vec<String>| {
            let lower = s.to_lowercase();
            for term in BANNED {
                if lower.contains(term) {
                    hits.push(format!("{term:?} in {s:?}"));
                }
            }
        };
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    scan_str(k, hits);
                    scan_banned(v, hits);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    scan_banned(item, hits);
                }
            }
            serde_json::Value::String(s) => scan_str(s, hits),
            _ => {}
        }
    }

    // -------------------------------------------------------------------------
    // TC-016-028 — /ws/v1/events: welcome, watch coalescing, adversarial
    // frame resilience.
    // -------------------------------------------------------------------------
    #[tokio::test]
    async fn tc_016_028_ws_events_contract() {
        use futures::StreamExt;
        use tokio_tungstenite::tungstenite::Message as WsMessage;

        let (mut handle, addr) = spawn_test_server(vec![]).await;
        let identity = NodeIdentity::generate().expect("identity");
        let system_id = {
            let state = handle.state();
            seed_system(&state.db, &identity)
        };
        let _ = &mut handle;

        let url = format!("ws://{addr}/ws/v1/events");
        let (mut ws, _resp) = tokio_tungstenite::connect_async(url)
            .await
            .expect("ws connect");
        use futures::SinkExt as _;

        // 1. Immediately receive welcome (TC-016-028 step 1).
        let welcome = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await;
        let welcome = welcome
            .expect("welcome within timeout")
            .expect("open stream")
            .expect("welcome frame");
        match welcome {
            WsMessage::Text(text) => {
                let value: serde_json::Value = serde_json::from_str(&text).expect("welcome json");
                assert_eq!(value["type"], "welcome");
                assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
            }
            other => panic!("expected Text welcome, got {other:?}"),
        }

        // 2. watch_system: a valid 32-hex id is accepted; null releases.
        ws.send(WsMessage::Text(
            serde_json::json!({"type": "watch_system", "system_id": system_id}).to_string().into(),
        ))
        .await
        .expect("send watch");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        {
            let state = handle.state();
            assert_eq!(state.watch_count(&system_id), 1, "one watcher registered");
        }
        ws.send(WsMessage::Text(
            serde_json::json!({"type": "watch_system", "system_id": null}).to_string().into(),
        ))
        .await
        .expect("send release");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        {
            let state = handle.state();
            assert_eq!(state.watch_count(&system_id), 0, "watch released");
        }

        // 3. Adversarial frames: malformed JSON, unknown type, invalid id,
        //    binary garbage — the server ignores them and stays connected.
        for frame in [
            r#""{broken""#.to_string(),
            r#"{"type":"admin.shutdown"}"#.to_string(),
            r#"{"type":"watch_system","system_id":"../../bad"}"#.to_string(),
        ] {
            ws.send(WsMessage::Text(frame.into())).await.expect("send adversarial");
        }
        ws.send(WsMessage::Binary(vec![0u8; 64].into())).await.expect("binary garbage");

        // 4. A sibling WS client stays fully functional (the oversized-frame
        //    handling is per client, TC-016-028 step 4/5).
        let url2 = format!("ws://{addr}/ws/v1/events");
        let (mut ws2, _) = tokio_tungstenite::connect_async(url2).await.expect("sibling connect");
        // Sibling gets its own welcome frame.
        let welcome2 = tokio::time::timeout(std::time::Duration::from_secs(5), ws2.next()).await;
        match welcome2 {
            Ok(Some(Ok(WsMessage::Text(_)))) => {}
            Ok(Some(Ok(_))) => panic!("sibling welcome must be Text"),
            other => panic!("sibling welcome expected, got {other:?}"),
        }
        // The meta API still answers while adversarial frames were flying.
        let (status, _, _) = http_request(addr, "GET", "/api/v1/meta", &[]).await;
        assert_eq!(status, 200, "meta must stay 200 through adversarial frames");

        // 5. Oversized frame (128 KiB > the 16 KiB cap): the server closes
        //    THAT client cleanly; the sibling stays connected.
        ws.send(WsMessage::Binary(vec![0xABu8; 128 * 1024].into()))
            .await
            .expect("send oversized");
        // The oversized client eventually closes (read until end).
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(_) = ws.next().await {}
        })
        .await;
        // Sibling still receives events (broadcast a galaxy event).
        let state = handle.state();
        let _ = state.galaxy_events.send(GalaxyUiEvent::SystemOnline {
            system_id: system_id.clone(),
        });
        let sibling_event =
            tokio::time::timeout(std::time::Duration::from_secs(5), ws2.next()).await;
        match sibling_event {
            Ok(Some(Ok(WsMessage::Text(text)))) => {
                let value: serde_json::Value = serde_json::from_str(&text).expect("sibling json");
                assert_eq!(value["type"], "system_online");
            }
            other => panic!("sibling must keep receiving events, got {other:?}"),
        }
        handle.shutdown();
    }

    // -------------------------------------------------------------------------
    // TC-016-023/024 — config lifecycle: default opt-in safety, wrong-type
    // rejection, SocketAddr validation, CLI override shapes.
    // (The migration/backfill legs live in daemon::migration::tests — the
    // re-baselined tc_mig_008/010 and tc_111_082/083.)
    // -------------------------------------------------------------------------
    #[test]
    fn tc_016_023_024_web_config_validation() {
        // Default: disabled, loopback bind, no CORS — safe opt-in.
        let web = WebConfig::default();
        assert!(!web.enabled);
        assert_eq!(web.listen_addr, "127.0.0.1:8080");
        assert!(web.cors_origins.is_empty());
        assert!(web.parse_listen_addr().is_ok());
        assert!(web.validate_cors_origins().is_ok());
        // Port 0 is valid (OS-assigned ephemeral, TC-016-023 step 4).
        let ephemeral = WebConfig {
            enabled: true,
            listen_addr: "127.0.0.1:0".to_string(),
            cors_origins: vec![],
        };
        assert!(ephemeral.parse_listen_addr().is_ok());
        // Malformed listen_addrs are rejected (TC-016-024).
        for bad in ["not-a-socket", "", "localhost"] {
            let label = bad.to_string();
            let web = WebConfig {
                enabled: true,
                listen_addr: label.clone(),
                cors_origins: vec![],
            };
            assert!(web.parse_listen_addr().is_err(), "{label:?} must be rejected");
        }
        // Valid CORS forms pass (TC-016-027 step 3).
        for origins in [
            vec![],
            vec!["*".to_string()],
            vec!["https://starbitrage.roguesignal.io".to_string()],
            vec![
                "https://a.example".to_string(),
                "http://b.example".to_string(),
            ],
        ] {
            let label = format!("{origins:#?}");
            let web = WebConfig {
                enabled: true,
                listen_addr: "127.0.0.1:8080".to_string(),
                cors_origins: origins,
            };
            assert!(web.validate_cors_origins().is_ok(), "{label} must pass");
        }
        // Invalid CORS entries are rejected (TC-016-024 cases 5-7).
        for origins in [
            vec!["".to_string()],
            vec!["https://starbitrage.roguesignal.io/".to_string()],
            vec!["ftp://invalid.example".to_string()],
            vec!["https://".to_string()],
        ] {
            let label = format!("{origins:#?}");
            let web = WebConfig {
                enabled: true,
                listen_addr: "127.0.0.1:8080".to_string(),
                cors_origins: origins,
            };
            assert!(
                web.validate_cors_origins().is_err(),
                "{label} must be rejected"
            );
        }
        // Wrong-type TOML values fail DESERIALIZATION (strict typing is the
        // gate; no permissive coercions — TC-016-024 cases 1/2/4).
        assert!(toml::from_str::<WebConfig>(r#"enabled = "true""#).is_err());
        assert!(toml::from_str::<WebConfig>(r#"listen_addr = 8080"#).is_err());
        assert!(toml::from_str::<WebConfig>(r#"cors_origins = "*""#).is_err());
        // Partial [web] tables fall back per key (S1A rule).
        let partial: WebConfig = toml::from_str("enabled = true").expect("partial parses");
        assert!(partial.enabled);
        assert_eq!(partial.listen_addr, "127.0.0.1:8080");
        assert!(partial.cors_origins.is_empty());
        // Default Config round-trips with the [web] section.
        let cfg = crate::daemon::config::Config::default();
        assert!(cfg.web.enabled == false);
        assert!(cfg.validate().is_ok());
    }

    // -------------------------------------------------------------------------
    // Supplemental: the galaxy SyncCatalog server side over the real router
    // (pagination parameters ride the P2P path, not HTTP — asserted here at
    // the module level via paginate_catalog in galaxy.rs tests; this test
    // pins that the clock probe command plumbing answers a local probe).
    // -------------------------------------------------------------------------
    #[tokio::test]
    async fn tc_016_026_clock_probe_local_fast_path_answers() {
        use crate::daemon::web::ClockProbeAnswer;
        // The local fast-path answer shape is asserted in the daemon's
        // execute_clock_probe; at the web layer, the command channel round
        // trip is the contract under test: a cmd sent with a reply channel
        // MUST produce exactly one answer.
        let conn = crate::storage::init_db(":memory:").expect("v8 db");
        let db = Arc::new(std::sync::Mutex::new(conn));
        let bus = galaxy::galaxy_event_bus();
        let (state, mut probe_rx) = build_state(db, bus, vec![], "local-test-peer".to_string());
        // Placeholder: drive a command manually through the state's probe_tx.
        let (tx, rx) = oneshot::channel::<ClockProbeAnswer>();
        state
            .probe_tx
            .send(ClockProbeCmd {
                system_id: "ab".repeat(16),
                reply: tx,
            })
            .expect("send cmd");
        let cmd = probe_rx.recv().await.expect("one cmd");
        assert_eq!(cmd.system_id, "ab".repeat(16));
        cmd.reply
            .send(ClockProbeAnswer {
                online: true,
                host_unix_ms: Some(1),
                rtt_ms: Some(0),
                clock_offset_ms: 0,
                checked_at_ms: 1,
            })
            .expect("reply");
        let answer = rx.await.expect("answer");
        assert!(answer.online);
        assert_eq!(answer.rtt_ms, Some(0));
        // Silence unused-import warnings for GalaxyRequest (used by sibling tests).
        let _ = GalaxyRequest::SyncCatalog {
            after_system_id: None,
            limit: 12,
        };
    }

    // -------------------------------------------------------------------------
    // Blocker #5 fix test: unsubscribing system_B NEVER kills system_A's
    // watch generation (the old global counter did exactly that).
    // -------------------------------------------------------------------------
    #[test]
    fn tc_16_028_fix_cross_system_watch_generation_isolation() {
        let conn = crate::storage::init_db(":memory:").expect("v8 db");
        let db = Arc::new(std::sync::Mutex::new(conn));
        let bus = galaxy::galaxy_event_bus();
        let (state, _probe_rx) = build_state(db, bus, vec![], "local-test-peer".to_string());

        let system_a = "a".repeat(32);
        let system_b = "b".repeat(32);

        // Client 1 watches A; Client 2 watches B.
        assert!(state.watch_inc(&system_a), "first watcher of A");
        assert!(state.watch_inc(&system_b), "first watcher of B");
        let gen_a = state.watch_generation_of(&system_a);

        // Client 2 unsubscribes from B.
        assert!(state.watch_dec(&system_b), "last watcher of B leaves");
        // (the old code bumped a GLOBAL generation here, killing A's task)
        assert!(
            state.watch_generation_of(&system_a) == gen_a,
            "unsubscribing B must NEVER change A's generation (Blocker #5)"
        );
        assert_eq!(state.watch_count(&system_a), 1, "A stays watched");
        assert_eq!(state.watch_count(&system_b), 0, "B is unwatched");

        // A re-watch of B gets a FRESH generation without touching A's.
        assert!(state.watch_inc(&system_b));
        assert!(
            state.watch_generation_of(&system_b) > 0,
            "B's new watch carries a fresh generation"
        );
        assert!(
            state.watch_generation_of(&system_a) == gen_a,
            "A's generation is still untouched"
        );
    }

    // =========================================================================
    // #29 / #32 / #33 (SE Run #1715, Chunk 1) — TC-029-003/004 and
    // TC-032-002/003/004/005.
    // =========================================================================

    /// Bind a router built from an EXPLICIT state on an OS-assigned port
    /// (tests that need a specific `local_peer_id` or a retained
    /// `probe_rx`, which `spawn_server` does not expose).
    async fn serve_state(state: Arc<WebState>) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let router = build_router(state);
        tokio::spawn(async move {
            // WHY a spawned serve (not spawn_server): the caller already
            // built the state; the task dies with the test runtime.
            let _ = axum::serve(listener, router).await;
        });
        addr
    }

    /// TC-029-003: the embedded static routes serve from an EMPTY working
    /// directory with byte-identical aliases and distinct landing vs
    /// visualizer HTML payloads.
    #[tokio::test]
    async fn tc_029_003_embedded_static_route_scaffold_serves_from_empty_cwd() {
        let empty = tempfile::TempDir::new().expect("empty dir");
        std::env::set_current_dir(empty.path()).ok();

        let (mut handle, addr) = spawn_test_server(vec![]).await;
        let _ = &mut handle;

        // `/` and `/index.html` serve the Deep-Space Observatory landing page.
        let (status, _, body_root) = http_request(addr, "GET", "/", &[]).await;
        assert_eq!(status, 200);
        let (status, _, body_index) = http_request(addr, "GET", "/index.html", &[]).await;
        assert_eq!(status, 200);
        assert_eq!(body_root, body_index, "/ and /index.html must be byte-identical");
        let root_text = String::from_utf8_lossy(&body_root);
        assert!(
            root_text.contains("class=\"landing-body\"") && root_text.contains("/landing.js"),
            "/ and /index.html must serve the landing-page shell"
        );
        assert!(
            !root_text.contains("<canvas id=\"orrery\">"),
            "/ landing page must not embed the #orrery visualizer canvas"
        );

        // `/galaxy` and `/galaxy.html` serve the 4-tier visualizer shell.
        let (status, _, body_galaxy) = http_request(addr, "GET", "/galaxy", &[]).await;
        assert_eq!(status, 200);
        let (status, _, body_galaxy_html) = http_request(addr, "GET", "/galaxy.html", &[]).await;
        assert_eq!(status, 200);
        assert_eq!(
            body_galaxy, body_galaxy_html,
            "/galaxy and /galaxy.html must be byte-identical"
        );
        let text = String::from_utf8_lossy(&body_galaxy);
        assert!(
            text.contains("<canvas id=\"orrery\">")
                && text.contains("/math.js")
                && text.contains("/app.js"),
            "/galaxy and /galaxy.html must serve the 4-tier visualizer shell"
        );

        // /landing.js serves a non-empty JavaScript body.
        let (status, headers, body_landing) = http_request(addr, "GET", "/landing.js", &[]).await;
        assert_eq!(status, 200);
        assert_eq!(
            header(&headers, "content-type"),
            Some("application/javascript; charset=utf-8")
        );
        assert!(!body_landing.is_empty());

        // Every asset is reachable under /assets/{file} too.
        for file in ["galaxy.html", "landing.js"] {
            let path = format!("/assets/{file}");
            let (status, _, body) = http_request(addr, "GET", &path, &[]).await;
            assert_eq!(status, 200, "{path} must serve");
            assert!(!body.is_empty(), "{path} must have a body");
        }
        handle.shutdown();
    }

    /// TC-029-004: `Cache-Control: no-cache` on all four HTML routes,
    /// traversal/unknown-path 404s, and `405 Method Not Allowed` on every
    /// mutation method — across BOTH CORS configurations.
    #[tokio::test]
    async fn tc_029_004_cache_control_traversal_and_method_guards() {
        for cors in [
            vec![],
            vec!["https://example.test".to_string()],
        ] {
            let (mut handle, addr) = spawn_test_server(cors).await;

            // 1. Cache-Control: no-cache on all 4 HTML routes.
            for path in ["/", "/index.html", "/galaxy", "/galaxy.html"] {
                let (_, headers, _) = http_request(addr, "GET", path, &[]).await;
                assert_eq!(
                    header(&headers, "cache-control"),
                    Some("no-cache"),
                    "{path} must carry Cache-Control: no-cache"
                );
            }

            // 2. Adversarial traversal + unknown paths: 404, zero leakage.
            for path in [
                "/../Cargo.toml",
                "/assets/..%2F..%2FCargo.toml",
                "/assets/nonexistent.js",
                "/galaxy/extra",
            ] {
                let (status, _, body) = http_request(addr, "GET", path, &[]).await;
                assert_eq!(status, 404, "{path} must 404");
                assert!(body.len() < 256, "{path} must not leak file contents");
            }

            // 3. Non-GET mutations: 405 on every defined path.
            for path in [
                "/",
                "/index.html",
                "/galaxy",
                "/galaxy.html",
                "/landing.js",
                "/api/v1/meta",
                "/api/v1/galaxy",
            ] {
                for method in ["POST", "PUT", "DELETE", "PATCH"] {
                    let (status, _, _) = http_request(addr, method, path, &[]).await;
                    assert_eq!(status, 405, "{method} {path} must be 405");
                }
            }

            // 4. OPTIONS preflight: 204 when CORS is configured, 405 when
            //    the allowlist is empty (the preflight routes are only
            //    registered in the CORS case).
            let (status, _, _) = http_request(addr, "OPTIONS", "/galaxy", &[]).await;
            if handle_preflight_probe(&handle) {
                assert_eq!(status, 204, "configured CORS must answer preflights");
            } else {
                assert_eq!(status, 405, "empty allowlist must not register preflights");
            }
            handle.shutdown();
        }
    }

    /// Probe the handle's state for a non-empty CORS allowlist (helper for
    /// the OPTIONS matrix in tc_029_004).
    fn handle_preflight_probe(handle: &WebHandle) -> bool {
        !handle.state().cors_origins.is_empty()
    }

    /// TC-032-002: `WebState.local_peer_id` defense-in-depth — a locally
    /// hosted system forced to NULL/NULL liveness (the pre-stamp race)
    /// still resolves `online: true` / `probed: true`, `local_peer_id` /
    /// `host_peer_id` NEVER leak into any JSON payload, and a stamped local
    /// row projects `online: true` with a numeric `last_seen_online_at`
    /// (TC-032-001 outcomes 2-3, API side).
    #[tokio::test]
    async fn tc_032_002_local_peer_id_defense_in_depth_zero_plumbing() {
        let conn = crate::storage::init_db(":memory:").expect("v8 db");
        let db = Arc::new(std::sync::Mutex::new(conn));
        let bus = galaxy::galaxy_event_bus();
        let identity = NodeIdentity::generate().expect("identity");
        let local_peer_id = identity.peer_id.to_string();
        let (state, _probe_rx) =
            build_state(Arc::clone(&db), bus, vec![], local_peer_id.clone());

        // Seed one system hosted by THIS identity, then force BOTH liveness
        // stamps to NULL (simulating the pre-stamp race, TC-032-002).
        let system_id = seed_system(&db, &identity);
        {
            let conn = db.lock().expect("db lock");
            conn.execute(
                "UPDATE discovered_systems SET last_seen_online_at = NULL, last_probed_at = NULL
                 WHERE system_id = ?1",
                [&system_id],
            )
            .expect("force liveness NULLs");
        }

        let addr = serve_state(state).await;
        let detail_path = format!("/api/v1/systems/{system_id}");

        // All three payloads must pass the banned-plumbing scan.
        let (_, _, meta_body) = http_request(addr, "GET", "/api/v1/meta", &[]).await;
        let (_, _, galaxy_body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
        let (_, _, detail_body) = http_request(addr, "GET", &detail_path, &[]).await;
        for (label, body) in [
            ("meta", meta_body.clone()),
            ("galaxy", galaxy_body.clone()),
            ("detail", detail_body.clone()),
        ] {
            let value: serde_json::Value =
                serde_json::from_slice(&body).unwrap_or_else(|e| panic!("{label} json: {e}"));
            let mut hits = Vec::new();
            scan_banned(&value, &mut hits);
            assert!(
                hits.is_empty(),
                "{label} payload must carry zero plumbing terms; hit: {hits:?}"
            );
            // The defense-in-depth field itself must NEVER be serialized.
            let text = String::from_utf8_lossy(&body).to_lowercase();
            assert!(
                !text.contains("local_peer_id") && !text.contains("host_peer_id"),
                "{label} payload must never serialize peer-id plumbing"
            );
        }

        // Outcome 1: both list + detail resolve the local system online via
        // the `host_peer_id == state.local_peer_id` rule.
        let galaxy: serde_json::Value =
            serde_json::from_slice(&galaxy_body).expect("galaxy json");
        let row = &galaxy["systems"][0];
        assert_eq!(
            row["online"], true,
            "a locally hosted row resolves online == true even unstamped"
        );
        let detail: serde_json::Value =
            serde_json::from_slice(&detail_body).expect("detail json");
        assert_eq!(detail["liveness"]["online"], true);
        assert_eq!(
            detail["liveness"]["probed"], true,
            "a locally hosted system is probed by definition"
        );

        // TC-032-001 outcome 3 (API side): genesis_lineage.created_at reads
        // the preserved origin commit time, not the discovery-time proxy.
        assert_eq!(
            detail["genesis_lineage"]["created_at"], 1_798_300_000,
            "genesis_lineage.created_at must equal the signed origin_created_at"
        );

        // TC-032-001 outcome 2 (API side): once the startup stamp lands
        // (touch_discovered_liveness online), the local row projects a
        // numeric last_seen_online_at alongside online == true.
        {
            let conn = db.lock().expect("db lock");
            crate::daemon::galaxy::touch_discovered_liveness(
                &conn,
                &system_id,
                true,
                1_750_000_123_456,
            )
            .expect("stamp");
        }
        let (_, _, galaxy_body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
        let galaxy: serde_json::Value =
            serde_json::from_slice(&galaxy_body).expect("galaxy json");
        let row = &galaxy["systems"][0];
        assert_eq!(row["online"], true, "JSON boolean true, never false or null");
        assert_eq!(
            row["last_seen_online_at"], 1_750_000_123_456i64,
            "a stamped local row carries a numeric last_seen_online_at"
        );
    }

    /// TC-032-003: newly ingested REMOTE systems report `online: null` with
    /// `probed: false` until probed — across both ingest paths (live
    /// `AnnounceSystem` gossip and `SyncCatalog` pages converge on the same
    /// no-probe storage behavior; the path distinction is exercised by
    /// TC-030-007 in the daemon tests).
    #[tokio::test]
    async fn tc_032_003_remote_systems_report_online_null_until_probed() {
        let (mut handle, addr) = spawn_test_server(vec![]).await;
        let db = Arc::clone(&handle.state().db);
        let _ = &mut handle;

        // Two remote systems, hosted by two distinct throwaway identities
        // (both distinct from the server's local-test-peer id).
        let system_r1 = seed_system(&db, &NodeIdentity::generate().expect("r1"));
        let system_r2 = seed_system(&db, &NodeIdentity::generate().expect("r2"));

        // Outcome 1: storage-level NULLs for both rows.
        {
            let conn = db.lock().expect("db lock");
            for id in [&system_r1, &system_r2] {
                let (seen, probed): (Option<i64>, Option<i64>) = conn
                    .query_row(
                        "SELECT last_seen_online_at, last_probed_at FROM discovered_systems
                         WHERE system_id = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .expect("liveness query");
                assert!(seen.is_none(), "unprobed remote row must have NULL last_seen");
                assert!(probed.is_none(), "unprobed remote row must have NULL last_probed");
            }
        }

        // Outcome 2: the galaxy row serializes an EXPLICIT "online": null
        // (key present, value null — never skipped, never false).
        let (_, _, body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
        let galaxy: serde_json::Value = serde_json::from_slice(&body).expect("galaxy json");
        for row in galaxy["systems"].as_array().expect("systems array") {
            assert!(
                row.get("online").is_some_and(|v| v.is_null()),
                "unprobed remote rows must serialize online == null: {row}"
            );
        }

        // Outcome 3: the detail endpoint carries the full 3-state shape.
        for id in [&system_r1, &system_r2] {
            let path = format!("/api/v1/systems/{id}");
            let (_, _, body) = http_request(addr, "GET", &path, &[]).await;
            let detail: serde_json::Value =
                serde_json::from_slice(&body).expect("detail json");
            assert_eq!(
                detail["liveness"]["online"], serde_json::Value::Null,
                "liveness.online must be an explicit JSON null"
            );
            assert_eq!(detail["liveness"]["probed"], false);
            assert!(detail["liveness"]["last_seen_online_at"].is_null());
            assert!(detail["liveness"]["last_probed_at"].is_null());
        }
        handle.shutdown();
    }

    /// TC-032-004: ZERO background remote liveness sweeps while idle —
    /// polling `/api/v1/galaxy` and holding an unwatched WebSocket open
    /// dispatches NO `ClockProbeCmd` and stamps no `last_probed_at`.
    /// (Structural side: the only probe dispatchers are `probe_coalesced`
    /// and the per-system refcounted `spawn_watched_probe_task` — verified
    /// by the exact-count assertion below plus the all-NULL storage check.)
    #[tokio::test]
    async fn tc_032_004_zero_background_remote_liveness_sweeps_while_idle() {
        use futures::{SinkExt as _, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;

        let conn = crate::storage::init_db(":memory:").expect("v8 db");
        let db = Arc::new(std::sync::Mutex::new(conn));
        let bus = galaxy::galaxy_event_bus();
        // The retained probe receiver is the instrument: ANY background
        // sweep would surface as a message on it.
        let (state, mut probe_rx) =
            build_state(Arc::clone(&db), bus, vec![], "local-test-peer".to_string());

        // 5 unprobed remote systems.
        let mut ids = Vec::new();
        for _ in 0..5 {
            ids.push(seed_system(&db, &NodeIdentity::generate().expect("remote")));
        }

        let addr = serve_state(state).await;

        // 1. Poll /api/v1/galaxy at t = 0 s, 1 s, and 3 s.
        // WHY a nested async fn (not a closure returning an async block):
        // closures capturing their parameters into `async move` futures hit
        // higher-ranked-lifetime errors (E0373 / "lifetime may not live long
        // enough"); a nested fn gets a clean signature.
        async fn poll_galaxy(addr: SocketAddr, delay_s: u64) {
            if delay_s > 0 {
                tokio::time::sleep(Duration::from_secs(delay_s)).await;
            }
            let (_, _, body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
            let galaxy: serde_json::Value =
                serde_json::from_slice(&body).expect("galaxy json");
            for row in galaxy["systems"].as_array().expect("systems") {
                assert!(
                    row.get("online").is_some_and(|v| v.is_null()),
                    "idle systems stay online == null: {row}"
                );
            }
        }
        poll_galaxy(addr, 0).await;
        poll_galaxy(addr, 1).await;
        poll_galaxy(addr, 3).await;

        // 2. Hold a Tier-0 WebSocket (watch_system: null) open for 3 s.
        let ws_url = format!("ws://{addr}/ws/v1/events");
        let (mut ws, _resp) = tokio_tungstenite::connect_async(ws_url)
            .await
            .expect("ws connect");
        // Consume the welcome frame.
        let _ = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
        ws.send(WsMessage::Text(
            serde_json::json!({"type": "watch_system", "system_id": null}).to_string().into(),
        ))
        .await
        .expect("send null watch");
        tokio::time::sleep(Duration::from_secs(3)).await;

        // 3. Zero probes dispatched across the ENTIRE idle window, and no
        //    row was ever stamped.
        assert!(
            probe_rx.try_recv().is_err(),
            "zero ClockProbeCmd may be dispatched while idle (no background sweeps)"
        );
        {
            let conn = db.lock().expect("db lock");
            let probed: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM discovered_systems
                     WHERE last_probed_at IS NOT NULL OR last_seen_online_at IS NOT NULL",
                    [],
                    |row| row.get(0),
                )
                .expect("count probed");
            assert_eq!(probed, 0, "no idle system may be stamped probed/online");
        }
    }

    /// TC-032-005: the on-demand `/api/v1/systems/:id/clock` 3-state
    /// transition machine — `null -> true`, `true -> false`, `false ->
    /// true`, and `null -> false` — with 5 s single-flight coalescing (3
    /// concurrent callers share ONE probe) and exactly one transition event
    /// per state change.
    ///
    /// The answerer task mirrors the daemon event loop's settled-probe
    /// contract (`execute_clock_probe` / `handle_system_probe_event`):
    /// reply AND stamp the 3-state liveness.  Each step uses a FRESH
    /// uncached `WebState` sharing the same DB + bus — the sanctioned
    /// alternative to sleeping past the 5 s coalescing window (the
    /// never-504 timeout backstop itself is covered by
    /// `tc_016_026_027_readonly_rest_contract`'s 5 s unanswered-channel leg).
    #[tokio::test]
    async fn tc_032_005_clock_probe_three_state_transitions_and_coalescing() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let db = Arc::new(std::sync::Mutex::new(
            crate::storage::init_db(":memory:").expect("v8 db"),
        ));
        let bus = galaxy::galaxy_event_bus();
        let mut events = bus.subscribe();

        let system_r = seed_system(&db, &NodeIdentity::generate().expect("r"));
        let system_r2 = seed_system(&db, &NodeIdentity::generate().expect("r2"));

        // Drain-and-count helper over the shared event bus.
        let count_of = |rx: &mut tokio::sync::broadcast::Receiver<GalaxyUiEvent>, want_online: bool| {
            let mut n = 0;
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    GalaxyUiEvent::SystemOnline { .. } if want_online => n += 1,
                    GalaxyUiEvent::SystemOffline { .. } if !want_online => n += 1,
                    _ => {}
                }
            }
            n
        };
        // Nested async fns (not closures returning async blocks): see the
        // E0373 note in tc_032_004.
        async fn galaxy_online(addr: SocketAddr, id: &str) -> serde_json::Value {
            let (_, _, body) = http_request(addr, "GET", "/api/v1/galaxy", &[]).await;
            let galaxy: serde_json::Value =
                serde_json::from_slice(&body).expect("galaxy json");
            galaxy["systems"]
                .as_array()
                .expect("systems")
                .iter()
                .find(|row| {
                    row.get("system_id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s == id)
                })
                .expect("row present")
                .get("online")
                .cloned()
                .expect("online key present")
        }

        // One fresh, uncached probe step: serve a new WebState over the
        // shared DB + bus with an answerer that counts probes and stamps
        // liveness exactly like the daemon loop does.
        async fn clock_step(
            db: &Arc<std::sync::Mutex<rusqlite::Connection>>,
            bus: &GalaxyEventBus,
            answer_online: bool,
            probe_count: Arc<AtomicUsize>,
        ) -> SocketAddr {
            let (state, mut probe_rx) = build_state(
                Arc::clone(db),
                bus.clone(),
                vec![],
                "local-test-peer".to_string(),
            );
            let addr = serve_state(state).await;
            let db = Arc::clone(db);
            let bus = bus.clone();
            tokio::spawn(async move {
                while let Some(cmd) = probe_rx.recv().await {
                    probe_count.fetch_add(1, Ordering::SeqCst);
                    // Keep the single-flight window open long enough
                    // for concurrent callers to queue up.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    let now_ms = now_unix_ms();
                    if let Ok(conn) = db.lock() {
                        let _ = crate::daemon::galaxy::apply_liveness_transition(
                            &conn,
                            &bus,
                            &cmd.system_id,
                            answer_online,
                            now_ms,
                        );
                    }
                    let _ = cmd.reply.send(ClockProbeAnswer {
                        online: answer_online,
                        host_unix_ms: if answer_online { Some(now_ms) } else { None },
                        rtt_ms: if answer_online { Some(18) } else { None },
                        clock_offset_ms: -42,
                        checked_at_ms: now_ms,
                    });
                }
            });
            addr
        }

        // ---- Step 1: null -> true, three CONCURRENT callers, one probe.
        let probes = Arc::new(AtomicUsize::new(0));
        let addr = clock_step(&db, &bus, true, Arc::clone(&probes)).await;
        let clock = format!("/api/v1/systems/{system_r}/clock");
        let (a, b, c) = tokio::join!(
            http_request(addr, "GET", &clock, &[]),
            http_request(addr, "GET", &clock, &[]),
            http_request(addr, "GET", &clock, &[])
        );
        for (label, (status, _, body)) in [("a", a), ("b", b), ("c", c)] {
            assert_eq!(status, 200, "concurrent caller {label} must get 200 OK");
            let json: serde_json::Value =
                serde_json::from_slice(&body).expect("clock json");
            assert_eq!(json["online"], true, "caller {label} sees online: true");
        }
        assert_eq!(
            probes.load(Ordering::SeqCst),
            1,
            "3 concurrent callers within the coalescing window share exactly ONE probe"
        );
        assert_eq!(
            galaxy_online(addr, &system_r).await,
            serde_json::Value::Bool(true),
            "galaxy transitions null -> true"
        );
        assert_eq!(
            count_of(&mut events, true),
            1,
            "exactly ONE SystemOnline event on the null -> true flip"
        );
        assert_eq!(count_of(&mut events, false), 0);

        // ---- Step 2: true -> false (fresh uncached fixture).
        let probes = Arc::new(AtomicUsize::new(0));
        let addr = clock_step(&db, &bus, false, Arc::clone(&probes)).await;
        let (status, _, body) = http_request(addr, "GET", &clock, &[]).await;
        assert_eq!(status, 200, "NEVER a 504 — an offline answer is 200 OK");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("clock json");
        assert_eq!(json["online"], false);
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert_eq!(
            galaxy_online(addr, &system_r).await,
            serde_json::Value::Bool(false),
            "galaxy transitions true -> false"
        );
        {
            let conn = db.lock().expect("db lock");
            let (seen, probed): (Option<i64>, Option<i64>) = conn
                .query_row(
                    "SELECT last_seen_online_at, last_probed_at FROM discovered_systems
                     WHERE system_id = ?1",
                    [&system_r],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("liveness");
            assert!(seen.is_none(), "last_seen_online_at clears on offline");
            assert!(probed.is_some(), "last_probed_at advances on offline");
        }
        assert_eq!(count_of(&mut events, false), 1, "exactly ONE SystemOffline");

        // ---- Step 3: false -> true (recovery).
        let probes = Arc::new(AtomicUsize::new(0));
        let addr = clock_step(&db, &bus, true, Arc::clone(&probes)).await;
        let (status, _, body) = http_request(addr, "GET", &clock, &[]).await;
        assert_eq!(status, 200);
        let json: serde_json::Value = serde_json::from_slice(&body).expect("clock json");
        assert_eq!(json["online"], true);
        assert_eq!(
            galaxy_online(addr, &system_r).await,
            serde_json::Value::Bool(true),
            "galaxy transitions false -> true"
        );
        assert_eq!(count_of(&mut events, true), 1, "exactly ONE SystemOnline");

        // ---- Step 4: null -> false on the fresh, never-probed system_r2.
        let probes = Arc::new(AtomicUsize::new(0));
        let addr = clock_step(&db, &bus, false, Arc::clone(&probes)).await;
        let clock2 = format!("/api/v1/systems/{system_r2}/clock");
        let (status, _, body) = http_request(addr, "GET", &clock2, &[]).await;
        assert_eq!(status, 200, "NEVER a 504 — even a first-probe offline is 200");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("clock json");
        assert_eq!(json["online"], false);
        assert_eq!(
            galaxy_online(addr, &system_r2).await,
            serde_json::Value::Bool(false),
            "galaxy transitions null -> false"
        );
        let detail = format!("/api/v1/systems/{system_r2}");
        let (_, _, body) = http_request(addr, "GET", &detail, &[]).await;
        let detail: serde_json::Value = serde_json::from_slice(&body).expect("detail");
        assert_eq!(detail["liveness"]["probed"], true, "probed flips true");
        assert_eq!(count_of(&mut events, false), 1, "exactly ONE SystemOffline");
        assert_eq!(count_of(&mut events, true), 0);
    }
}
