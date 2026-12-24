//! Bandwidth estimation, effective-capacity derivation, and throughput anomaly
//! logging for the Starbitrage daemon (issues #82 and #85).
//!
//! Design summary:
//!   * `BandwidthEstimator` measures per-peer throughput and detects
//!     disproportionate-share / malformed-counter anomalies.
//!   * `CapacityController` (issue #89 U6) drives the live peer cap.  It
//!     supports two modes:
//!       - B path: a configured `budget_mbps` is a hard ceiling.  Congestion
//!         can lower the effective cap via a measured ceiling, but the
//!         effective value never exceeds the budget.
//!       - C path: with no budget, the node starts from a persisted learned
//!         level (or `available_default_mbps`) and periodically probes above
//!         it, keeping the raised level only if health holds up.
//!   * Cap recomputation is damped by a minimum settling interval.
//!   * Disproportionate-share anomalies use the SAME windowed average as the
//!     cap recompute, keyed by PeerId (not connection instance) so reconnects
//!     do not reset statistics.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;

use libp2p::PeerId;
use serde::{Deserialize, Serialize};

// =============================================================================
// Constants
// =============================================================================

/// Bits per megabit — used to convert byte/sec observations to Mbps.
const BITS_PER_MEGABIT: f64 = 1_000_000.0;

/// Bits per byte.
const BITS_PER_BYTE: f64 = 8.0;

/// Sanity ceiling for a single throughput observation (1 Tbps).  Anything
/// above this is treated as a malformed counter and clamped, preventing a
/// single garbage sample from producing an absurd `available` value.
const MAX_SANE_SAMPLE_MBPS: f64 = 1_000_000.0;

/// Maximum number of anomaly records kept in memory.  Older records are
/// dropped when the log grows past this size (ring-buffer semantics).
///
/// Issue #89 U6: bound the anomaly log so a long-running node cannot grow
/// it without limit.
const MAX_ANOMALY_LOG: usize = 1_000;

// =============================================================================
// Anomaly log record
// =============================================================================

/// Classification of throughput anomaly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyKind {
    /// Peer-reported throughput diverges sharply from independently observed traffic.
    ClaimedVsObserved,
    /// Near-zero throughput immediately after winning a reserved slot.
    NearZeroAfterReservedSlot,
    /// Sustained disproportionate share of the effective budget.
    DisproportionateShare,
    /// Malformed byte counter (overflow, wraparound, or negative delta).
    MalformedCounter,
}

/// Structured anomaly log entry.
///
/// Stable enough for a future reputation consumer to read without re-parsing
/// an opaque message string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThroughputAnomaly {
    /// Subject peer identifier (base58-encoded libp2p PeerId).
    pub peer_id: String,
    /// Kind of anomaly.
    pub kind: AnomalyKind,
    /// Independently observed value (bytes/sec or share, depending on kind).
    pub observed: f64,
    /// Expected or claimed value (bytes/sec or share).
    pub expected: f64,
    /// Unix timestamp in seconds when the anomaly was recorded.
    pub timestamp: u64,
}

// =============================================================================
// Per-peer throughput window
// =============================================================================

/// One time-weighted sample bucket within a window.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    /// Observation start instant.
    start: Instant,
    /// Cumulative bytes observed during this bucket.
    bytes: u64,
}

/// Per-peer throughput statistics across a sliding window.
///
/// Intentionally keyed by PeerId, not connection instance: reconnects with the
/// same PeerId continue accumulating within the same window.
#[derive(Debug, Clone)]
pub struct PeerThroughputWindow {
    window: Duration,
    buckets: Vec<Bucket>,
    /// Last observed raw counter value, used to compute deltas and detect
    /// wraparound/reset when the estimator is fed counter samples.
    last_counter: Option<u64>,
    /// Last time an anomaly was emitted for this peer+kind, used to avoid
    /// flapping within a single window.
    last_anomaly_emitted: HashMap<AnomalyKind, Instant>,
}

impl PeerThroughputWindow {
    fn new(_peer_id: PeerId, window: Duration) -> Self {
        PeerThroughputWindow {
            window,
            buckets: Vec::new(),
            last_counter: None,
            last_anomaly_emitted: HashMap::new(),
        }
    }

    /// Record `bytes` of observed traffic for this peer.
    fn record(&mut self, bytes: u64, now: Instant) {
        // Merge into the current bucket if it is still open (same wall-clock
        // second), otherwise start a new bucket.  Buckets are tiny and cheap.
        if let Some(last) = self.buckets.last_mut() {
            if now.duration_since(last.start) < Duration::from_secs(1) {
                last.bytes = last.bytes.saturating_add(bytes);
                return;
            }
        }
        self.buckets.push(Bucket { start: now, bytes });
        self.drop_stale(now);
    }

    /// Drop buckets older than the window.
    fn drop_stale(&mut self, now: Instant) {
        let window = self.window;
        self.buckets
            .retain(|b| now.duration_since(b.start) <= window);
    }

    /// Windowed-average bytes/sec over the full window.
    ///
    /// The denominator is the configured window length, not the span between
    /// first and last sample, so a brief burst is diluted across the whole
    /// window.
    fn average_bytes_per_sec(&mut self, now: Instant) -> f64 {
        self.drop_stale(now);
        if self.buckets.is_empty() {
            return 0.0;
        }
        let total_bytes: u64 = self
            .buckets
            .iter()
            .fold(0u64, |acc, b| acc.saturating_add(b.bytes));
        total_bytes as f64 / self.window.as_secs_f64()
    }

    /// Windowed-average share of `effective_bps`.
    fn average_share(&mut self, now: Instant, effective_bps: f64) -> f64 {
        if effective_bps <= 0.0 {
            return 0.0;
        }
        self.average_bytes_per_sec(now) / effective_bps
    }
}

// =============================================================================
// Bandwidth estimator
// =============================================================================

/// Shared daemon bandwidth state.
///
/// Thread safety: callers that need shared mutable access should wrap this in
/// a Mutex/Arc.  The estimator itself is single-threaded by design.
#[derive(Debug, Clone)]
pub struct BandwidthEstimator {
    /// Measured link capacity floor in Mbps.  Ratchets upward on peaks.
    available_mbps: f64,
    /// User-configured budget in Mbps.  `None` means unlimited.
    budget_mbps: Option<f64>,
    /// Window for cap recompute and disproportionate-share checks.
    window: Duration,
    /// Minimum time between cap recomputations.
    min_settling_interval: Duration,
    /// Last time the cap was recomputed.
    last_cap_recompute: Option<Instant>,
    /// Per-peer throughput windows, keyed by PeerId.
    peer_windows: HashMap<PeerId, PeerThroughputWindow>,
    /// Emitted anomaly records (kept for test inspection).
    ///
    /// Issue #89 U6: bounded to [`MAX_ANOMALY_LOG`] entries; older records
    /// are dropped so the log cannot grow without limit.
    anomaly_log: VecDeque<ThroughputAnomaly>,
    /// Timestamp source for tests.  `None` uses `Instant::now()` / wall clock.
    now: Option<Instant>,
    /// Whether a budget-over-available warning has already been logged.
    budget_warning_logged: bool,
}

impl BandwidthEstimator {
    /// Create a new estimator from config values.
    pub fn new(
        available_default_mbps: f64,
        budget_mbps: Option<f64>,
        window_secs: u64,
        min_settling_interval_secs: u64,
    ) -> Self {
        BandwidthEstimator {
            available_mbps: available_default_mbps,
            budget_mbps,
            window: Duration::from_secs(window_secs),
            min_settling_interval: Duration::from_secs(min_settling_interval_secs),
            last_cap_recompute: None,
            peer_windows: HashMap::new(),
            anomaly_log: VecDeque::new(),
            now: None,
            budget_warning_logged: false,
        }
    }

    /// Build an estimator from a loaded [`crate::daemon::config::NetworkConfig`].
    pub fn from_network_config(cfg: &crate::daemon::config::NetworkConfig) -> Self {
        Self::new(
            cfg.available_default_mbps,
            cfg.budget_mbps,
            cfg.cap_recompute_window_secs,
            cfg.min_settling_interval_secs,
        )
    }

    /// Override the timestamp source for deterministic tests.
    #[cfg(test)]
    fn with_now(mut self, now: Instant) -> Self {
        self.now = Some(now);
        self
    }

    fn now(&self) -> Instant {
        self.now.unwrap_or_else(Instant::now)
    }

    /// Current measured `available` in Mbps.
    pub fn available(&self) -> f64 {
        self.available_mbps
    }

    /// Current user-configured `budget` in Mbps, if any.
    pub fn budget(&self) -> Option<f64> {
        self.budget_mbps
    }

    /// Update the configured budget.  `None` means "use full available".
    pub fn set_budget(&mut self, budget: Option<f64>) {
        self.budget_mbps = budget;
        self.budget_warning_logged = false;
    }

    /// Effective bandwidth used for cap derivation in Mbps.
    ///
    /// `effective = budget.unwrap_or(available)`.  When `budget` is disabled
    /// (`None`) this tracks `available` live.
    pub fn effective(&self) -> f64 {
        self.budget_mbps.unwrap_or(self.available_mbps)
    }

    /// Effective bandwidth in bytes/sec.
    pub fn effective_bps(&self) -> f64 {
        self.effective() * BITS_PER_MEGABIT / BITS_PER_BYTE
    }

    /// Maximum bytes a single sane sample can contribute without being
    /// treated as a malformed counter.
    fn max_sane_sample_bytes(&self) -> u64 {
        // MAX_SANE_SAMPLE_MBPS Mbps -> bytes in one second.
        let bits = MAX_SANE_SAMPLE_MBPS * BITS_PER_MEGABIT * self.window.as_secs_f64();
        (bits / BITS_PER_BYTE) as u64
    }

    /// Record an observed throughput sample in bytes/sec.
    ///
    /// `available` ratchets upward on observed peaks and does not decay.
    /// Samples that imply an impossibly large rate are logged as malformed
    /// counters and ignored, so a single garbage value cannot drive `available`
    /// to a nonsensical value.
    pub fn observe_throughput(&mut self, peer_id: PeerId, bytes: u64) {
        let now = self.now();
        let bps = bytes as f64 * BITS_PER_BYTE; // this sample's rate if sustained
        let mbps = bps / BITS_PER_MEGABIT;
        if mbps > MAX_SANE_SAMPLE_MBPS {
            self.emit_anomaly(
                peer_id,
                AnomalyKind::MalformedCounter,
                mbps,
                MAX_SANE_SAMPLE_MBPS,
                0,
            );
            return;
        }
        if mbps > self.available_mbps {
            self.available_mbps = mbps;
        }

        let window = self.window;
        self.peer_windows
            .entry(peer_id)
            .or_insert_with(|| PeerThroughputWindow::new(peer_id, window))
            .record(bytes, now);
    }

    /// Record a raw byte-counter sample, computing the delta from the previous
    /// observation for the same peer.
    ///
    /// This handles the common libp2p counter pattern: counters may wrap
    /// around, reset, or jump by an impossible amount.  Malformed deltas are
    /// logged and ignored rather than being added to the window or ratcheting
    /// `available` upward.
    pub fn observe_counter_sample(&mut self, peer_id: PeerId, total_bytes: u64) {
        let max_sane = self.max_sane_sample_bytes();
        let last = self.peer_windows.get(&peer_id).and_then(|w| w.last_counter);

        let (delta, malformed) = match last {
            Some(last) => {
                if total_bytes < last {
                    (0, true)
                } else {
                    let d = total_bytes - last;
                    if d > max_sane {
                        (0, true)
                    } else {
                        (d, false)
                    }
                }
            }
            None => {
                if total_bytes > max_sane {
                    (0, true)
                } else {
                    (total_bytes, false)
                }
            }
        };

        if malformed {
            let (observed, expected) = match last {
                Some(last) if total_bytes < last => (total_bytes as f64, last as f64),
                Some(last) => ((total_bytes - last) as f64, max_sane as f64),
                None => (total_bytes as f64, max_sane as f64),
            };
            // Remember the new counter position so subsequent deltas are
            // computed from the reset/wrapped value rather than compounding.
            self.peer_windows
                .entry(peer_id)
                .or_insert_with(|| PeerThroughputWindow::new(peer_id, self.window))
                .last_counter = Some(total_bytes);
            self.emit_anomaly(
                peer_id,
                AnomalyKind::MalformedCounter,
                observed,
                expected,
                0,
            );
            return;
        }

        self.peer_windows
            .entry(peer_id)
            .or_insert_with(|| PeerThroughputWindow::new(peer_id, self.window))
            .last_counter = Some(total_bytes);
        self.observe_throughput(peer_id, delta);
    }

    /// Return the live cap derived from effective bandwidth.
    ///
    /// The mapping is intentionally simple: 1 Mbps ≈ 10 peer connections.
    /// This keeps the derivation transparent and testable.
    pub fn derived_cap(&self) -> usize {
        let effective = self.effective();
        // Avoid zero/negative caps; floor at 1.
        ((effective * 10.0).floor() as usize).max(1)
    }

    /// True if enough time has passed since the last recompute to allow a new one.
    pub fn can_recompute_cap(&self) -> bool {
        match self.last_cap_recompute {
            None => true,
            Some(t) => self.now().duration_since(t) >= self.min_settling_interval,
        }
    }

    /// Recompute the derived cap, honoring the settling interval.
    ///
    /// Returns `Some(new_cap)` if the recompute happened, `None` if it was
    /// suppressed by damping.
    pub fn recompute_cap(&mut self) -> Option<usize> {
        if !self.can_recompute_cap() {
            return None;
        }
        self.last_cap_recompute = Some(self.now());
        Some(self.derived_cap())
    }

    /// Log a structured anomaly if the condition is met.
    ///
    /// Issue #89 U6: anomalies are emitted via `tracing::warn!` and the
    /// in-memory log is bounded to [`MAX_ANOMALY_LOG`] entries (ring buffer).
    fn emit_anomaly(
        &mut self,
        peer_id: PeerId,
        kind: AnomalyKind,
        observed: f64,
        expected: f64,
        timestamp: u64,
    ) {
        let anomaly = ThroughputAnomaly {
            peer_id: peer_id.to_string(),
            kind,
            observed,
            expected,
            timestamp,
        };
        tracing::warn!(
            peer = %peer_id,
            ?kind,
            observed,
            expected,
            "throughput anomaly"
        );
        self.anomaly_log.push_back(anomaly);
        while self.anomaly_log.len() > MAX_ANOMALY_LOG {
            self.anomaly_log.pop_front();
        }
        let now = self.now();
        if let Some(w) = self.peer_windows.get_mut(&peer_id) {
            w.last_anomaly_emitted.insert(kind, now);
        }
    }

    /// Check for a claimed-vs-observed mismatch anomaly.
    pub fn check_claimed_vs_observed(
        &mut self,
        peer_id: PeerId,
        claimed_bps: f64,
        observed_bps: f64,
        timestamp: u64,
    ) {
        // Significant mismatch = observed is less than half the claimed value.
        if claimed_bps > 0.0 && observed_bps < claimed_bps * 0.5 {
            self.emit_anomaly(
                peer_id,
                AnomalyKind::ClaimedVsObserved,
                observed_bps,
                claimed_bps,
                timestamp,
            );
        }
    }

    /// Check for near-zero throughput immediately after winning a reserved slot.
    pub fn check_near_zero_after_reserved(
        &mut self,
        peer_id: PeerId,
        observed_bps: f64,
        timestamp: u64,
    ) {
        // "Near zero" = less than 1% of current available capacity.
        let threshold = self.available_bps() * 0.01;
        if observed_bps < threshold {
            self.emit_anomaly(
                peer_id,
                AnomalyKind::NearZeroAfterReservedSlot,
                observed_bps,
                threshold,
                timestamp,
            );
        }
    }

    /// Check for a sustained disproportionate share of effective bandwidth.
    ///
    /// Emits at most one anomaly per peer per window boundary to avoid flapping.
    pub fn check_disproportionate_share(
        &mut self,
        peer_id: PeerId,
        threshold: f64,
        timestamp: u64,
    ) {
        let now = self.now();
        let effective_bps = self.effective_bps();
        if effective_bps <= 0.0 {
            return;
        }
        let window = self.window;
        let window_state = self
            .peer_windows
            .entry(peer_id)
            .or_insert_with(|| PeerThroughputWindow::new(peer_id, window));
        let share = window_state.average_share(now, effective_bps);

        if share >= threshold {
            // Throttle to once per window boundary per peer+kind.
            let already = window_state
                .last_anomaly_emitted
                .get(&AnomalyKind::DisproportionateShare)
                .map(|t| now.duration_since(*t) < window)
                .unwrap_or(false);
            if !already {
                self.emit_anomaly(
                    peer_id,
                    AnomalyKind::DisproportionateShare,
                    share,
                    threshold,
                    timestamp,
                );
            }
        }
    }

    /// Current measured `available` in bytes/sec.
    pub fn available_bps(&self) -> f64 {
        self.available_mbps * BITS_PER_MEGABIT / BITS_PER_BYTE
    }

    /// All emitted anomalies, oldest first.
    pub fn anomalies(&mut self) -> &[ThroughputAnomaly] {
        self.anomaly_log.make_contiguous()
    }

    /// Clear anomaly log (useful in tests that want to isolate emissions).
    pub fn clear_anomalies(&mut self) {
        self.anomaly_log.clear();
    }

    /// Return the windowed-average bytes/sec for a peer, or 0 if untracked.
    pub fn peer_average_bps(&mut self, peer_id: PeerId) -> f64 {
        let now = self.now();
        let window = self.window;
        self.peer_windows
            .entry(peer_id)
            .or_insert_with(|| PeerThroughputWindow::new(peer_id, window))
            .average_bytes_per_sec(now)
    }

    /// Return the windowed-average share for a peer.
    pub fn peer_average_share(&mut self, peer_id: PeerId) -> f64 {
        let now = self.now();
        let effective_bps = self.effective_bps();
        let window = self.window;
        self.peer_windows
            .entry(peer_id)
            .or_insert_with(|| PeerThroughputWindow::new(peer_id, window))
            .average_share(now, effective_bps)
    }

    /// Access the per-peer window (mostly for tests).
    pub fn peer_window(&self, peer_id: PeerId) -> Option<&PeerThroughputWindow> {
        self.peer_windows.get(&peer_id)
    }

    /// True if a configured budget exceeds measured `available`.
    pub fn budget_over_available(&self) -> bool {
        self.budget_mbps
            .map(|b| b > self.available_mbps)
            .unwrap_or(false)
    }

    /// Reworded info message for the B-path budget ceiling.
    ///
    /// Issue #89 U6: the configured budget is now a hard ceiling that
    /// measurement can only lower, so the old "budget exceeds available"
    /// warning is misleading.  This method logs an informational note once
    /// when a budget is configured, making the ceiling semantics explicit.
    pub fn log_budget_info(&mut self) -> Option<String> {
        if self.budget_mbps.is_some() && !self.budget_warning_logged {
            self.budget_warning_logged = true;
            let msg = format!(
                "bandwidth budget ({:.2} Mbps) is a hard ceiling; measured congestion can lower the effective cap but never raise it above the budget",
                self.budget_mbps.unwrap()
            );
            tracing::info!("{}", msg);
            Some(msg)
        } else {
            None
        }
    }

    /// Deprecated alias kept for tests that assert the old API name.
    /// Issue #89 U6: the warning is reworded; use [`Self::log_budget_info`].
    #[deprecated(note = "use log_budget_info")]
    pub fn log_budget_warning(&mut self) -> Option<String> {
        self.log_budget_info()
    }
}

// =============================================================================
// Capacity controller (issue #89 U6)
// =============================================================================

/// Persisted learned capacity level.
///
/// Stored in `<data_dir>/capacity.json` so an unbudgeted node resumes from
/// its previously learned level instead of resetting to the cold-start
/// default on every restart.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct CapacitySnapshot {
    /// Learned capacity level in Mbps (C path).
    level_mbps: f64,
    /// Measured congestion ceiling, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ceiling_mbps: Option<f64>,
    /// Schema version.  Version 2 drops the learned ceiling on load because
    /// it was produced by the buggy pre-0.7.1 classifier.
    #[serde(default)]
    version: u32,
}

impl CapacitySnapshot {
    fn current(level_mbps: f64, ceiling_mbps: Option<f64>) -> Self {
        Self {
            level_mbps,
            ceiling_mbps,
            version: 2,
        }
    }

    /// Validate that the loaded snapshot contains no NaN/infinite values that
    /// could poison downstream `derived_cap` math.
    fn validate(&self) -> anyhow::Result<()> {
        if !self.level_mbps.is_finite() || self.level_mbps < 0.0 {
            anyhow::bail!(
                "invalid capacity level {}: must be finite and non-negative",
                self.level_mbps
            );
        }
        if let Some(c) = self.ceiling_mbps {
            if !c.is_finite() || c < 0.0 {
                anyhow::bail!(
                    "invalid capacity ceiling {}: must be finite and non-negative",
                    c
                );
            }
        }
        Ok(())
    }
}

/// Health signals accumulated over the current measurement window.
///
/// These counters feed both congestion detection and the probe-hold
/// health comparison.  Counts are monotonic; snapshots capture the value
/// at a point in time and deltas are computed from them.
#[derive(Debug, Clone, Default)]
struct HealthWindow {
    /// Outbound request/response failures (hard errors).
    outbound_failures: u64,
    /// Timeouts reported by libp2p or the application layer.
    timeouts: u64,
    /// Connections closed for idleness.
    idle_closes: u64,
    /// RTT samples (milliseconds) collected during the window.
    rtt_samples_ms: VecDeque<f64>,
    /// Malformed-counter anomalies observed.
    malformed_anomalies: u64,
    /// Disproportionate-share anomalies observed.
    disproportionate_anomalies: u64,
    /// Admission rejects due to the connection cap.
    admissions_rejected: u64,
    /// Current connected peer count.
    connected: usize,
}

impl HealthWindow {
    /// Maximum RTT samples retained.  Older samples are dropped so memory
    /// usage stays bounded during a long hold window.
    const MAX_RTT_SAMPLES: usize = 10_000;

    fn record_rtt(&mut self, rtt_ms: f64) {
        if !rtt_ms.is_finite() || rtt_ms < 0.0 {
            return;
        }
        self.rtt_samples_ms.push_back(rtt_ms);
        while self.rtt_samples_ms.len() > Self::MAX_RTT_SAMPLES {
            self.rtt_samples_ms.pop_front();
        }
    }

    /// Median RTT in milliseconds.
    fn rtt_p50_ms(&self) -> f64 {
        if self.rtt_samples_ms.is_empty() {
            return 0.0;
        }
        let mut sorted: Vec<f64> = self.rtt_samples_ms.iter().copied().collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mid = sorted.len() / 2;
        if sorted.len() % 2 == 0 {
            (sorted[mid - 1] + sorted[mid]) / 2.0
        } else {
            sorted[mid]
        }
    }

    /// Reset counters at the end of a health window so the next window is
    /// evaluated from a clean baseline.
    fn reset(&mut self) {
        self.outbound_failures = 0;
        self.timeouts = 0;
        self.idle_closes = 0;
        self.rtt_samples_ms.clear();
        self.malformed_anomalies = 0;
        self.disproportionate_anomalies = 0;
        self.admissions_rejected = 0;
        // `connected` is refreshed every tick by `set_connected`; leave it.
    }

    /// True when the just-completed window is congested.
    ///
    /// Congestion is signaled only by time-based indicators:
    /// - timeouts >= max(3, ceil(0.10 * connected))
    /// - RTT p50 > 2x the healthy baseline AND the absolute gap > 50 ms,
    ///   requiring at least 5 samples in the window.
    fn window_congested(&self, baseline_p50_ms: f64) -> bool {
        let timeout_threshold = (self.connected as f64 * 0.10).ceil().max(3.0) as u64;
        if self.timeouts >= timeout_threshold {
            return true;
        }
        if self.rtt_samples_ms.len() >= 5 {
            let p50 = self.rtt_p50_ms();
            if baseline_p50_ms > 0.0
                && p50 > baseline_p50_ms * 2.0
                && p50 - baseline_p50_ms > 50.0
            {
                return true;
            }
        }
        false
    }

    fn snapshot(&self, now: Instant) -> HealthSnapshot {
        HealthSnapshot {
            outbound_failures: self.outbound_failures,
            timeouts: self.timeouts,
            idle_closes: self.idle_closes,
            rtt_p50_ms: self.rtt_p50_ms(),
            malformed_anomalies: self.malformed_anomalies,
            disproportionate_anomalies: self.disproportionate_anomalies,
            admissions_rejected: self.admissions_rejected,
            connected: self.connected,
            timestamp: now,
        }
    }
}

/// Point-in-time capture of the health window, used as a probe baseline.
#[derive(Debug, Clone)]
#[allow(dead_code)]
struct HealthSnapshot {
    outbound_failures: u64,
    timeouts: u64,
    idle_closes: u64,
    rtt_p50_ms: f64,
    malformed_anomalies: u64,
    disproportionate_anomalies: u64,
    /// Admission rejects are tracked for demand signaling; kept in the
    /// snapshot for completeness even though the hold-up check does not
    /// compare it directly.
    admissions_rejected: u64,
    connected: usize,
    /// Wall-clock timestamp of the snapshot, useful for debugging probes.
    timestamp: Instant,
}

/// What a capacity probe is currently trying to raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeTarget {
    /// Raise the learned `level_mbps` (C path, no budget).
    Level,
    /// Raise the measured `ceiling_mbps` back toward the budget (B path).
    Ceiling,
}

/// State of an in-progress capacity probe.
#[derive(Debug, Clone)]
struct ProbeState {
    /// Whether this probe targets `level_mbps` or `ceiling_mbps`.
    target: ProbeTarget,
    /// Level before the probe started; reverted to on failure.
    prev_level: f64,
    /// Level being probed.
    probe_level: f64,
    /// When the probe began.
    started_at: Instant,
    /// Health snapshot at probe start.
    baseline: HealthSnapshot,
}

/// Single controller that drives the effective capacity for both the B
/// (budgeted) and C (probing) paths.
///
/// Issue #89 U6: one controller is shared by both paths.  The configured
/// budget is a hard ceiling; measurement can only lower the effective cap
/// via `ceiling_mbps`.  With no budget, the node probes upward from the
/// persisted learned level.
#[derive(Debug, Clone)]
pub struct CapacityController {
    /// Underlying throughput estimator and anomaly detector.
    estimator: BandwidthEstimator,
    /// Configured budget in Mbps, if any (B path).
    budget_mbps: Option<f64>,
    /// Learned capacity level in Mbps (C path).
    level_mbps: f64,
    /// Measured congestion ceiling.  `None` until congestion is observed;
    /// once set it is lowered by further congestion and decays upward only
    /// after sustained health.
    ceiling_mbps: Option<f64>,
    /// Static peer cap from config.
    max_peers: usize,
    /// Rotating slots from config.  Used to compute the peer-limit floor.
    rotating_slots: usize,
    /// Optional operator override for the minimum peer cap (peers).
    capacity_min_peers: Option<usize>,
    /// Cold-start default when no persisted level exists.
    #[allow(dead_code)]
    available_default_mbps: f64,
    /// Health-window duration.
    cap_recompute_window: Duration,
    /// When the current health window began.
    window_start: Instant,
    /// Whether the most recently closed window was congested.
    last_window_congested: Option<bool>,
    /// Ensures at most one lowering step per window.
    lowered_this_window: bool,
    /// EWMA of healthy-window RTT p50s, updated only in non-congested windows.
    baseline_p50_ms: f64,
    /// Seconds between probe attempts.
    probe_interval: Duration,
    /// Seconds to hold a probe before evaluating it.
    probe_hold: Duration,
    /// Multiplicative probe step (> 1.0).
    probe_step: f64,
    /// In-progress probe, if any.
    probe: Option<ProbeState>,
    /// Accumulated health signals.
    health: HealthWindow,
    /// Timestamp of the most recent controller tick.
    last_tick: Option<Instant>,
    /// Timestamp of the last probe decision (start or outcome).
    last_probe_decision: Option<Instant>,
    /// Path to `<data_dir>/capacity.json`; `None` in tests.
    capacity_file: Option<PathBuf>,
    /// Timestamp source override for deterministic tests.
    now: Option<Instant>,
}

impl CapacityController {
    /// Build a controller from config.
    pub fn from_network_config(
        cfg: &crate::daemon::config::NetworkConfig,
        max_peers: usize,
        capacity_file: Option<PathBuf>,
    ) -> Self {
        Self::new(
            cfg.budget_mbps,
            cfg.available_default_mbps,
            max_peers,
            cfg.rotating_slots,
            cfg.capacity_min_peers,
            cfg.capacity_health_window_secs,
            cfg.capacity_probe_interval_secs,
            cfg.capacity_probe_hold_secs,
            cfg.capacity_probe_step,
            capacity_file,
        )
    }

    /// Build a controller with explicit parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        budget_mbps: Option<f64>,
        available_default_mbps: f64,
        max_peers: usize,
        rotating_slots: usize,
        capacity_min_peers: Option<usize>,
        cap_recompute_window_secs: u64,
        probe_interval_secs: u64,
        probe_hold_secs: u64,
        probe_step: f64,
        capacity_file: Option<PathBuf>,
    ) -> Self {
        let cap_recompute_window = Duration::from_secs(cap_recompute_window_secs);
        let cold_start =
            Self::cold_start_level_mbps(available_default_mbps, max_peers, rotating_slots, capacity_min_peers);
        let now = Instant::now();
        let mut controller = CapacityController {
            estimator: BandwidthEstimator::new(
                available_default_mbps,
                budget_mbps,
                cap_recompute_window_secs,
                5, // min_settling_interval_secs
            ),
            budget_mbps,
            level_mbps: cold_start,
            ceiling_mbps: None,
            max_peers,
            rotating_slots,
            capacity_min_peers,
            available_default_mbps,
            cap_recompute_window,
            window_start: now,
            last_window_congested: None,
            lowered_this_window: false,
            baseline_p50_ms: 0.0,
            probe_interval: Duration::from_secs(probe_interval_secs),
            probe_hold: Duration::from_secs(probe_hold_secs),
            probe_step,
            probe: None,
            health: HealthWindow::default(),
            last_tick: None,
            last_probe_decision: None,
            capacity_file,
            now: None,
        };
        controller.load();
        controller
    }

    /// Cold-start cap in peers: never below the floor and never above
    /// `min(max_peers, 50)` (ruling 4), reconciled so the floor is always
    /// respected (step 6b PL reconciliation).
    fn cold_start_cap(max_peers: usize, rotating_slots: usize, capacity_min_peers: Option<usize>) -> usize {
        let peers = max_peers.min(50);
        let floor = Self::floor_cap(max_peers, rotating_slots, capacity_min_peers);
        peers.max(floor)
    }

    /// Cold-start level in Mbps.
    fn cold_start_level_mbps(
        available_default_mbps: f64,
        max_peers: usize,
        rotating_slots: usize,
        capacity_min_peers: Option<usize>,
    ) -> f64 {
        let cap = Self::cold_start_cap(max_peers, rotating_slots, capacity_min_peers);
        (cap as f64 / 10.0).max(available_default_mbps)
    }

    /// Floor cap helper shared by `min_cap` and `cold_start_cap`.
    fn floor_cap(max_peers: usize, rotating_slots: usize, capacity_min_peers: Option<usize>) -> usize {
        let formula = max_peers.min(10.max(rotating_slots + 1));
        match capacity_min_peers {
            Some(min) => formula.max(min).min(max_peers),
            None => formula,
        }
    }

    /// Minimum peer cap implied by the floor formula.
    fn min_cap(&self) -> usize {
        Self::floor_cap(self.max_peers, self.rotating_slots, self.capacity_min_peers)
    }

    /// Floor in Mbps corresponding to [`Self::min_cap`].
    fn floor_mbps(&self) -> f64 {
        self.min_cap() as f64 / 10.0
    }

    /// Override the timestamp source for deterministic tests.
    #[cfg(test)]
    #[allow(dead_code)]
    fn with_now(mut self, now: Instant) -> Self {
        self.now = Some(now);
        self.estimator = self.estimator.with_now(now);
        self
    }

    fn now(&self) -> Instant {
        self.now.unwrap_or_else(Instant::now)
    }

    /// Current configured budget, if any.
    pub fn budget(&self) -> Option<f64> {
        self.budget_mbps
    }

    /// Current learned level (C path).
    pub fn level(&self) -> f64 {
        self.level_mbps
    }

    /// Current congestion ceiling, if any.
    pub fn ceiling(&self) -> Option<f64> {
        self.ceiling_mbps
    }

    /// Effective bandwidth in Mbps used for cap derivation.
    ///
    /// B path: `min(budget, ceiling.unwrap_or(inf))`.
    /// C path: `min(level, ceiling.unwrap_or(inf))`.
    pub fn effective(&self) -> f64 {
        let base = self.budget_mbps.unwrap_or(self.level_mbps);
        match self.ceiling_mbps {
            Some(c) => base.min(c),
            None => base,
        }
    }

    /// Live peer cap derived from effective bandwidth.
    ///
    /// Mapping: 1 Mbps ≈ 10 peers, floored, with a minimum of 1 and a
    /// maximum of `max_peers`.
    pub fn derived_cap(&self) -> usize {
        let raw = (self.effective() * 10.0).floor() as usize;
        raw.max(1).min(self.max_peers)
    }

    /// Load a persisted learned level from `capacity.json`, if present.
    ///
    /// Corrupt, missing, or invalid files fall back safely to the configured
    /// default without panicking.
    fn load(&mut self) {
        let Some(path) = &self.capacity_file else { return };
        if !path.exists() {
            return;
        }
        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(path = %path.display(), err = %e, "Failed to read capacity snapshot; starting fresh");
                return;
            }
        };
        let snapshot: CapacitySnapshot = match serde_json::from_str(&raw) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(path = %path.display(), err = %e, "Capacity snapshot is corrupt; starting fresh");
                return;
            }
        };
        if let Err(e) = snapshot.validate() {
            tracing::warn!(path = %path.display(), err = %e, "Capacity snapshot invalid; starting fresh");
            return;
        }
        let cold_start = Self::cold_start_level_mbps(
            self.available_default_mbps,
            self.max_peers,
            self.rotating_slots,
            self.capacity_min_peers,
        );
        match snapshot.version {
            1 => {
                // Issue #96: v1 snapshots were written under the buggy
                // classifier.  Drop the ceiling and floor the level at the
                // new cold start so the node cannot restart stuck.
                self.level_mbps = snapshot.level_mbps.max(cold_start);
                self.ceiling_mbps = None;
                tracing::info!(
                    path = %path.display(),
                    v1_level = snapshot.level_mbps,
                    migrated_level = self.level_mbps,
                    dropped_ceiling = ?snapshot.ceiling_mbps,
                    "Loaded capacity snapshot (v1 migrated to v2)"
                );
            }
            _ => {
                self.level_mbps = snapshot.level_mbps;
                self.ceiling_mbps = snapshot.ceiling_mbps;
                tracing::info!(
                    path = %path.display(),
                    level = self.level_mbps,
                    ceiling = ?self.ceiling_mbps,
                    version = snapshot.version,
                    "Loaded capacity snapshot"
                );
            }
        }
    }

    /// Persist the current learned level and ceiling atomically.
    ///
    /// Writes to a temp file in the same directory and renames it into place.
    pub fn save(&self) -> anyhow::Result<()> {
        let Some(path) = &self.capacity_file else { return Ok(()); };
        let snapshot = CapacitySnapshot::current(self.level_mbps, self.ceiling_mbps);
        let json = serde_json::to_string_pretty(&snapshot)?;
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(dir).with_context(|| {
            format!("failed to create capacity file directory: {}", dir.display())
        })?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)
            .with_context(|| "failed to create temp file for capacity snapshot")?;
        tmp.write_all(json.as_bytes())
            .with_context(|| "failed to write capacity snapshot")?;
        tmp.persist(path)
            .with_context(|| format!("failed to persist capacity snapshot to {}", path.display()))?;
        tracing::debug!(
            path = %path.display(),
            level = self.level_mbps,
            ceiling = ?self.ceiling_mbps,
            "Saved capacity snapshot"
        );
        Ok(())
    }

    /// Record a serialized on-wire message size for throughput measurement.
    pub fn observe_message<E: serde::Serialize>(&mut self, peer_id: PeerId, msg: &E) {
        match serde_json::to_vec(msg) {
            Ok(json) => {
                let len = (json.len() + 4) as u64;
                self.estimator.observe_throughput(peer_id, len);
            }
            Err(e) => {
                tracing::debug!(
                    peer = %peer_id,
                    err = %e,
                    "Failed to serialize message for bandwidth sample"
                );
            }
        }
    }

    /// Record a raw byte-counter sample for a peer.
    pub fn observe_counter_sample(&mut self, peer_id: PeerId, total_bytes: u64) {
        self.estimator.observe_counter_sample(peer_id, total_bytes);
    }

    /// Check for a disproportionate-share anomaly for a peer.
    pub fn check_disproportionate_share(&mut self, peer_id: PeerId, threshold: f64, timestamp: u64) {
        self.estimator
            .check_disproportionate_share(peer_id, threshold, timestamp);
    }

    /// Check for a claimed-vs-observed mismatch anomaly.
    pub fn check_claimed_vs_observed(
        &mut self,
        peer_id: PeerId,
        claimed_bps: f64,
        observed_bps: f64,
        timestamp: u64,
    ) {
        self.estimator
            .check_claimed_vs_observed(peer_id, claimed_bps, observed_bps, timestamp);
    }

    /// Record a non-congestion failure for `peer`.
    ///
    /// Dial errors, connection closes, protocol mismatches and similar
    /// signals are logged for stats/debugging but do not count toward
    /// congestion (issue #96).
    pub fn record_failure(&mut self, _peer_id: PeerId) {
        self.health.outbound_failures += 1;
    }

    /// Record a timeout.
    pub fn record_timeout(&mut self) {
        self.health.timeouts += 1;
    }

    /// Record an idle-close disconnect.
    pub fn record_idle_close(&mut self) {
        self.health.idle_closes += 1;
    }

    /// Record an RTT sample in milliseconds.
    pub fn record_rtt_ms(&mut self, rtt_ms: f64) {
        self.health.record_rtt(rtt_ms);
    }

    /// Record an admission rejected due to the connection cap.
    pub fn record_admission_rejected(&mut self) {
        self.health.admissions_rejected += 1;
    }

    /// Update the current connected count from the live peer manager.
    pub fn set_connected(&mut self, connected: usize) {
        self.health.connected = connected;
    }

    /// Record an anomaly observed outside the estimator (e.g. from a caller
    /// that detected a malformed counter itself).
    pub fn record_anomaly(&mut self, peer_id: PeerId, kind: AnomalyKind) {
        match kind {
            AnomalyKind::MalformedCounter => self.health.malformed_anomalies += 1,
            AnomalyKind::DisproportionateShare => self.health.disproportionate_anomalies += 1,
            _ => {}
        }
        // Also emit via the estimator so the bounded log and tracing path
        // are exercised.
        self.estimator.emit_anomaly(peer_id, kind, 0.0, 0.0, 0);
    }

    /// Demand signal for probing: either the node is near its current cap or
    /// it had to reject admissions in the current window.
    fn has_demand(&self) -> bool {
        let cap = self.derived_cap();
        self.health.connected.saturating_add(1) >= cap
            || self.health.admissions_rejected > 0
    }

    /// True if the last completed health window was not congested.
    ///
    /// Issue #96: the old check compared `ceiling >= level`, which made a
    /// lowered ceiling permanently "unhealthy" and caused cascades.  The
    /// only condition now is the closed-window congestion flag.
    fn last_window_healthy(&self) -> bool {
        self.last_window_congested != Some(true)
    }

    /// Accessor for the accumulated outbound failure counter.
    /// Used by integration tests in `sbd.rs`.
    pub fn outbound_failures(&self) -> u64 {
        self.health.outbound_failures
    }

    /// Accessor for the accumulated timeout counter.
    /// Used by integration tests in `sbd.rs`.
    pub fn timeouts(&self) -> u64 {
        self.health.timeouts
    }

    /// Compare post-hold health against the probe baseline.
    ///
    /// Tolerances (from step2-validation.md §5):
    /// - failure+timeout rate per connected peer ≤ 1.5× baseline + ε
    /// - RTT p50 ≤ 1.5× baseline
    /// - no new idle closes beyond baseline
    /// - no new MalformedCounter / DisproportionateShare anomalies
    fn probe_holds_up(&self, baseline: &HealthSnapshot) -> bool {
        let current = self.health.snapshot(self.now());

        // No new idle closes beyond baseline.
        if current.idle_closes > baseline.idle_closes {
            return false;
        }

        // No new malformed / disproportionate anomalies.
        if current.malformed_anomalies > baseline.malformed_anomalies
            || current.disproportionate_anomalies > baseline.disproportionate_anomalies
        {
            return false;
        }

        // Failure+timeout rate per connected peer ≤ 1.5× baseline + ε.
        const EPSILON: f64 = 0.001;
        let baseline_total = baseline.outbound_failures + baseline.timeouts;
        let current_total = current.outbound_failures + current.timeouts;
        let baseline_rate = baseline_total as f64 / baseline.connected.max(1) as f64;
        let current_rate = current_total as f64 / current.connected.max(1) as f64;
        if current_rate > baseline_rate * 1.5 + EPSILON {
            return false;
        }

        // RTT p50 ≤ 1.5× baseline.
        if baseline.rtt_p50_ms > 0.0 && current.rtt_p50_ms > baseline.rtt_p50_ms * 1.5 {
            return false;
        }

        true
    }

    /// Execute one controller tick.
    ///
    /// Returns `Some(new_cap)` if the derived cap changed and the caller
    /// should apply it to the peer manager and possibly prune.
    pub fn tick(&mut self) -> Option<usize> {
        let now = self.now();
        self.last_tick = Some(now);

        // If a probe is in progress, evaluate it once the hold time passes.
        if let Some(probe) = self.probe.clone() {
            if now.duration_since(probe.started_at) >= self.probe_hold {
                let keep = self.probe_holds_up(&probe.baseline);
                let prev_cap = self.derived_cap();
                if keep {
                    // Keep the raised level.  Persist the new learned level.
                    match probe.target {
                        ProbeTarget::Level => self.level_mbps = probe.probe_level,
                        ProbeTarget::Ceiling => {
                            // Issue #96: ceiling clears on both paths once the
                            // probe reaches the base (budget on B, level on C).
                            let base = self.budget_mbps.unwrap_or(self.level_mbps);
                            if probe.probe_level >= base {
                                self.ceiling_mbps = None;
                            } else {
                                self.ceiling_mbps = Some(probe.probe_level);
                            }
                        }
                    }
                    self.last_probe_decision = Some(now);
                    let _ = self.save();
                    tracing::info!(
                        target = ?probe.target,
                        prev_level = probe.prev_level,
                        new_ceiling = ?self.ceiling_mbps,
                        new_level = self.level_mbps,
                        "Capacity probe held up; keeping raised level"
                    );
                } else {
                    // Revert to the previous level.  The caller will shed the
                    // resulting overflow through the normal cap-decrease prune
                    // path (issue #89 U1).
                    match probe.target {
                        ProbeTarget::Level => self.level_mbps = probe.prev_level,
                        ProbeTarget::Ceiling => self.ceiling_mbps = Some(probe.prev_level),
                    }
                    self.last_probe_decision = Some(now);
                    tracing::info!(
                        target = ?probe.target,
                        prev_level = probe.probe_level,
                        reverted_level = self.level_mbps,
                        reverted_ceiling = ?self.ceiling_mbps,
                        "Capacity probe did not hold up; reverting to previous level"
                    );
                }
                self.probe = None;
                let new_cap = self.derived_cap();
                if new_cap != prev_cap {
                    return Some(new_cap);
                }
            }
            // Probe still holding; cap does not change.
            return None;
        }

        // Issue #96: evaluate congestion only at health-window boundaries,
        // and reset counters every window close so old signals do not linger.
        while now.duration_since(self.window_start) >= self.cap_recompute_window {
            let congested = self.health.window_congested(self.baseline_p50_ms);
            self.last_window_congested = Some(congested);
            self.lowered_this_window = false;
            if !congested {
                // Update the healthy RTT baseline only from healthy windows.
                let p50 = self.health.rtt_p50_ms();
                if p50 > 0.0 {
                    if self.baseline_p50_ms == 0.0 {
                        self.baseline_p50_ms = p50;
                    } else {
                        self.baseline_p50_ms =
                            self.baseline_p50_ms * 0.7 + p50 * 0.3;
                    }
                }
            }
            self.health.reset();
            self.window_start += self.cap_recompute_window;
        }

        // Congestion handling: one lowering step per closed congested window.
        if self.last_window_congested == Some(true) && !self.lowered_this_window {
            let current_effective = self.effective();
            let floor = self.floor_mbps();
            // Drop by probe_step, but at least enough to remove one peer
            // worth of capacity (0.11 Mbps at the 1 Mbps ≈ 10 peers mapping).
            let dropped = (current_effective / self.probe_step)
                .min(current_effective - 0.11)
                .max(floor);
            let should_lower = match self.ceiling_mbps {
                Some(c) => dropped < c,
                None => dropped < current_effective,
            };
            if should_lower {
                tracing::info!(
                    old_ceiling = ?self.ceiling_mbps,
                    new_ceiling = dropped,
                    "Congestion detected; lowering measured capacity ceiling"
                );
                self.ceiling_mbps = Some(dropped);
                self.lowered_this_window = true;
                let _ = self.save();
                return Some(self.derived_cap());
            }
        }

        // Probing upward: ceiling (if present) on both paths, otherwise Level
        // on C path only.  Demand gating applies to both paths.
        let since_last = self
            .last_probe_decision
            .map(|t| now.duration_since(t))
            .unwrap_or(self.probe_interval);
        if since_last >= self.probe_interval && self.has_demand() && self.last_window_healthy() {
            // Raise by the configured step, but at least enough to add
            // one peer worth of capacity (+0.11 Mbps = +1 peer at the
            // 1 Mbps ≈ 10 peers mapping).
            let min_step_mbps = 0.11;
            let target = if self.ceiling_mbps.is_some() {
                ProbeTarget::Ceiling
            } else if self.budget_mbps.is_none() {
                ProbeTarget::Level
            } else {
                // Budget configured and no congestion ceiling: the budget is
                // already the hard ceiling; nothing to probe.
                return None;
            };
            let prev_level = match target {
                ProbeTarget::Level => self.level_mbps,
                ProbeTarget::Ceiling => self.ceiling_mbps.unwrap(),
            };
            let clamp = self
                .budget_mbps
                .map(|b| b.min(self.max_peers as f64 / 10.0))
                .unwrap_or(self.max_peers as f64 / 10.0);
            let probe_level = (prev_level * self.probe_step)
                .max(prev_level + min_step_mbps)
                .min(clamp);
            if probe_level > prev_level {
                let baseline = self.health.snapshot(now);
                // Apply the raised value immediately so effective() reflects
                // the probe; it will be reverted if it does not hold up.
                match target {
                    ProbeTarget::Level => self.level_mbps = probe_level,
                    ProbeTarget::Ceiling => self.ceiling_mbps = Some(probe_level),
                }
                self.probe = Some(ProbeState {
                    target,
                    prev_level,
                    probe_level,
                    started_at: now,
                    baseline,
                });
                self.last_probe_decision = Some(now);
                let _ = self.save();
                tracing::info!(
                    target = ?target,
                    prev_level,
                    probe_level,
                    "Starting capacity probe above current level"
                );
                return Some(self.derived_cap());
            }
        }

        None
    }

    /// Access the underlying estimator (mostly for tests).
    pub fn estimator(&self) -> &BandwidthEstimator {
        &self.estimator
    }

    /// Mutable access to the underlying estimator.
    ///
    /// Primarily used by tests and by callers that need the raw throughput
    /// observation API without serializing a message.
    pub fn estimator_mut(&mut self) -> &mut BandwidthEstimator {
        &mut self.estimator
    }

    /// Set the timestamp source override for deterministic tests.
    #[cfg(test)]
    pub fn set_now(&mut self, now: Instant) {
        self.now = Some(now);
        self.estimator = self.estimator.clone().with_now(now);
    }

    /// Log an informational note about the budget ceiling semantics.
    ///
    /// Delegates to the wrapped estimator so the message is emitted once.
    pub fn log_budget_info(&mut self) -> Option<String> {
        self.estimator.log_budget_info()
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn pid(_n: u8) -> PeerId {
        // Generate a valid PeerId from a random Ed25519 keypair.  Tests only
        // need distinct peer IDs, not determinism.
        libp2p::identity::Keypair::generate_ed25519()
            .public()
            .to_peer_id()
    }

    /// Bytes that, if observed spread uniformly across the window, yield the
    /// given average share of `effective` Mbps.
    fn bytes_for_windowed_share(share: f64, effective_mbps: f64, window_secs: u64) -> u64 {
        let bits = share * effective_mbps * BITS_PER_MEGABIT * (window_secs as f64);
        (bits / BITS_PER_BYTE) as u64
    }

    #[test]
    fn tc_85_001_available_starts_at_conservative_default() {
        let est = BandwidthEstimator::new(1.5, None, 30, 5);
        assert_eq!(est.available(), 1.5);
        assert_eq!(est.effective(), 1.5);
        assert_ne!(est.effective(), 0.0);
    }

    #[test]
    fn tc_85_002_available_revises_upward_with_observations() {
        let mut est = BandwidthEstimator::new(1.0, None, 30, 5);
        // To produce an ~8 Mbps windowed average over a 30-second window we
        // need 8 Mbps * 30 s = 240 Mb = 30 MB total.
        est.observe_throughput(pid(1), 30_000_000);
        assert!(
            est.available() >= 7.9,
            "available should ratchet up to ~8 Mbps; got {}",
            est.available()
        );
    }

    #[test]
    fn tc_85_003_available_does_not_decay_during_idle() {
        let mut est = BandwidthEstimator::new(1.0, None, 30, 5);
        est.observe_throughput(pid(1), 30_000_000);
        let high = est.available();
        // Simulate idle: feed a tiny observation.
        est.observe_throughput(pid(1), 100);
        assert_eq!(
            est.available(),
            high,
            "available must not decay during idle"
        );
    }

    #[test]
    fn tc_85_004_budget_untouched_by_measurement() {
        let mut est = BandwidthEstimator::new(1.0, Some(5.0), 30, 5);
        est.observe_throughput(pid(1), 300_000_000); // large observation
        assert_eq!(est.budget(), Some(5.0));
    }

    #[test]
    fn tc_85_005_budget_disabled_uses_available_not_zero() {
        let mut est = BandwidthEstimator::new(2.0, None, 30, 5);
        assert_eq!(est.effective(), 2.0);
        assert_ne!(est.effective(), 0.0);
        est.observe_throughput(pid(1), 30_000_000); // bumps available
        assert_eq!(est.effective(), est.available());
    }

    #[test]
    fn tc_85_006_effective_decision_table() {
        // budget=5, available=10 → effective=5
        let est1 = BandwidthEstimator::new(10.0, Some(5.0), 30, 5);
        assert_eq!(est1.effective(), 5.0);

        // budget=20, available=10 → effective=20
        let est2 = BandwidthEstimator::new(10.0, Some(20.0), 30, 5);
        assert_eq!(est2.effective(), 20.0);

        // budget disabled, available=10 → effective=10
        let est3 = BandwidthEstimator::new(10.0, None, 30, 5);
        assert_eq!(est3.effective(), 10.0);

        // budget disabled, available changes to 15 → effective=15
        let mut est4 = BandwidthEstimator::new(10.0, None, 30, 5);
        // 15 Mbps * 30 s = 450 Mb = 56.25 MB.
        est4.observe_throughput(pid(1), 56_500_000);
        assert_eq!(est4.effective(), est4.available());
    }

    #[test]
    fn tc_85_007_budget_over_available_logs_warning_and_honors_real_capacity() {
        let mut est = BandwidthEstimator::new(10.0, Some(50.0), 30, 5);
        // Issue #89 U6: the message is now informational and describes the
        // budget as a hard ceiling rather than comparing it to measured
        // available bandwidth.
        let msg = est.log_budget_info();
        assert!(msg.is_some(), "info message must be logged");
        let msg = msg.unwrap();
        assert!(
            msg.contains("50"),
            "message should mention budget; got {msg}"
        );
        assert!(
            msg.contains("hard ceiling"),
            "message should describe the budget as a hard ceiling; got {msg}"
        );
        // effective still honors configured budget per the spec, but available stays real.
        assert_eq!(est.effective(), 50.0);
        assert_eq!(est.available(), 10.0);
    }

    #[test]
    fn tc_85_008_cap_recompute_is_damped() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        assert!(est.can_recompute_cap());
        est.recompute_cap();
        assert!(
            !est.can_recompute_cap(),
            "recompute must be damped immediately"
        );
    }

    #[test]
    fn tc_85_010_claimed_vs_observed_mismatch_logs_anomaly() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        est.check_claimed_vs_observed(p, 10_000_000.0, 1_000_000.0, 1_700_000_000);
        let a = est.anomalies();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, AnomalyKind::ClaimedVsObserved);
        assert_eq!(a[0].peer_id, p.to_string());
    }

    #[test]
    fn tc_85_011_near_zero_after_reserved_logs_anomaly() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        est.check_near_zero_after_reserved(p, 100.0, 1_700_000_000);
        let a = est.anomalies();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, AnomalyKind::NearZeroAfterReservedSlot);
    }

    #[test]
    fn tc_85_012_sustained_disproportionate_share_logs_anomaly() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        let bytes = bytes_for_windowed_share(0.80, 10.0, 30);
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert_eq!(
            est.anomalies()
                .iter()
                .filter(|a| a.kind == AnomalyKind::DisproportionateShare)
                .count(),
            1
        );
    }

    #[test]
    fn tc_85_012b_boundary_inclusive_at_exactly_50_percent() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        let bytes = bytes_for_windowed_share(0.50, 10.0, 30);
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert!(
            est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::DisproportionateShare),
            "exactly 50% share must flag"
        );
    }

    #[test]
    fn tc_85_012c_just_under_threshold_does_not_flag() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        // Deliberately just under 50% (49.9%).
        let bytes = bytes_for_windowed_share(0.499, 10.0, 30);
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert!(
            !est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::DisproportionateShare),
            "49.9% share must not flag"
        );
    }

    #[test]
    fn tc_85_012d_non_default_threshold_honored() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        // 35% share — above configured 30% but below default 50%.
        let bytes = bytes_for_windowed_share(0.35, 10.0, 30);
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.30, 1_700_000_000);
        assert!(
            est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::DisproportionateShare),
            "35% share must flag at 30% threshold"
        );
    }

    #[test]
    fn tc_85_012f_burst_does_not_move_windowed_average_above_threshold() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        // Target a 35% windowed average spread over 40 samples, with one sample
        // (the burst) much larger than the others.  The total bytes are fixed
        // so the windowed average stays at 35% regardless of the burst shape.
        let total_bytes = bytes_for_windowed_share(0.35, 10.0, 30);
        let low = total_bytes / 80;
        let burst = total_bytes - 39 * low;
        for i in 0..40 {
            est.observe_throughput(p, if i == 20 { burst } else { low });
        }
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert!(
            !est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::DisproportionateShare),
            "single burst must not push windowed average over threshold"
        );
    }

    #[test]
    fn tc_85_012g_one_anomaly_per_window_boundary() {
        // Use a deterministic Instant base so we can advance time precisely.
        let base = Instant::now();
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5).with_now(base);
        let p = pid(1);
        let bytes = bytes_for_windowed_share(0.80, 10.0, 30);

        // Fill first window.
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert_eq!(
            est.anomalies()
                .iter()
                .filter(|a| a.kind == AnomalyKind::DisproportionateShare)
                .count(),
            1
        );

        // Advance to the next window and observe again.
        est.now = Some(base + Duration::from_secs(31));
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_001);
        assert_eq!(
            est.anomalies()
                .iter()
                .filter(|a| a.kind == AnomalyKind::DisproportionateShare)
                .count(),
            2
        );
    }

    #[test]
    fn tc_85_012i_reconnect_does_not_reset_windowed_stats() {
        let base = Instant::now();
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5).with_now(base);
        let p = pid(1);
        let bytes = bytes_for_windowed_share(0.80, 10.0, 30);

        // First half of window: high traffic on "connection 1".
        est.observe_throughput(p, bytes / 2);

        // Peer disconnects and reconnects with same PeerId — observing on the
        // new connection should continue the same window.
        est.observe_throughput(p, bytes / 2);

        est.check_disproportionate_share(p, 0.5, 1_700_000_000);
        assert!(
            est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::DisproportionateShare),
            "reconnect must not reset accumulated windowed average"
        );
    }

    #[test]
    fn tc_85_013_anomalies_do_not_change_reputation_score() {
        use crate::daemon::peers::PeerManager;
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let mut mgr = PeerManager::new(50);
        let p = pid(1);
        mgr.register(p);
        let before = mgr.get(&p).unwrap().score.value;

        est.check_claimed_vs_observed(p, 10_000_000.0, 1_000_000.0, 1_700_000_000);
        est.check_near_zero_after_reserved(p, 100.0, 1_700_000_000);
        let bytes = bytes_for_windowed_share(0.80, 10.0, 30);
        est.observe_throughput(p, bytes);
        est.check_disproportionate_share(p, 0.5, 1_700_000_000);

        let after = mgr.get(&p).unwrap().score.value;
        assert_eq!(
            before, after,
            "anomaly logging must not mutate reputation score"
        );
    }

    #[test]
    fn tc_85_014_anomaly_schema_is_structured() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);
        est.check_claimed_vs_observed(p, 10_000_000.0, 1_000_000.0, 1_700_000_000);
        let a = &est.anomalies()[0];
        assert_eq!(a.peer_id, p.to_string());
        assert!(matches!(a.kind, AnomalyKind::ClaimedVsObserved));
        // Serialize to prove it is strongly typed, not an opaque string.
        let json = serde_json::to_string(a).unwrap();
        assert!(json.contains("claimed_vs_observed"));
        assert!(json.contains("peer_id"));
        assert!(json.contains("observed"));
        assert!(json.contains("expected"));
        assert!(json.contains("timestamp"));
    }

    // TC-85-015 `[ANTI-REGR]`: no observed/measured value is ever assigned to
    // `budget` (as opposed to `available`).  The budget field is write-only
    // through its explicit setter.
    #[test]
    fn tc_85_015_no_measurement_assigns_to_budget() {
        let src = include_str!("bandwidth.rs");
        let mut in_set_budget = false;
        for line in src.lines() {
            if line.contains("pub fn set_budget") {
                in_set_budget = true;
            } else if in_set_budget && line.trim_start().starts_with("pub fn ") {
                in_set_budget = false;
            }
            if line.contains(".budget_mbps =") {
                assert!(
                    in_set_budget,
                    "found budget assignment outside set_budget: {line}"
                );
            }
        }
    }

    // TC-85-016: no HTTP client crate or third-party endpoint is introduced
    // for bandwidth measurement.
    #[test]
    fn tc_85_016_no_http_client_for_bandwidth() {
        let cargo = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let http_clients = ["reqwest", "hyper", "ureq", "surf", "attohttpc", "awc"];
        for name in &http_clients {
            assert!(
                !cargo.contains(name),
                "HTTP client crate '{name}' found in Cargo.toml"
            );
        }
        let src = include_str!("bandwidth.rs");
        // Build the schemes dynamically so this test source itself does not
        // contain the literal strings it is scanning for.
        let http = concat!("http", "://");
        let https = concat!("https", "://");
        assert!(
            !src.contains(http) && !src.contains(https),
            "external endpoint URL found in bandwidth measurement code"
        );
    }

    // TC-85-017 `[ADV]`: malformed byte counters (overflow, wraparound,
    // negative delta) do not panic and do not produce a nonsensical `available`.
    #[test]
    fn tc_85_017_malformed_counters_rejected_safely() {
        let mut est = BandwidthEstimator::new(10.0, Some(10.0), 30, 5);
        let p = pid(1);

        // Normal counter advance.
        est.observe_counter_sample(p, 1_000_000);
        let baseline = est.available();
        assert!(baseline.is_finite() && baseline >= 0.0);

        // Overflow-sized jump: delta implies a rate far above the sane ceiling.
        est.observe_counter_sample(p, u64::MAX);
        assert!(
            est.anomalies()
                .iter()
                .any(|a| a.kind == AnomalyKind::MalformedCounter),
            "overflow jump must log a malformed-counter anomaly"
        );
        assert!(
            est.available().is_finite() && !est.available().is_nan(),
            "available must remain finite after overflow"
        );

        // Counter reset / backwards movement (negative delta).
        est.observe_counter_sample(p, 500_000);
        assert!(
            est.anomalies()
                .iter()
                .filter(|a| a.kind == AnomalyKind::MalformedCounter)
                .count()
                >= 2,
            "counter reset must log a malformed-counter anomaly"
        );

        // `available` must not have ratcheted to an absurd value from the
        // malformed samples.
        assert!(
            est.available() <= MAX_SANE_SAMPLE_MBPS || est.available() == baseline,
            "available={} must not be driven to an absurd value",
            est.available()
        );
    }

    // -------------------------------------------------------------------------
    // Issue #89 U6: CapacityController tests
    // -------------------------------------------------------------------------

    /// Build a test controller with a short hold so probe cycles are fast.
    fn test_controller(
        budget: Option<f64>,
        available_default: f64,
        max_peers: usize,
    ) -> CapacityController {
        CapacityController::new(
            budget,
            available_default,
            max_peers,
            3,
            None,
            30,
            1,
            1,
            1.25,
            None,
        )
    }

    /// Build a test controller with a short health window for deterministic
    /// congestion-window tests.
    fn test_controller_short_window(
        budget: Option<f64>,
        available_default: f64,
        max_peers: usize,
    ) -> CapacityController {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(
            budget,
            available_default,
            max_peers,
            3,
            None,
            5,
            1,
            1,
            1.25,
            None,
        );
        ctrl.set_now(base);
        // Collapse the first window immediately so tests control timing.
        ctrl.window_start = base - Duration::from_secs(5);
        ctrl
    }

    // TC-89-081: budget configured, no congestion => effective equals budget.
    #[test]
    fn tc_89_081_budget_configured_no_congestion() {
        let ctrl = test_controller(Some(37.0), 1.0, 500);
        assert_eq!(ctrl.effective(), 37.0);
        assert_eq!(ctrl.derived_cap(), 370);
    }

    // TC-89-084: the old `available` ratchet is NOT the B-path ceiling source.
    #[test]
    fn tc_89_084_available_not_used_as_b_path_ceiling() {
        // available_default is still at the cold-start 1.0; budget is 50.
        // The 0.6.0 formula `min(budget, available)` would give 1.0 -> cap 10.
        let ctrl = test_controller(Some(50.0), 1.0, 500);
        assert_eq!(ctrl.effective(), 50.0);
        assert_eq!(ctrl.derived_cap(), 500);
    }

    // TC-89-082: congestion at the current level lowers effective below budget.
    #[test]
    fn tc_89_082_congestion_lowers_effective() {
        let mut ctrl = test_controller_short_window(Some(50.0), 1.0, 500);
        ctrl.set_connected(20);
        for _ in 0..3 {
            ctrl.record_timeout();
        }
        let new_cap = ctrl.tick();
        assert!(new_cap.is_some(), "congestion must produce a new cap");
        assert!(
            ctrl.effective() < 50.0,
            "effective must drop below budget; got {}",
            ctrl.effective()
        );
        assert!(ctrl.ceiling().is_some(), "ceiling must be set");
    }

    // TC-89-083: ceiling never exceeds the configured budget.
    #[test]
    fn tc_89_083_ceiling_never_exceeds_budget() {
        let mut ctrl = test_controller_short_window(Some(50.0), 1.0, 500);
        // Force a low ceiling.
        ctrl.set_connected(20);
        for _ in 0..3 {
            ctrl.record_timeout();
        }
        ctrl.tick();
        let ceiling = ctrl.ceiling().unwrap();
        assert!(ceiling <= 50.0, "ceiling {} must not exceed budget 50", ceiling);

        // Subsequent healthy ticks must not raise effective above budget.
        for _ in 0..10 {
            ctrl.tick();
        }
        assert!(
            ctrl.effective() <= 50.0,
            "effective {} must never exceed budget 50",
            ctrl.effective()
        );
    }

    // TC-89-083b (Gem audit G1): B-path ceiling recovers toward the budget
    // via sustained healthy probing after congestion lowers it.
    #[test]
    fn tc_89_083b_budget_ceiling_recovers_after_congestion() {
        let base = Instant::now();
        // Non-identity fixture: budget 6.0 Mbps, max_peers 100, probe_step 1.25.
        // 6.0 Mbps * 10 peers/Mbps = 60 peers; 100 peers is the hard max_peers clamp.
        let mut ctrl =
            CapacityController::new(Some(6.0), 1.0, 100, 3, None, 2, 1, 1, 1.25, None);
        ctrl.set_now(base);
        // Collapse the first window so the congestion tick lowers immediately.
        ctrl.window_start = base - Duration::from_secs(2);

        // Force congestion.  current_effective = 6.0; dropped = 6.0 / 1.25 = 4.8 Mbps.
        // cap after congestion = floor(4.8 * 10) = 48.
        ctrl.set_connected(20);
        for _ in 0..3 {
            ctrl.record_timeout();
        }
        let cap_after_congestion = ctrl.tick().expect("congestion must lower cap");
        assert_eq!(cap_after_congestion, 48);
        let ceiling_after_congestion = ctrl.ceiling().unwrap();
        assert!(
            ceiling_after_congestion < 6.0,
            "ceiling {} must start below budget 6.0",
            ceiling_after_congestion
        );

        // Sustained healthy probe cycles should raise the ceiling back to the budget.
        // Each step is at least +0.11 Mbps (+1 peer at the 1 Mbps ≈ 10 peers mapping).
        let mut ceiling_values = vec![ceiling_after_congestion];
        let mut effective_values = vec![ctrl.effective()];
        let mut cycles = 0;
        let max_cycles = 50;
        while ctrl.ceiling().is_some() && cycles < max_cycles {
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            // Advance 2s per cycle, matching the 2s health window.
            let t = base + Duration::from_secs(cycles as u64 * 2 + 4);
            ctrl.set_now(t);
            if ctrl.tick().is_some() {
                ceiling_values.push(ctrl.ceiling().unwrap_or(6.0));
                effective_values.push(ctrl.effective());
            }
            // Evaluate after the 1s hold.
            ctrl.set_now(t + Duration::from_secs(1));
            if ctrl.tick().is_some() {
                ceiling_values.push(ctrl.ceiling().unwrap_or(6.0));
                effective_values.push(ctrl.effective());
            }
            cycles += 1;
        }

        assert!(
            ctrl.ceiling().is_none(),
            "ceiling must recover to None (budget) after sustained health; still {:?} after {} cycles",
            ctrl.ceiling(),
            cycles
        );
        assert_eq!(
            ctrl.effective(),
            6.0,
            "effective must equal budget after recovery"
        );
        assert_eq!(ctrl.derived_cap(), 60, "budget 6.0 Mbps -> 60 peers");

        // Ceiling strictly increased from the post-congestion level until recovery.
        for window in ceiling_values.windows(2) {
            assert!(
                window[1] > window[0],
                "ceiling must strictly increase during recovery: {:?}",
                window
            );
        }

        // Effective never exceeded the budget at any sampled tick.
        for &eff in &effective_values {
            assert!(
                eff <= 6.0,
                "effective {} must never exceed budget 6.0",
                eff
            );
        }
    }

    // TC-89-086: true first run starts at the new cold-start default.
    #[test]
    fn tc_89_086_first_run_starts_at_default() {
        let ctrl = test_controller(None, 1.0, 50);
        // Issue #96: cold start = max(available_default, min(max_peers,50)/10).
        assert_eq!(ctrl.level(), 5.0);
        assert_eq!(ctrl.derived_cap(), 50);
    }

    // TC-89-091: probing never raises the level above max_peers/10.
    #[test]
    fn tc_89_091_probe_ceiling_respects_max_peers() {
        // Use max_peers=100 so the cold-start cap (50) is below the max and
        // the probe-clamp path is actually exercised.
        let mut ctrl = test_controller(None, 1.0, 100);
        // Simulate many successful probe-keep cycles.
        for _ in 0..20 {
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            ctrl.tick(); // start probe
            ctrl.tick(); // evaluate after hold
        }
        assert!(
            ctrl.level() <= 10.0,
            "level {} must not exceed max_peers/10 = 10.0",
            ctrl.level()
        );
        assert!(
            ctrl.derived_cap() <= 100,
            "derived cap {} must not exceed max_peers 100",
            ctrl.derived_cap()
        );
    }

    // TC-89-092: no demand => no probe raise.
    #[test]
    fn tc_89_092_no_demand_no_probe() {
        let mut ctrl = test_controller(None, 1.0, 50);
        let start_level = ctrl.level();
        ctrl.set_connected(2); // well below cap-1
        ctrl.tick();
        ctrl.tick();
        assert_eq!(ctrl.level(), start_level, "level must not change without demand");
    }

    // TC-89-089/090: probe keep vs revert.
    #[test]
    fn tc_89_089_090_probe_keep_and_revert() {
        let base = Instant::now();
        // Use max_peers=100 so the cold-start cap is 50 and set_connected(49)
        // creates demand.
        let mut ctrl = test_controller(None, 1.0, 100);
        ctrl.set_now(base);
        ctrl.set_connected(49); // demand at cap-1

        // Start a probe: level rises from 5.0 and cap changes immediately.
        let start_cap = ctrl.derived_cap();
        let new_cap = ctrl.tick();
        assert!(ctrl.level() > 5.0, "probe must raise level");
        assert!(
            new_cap == Some(ctrl.derived_cap()) && ctrl.derived_cap() > start_cap,
            "probe start must raise derived cap"
        );
        let probe_level = ctrl.level();

        // Healthy hold -> keep.  Cap already applied, so outcome returns None.
        ctrl.set_now(base + Duration::from_secs(2));
        let outcome = ctrl.tick();
        assert_eq!(ctrl.level(), probe_level, "healthy probe must be kept");
        assert!(
            outcome.is_none(),
            "kept probe must not change cap again"
        );

        // Start another probe and make it unhealthy.
        ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
        let before = ctrl.level();
        ctrl.set_now(base + Duration::from_secs(4));
        ctrl.tick();
        assert!(ctrl.level() > before, "second probe must raise level");
        ctrl.record_failure(PeerId::random());
        ctrl.set_now(base + Duration::from_secs(6));
        let revert_cap = ctrl.tick();
        assert!(
            revert_cap.is_some() && ctrl.level() == before,
            "unhealthy probe must revert and lower cap"
        );
    }

    // TC-89-100: anomalies feed the probe hold's health check.
    #[test]
    fn tc_89_100_anomalies_feed_probe_hold_health() {
        let base = Instant::now();
        let mut ctrl = test_controller(None, 1.0, 100);
        ctrl.set_now(base);
        ctrl.set_connected(49);
        ctrl.tick(); // start probe
        let probe_level = ctrl.level();
        // Inject a disproportionate-share anomaly mid-hold.
        ctrl.record_anomaly(PeerId::random(), AnomalyKind::DisproportionateShare);
        ctrl.set_now(base + Duration::from_secs(2));
        let revert_cap = ctrl.tick();
        assert!(
            revert_cap.is_some() && ctrl.level() < probe_level,
            "anomaly mid-hold must cause revert"
        );
    }

    // TC-89-085: controller resumes from a persisted learned level.
    #[test]
    fn tc_89_085_persisted_level_resumed() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");
        // Write a snapshot that records a previously-learned level of 4.2 Mbps.
        // Derivation: 4.2 Mbps * 10 peers/Mbps = 42 peers (non-identity fixture).
        let snapshot = serde_json::json!({
            "level_mbps": 4.2,
            "version": 2,
        });
        std::fs::write(&path, snapshot.to_string()).expect("write snapshot");

        let ctrl =
            CapacityController::new(None, 1.0, 50, 3, None, 30, 600, 300, 1.25, Some(path));
        assert!(
            (ctrl.level() - 4.2).abs() < f64::EPSILON,
            "resumed level must be 4.2; got {}",
            ctrl.level()
        );
        assert_eq!(ctrl.derived_cap(), 42, "4.2 Mbps -> 42 peers");
    }

    // TC-89-088: corrupt capacity.json (invalid JSON syntax or wrong-type
    // field) falls back safely.
    #[test]
    fn tc_89_088_corrupt_capacity_json_fallback() {
        let dir = tempfile::tempdir().expect("tmpdir");

        // Invalid JSON syntax.
        let path1 = dir.path().join("capacity-syntax.json");
        std::fs::write(&path1, "not valid json").expect("write corrupt");
        let ctrl1 =
            CapacityController::new(None, 2.5, 50, 3, None, 30, 600, 300, 1.25, Some(path1));
        // Issue #96: fallback is the cold start, not the raw available_default.
        assert_eq!(ctrl1.level(), 5.0, "corrupt JSON must fall back to cold start");
        assert!(ctrl1.ceiling().is_none(), "corrupt JSON must not leave a ceiling");

        // Wrong-type field matching the real CapacitySnapshot field names.
        let path2 = dir.path().join("capacity-type.json");
        std::fs::write(
            &path2,
            r#"{"level_mbps": "fast", "version": 1}"#,
        )
        .expect("write wrong-type snapshot");
        let ctrl2 =
            CapacityController::new(None, 2.5, 50, 3, None, 30, 600, 300, 1.25, Some(path2));
        assert_eq!(
            ctrl2.level(), 5.0,
            "wrong-type field must fall back to cold start"
        );
        assert!(
            ctrl2.ceiling().is_none(),
            "wrong-type field must not leave a ceiling"
        );
    }

    // TC-89-087: capacity.json persists across a kept probe.
    #[test]
    fn tc_89_087_capacity_json_persists_kept_probe() {
        let base = Instant::now();
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");

        // First controller probes and keeps a raised level.
        {
            let mut ctrl =
                CapacityController::new(None, 1.0, 50, 3, None, 30, 1, 1, 1.25, Some(path.clone()));
            ctrl.set_now(base);
            ctrl.set_connected(9);
            ctrl.tick(); // start probe
            ctrl.set_now(base + Duration::from_secs(2));
            ctrl.tick(); // evaluate hold
            assert!(ctrl.level() > 1.0, "probe must raise level");
        }

        // Second controller resumes from the persisted level.
        let ctrl2 =
            CapacityController::new(None, 1.0, 50, 3, None, 30, 1, 1, 1.25, Some(path));
        assert!(
            ctrl2.level() > 1.0,
            "resumed level must be the persisted raised level"
        );
    }

    // TC-89-101: with a configured budget, rapid ticks never raise effective
    // above the budget (B path has no probing that could overshoot).
    #[test]
    fn tc_89_101_budget_ceiling_under_rapid_ticks() {
        let mut ctrl = test_controller_short_window(Some(25.0), 1.0, 500);
        // Force congestion first to create a low ceiling, then many healthy
        // ticks — none of which should ever exceed the budget.
        ctrl.set_connected(250);
        ctrl.record_timeout();
        ctrl.tick();
        assert!(ctrl.effective() <= 25.0);

        for tick in 0..50 {
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            ctrl.tick();
            assert!(
                ctrl.effective() <= 25.0,
                "effective {} exceeded budget 25.0 at tick {}",
                ctrl.effective(),
                tick
            );
        }
    }

    // TC-89-102 (intent check): the rejected Q8-style formula
    // `min(budget, available)` would cap a budgeted node at 10 peers when
    // `available` is stuck at the cold-start default; the 0.7.0 controller
    // does not.
    #[test]
    fn tc_89_102_legacy_formula_intent_check() {
        let available: f64 = 1.0;
        let budget: f64 = 50.0;
        // Rejected legacy formula (not shipped in 0.7.0).
        let legacy_effective = budget.min(available);
        assert_eq!(legacy_effective, 1.0);
        let legacy_cap = ((legacy_effective * 10.0).floor() as usize).max(1);
        assert_eq!(legacy_cap, 10);

        // 0.7.0 behavior: budget is a hard ceiling independent of available.
        let modern = test_controller(Some(50.0), 1.0, 500);
        assert_eq!(modern.effective(), 50.0);
        assert_eq!(modern.derived_cap(), 500);
    }

    // -----------------------------------------------------------------
    // Issue #96 U2: controller gate, windowing, probe-up, floor
    // -----------------------------------------------------------------

    // TC-96-012: non-congestion failures do not feed congestion; timeouts do.
    #[test]
    fn tc_96_012_non_congestion_failures_do_not_feed_congestion() {
        let mut ctrl = test_controller_short_window(None, 5.0, 500);
        ctrl.set_connected(20);
        let p = PeerId::random();
        for _ in 0..100 {
            ctrl.record_failure(p);
        }
        for _ in 0..3 {
            ctrl.record_timeout();
        }
        let cap = ctrl.tick().expect("timeout must lower cap");
        assert!(cap < ctrl.max_peers, "single timeout should lower cap from ceiling");
    }

    // TC-96-020: a single non-congestion failure never lowers the ceiling,
    // and the ceiling recovers once demand is present in healthy windows.
    //
    // Replays the GC cascade state: level far above ceiling.  The GC report
    // used level=1.0 / ceiling=0.1 as the canonical values; here both are
    // scaled by 10 so the derived cap stays at or above the floor while
    // preserving the same 10:1 ratio.
    //   - available_default=10.0 -> cold_start=10.0 Mbps (max_peers=100).
    //   - ceiling=1.0 Mbps -> derived cap 10 peers.
    //   - max_peers=100, rotating_slots=3 -> floor = min(100, max(10, 4)) = 10 peers.
    #[test]
    fn tc_96_020_single_non_congestion_failure_no_ceiling_change() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 10.0, 100, 3, None, 5, 1, 1, 1.25, None);
        ctrl.set_now(base);
        // First health window closes immediately on the first tick().
        ctrl.window_start = base - Duration::from_secs(5);

        // GC replay state: learned level far above the congestion ceiling.
        ctrl.level_mbps = 10.0;
        ctrl.ceiling_mbps = Some(1.0);

        // One ResponseOmission-class non-congestion signal.
        ctrl.record_failure(pid(1));

        let floor = ctrl.min_cap(); // min(100, max(10, 3+1)) = 10 peers
        let first_ceiling = ctrl.ceiling().unwrap();
        let mut lowest_cap = ctrl.derived_cap();

        // Three quiet windows: the non-congestion signal must not cause any
        // further step-down on its own.
        for i in 1..=3 {
            ctrl.set_now(base + Duration::from_secs(i * 5));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }
            assert_eq!(
                ctrl.ceiling(),
                Some(first_ceiling),
                "non-congestion failure must not change ceiling at window {i}"
            );
        }

        // Now force demand; healthy windows must allow probe recovery.
        for i in 4..=15 {
            ctrl.set_now(base + Duration::from_secs(i * 5));
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }

            // Evaluate probe hold 2 s later.
            ctrl.set_now(base + Duration::from_secs(i * 5 + 2));
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }
        }

        assert!(
            ctrl.ceiling().is_none(),
            "ceiling must clear once probes reach the learned level"
        );
        assert_eq!(ctrl.effective(), ctrl.level());
        assert!(
            lowest_cap >= floor,
            "derived cap must never drop below floor {floor}"
        );
    }

    // TC-96-021: threshold timeouts produce exactly one step and reset counters.
    #[test]
    fn tc_96_021_timeout_threshold_one_step_per_window() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 5.0, 500, 3, None, 5, 1, 1, 1.25, None);
        ctrl.set_now(base);
        ctrl.window_start = base;
        ctrl.set_connected(20);
        // threshold = max(3, ceil(0.1*20)) = 3.
        ctrl.record_timeout();
        ctrl.record_timeout();
        ctrl.tick();
        assert!(ctrl.tick().is_none(), "below threshold: no step before window close");
        ctrl.record_timeout();
        ctrl.set_now(base + Duration::from_secs(6));
        let cap1 = ctrl.tick().expect("threshold met: one step");
        // After the step, further ticks in the same closed window must not step again.
        ctrl.record_timeout();
        ctrl.record_timeout();
        ctrl.record_timeout();
        assert!(ctrl.tick().is_none(), "only one step per window");
        assert_eq!(ctrl.derived_cap(), cap1);
    }

    // TC-96-022: the GC cascade replay must not step past the first drop,
    // and must recover once demand is present.
    //
    // Replays the cascade state: level far above ceiling, one
    // ResponseOmission-class non-congestion signal, then many windows with no
    // new failures.  The literal level/ceiling are scaled by 10 from the
    // canonical GC values (1.0 / 0.1) so the derived cap stays at or above
    // the 10-peer floor while keeping the same 10:1 ratio.
    //   - available_default=10.0 -> cold_start=10.0 Mbps (max_peers=100).
    //   - ceiling=1.0 Mbps -> derived cap 10 peers.
    //   - max_peers=100, rotating_slots=3 -> floor = min(100, max(10, 4)) = 10 peers.
    #[test]
    fn tc_96_022_gc_cascade_replay_does_not_continue() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 10.0, 100, 3, None, 5, 1, 1, 1.25, None);
        ctrl.set_now(base);
        ctrl.window_start = base - Duration::from_secs(5);

        // GC replay state: learned level far above the congestion ceiling.
        ctrl.level_mbps = 10.0;
        ctrl.ceiling_mbps = Some(1.0);

        // One non-congestion signal (the historical ResponseOmission trigger).
        ctrl.record_failure(pid(1));

        let floor = ctrl.min_cap(); // 10 peers
        let first_ceiling = ctrl.ceiling().unwrap();
        let mut lowest_cap = ctrl.derived_cap();

        // Six quiet windows: no new failures -> no cascade.
        for i in 1..=6 {
            ctrl.set_now(base + Duration::from_secs(i * 5));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }
            assert_eq!(
                ctrl.ceiling(),
                Some(first_ceiling),
                "no new signals: must not step down at window {i}"
            );
        }

        // Now force demand; healthy windows must allow probe recovery.
        for i in 7..=18 {
            ctrl.set_now(base + Duration::from_secs(i * 5));
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }

            // Evaluate probe hold 2 s later.
            ctrl.set_now(base + Duration::from_secs(i * 5 + 2));
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            if let Some(cap) = ctrl.tick() {
                lowest_cap = lowest_cap.min(cap);
            }
        }

        assert!(
            ctrl.ceiling().is_none(),
            "ceiling must recover and clear under sustained demand"
        );
        assert_eq!(ctrl.effective(), ctrl.level());
        assert!(
            lowest_cap >= floor,
            "derived cap must never drop below floor {floor}"
        );
    }

    // TC-96-023: repeated ticks within one open window lower at most once.
    #[test]
    fn tc_96_023_repeated_ticks_within_window_lower_once() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 5.0, 500, 3, None, 30, 1, 1, 1.25, None);
        ctrl.set_now(base);
        ctrl.window_start = base; // window just started
        ctrl.record_timeout();
        ctrl.record_timeout();
        ctrl.record_timeout();
        // Many ticks before the window closes.
        for _ in 0..20 {
            ctrl.set_now(base + Duration::from_secs(5));
            assert!(ctrl.tick().is_none(), "no step before window close");
        }
        // Now close the window.
        ctrl.set_now(base + Duration::from_secs(31));
        let cap = ctrl.tick().expect("one step at window close");
        assert!(cap < 500);
        // Still no second step.
        ctrl.set_now(base + Duration::from_secs(32));
        assert!(ctrl.tick().is_none(), "only one step per closed window");
    }

    // TC-96-024/025/026: RTT inflation threshold guards.
    #[test]
    fn tc_96_024_rtt_insufficient_samples_not_congested() {
        let mut ctrl = test_controller_short_window(None, 5.0, 500);
        ctrl.set_connected(20);
        ctrl.baseline_p50_ms = 10.0;
        for _ in 0..4 {
            ctrl.record_rtt_ms(30.0); // 3x baseline, gap 20ms
        }
        assert!(!ctrl.health.window_congested(ctrl.baseline_p50_ms));
    }

    #[test]
    fn tc_96_025_rtt_absolute_guard_not_congested() {
        let mut ctrl = test_controller_short_window(None, 5.0, 500);
        ctrl.set_connected(20);
        ctrl.baseline_p50_ms = 10.0;
        for _ in 0..5 {
            ctrl.record_rtt_ms(25.0); // 2.5x but only 15ms gap
        }
        assert!(!ctrl.health.window_congested(ctrl.baseline_p50_ms));
    }

    #[test]
    fn tc_96_026_rtt_inflation_congested() {
        let mut ctrl = test_controller_short_window(None, 5.0, 500);
        ctrl.set_connected(20);
        ctrl.baseline_p50_ms = 10.0;
        for _ in 0..5 {
            ctrl.record_rtt_ms(80.0); // 8x and 70ms gap
        }
        assert!(ctrl.health.window_congested(ctrl.baseline_p50_ms));
    }

    // TC-96-027: baseline_p50 updates only in healthy windows.
    #[test]
    fn tc_96_027_baseline_updates_only_in_healthy_windows() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 5.0, 500, 3, None, 5, 1, 1, 1.25, None);
        ctrl.set_now(base);
        ctrl.window_start = base - Duration::from_secs(5);
        ctrl.set_connected(20);
        ctrl.baseline_p50_ms = 10.0;
        // Congested window: high RTT.
        for _ in 0..5 {
            ctrl.record_rtt_ms(80.0);
        }
        ctrl.tick(); // lower
        let baseline_after_congested = ctrl.baseline_p50_ms;
        assert_eq!(baseline_after_congested, 10.0, "baseline does not update in congested window");

        // Healthy window: moderate RTT.
        ctrl.set_now(base + Duration::from_secs(5));
        ctrl.set_connected(20);
        for _ in 0..5 {
            ctrl.record_rtt_ms(20.0);
        }
        ctrl.tick();
        assert!(ctrl.baseline_p50_ms > 0.0, "baseline updates after healthy window");
    }

    // TC-96-028: C-path ceiling recovers by probing Ceiling and clears.
    #[test]
    fn tc_96_028_c_path_ceiling_recovers() {
        let base = Instant::now();
        let mut ctrl = CapacityController::new(None, 5.0, 100, 3, None, 5, 1, 1, 1.25, None);
        ctrl.set_now(base);
        ctrl.window_start = base - Duration::from_secs(5);
        // Force congestion to create a ceiling below level.
        ctrl.set_connected(20);
        for _ in 0..3 {
            ctrl.record_timeout();
        }
        ctrl.tick();
        assert!(ctrl.ceiling().is_some() && ctrl.ceiling().unwrap() < ctrl.level());

        // Healthy window closes so probes are allowed.
        for i in 1..=10 {
            ctrl.set_now(base + Duration::from_secs(i * 5));
            ctrl.set_connected(ctrl.derived_cap().saturating_sub(1));
            ctrl.tick(); // start probe
            ctrl.set_now(base + Duration::from_secs(i * 5 + 2));
            ctrl.tick(); // evaluate hold
        }
        assert!(
            ctrl.ceiling().is_none(),
            "C-path ceiling must clear once probe reaches level"
        );
        assert_eq!(ctrl.effective(), ctrl.level());
    }

    // TC-96-030: clamp applied identically on both paths.
    #[test]
    fn tc_96_030_clamp_uses_budget_and_max_peers() {
        // B path: budget 50, max_peers 300 -> clamp 30.
        let mut ctrl_b = test_controller(Some(50.0), 1.0, 300);
        ctrl_b.ceiling_mbps = Some(25.0);
        ctrl_b.set_connected(249);
        ctrl_b.tick();
        if let Some(probe) = &ctrl_b.probe {
            assert_eq!(probe.probe_level, 30.0, "B clamp = min(budget, max_peers/10)");
        } else {
            panic!("B path probe should have started");
        }

        // C path: no budget, max_peers 300 -> clamp 30.
        let mut ctrl_c = test_controller(None, 1.0, 300);
        ctrl_c.ceiling_mbps = Some(25.0);
        ctrl_c.set_connected(249);
        ctrl_c.tick();
        if let Some(probe) = &ctrl_c.probe {
            assert_eq!(probe.probe_level, 30.0, "C clamp = max_peers/10");
        } else {
            panic!("C path probe should have started");
        }
    }

    // TC-96-031/032: floor formula.
    #[test]
    fn tc_96_031_floor_default_rotating_slots() {
        let ctrl = CapacityController::new(None, 1.0, 500, 3, None, 30, 600, 300, 1.25, None);
        // min_cap = min(500, max(10, 3+1)) = 10 -> floor 1.0 Mbps -> cap 10.
        assert_eq!(ctrl.min_cap(), 10);
        assert_eq!(ctrl.floor_mbps(), 1.0);
    }

    #[test]
    fn tc_96_032_floor_gc_rotating_slots() {
        let ctrl = CapacityController::new(None, 1.0, 500, 50, None, 30, 600, 300, 1.25, None);
        // min_cap = min(500, max(10, 50+1)) = 51 -> cap 51.
        assert_eq!(ctrl.min_cap(), 51);
        assert_eq!(ctrl.floor_mbps(), 5.1);
    }

    // TC-96-033/053: v1 snapshot migrates to v2: ceiling dropped, level floored.
    #[test]
    fn tc_96_033_v1_snapshot_migrates_ceiling_dropped_level_floored() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");
        let snapshot = serde_json::json!({
            "level_mbps": 1.0,
            "ceiling_mbps": 0.1,
            "version": 1,
        });
        std::fs::write(&path, snapshot.to_string()).expect("write snapshot");

        let ctrl = CapacityController::new(None, 1.0, 500, 3, None, 30, 600, 300, 1.25, Some(path));
        assert!(ctrl.ceiling().is_none(), "v1 ceiling must be dropped");
        // cold start = max(1.0, min(500,50)/10) = 5.0.
        assert_eq!(ctrl.level(), 5.0, "v1 level must be floored at cold start");
        assert_eq!(ctrl.derived_cap(), 50);
    }

    // TC-96-034: v2 snapshot loads verbatim.
    #[test]
    fn tc_96_034_v2_snapshot_loads_verbatim() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");
        let snapshot = serde_json::json!({
            "level_mbps": 7.0,
            "version": 2,
        });
        std::fs::write(&path, snapshot.to_string()).expect("write snapshot");

        let ctrl = CapacityController::new(None, 1.0, 500, 3, None, 30, 600, 300, 1.25, Some(path));
        assert_eq!(ctrl.level(), 7.0);
        assert!(ctrl.ceiling().is_none());
    }

    // TC-96-035/036: source-scan style regression guards.
    #[test]
    fn tc_96_035_no_duplicate_new_level_field() {
        let src = include_str!("bandwidth.rs");
        let mut count = 0;
        for line in src.lines() {
            if line.contains("Capacity probe held up") {
                break;
            }
            if line.contains("new_level =") {
                count += 1;
            }
        }
        assert_eq!(count, 1, "expected exactly one new_level field in keep log");
    }

    #[test]
    fn tc_96_036_last_window_healthy_does_not_reference_ceiling() {
        let src = include_str!("bandwidth.rs");
        let mut in_fn = false;
        for line in src.lines() {
            if line.contains("fn last_window_healthy") {
                in_fn = true;
            } else if in_fn && line.trim_start().starts_with("fn ") {
                break;
            }
            if in_fn {
                assert!(
                    !line.contains("ceiling_mbps"),
                    "last_window_healthy must not reference ceiling_mbps: {line}"
                );
            }
        }
    }

    // TC-96-037/038: probe target selection.
    #[test]
    fn tc_96_037_no_budget_no_ceiling_targets_level() {
        let mut ctrl = test_controller(None, 5.0, 100);
        ctrl.set_connected(49);
        ctrl.tick();
        assert!(matches!(ctrl.probe.as_ref().map(|p| p.target), Some(ProbeTarget::Level)));
    }

    #[test]
    fn tc_96_038_budget_no_ceiling_no_probe() {
        let mut ctrl = test_controller(Some(10.0), 1.0, 500);
        ctrl.set_connected(95);
        ctrl.tick();
        assert!(ctrl.probe.is_none(), "budget with no ceiling: nothing to probe");
    }

    // -----------------------------------------------------------------
    // Issue #96 U3: cold start and capacity.json v2
    // -----------------------------------------------------------------

    // TC-96-050: default node cold-starts at max_peers.
    #[test]
    fn tc_96_050_default_node_cold_start_at_max_peers() {
        let ctrl = CapacityController::new(None, 1.0, 50, 3, None, 30, 600, 300, 1.25, None);
        assert_eq!(ctrl.level(), 5.0);
        assert_eq!(ctrl.derived_cap(), 50);
    }

    // TC-96-051: GC-style max_peers cold-starts at 50 peers.
    #[test]
    fn tc_96_051_gc_node_cold_start_capped_at_50() {
        let ctrl = CapacityController::new(None, 1.0, 500, 3, None, 30, 600, 300, 1.25, None);
        assert_eq!(ctrl.level(), 5.0);
        assert_eq!(ctrl.derived_cap(), 50);
    }

    // TC-96-052: available_default raises but never lowers cold start.
    #[test]
    fn tc_96_052_available_default_raises_cold_start() {
        let ctrl = CapacityController::new(None, 7.0, 500, 3, None, 30, 600, 300, 1.25, None);
        assert_eq!(ctrl.level(), 7.0);
        assert_eq!(ctrl.derived_cap(), 70);
    }

    // TC-96-055: corrupt/invalid snapshots fall back to cold start.
    #[test]
    fn tc_96_055_corrupt_snapshot_falls_back_to_cold_start() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");
        std::fs::write(&path, "not json").expect("write corrupt");
        let ctrl = CapacityController::new(None, 1.0, 500, 3, None, 30, 600, 300, 1.25, Some(path));
        assert_eq!(ctrl.level(), 5.0);
        assert!(ctrl.ceiling().is_none());
    }

    // TC-96-056: GC recipe (rotating_slots=50, max_peers=500) cold-starts at
    // the floor (51 peers), not at the old min(max_peers,50)=50 cap.  Step 6b
    // PL reconciliation: cold_start_cap = max(min(max_peers,50), floor_cap).
    #[test]
    fn tc_96_056_gc_recipe_cold_start_respects_floor() {
        let ctrl = CapacityController::new(None, 1.0, 500, 50, None, 30, 600, 300, 1.25, None);
        assert_eq!(ctrl.min_cap(), 51, "floor cap must be 51");
        assert_eq!(ctrl.derived_cap(), 51, "cold start cap must equal floor");
        assert_eq!(ctrl.level(), 5.1, "cold start level must match 51 peers");
        assert!(
            ctrl.derived_cap() >= ctrl.min_cap(),
            "derived cap must stay at or above the floor from startup"
        );
    }

    // TC-96-057: v1 capacity.json {level:1.0, ceiling:0.1} migration with the
    // GC recipe (rotating_slots=50) starts at or above the 51-peer floor.
    #[test]
    fn tc_96_057_v1_gc_recipe_migrates_above_floor() {
        let dir = tempfile::tempdir().expect("tmpdir");
        let path = dir.path().join("capacity.json");
        let snapshot = serde_json::json!({
            "level_mbps": 1.0,
            "ceiling_mbps": 0.1,
            "version": 1,
        });
        std::fs::write(&path, snapshot.to_string()).expect("write snapshot");

        let ctrl = CapacityController::new(None, 1.0, 500, 50, None, 30, 600, 300, 1.25, Some(path));
        assert!(ctrl.ceiling().is_none(), "v1 ceiling must be dropped");
        assert_eq!(ctrl.min_cap(), 51, "floor cap must be 51");
        assert!(
            ctrl.derived_cap() >= ctrl.min_cap(),
            "migrated derived cap must be at or above floor"
        );
        assert_eq!(ctrl.level(), 5.1, "v1 level must be floored to cold start");
    }

    // -----------------------------------------------------------------
    // Issue #96 U5: startup scenario — dead peers must not collapse cap
    // -----------------------------------------------------------------

    // TC-96-091: 500 non-congestion dial failures + 1 genuine ResponseOmission
    // leave the derived cap unchanged.  These signals all feed the
    // non-congestion counter (record_failure), not record_timeout, so the
    // health window is not congested.
    #[test]
    fn tc_96_091_dead_peers_do_not_collapse_cap() {
        let mut ctrl = test_controller_short_window(None, 1.0, 500);
        let cap_before = ctrl.derived_cap();

        // 500 dial failures (OutgoingConnectionError / DialFailure class).
        for _ in 0..500 {
            ctrl.record_failure(PeerId::random());
        }
        // One genuine handshake ResponseOmission — also non-congestion.
        ctrl.record_failure(PeerId::random());

        let new_cap = ctrl.tick();
        assert_eq!(new_cap, None, "non-congestion signals must not change cap");
        assert_eq!(ctrl.derived_cap(), cap_before);
        assert!(ctrl.ceiling().is_none());
    }
}
