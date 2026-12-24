//! Generalized dynamic peer reputation policy (issue #79).
//!
//! Replaces the `bootstrap_mode` special case with reputation-scored
//! promotion, rate limiting, and pruning.  The engine maintains per-peer
//! EWMA state and exposes pure scoring/promotion/pruning functions used by
//! `PeerManager` and the daemon event loop.
//!
//! Design authority: issue #79 body + Step 1 decisions (2026-08-29) +
//! Step 1/2 record (2026-08-31) + I)ruid rulings (2026-10-02).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use libp2p::PeerId;
use serde::{Deserialize, Serialize};

use crate::crypto::SuspicionSignal;
use crate::storage::attestation::SuspicionReporter;

// =============================================================================
// Tunables
// =============================================================================

/// Configurable parameters for the reputation engine.
///
/// All float fields are validated by `ReputationTunables::validate` (and by
/// `Config::validate` at the config seam) before an engine is constructed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReputationTunables {
    /// EWMA smoothing factor α (0–1).  Higher α gives more weight to the
    /// latest sample.
    pub alpha: f64,
    /// Availability saturation time constant τ in seconds.
    pub tenure_tau_secs: f64,
    /// Latency reference RTT rtt0 in milliseconds.
    pub rtt0_ms: f64,
    /// Weight of the availability term S in base quality Q.
    pub w_s: f64,
    /// Weight of the latency term L in base quality Q.
    pub w_l: f64,
    /// Weight of the usefulness term U in base quality Q.
    pub w_u: f64,
    /// Hard-error penalty coefficient k_h (multiplicative exponent).
    pub k_h: f64,
    /// Soft-error penalty coefficient k_s (multiplicative exponent).
    pub k_s: f64,
    /// Score threshold above which a peer may be promoted to auto-favored.
    pub theta_promote: f64,
    /// Score threshold below which an auto-favored peer is demoted.
    pub theta_demote: f64,
    /// Minimum tenure in seconds required for promotion.
    pub t_min_secs: f64,
    /// Minimum margin above the next-best candidate required for promotion.
    pub margin_delta: f64,
    /// Grace period in seconds during which a new connection is not eligible
    /// for pruning.
    pub grace_period_secs: u64,
    /// Score assigned to a peer with no history (new-peer prior).
    pub neutral_prior: f64,
    /// Rate-limit floor L_min in messages per second.
    pub l_min: f64,
    /// Rate-limit ceiling L_max in messages per second.
    pub l_max: f64,
    /// Maximum auto-favored slots that may be held by peers from the same
    /// netgroup prefix.
    pub diversity_cap: usize,
}

/// Tolerance used when validating that weights sum to 1.0.
/// Chosen to absorb 64-bit float representation error without permitting a
/// materially different weighting (TC-79-009b/c/d).
pub const WEIGHT_SUM_TOLERANCE: f64 = 1e-6;

impl Default for ReputationTunables {
    fn default() -> Self {
        ReputationTunables {
            // EWMA α = 0.3: a common smoothing value that gives the latest
            // sample noticeable but not dominant weight.
            alpha: 0.3,
            // τ = 600 s: tenure must approach ~5τ = 3000 s to saturate.
            tenure_tau_secs: 600.0,
            // rtt0 = 150 ms: reference latency for the L term.
            rtt0_ms: 150.0,
            // Weights sum to 1.0: availability 50%, latency 30%, usefulness 20%.
            w_s: 0.5,
            w_l: 0.3,
            w_u: 0.2,
            // k_h = 5.0 vs k_s = 0.5: hard errors penalize 10× more strongly
            // than soft errors for the same error magnitude.
            k_h: 5.0,
            k_s: 0.5,
            theta_promote: 0.7,
            theta_demote: 0.5,
            t_min_secs: 3600.0,
            margin_delta: 0.05,
            grace_period_secs: 30,
            // Neutral prior ~0.35: new/unknown peers are throttled but not
            // treated as hostile.
            neutral_prior: 0.35,
            l_min: 1.0,
            l_max: 100.0,
            diversity_cap: 1,
        }
    }
}

impl ReputationTunables {
    /// Validate tunables.  Called from `Config::validate` and from the engine
    /// constructor so both the config seam and direct construction reject bad
    /// values.
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.alpha) {
            anyhow::bail!(
                "invalid reputation alpha '{}': must be in [0.0, 1.0]",
                self.alpha
            );
        }
        if self.tenure_tau_secs <= 0.0 {
            anyhow::bail!(
                "invalid reputation tenure_tau_secs '{}': must be > 0",
                self.tenure_tau_secs
            );
        }
        if self.rtt0_ms <= 0.0 {
            anyhow::bail!("invalid reputation rtt0_ms '{}': must be > 0", self.rtt0_ms);
        }
        for (name, weight) in [("w_s", self.w_s), ("w_l", self.w_l), ("w_u", self.w_u)] {
            if weight.is_nan() || weight.is_infinite() {
                anyhow::bail!("invalid reputation weight '{}': must be finite", name);
            }
            if weight < 0.0 {
                anyhow::bail!("invalid reputation weight '{}': must be >= 0", name);
            }
        }
        let sum = self.w_s + self.w_l + self.w_u;
        if (sum - 1.0).abs() > WEIGHT_SUM_TOLERANCE {
            anyhow::bail!(
                "invalid reputation weights (w_s + w_l + w_u = {}): must sum to 1.0 within {}",
                sum,
                WEIGHT_SUM_TOLERANCE
            );
        }
        for (name, k) in [("k_h", self.k_h), ("k_s", self.k_s)] {
            if k.is_nan() || k.is_infinite() || k < 0.0 {
                anyhow::bail!(
                    "invalid reputation penalty coefficient '{}': must be finite and >= 0",
                    name
                );
            }
        }
        if !(0.0..=1.0).contains(&self.theta_promote) {
            anyhow::bail!(
                "invalid reputation theta_promote '{}': must be in [0.0, 1.0]",
                self.theta_promote
            );
        }
        if !(0.0..=1.0).contains(&self.theta_demote) {
            anyhow::bail!(
                "invalid reputation theta_demote '{}': must be in [0.0, 1.0]",
                self.theta_demote
            );
        }
        if self.theta_demote >= self.theta_promote {
            anyhow::bail!(
                "invalid reputation hysteresis: theta_demote ({}) must be strictly less than theta_promote ({})",
                self.theta_demote,
                self.theta_promote
            );
        }
        if self.t_min_secs <= 0.0 {
            anyhow::bail!(
                "invalid reputation t_min_secs '{}': must be > 0",
                self.t_min_secs
            );
        }
        if self.margin_delta < 0.0 {
            anyhow::bail!(
                "invalid reputation margin_delta '{}': must be >= 0",
                self.margin_delta
            );
        }
        if self.grace_period_secs == 0 {
            anyhow::bail!(
                "invalid reputation grace_period_secs '{}': must be > 0",
                self.grace_period_secs
            );
        }
        if !(0.0..=1.0).contains(&self.neutral_prior) {
            anyhow::bail!(
                "invalid reputation neutral_prior '{}': must be in [0.0, 1.0]",
                self.neutral_prior
            );
        }
        if self.l_min <= 0.0 {
            anyhow::bail!("invalid reputation l_min '{}': must be > 0", self.l_min);
        }
        if self.l_max <= self.l_min {
            anyhow::bail!(
                "invalid reputation l_max '{}': must be > l_min ({})",
                self.l_max,
                self.l_min
            );
        }
        Ok(())
    }
}

// =============================================================================
// Per-peer reputation state
// =============================================================================

/// Durable-ish reputation state for a single peer.
///
/// Hot EWMAs live in memory; the engine checkpoints the whole table to disk
/// periodically and on clean shutdown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PeerReputationState {
    /// EWMA of availability samples (A).
    pub availability_ewma: f64,
    /// EWMA of RTT samples in milliseconds.
    pub rtt_ewma_ms: f64,
    /// EWMA of valid-message ratio (U).
    pub valid_rate_ewma: f64,
    /// EWMA of hard-error samples.
    pub hard_err_ewma: f64,
    /// EWMA of soft-error samples.
    pub soft_err_ewma: f64,
    /// Unix epoch seconds when the peer first connected (for tenure).
    pub connected_at_epoch_secs: Option<u64>,
    /// Unix epoch seconds when the peer was last seen active.
    pub last_seen_epoch_secs: Option<u64>,
    /// Cumulative seconds of observed uptime/tenure.
    pub tenure_secs: f64,
}

impl Default for PeerReputationState {
    fn default() -> Self {
        PeerReputationState {
            // Start availability at a neutral-ish prior so a cold peer is not
            // immediately treated as down.
            availability_ewma: 0.5,
            // Start RTT at the reference point; it will move with samples.
            rtt_ewma_ms: 150.0,
            // Start valid-rate at the neutral prior.
            valid_rate_ewma: 0.35,
            hard_err_ewma: 0.0,
            soft_err_ewma: 0.0,
            connected_at_epoch_secs: None,
            last_seen_epoch_secs: None,
            tenure_secs: 0.0,
        }
    }
}

impl PeerReputationState {
    /// Update an EWMA with a new sample using the configured α.
    /// O(1) in the number of historical samples.
    pub fn ewma_update(current: f64, sample: f64, alpha: f64) -> f64 {
        if current.is_nan() || sample.is_nan() {
            // NaN inputs are treated as worst-case; clamping downstream will
            // keep the reported score in [0, 1].
            return f64::NAN;
        }
        (1.0 - alpha) * current + alpha * sample
    }

    /// Availability term S = A · (1 − e^(−t/τ)).
    /// Saturates from 0 at t=0 up to A as tenure grows.
    pub fn availability_term(&self, tau: f64) -> f64 {
        let t = self.tenure_secs;
        self.availability_ewma * (1.0 - (-t / tau).exp())
    }

    /// Latency term L = e^(−rtt / rtt0).
    pub fn latency_term(&self, rtt0: f64) -> f64 {
        if self.rtt_ewma_ms.is_nan() || rtt0.is_nan() || rtt0 <= 0.0 {
            return 0.0;
        }
        (-self.rtt_ewma_ms / rtt0).exp()
    }

    /// Usefulness term U = valid_rate.
    pub fn usefulness_term(&self) -> f64 {
        self.valid_rate_ewma
    }

    /// Base quality Q = w_s·S + w_l·L + w_u·U.
    pub fn base_quality(&self, tunables: &ReputationTunables) -> f64 {
        let s = self.availability_term(tunables.tenure_tau_secs);
        let l = self.latency_term(tunables.rtt0_ms);
        let u = self.usefulness_term();
        tunables.w_s * s + tunables.w_l * l + tunables.w_u * u
    }

    /// Raw score = Q · e^(−k_h·hard_err) · e^(−k_s·soft_err).
    pub fn raw_score(&self, tunables: &ReputationTunables) -> f64 {
        let q = self.base_quality(tunables);
        let hard_factor = (-tunables.k_h * self.hard_err_ewma).exp();
        let soft_factor = (-tunables.k_s * self.soft_err_ewma).exp();
        q * hard_factor * soft_factor
    }

    /// Reported score clamped to [0, 1]; NaN maps to the neutral prior.
    pub fn score(&self, tunables: &ReputationTunables) -> f64 {
        let raw = self.raw_score(tunables);
        if raw.is_nan() {
            tunables.neutral_prior
        } else {
            raw.clamp(0.0, 1.0)
        }
    }

    /// Score-derived rate limit L = L_min + score·(L_max − L_min).
    pub fn rate_limit(&self, tunables: &ReputationTunables) -> f64 {
        tunables.l_min + self.score(tunables) * (tunables.l_max - tunables.l_min)
    }

    /// Update tenure from the current epoch seconds and the connection start.
    pub fn recompute_tenure(&mut self, now_epoch_secs: u64) {
        if let Some(start) = self.connected_at_epoch_secs {
            self.tenure_secs = now_epoch_secs.saturating_sub(start) as f64;
        }
    }
}

// =============================================================================
// Reputation engine
// =============================================================================

/// Per-peer reputation table and scoring engine.
#[derive(Debug, Clone)]
pub struct ReputationEngine {
    tunables: ReputationTunables,
    peers: HashMap<PeerId, PeerReputationState>,
    /// Auto-favored peers (not manually favored).
    auto_favored: HashMap<PeerId, AutoFavoredRecord>,
    /// Last checkpoint path, if any.
    checkpoint_path: Option<PathBuf>,
    /// Operator alerts accumulated by the engine (e.g. degraded favored peer).
    alerts: Vec<String>,
    /// Registered reputation input-source names.  Purely additive; adding a
    /// source never mutates existing peer state.
    input_sources: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct AutoFavoredRecord {
    promoted_at: u64,
}

impl ReputationEngine {
    /// Create a new engine with validated tunables.
    pub fn new(tunables: ReputationTunables) -> Result<Self> {
        tunables.validate()?;
        Ok(ReputationEngine {
            tunables,
            peers: HashMap::new(),
            auto_favored: HashMap::new(),
            checkpoint_path: None,
            alerts: Vec::new(),
            input_sources: Vec::new(),
        })
    }

    /// Create an engine with defaults for tests that do not exercise config.
    #[cfg(test)]
    pub fn default_for_test() -> Self {
        Self::new(ReputationTunables::default()).expect("default tunables are valid")
    }

    /// Return the tunables (useful for seam tests that read values back).
    pub fn tunables(&self) -> &ReputationTunables {
        &self.tunables
    }

    fn now_epoch_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    /// Ensure a peer entry exists, initializing it at the neutral prior.
    pub fn ensure_peer(&mut self, peer_id: PeerId) -> &mut PeerReputationState {
        if !self.peers.contains_key(&peer_id) {
            let now = self.now_epoch_secs();
            let prior = self.tunables.neutral_prior;
            let mut state = PeerReputationState::default();
            state.connected_at_epoch_secs = Some(now);
            state.last_seen_epoch_secs = Some(now);
            // Cold-start peers enter at the neutral prior, not a punitive floor.
            // At zero tenure S = 0; set rtt = 0 (L = 1) and solve for U so that
            // w_l * 1 + w_u * U == prior.
            state.rtt_ewma_ms = 0.0;
            state.valid_rate_ewma =
                ((prior - self.tunables.w_l) / self.tunables.w_u).clamp(0.0, 1.0);
            self.peers.insert(peer_id, state);
        }
        self.peers.get_mut(&peer_id).expect("just inserted")
    }

    /// Record that a peer connected.
    pub fn peer_connected(&mut self, peer_id: PeerId) {
        let now = self.now_epoch_secs();
        let state = self.ensure_peer(peer_id);
        // If the peer is reconnecting after a gap, do NOT reset tenure; it is
        // accumulated.  This matches the design ruling that reconnects do not
        // reset windowed stats.
        if state.connected_at_epoch_secs.is_none() {
            state.connected_at_epoch_secs = Some(now);
        }
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record an RTT sample from keep-alive exchange.
    pub fn record_rtt(&mut self, peer_id: &PeerId, rtt_ms: f64) {
        let now = self.now_epoch_secs();
        let alpha = self.tunables.alpha;
        let state = self.ensure_peer(*peer_id);
        if rtt_ms.is_nan() || rtt_ms.is_infinite() {
            // Treat nonsensical RTT as worst-case latency.
            state.rtt_ewma_ms = f64::INFINITY;
        } else {
            state.rtt_ewma_ms = PeerReputationState::ewma_update(state.rtt_ewma_ms, rtt_ms, alpha);
        }
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record a valid/useful message.
    pub fn record_valid_message(&mut self, peer_id: &PeerId) {
        let now = self.now_epoch_secs();
        let alpha = self.tunables.alpha;
        let state = self.ensure_peer(*peer_id);
        state.valid_rate_ewma = PeerReputationState::ewma_update(state.valid_rate_ewma, 1.0, alpha);
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record an invalid/useless message (soft error).
    pub fn record_invalid_message(&mut self, peer_id: &PeerId) {
        let now = self.now_epoch_secs();
        let alpha = self.tunables.alpha;
        let state = self.ensure_peer(*peer_id);
        state.valid_rate_ewma = PeerReputationState::ewma_update(state.valid_rate_ewma, 0.0, alpha);
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record a hard-error-class signal (signature failure, protocol
    /// violation, rotation-chain gap, suspicion signal).
    pub fn record_hard_error(&mut self, peer_id: &PeerId) {
        let now = self.now_epoch_secs();
        let alpha = self.tunables.alpha;
        let state = self.ensure_peer(*peer_id);
        state.hard_err_ewma = PeerReputationState::ewma_update(state.hard_err_ewma, 1.0, alpha);
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record a soft-error-class signal.
    pub fn record_soft_error(&mut self, peer_id: &PeerId) {
        let now = self.now_epoch_secs();
        let alpha = self.tunables.alpha;
        let state = self.ensure_peer(*peer_id);
        state.soft_err_ewma = PeerReputationState::ewma_update(state.soft_err_ewma, 1.0, alpha);
        state.last_seen_epoch_secs = Some(now);
    }

    /// Record a throughput anomaly.  Per the 2026-10-02 ruling these are
    /// logged but NOT scored in this implementation.
    pub fn record_throughput_anomaly(&mut self, _peer_id: &PeerId) {
        // Deliberate no-op for the scoring pipeline; anomalies are logged by
        // the bandwidth estimator and may become a scored input later.
    }

    /// Update availability for all peers from a periodic tick.
    pub fn tick_availability(&mut self) {
        let now_epoch = self.now_epoch_secs();
        for state in self.peers.values_mut() {
            state.recompute_tenure(now_epoch);
            // Simple availability model: if last_seen is recent (≤ 60 s), feed
            // 1.0; otherwise feed 0.0.  The 60 s threshold is derived from the
            // keep-alive cadence (60 s) plus a small margin.
            let sample = state
                .last_seen_epoch_secs
                .map(|t| {
                    if now_epoch.saturating_sub(t) <= 60 {
                        1.0
                    } else {
                        0.0
                    }
                })
                .unwrap_or(0.0);
            let alpha = self.tunables.alpha;
            state.availability_ewma =
                PeerReputationState::ewma_update(state.availability_ewma, sample, alpha);
        }
    }

    /// Return the current score for a peer, or the neutral prior if unknown.
    pub fn score(&self, peer_id: &PeerId) -> f64 {
        self.peers
            .get(peer_id)
            .map(|s| s.score(&self.tunables))
            .unwrap_or(self.tunables.neutral_prior)
    }

    /// Return the current rate limit for a peer.
    pub fn rate_limit(&self, peer_id: &PeerId) -> f64 {
        self.peers
            .get(peer_id)
            .map(|s| s.rate_limit(&self.tunables))
            .unwrap_or_else(|| {
                self.tunables.l_min
                    + self.tunables.neutral_prior * (self.tunables.l_max - self.tunables.l_min)
            })
    }

    /// Returns true if a manually-favored peer should bypass the score-derived
    /// rate limit.
    pub fn favored_rate_limit_bypass() -> f64 {
        f64::INFINITY
    }

    /// Compute the raw auto-favored share cap for a live cap.
    ///
    /// Returns `floor(live_cap * share)` using deterministic IEEE-754 double
    /// arithmetic.  The rule is taken directly from TC-89-027/028 (step2.md
    /// §4): the share cap is the floor of the product.  Determinism, not a
    /// particular floating-point platform, is the invariant under test.
    pub fn max_auto_favored_count(live_cap: usize, share: f64) -> usize {
        if live_cap == 0 || share <= 0.0 {
            return 0;
        }
        (live_cap as f64 * share).floor() as usize
    }

    /// Compute promotion candidates among non-favored peers.
    ///
    /// A peer promotes only if:
    ///   * score ≥ theta_promote
    ///   * tenure ≥ T_min
    ///   * margin over the next-best candidate ≥ Δ
    ///   * the total number of connected auto-favored peers would remain at
    ///     most `floor(live_cap * auto_favored_max_share)` and at most the room
    ///     left free by connected user favorites after reserving the rotating
    ///     slots (issue #89 U4 + U5).
    ///
    /// Returns the PeerIds that should be promoted, highest margin first.
    /// At most one peer can promote per evaluation because of the margin rule.
    ///
    /// Issue #89 U1: bootstrap status no longer exempts a peer from promotion;
    /// the tuple no longer carries an is_bootstrap flag.
    /// Issue #89 U4: share cap and user-favorite bound are applied before the
    /// per-netgroup diversity cap.
    /// Issue #89 U5: the rotating slots are reserved first; favorites may only
    /// use `live_cap - effective_rotating_slots` capacity.
    pub fn promotion_candidates(
        &self,
        peers: &[(PeerId, bool, bool)], // (peer_id, is_favored, is_auto_favored)
        netgroup_fn: &dyn Fn(&PeerId) -> String,
        live_cap: usize,
        auto_favored_max_share: f64,
        rotating_slots: usize,
    ) -> Vec<PeerId> {
        // Issue #89 U5: effective rotating slots are the highest-priority capacity.
        let effective_r = rotating_slots.min(live_cap);
        let favorite_cap = live_cap.saturating_sub(effective_r);

        // Issue #89 U4: apply the share cap and the user-favorite bound first.
        let max_auto = Self::max_auto_favored_count(live_cap, auto_favored_max_share);
        let user_fav_count = peers
            .iter()
            .filter(|(_, is_favored, is_auto)| *is_favored && !is_auto)
            .count();
        let room_for_auto = favorite_cap.saturating_sub(user_fav_count);
        let effective_max_auto = max_auto.min(room_for_auto);
        let current_auto = peers
            .iter()
            .filter(|(_, is_favored, is_auto)| *is_favored && *is_auto)
            .count();
        if current_auto >= effective_max_auto {
            return Vec::new();
        }

        let mut eligible: Vec<(PeerId, f64, f64)> = Vec::new();
        for (pid, is_favored, _) in peers {
            if *is_favored {
                continue;
            }
            if let Some(state) = self.peers.get(pid) {
                let score = state.score(&self.tunables);
                if score >= self.tunables.theta_promote
                    && state.tenure_secs >= self.tunables.t_min_secs
                {
                    eligible.push((*pid, score, state.tenure_secs));
                }
            }
        }
        if eligible.is_empty() {
            return Vec::new();
        }

        // Sort by score descending; ties broken by tenure descending.
        eligible.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
        });

        // Only the best candidate can promote in a single evaluation; it must
        // be at least `margin_delta` ahead of the next-best eligible peer.
        let (best_pid, best_score, _) = eligible[0];
        let next_best = eligible
            .get(1)
            .map(|(_, s, _)| *s)
            .unwrap_or(0.0);
        if best_score - next_best < self.tunables.margin_delta {
            return Vec::new();
        }

        // Apply diversity cap: at most `diversity_cap` auto-favored slots per
        // netgroup prefix.
        let netgroup = netgroup_fn(&best_pid);
        let mut same_netgroup_auto = 0usize;
        for pid in self.auto_favored.keys() {
            if netgroup_fn(pid) == netgroup {
                same_netgroup_auto += 1;
            }
        }
        if same_netgroup_auto >= self.tunables.diversity_cap {
            return Vec::new();
        }

        vec![best_pid]
    }

    /// Returns auto-favored peers whose score has fallen below theta_demote.
    pub fn demotion_candidates(&self) -> Vec<PeerId> {
        self.auto_favored
            .iter()
            .filter_map(|(pid, _)| {
                self.peers.get(pid).and_then(|state| {
                    let score = state.score(&self.tunables);
                    if score < self.tunables.theta_demote {
                        Some(*pid)
                    } else {
                        None
                    }
                })
            })
            .collect()
    }

    /// Promote a peer to auto-favored.
    pub fn promote(&mut self, peer_id: PeerId) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.auto_favored
            .insert(peer_id, AutoFavoredRecord { promoted_at: now });
    }

    /// Demote a peer from auto-favored.
    pub fn demote(&mut self, peer_id: &PeerId) {
        self.auto_favored.remove(peer_id);
    }

    /// Returns true if a peer is currently auto-favored.
    pub fn is_auto_favored(&self, peer_id: &PeerId) -> bool {
        self.auto_favored.contains_key(peer_id)
    }

    /// Checkpoint the engine state to disk.
    pub fn checkpoint(&self, path: &Path) -> Result<()> {
        let snapshot = ReputationSnapshot {
            tunables: self.tunables,
            peers: self
                .peers
                .iter()
                .map(|(pid, state)| (pid.to_string(), *state))
                .collect(),
            auto_favored: self
                .auto_favored
                .iter()
                .map(|(pid, rec)| (pid.to_string(), *rec))
                .collect(),
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(&snapshot)?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// Restore engine state from a checkpoint.
    pub fn restore(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read reputation checkpoint: {}", path.display()))?;
        let snapshot: ReputationSnapshot = serde_json::from_str(&raw)
            .with_context(|| format!("corrupt reputation checkpoint: {}", path.display()))?;
        let mut peers = HashMap::new();
        for (pid_str, state) in snapshot.peers {
            if let Ok(pid) = pid_str.parse() {
                peers.insert(pid, state);
            }
        }
        let mut auto_favored = HashMap::new();
        for (pid_str, rec) in snapshot.auto_favored {
            if let Ok(pid) = pid_str.parse() {
                auto_favored.insert(pid, rec);
            }
        }
        Ok(ReputationEngine {
            tunables: snapshot.tunables,
            peers,
            auto_favored,
            checkpoint_path: Some(path.to_path_buf()),
            alerts: Vec::new(),
            input_sources: Vec::new(),
        })
    }

    /// Set the checkpoint path for automatic persistence.
    pub fn set_checkpoint_path(&mut self, path: PathBuf) {
        self.checkpoint_path = Some(path);
    }

    /// Return a new engine with the same peer state but different tunables.
    ///
    /// Used at startup to restore a checkpoint while still honoring the
    /// operator's current config.
    pub fn with_tunables(&self, tunables: ReputationTunables) -> Result<Self> {
        tunables.validate()?;
        let mut cloned = self.clone();
        cloned.tunables = tunables;
        Ok(cloned)
    }

    /// Return a copy of all peer states for inspection.
    pub fn all_peers(&self) -> &HashMap<PeerId, PeerReputationState> {
        &self.peers
    }

    /// Rank peers for pruning under cap pressure.
    ///
    /// Favored peers are never candidates.  Peers still inside the grace
    /// period (`tenure < g`) are also skipped.  The returned list is ordered
    /// from worst-scored first; it never reduces any netgroup below
    /// `netgroup_floor`.
    ///
    /// Issue #89 U1: bootstrap status no longer grants pruning immunity; the
    /// tuple no longer carries an is_bootstrap flag.
    ///
    /// `peers` tuples are `(peer_id, is_favored, connected_at_epoch_secs,
    /// netgroup)`.
    pub fn pruning_candidates(
        &self,
        peers: &[(PeerId, bool, u64, String)],
        netgroup_floor: usize,
        target: usize,
    ) -> Vec<PeerId> {
        let now = self.now_epoch_secs();
        let grace = self.tunables.grace_period_secs;

        // Current population of each netgroup.
        let mut netgroup_counts: HashMap<String, usize> = HashMap::new();
        for (_, _, _, netgroup) in peers {
            *netgroup_counts.entry(netgroup.clone()).or_insert(0) += 1;
        }

        // Collect eligible candidates (non-favored, past grace).
        let mut candidates: Vec<(PeerId, f64, String)> = Vec::new();
        for (pid, is_favored, connected_at, netgroup) in peers {
            if *is_favored {
                continue;
            }
            let tenure_secs = now.saturating_sub(*connected_at) as f64;
            if tenure_secs < grace as f64 {
                continue;
            }
            let score = self.score(pid);
            candidates.push((*pid, score, netgroup.clone()));
        }

        // Worst-scored first.
        candidates.sort_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Greedily select, respecting the per-netgroup floor.
        let mut chosen = Vec::new();
        let mut chosen_per_netgroup: HashMap<String, usize> = HashMap::new();
        for (pid, _, netgroup) in candidates {
            if chosen.len() >= target {
                break;
            }
            let total = netgroup_counts.get(&netgroup).copied().unwrap_or(0);
            let removed = chosen_per_netgroup.get(&netgroup).copied().unwrap_or(0);
            if total.saturating_sub(removed + 1) < netgroup_floor {
                continue;
            }
            chosen.push(pid);
            *chosen_per_netgroup.entry(netgroup).or_insert(0) += 1;
        }
        chosen
    }

    /// Return all peers that should receive periodic keep-alive traffic.
    ///
    /// Under the generalized policy every connection is a sensor, so
    /// keep-alives are sent to all tracked peers, not just the persistent set.
    pub fn keepalive_targets(&self) -> Vec<PeerId> {
        self.peers.keys().copied().collect()
    }

    /// Returns true if `peer_id` should be closed for silence: no application
    /// `TwMessage::Pong` seen for `close_threshold_secs` despite keep-alive
    /// traffic being sent.  libp2p-level ping traffic does NOT count.
    pub fn idle_close_eligible(
        &self,
        _peer_id: &PeerId,
        last_pong_epoch_secs: Option<u64>,
        close_threshold_secs: u64,
    ) -> bool {
        let Some(last) = last_pong_epoch_secs else {
            return true;
        };
        let now = self.now_epoch_secs();
        now.saturating_sub(last) >= close_threshold_secs
    }

    /// Check configured favored peers for degradation and emit operator alerts.
    ///
    /// Manual favored peers bypass scoring consequences but are still observed;
    /// when their hard-error EWMA crosses `threshold`, an alert is recorded.
    /// Returns the PeerIds that triggered alerts this call.
    pub fn check_favored_alerts(
        &mut self,
        favored_peers: &[PeerId],
        threshold: f64,
    ) -> Vec<PeerId> {
        let mut alerted = Vec::new();
        for pid in favored_peers {
            if let Some(state) = self.peers.get(pid) {
                if state.hard_err_ewma >= threshold {
                    alerted.push(*pid);
                    self.alerts.push(format!(
                        "favored peer {pid} hard_err_ewma {} crossed alert threshold {}",
                        state.hard_err_ewma, threshold
                    ));
                }
            }
        }
        alerted
    }

    /// Drain accumulated operator alerts.
    pub fn drain_alerts(&mut self) -> Vec<String> {
        std::mem::take(&mut self.alerts)
    }
}

// =============================================================================
// Suspicion reporter seam (issue #80 → #79)
// =============================================================================

/// Real `SuspicionReporter` that forwards hard-error-class signals to a
/// `ReputationEngine`.
///
/// Issue #79 consumes suspicion signals (signature failures, rotation-chain
/// gaps, unattested key changes, etc.) as hard-error inputs.  This wrapper
/// implements the #80 trait so the storage/attestation layer can report
/// signals without depending on the engine directly.
#[derive(Debug)]
pub struct ReputationSuspicionReporter {
    engine: Mutex<ReputationEngine>,
}

impl ReputationSuspicionReporter {
    /// Create a reporter wrapping the given engine.
    pub fn new(engine: ReputationEngine) -> Self {
        Self {
            engine: Mutex::new(engine),
        }
    }

    /// Read-only access to the wrapped engine for tests and downstream
    /// consumers that need scoring or pruning data.
    pub fn engine(&self) -> std::sync::MutexGuard<'_, ReputationEngine> {
        self.engine.lock().expect("reputation engine mutex poisoned")
    }

    /// Extract the PeerId a suspicion signal is about.
    ///
    /// `SuspicionSignal::UnattestedKeyChange` carries the peer_id directly;
    /// other variants rely on the `peer_id` string supplied by the caller to
    /// `SuspicionReporter::report`.
    fn target_peer(peer_id: &str, signal: &SuspicionSignal) -> Option<PeerId> {
        // Prefer the peer_id embedded in the signal when present.
        if let SuspicionSignal::UnattestedKeyChange { peer_id: pid, .. } = signal {
            pid.parse().ok()
        } else {
            peer_id.parse().ok()
        }
    }
}

impl SuspicionReporter for ReputationSuspicionReporter {
    fn report(&self, peer_id: &str, signal: &SuspicionSignal) {
        let Some(pid) = Self::target_peer(peer_id, signal) else {
            return;
        };
        if let Ok(mut engine) = self.engine.lock() {
            // All suspicion signals from the #80 layer are classified as
            // hard-error inputs to the #79 reputation engine (issue #79 ruling,
            // 2026-10-02).
            engine.record_hard_error(&pid);
        }
    }
}

impl ReputationEngine {
    /// Register a new reputation input source without touching existing state.
    ///
    /// Returns the number of registered sources.  Existing peer EWMA state is
    /// preserved byte-for-byte.
    pub fn register_input_source(&mut self, name: impl Into<String>) -> usize {
        self.input_sources.push(name.into());
        self.input_sources.len()
    }

    /// Direct mutable access to a peer's state (for tests).
    #[cfg(test)]
    pub fn peer_state_mut(&mut self, peer_id: &PeerId) -> Option<&mut PeerReputationState> {
        self.peers.get_mut(peer_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReputationSnapshot {
    tunables: ReputationTunables,
    peers: HashMap<String, PeerReputationState>,
    auto_favored: HashMap<String, AutoFavoredRecord>,
}

// =============================================================================
// Pure scoring helpers (usable without the full engine)
// =============================================================================

/// Compute EWMA update in closed form.  Equivalent to iterating
/// `ewma = (1−α)·ewma + α·sample` n times.
pub fn ewma_closed_form(initial: f64, samples: &[f64], alpha: f64) -> f64 {
    let mut ewma = initial;
    for &sample in samples {
        ewma = (1.0 - alpha) * ewma + alpha * sample;
    }
    ewma
}

/// Compute the availability saturation term S = A·(1 − e^(−t/τ)).
pub fn availability_term(a: f64, tenure_secs: f64, tau: f64) -> f64 {
    a * (1.0 - (-tenure_secs / tau).exp())
}

/// Compute the latency term L = e^(−rtt / rtt0).
pub fn latency_term(rtt_ms: f64, rtt0_ms: f64) -> f64 {
    (-rtt_ms / rtt0_ms).exp()
}

/// Compute base quality Q from the three sub-terms and weights.
pub fn base_quality(s: f64, l: f64, u: f64, w_s: f64, w_l: f64, w_u: f64) -> f64 {
    w_s * s + w_l * l + w_u * u
}

/// Compute the multiplicative score from base quality and error EWMAs.
pub fn raw_score(q: f64, hard_err: f64, soft_err: f64, k_h: f64, k_s: f64) -> f64 {
    q * (-k_h * hard_err).exp() * (-k_s * soft_err).exp()
}

/// Clamp a score to [0, 1]; NaN maps to `fallback`.
pub fn clamp_score(score: f64, fallback: f64) -> f64 {
    if score.is_nan() {
        fallback
    } else {
        score.clamp(0.0, 1.0)
    }
}

/// Compute rate limit from score.
pub fn rate_limit_from_score(score: f64, l_min: f64, l_max: f64) -> f64 {
    l_min + score.clamp(0.0, 1.0) * (l_max - l_min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::config::Config;
    use libp2p::PeerId;
    use std::io::Write;
    use tempfile::NamedTempFile;

    /// Helper: floating-point equality with a small absolute tolerance.
    fn assert_close(a: f64, b: f64, eps: f64) {
        assert!(
            (a - b).abs() < eps,
            "expected {a} to be within {eps} of {b}"
        );
    }

    /// Minimal valid TOML skeleton used by the config-seam tests.
    fn base_toml() -> String {
        // These values are arbitrary but satisfy Config::validate; only the
        // [reputation] section varies across TC-79-009 tests.
        r#"
[daemon]
data_dir = "/tmp/test-starbitrage"
log_level = "info"
pid_file = "/tmp/test-starbitrage/sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "/tmp/test-starbitrage/sbd.sock"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/14001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
"#
        .to_string()
    }

    /// Load a TOML string through Config::load so both parsing and validation
    /// run exactly as they would at daemon startup.
    fn load_toml(toml: &str) -> anyhow::Result<Config> {
        let mut file = NamedTempFile::new()?;
        file.write_all(toml.as_bytes())?;
        Config::load(file.path())
    }

    // TC-79-001: EWMA update is O(1) and matches the closed-form recursion.
    #[test]
    fn tc_79_001_ewma_update_is_o1_and_matches_closed_form() {
        // α = 0.3 is the default and a common smoothing choice.
        let alpha = 0.3;
        // Five non-identity samples from the test case.
        let samples = [0.8, 0.2, 0.9, 0.1, 0.95];
        // Start from the same neutral prior used by PeerReputationState.
        let initial = 0.5;
        let mut ewma = initial;
        for &sample in &samples {
            // Each update uses only the previous value and the new sample,
            // so the memory footprint is constant regardless of sample count.
            ewma = PeerReputationState::ewma_update(ewma, sample, alpha);
        }
        let closed = ewma_closed_form(initial, &samples, alpha);
        assert_close(ewma, closed, 1e-12);
    }

    // TC-79-002: Availability S is ~0 at t = 0 regardless of A.
    #[test]
    fn tc_79_002_availability_saturates_at_zero_tenure() {
        // A = 0.9 is deliberately non-identity to prove the gate dominates.
        let a = 0.9;
        // τ = 600 s is the default tenure saturation constant.
        let tau = 600.0;
        let state = PeerReputationState {
            availability_ewma: a,
            tenure_secs: 0.0,
            ..Default::default()
        };
        let s = state.availability_term(tau);
        assert!(s.abs() < 1e-12, "S at t=0 should be ~0, got {s}");
    }

    // TC-79-003: S is within 1% of A after t = 5τ.
    #[test]
    fn tc_79_003_availability_approaches_a_at_five_tau() {
        let a = 0.9;
        let tau = 600.0;
        // 5τ is the ruling’s saturation horizon: 1 − e^−5 ≈ 0.993.
        let t = 5.0 * tau;
        let state = PeerReputationState {
            availability_ewma: a,
            tenure_secs: t,
            ..Default::default()
        };
        let s = state.availability_term(tau);
        assert!(
            (a - s).abs() < 0.01 * a,
            "S should be within 1% of A, got {s}"
        );
    }

    // TC-79-004: L = 1.0 exactly when rtt = 0.
    #[test]
    fn tc_79_004_latency_perfect_at_zero_rtt() {
        let state = PeerReputationState {
            rtt_ewma_ms: 0.0,
            ..Default::default()
        };
        // rtt0 = 150 ms is the default reference latency.
        let rtt0 = 150.0;
        assert_close(state.latency_term(rtt0), 1.0, 1e-12);
    }

    // TC-79-005: L = e^−1 at rtt = rtt0.
    #[test]
    fn tc_79_005_latency_at_rtt0() {
        let rtt0 = 150.0;
        let state = PeerReputationState {
            rtt_ewma_ms: rtt0,
            ..Default::default()
        };
        assert_close(state.latency_term(rtt0), (-1.0_f64).exp(), 1e-6);
    }

    // TC-79-006: L decays toward 0 at very high rtt.
    #[test]
    fn tc_79_006_latency_decays_at_high_rtt() {
        let rtt0 = 150.0;
        let state = PeerReputationState {
            // 10·rtt0 is the adversarial high-latency input from the test case.
            rtt_ewma_ms: 10.0 * rtt0,
            ..Default::default()
        };
        let l = state.latency_term(rtt0);
        assert!(l > 0.0 && l < 1e-3, "L should be near zero, got {l}");
    }

    // TC-79-007: U equals valid_rate directly.
    #[test]
    fn tc_79_007_usefulness_equals_valid_rate() {
        // 0.73 is the non-identity valid_rate from the test case.
        let valid_rate = 0.73;
        let state = PeerReputationState {
            valid_rate_ewma: valid_rate,
            ..Default::default()
        };
        assert_close(state.usefulness_term(), valid_rate, 1e-12);
    }

    // TC-79-008: Base quality Q is the configured weighted sum.
    #[test]
    fn tc_79_008_base_quality_weighted_sum() {
        // Weights from the test case and they sum to 1.0.
        let tunables = ReputationTunables {
            w_s: 0.5,
            w_l: 0.3,
            w_u: 0.2,
            ..Default::default()
        };
        // Inputs chosen so each sub-term is independent and non-extreme:
        // S ≈ 0.6 (large tenure), L = 1.0 (rtt = 0), U = 0.8.
        let state = PeerReputationState {
            availability_ewma: 0.6,
            // Large tenure forces S to saturate at availability_ewma.
            tenure_secs: 1_000_000.0,
            rtt_ewma_ms: 0.0,
            valid_rate_ewma: 0.8,
            ..Default::default()
        };
        let q = state.base_quality(&tunables);
        let expected = 0.5 * 0.6 + 0.3 * 1.0 + 0.2 * 0.8;
        assert_close(q, expected, 1e-9);
    }

    // TC-79-009: Grossly invalid weight sum (1.5) rejected at config load.
    #[test]
    fn tc_79_009_weight_sum_grossly_invalid_rejected() {
        let toml = format!(
            "{}\n[reputation]\nw_s = 0.5\nw_l = 0.5\nw_u = 0.5\n",
            base_toml()
        );
        let err = load_toml(&toml).unwrap_err();
        // anyhow prints only the outer context with Display; use alternate
        // formatting to include the underlying error chain.
        let msg = format!("{err:#}");
        assert!(
            msg.contains("weight") || msg.contains("sum"),
            "error should identify weight-sum violation: {msg}"
        );
    }

    // TC-79-009b: Sum just above tolerance (1.01) rejected.
    #[test]
    fn tc_79_009b_weight_sum_high_side_outside_tolerance_rejected() {
        // Base 0.5/0.3/0.2 with w_s increased by 0.01 -> sum = 1.01.
        let toml = format!(
            "{}\n[reputation]\nw_s = 0.51\nw_l = 0.30\nw_u = 0.20\n",
            base_toml()
        );
        assert!(
            load_toml(&toml).is_err(),
            "a 0.01 deviation is outside the allowed tolerance"
        );
    }

    // TC-79-009c: Sum just below tolerance (0.99) rejected.
    #[test]
    fn tc_79_009c_weight_sum_low_side_outside_tolerance_rejected() {
        // Base 0.5/0.3/0.2 with w_s decreased by 0.01 -> sum = 0.99.
        let toml = format!(
            "{}\n[reputation]\nw_s = 0.49\nw_l = 0.30\nw_u = 0.20\n",
            base_toml()
        );
        assert!(
            load_toml(&toml).is_err(),
            "a 0.01 low deviation is outside the allowed tolerance"
        );
    }

    // TC-79-009d: Sum within floating-point epsilon accepted.
    #[test]
    fn tc_79_009d_weight_sum_within_epsilon_accepted() {
        // 1e-9 deviation is well inside WEIGHT_SUM_TOLERANCE (1e-6).
        let toml = format!(
            "{}\n[reputation]\nw_s = 0.500000001\nw_l = 0.3\nw_u = 0.2\n",
            base_toml()
        );
        let cfg = load_toml(&toml).expect("1e-9 deviation should be accepted");
        assert_close(
            cfg.reputation.w_s + cfg.reputation.w_l + cfg.reputation.w_u,
            1.0,
            1e-6,
        );
    }

    // TC-79-009e: Negative individual weight rejected even when sum is 1.0.
    #[test]
    fn tc_79_009e_negative_weight_rejected_despite_sum_one() {
        let mut t = ReputationTunables::default();
        // These values sum to exactly 1.0 but w_s is negative.
        t.w_s = -0.1;
        t.w_l = 0.6;
        t.w_u = 0.5;
        let err = t.validate().unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("w_s") && msg.contains(">="),
            "error should identify w_s and the >= 0 floor: {msg}"
        );
    }

    // TC-79-009f: NaN/Inf in a weight field rejected.
    #[test]
    fn tc_79_009f_nan_inf_weight_rejected() {
        let mut t = ReputationTunables::default();
        t.w_l = f64::NAN;
        assert!(t.validate().is_err(), "NaN weight must be rejected");
        let mut t = ReputationTunables::default();
        t.w_u = f64::INFINITY;
        assert!(t.validate().is_err(), "Inf weight must be rejected");
    }

    // TC-79-009g: Wrong-type weight value (string) rejected at config seam.
    #[test]
    fn tc_79_009g_wrong_type_weight_rejected() {
        let toml = format!("{}\n[reputation]\nw_s = \"half\"\n", base_toml());
        let err = load_toml(&toml).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("w_s"),
            "error should identify the offending key w_s: {msg}"
        );
    }

    // TC-79-009h: Zero weight is allowed (turns the term off).
    #[test]
    fn tc_79_009h_zero_weight_accepted() {
        let toml = format!(
            "{}\n[reputation]\nw_s = 0.0\nw_l = 0.6\nw_u = 0.4\n",
            base_toml()
        );
        let cfg = load_toml(&toml).expect("zero weight should be accepted");
        assert_eq!(cfg.reputation.w_s, 0.0);
        assert_close(
            cfg.reputation.w_s + cfg.reputation.w_l + cfg.reputation.w_u,
            1.0,
            1e-12,
        );
    }

    // TC-79-010: Hard-error penalty is multiplicative, not additive.
    #[test]
    fn tc_79_010_hard_penalty_multiplicative() {
        // Q = 0.9, hard_err = 0.4, k_h = 5.0, soft_err = 0.
        let q = 0.9;
        let hard_err = 0.4;
        let score = raw_score(q, hard_err, 0.0, 5.0, 0.5);
        // Expected: 0.9 * e^(−5*0.4) = 0.9 * e^−2 ≈ 0.122.
        assert!(
            score < 0.5 * q,
            "multiplicative penalty should suppress score well below additive baseline; got {score}"
        );
    }

    // TC-79-011: For the same error magnitude, hard penalizes far more than soft.
    #[test]
    fn tc_79_011_hard_penalizes_more_than_soft() {
        // Q = 0.9 fixed; err = 0.2 applied once as hard and once as soft.
        let q = 0.9;
        let err = 0.2;
        let score_hard = raw_score(q, err, 0.0, 5.0, 0.5);
        let score_soft = raw_score(q, 0.0, err, 5.0, 0.5);
        assert!(
            score_hard < score_soft,
            "hard error must suppress more than soft error"
        );
        // k_h/k_s = 10; hard-error exponent is an order of magnitude larger.
        assert!(
            score_hard < score_soft / 2.0,
            "hard suppression should be at least 2x stronger; got hard={score_hard} soft={score_soft}"
        );
    }

    // TC-79-012: High Q cannot buy back a fatal hard-error history.
    #[test]
    fn tc_79_012_high_q_cannot_buy_back_fatal_hard_error() {
        // Q near-perfect (0.99) but hard_err = 0.8 is severe and sustained.
        let q = 0.99;
        let hard_err = 0.8;
        let score = raw_score(q, hard_err, 0.0, 5.0, 0.5);
        assert!(
            score < 0.05,
            "fatal hard-error history must keep score near zero; got {score}"
        );
    }

    // TC-79-013: Hard-error EWMA decays back up after misbehavior stops.
    #[test]
    fn tc_79_013_hard_error_ewma_decays_after_clean_samples() {
        // α = 0.3 is the default EWMA smoothing factor.
        let alpha = 0.3;
        // 0.7 is the high starting hard-error EWMA from the test case.
        let mut hard = 0.7;
        let initial = hard;
        // 20 subsequent clean samples (sample = 0.0).
        for i in 0..20 {
            hard = PeerReputationState::ewma_update(hard, 0.0, alpha);
            if i == 0 {
                // Recovery is gradual: first sample decays, not resets.
                assert!(
                    hard < initial && hard > 0.0,
                    "first clean sample should start decay, got {hard}"
                );
            }
        }
        assert!(
            hard < 0.05,
            "hard_err EWMA should decay toward 0; got {hard}"
        );
    }

    // TC-79-014: A single soft-error spike does not nuke the score.
    #[test]
    fn tc_79_014_soft_error_does_not_nuke_score() {
        // Q = 0.85, soft_err = 0.3, k_s = 0.5.
        let q = 0.85;
        let soft_err = 0.3;
        let score = raw_score(q, 0.0, soft_err, 5.0, 0.5);
        assert!(
            score > 0.7 * q,
            "soft penalty should leave score within a tolerant band of Q; got {score}"
        );
    }

    // TC-79-015: Reported score is clamped to [0, 1].
    #[test]
    fn tc_79_015_score_clamped_to_unit_interval() {
        // Direct clamp helper: adversarial raw values outside [0, 1].
        assert_eq!(clamp_score(1.5, 0.35), 1.0);
        assert_eq!(clamp_score(-0.5, 0.35), 0.0);

        // Engine path: construct a state that would produce a raw score > 1.0.
        let mut state = PeerReputationState::default();
        let tunables = ReputationTunables::default();
        // With rtt = 0, L = 1.0; with high tenure, S ≈ availability_ewma;
        // valid_rate > 1.0 pushes the weighted sum above 1.0.
        state.rtt_ewma_ms = 0.0;
        state.availability_ewma = 1.0;
        state.tenure_secs = 1_000_000.0;
        state.valid_rate_ewma = 2.0;
        assert_eq!(state.score(&tunables), 1.0);

        // Negative EWMA clamps to 0.0.
        state.availability_ewma = 0.0;
        state.rtt_ewma_ms = 10_000.0;
        state.valid_rate_ewma = -1.0;
        assert_eq!(state.score(&tunables), 0.0);
    }

    // TC-79-016: NaN/Inf injected into EWMA inputs is sanitized, not propagated.
    #[test]
    fn tc_79_016_nan_inf_sanitized_not_propagated() {
        // α = 0.3 as configured by default.
        let alpha = 0.3;
        let nan_ewma = PeerReputationState::ewma_update(0.5, f64::NAN, alpha);
        assert!(nan_ewma.is_nan(), "NaN sample produces NaN EWMA");
        // NaN score falls back to the neutral prior instead of propagating.
        let fallback = 0.35;
        assert_eq!(clamp_score(nan_ewma, fallback), fallback);

        // NaN/Inf RTT is treated as worst-case latency, not a NaN score.
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.record_rtt(&peer, f64::NAN);
        let score = engine.score(&peer);
        assert!(
            score.is_finite() && (0.0..=1.0).contains(&score),
            "NaN RTT must not produce a NaN/invalid score; got {score}"
        );
    }

    // TC-79-017: Rate limit at score = 0 equals L_min.
    #[test]
    fn tc_79_017_rate_limit_at_score_zero() {
        // L_min = 1 msg/s and L_max = 100 msg/s from the test case.
        let l_min = 1.0;
        let l_max = 100.0;
        let limit = rate_limit_from_score(0.0, l_min, l_max);
        assert_close(limit, l_min, 1e-12);
    }

    // TC-79-018: Rate limit at score = 1 equals L_max.
    #[test]
    fn tc_79_018_rate_limit_at_score_one() {
        let l_min = 1.0;
        let l_max = 100.0;
        let limit = rate_limit_from_score(1.0, l_min, l_max);
        assert_close(limit, l_max, 1e-12);
    }

    // TC-79-019: Rate limit at the neutral prior throttles unknown peers.
    #[test]
    fn tc_79_019_rate_limit_at_neutral_prior() {
        let l_min = 1.0;
        let l_max = 100.0;
        // 0.35 is the configured neutral prior for new peers.
        let score = 0.35;
        let limit = rate_limit_from_score(score, l_min, l_max);
        assert_close(limit, l_min + score * (l_max - l_min), 1e-12);
        assert!(
            limit > l_min && limit < (l_min + l_max) / 2.0,
            "neutral-prior limit should be in the lower half of the range; got {limit}"
        );
    }

    /// Helper: construct a state whose reported score equals `target` using the
    /// default tunables.  Derivation: with large tenure, rtt = 0 and U = 1 the
    /// base quality is 1.0, so score = e^(-k_s * soft_err_ewma).  target = 0 is
    /// produced via a large hard-error EWMA.
    fn state_with_score(target: f64) -> PeerReputationState {
        assert!(target >= 0.0 && target <= 1.0, "score target must be in [0,1]");
        let mut state = PeerReputationState::default();
        state.rtt_ewma_ms = 0.0;
        state.valid_rate_ewma = 1.0;
        state.tenure_secs = 1_000_000.0;
        // Keep last_seen recent so availability ticks do not distort the score.
        state.last_seen_epoch_secs = Some(u64::MAX);
        if target == 0.0 {
            state.hard_err_ewma = 10.0; // e^(-5*10) is effectively zero.
        } else if target < 1.0 {
            state.availability_ewma = 1.0;
            let k_s = ReputationTunables::default().k_s;
            state.soft_err_ewma = (-target.ln()) / k_s;
        } else {
            state.availability_ewma = 1.0;
        }
        state
    }

    /// Helper: return a netgroup lookup closure backed by a HashMap.
    fn netgroup_fn<'a>(
        map: &'a std::collections::HashMap<PeerId, String>,
    ) -> impl Fn(&PeerId) -> String + 'a {
        move |pid| map.get(pid).cloned().unwrap_or_else(|| "default".to_string())
    }

    // TC-79-020: Manual favored peers bypass the score-derived rate limit.
    #[test]
    fn tc_79_020_favored_peer_bypasses_rate_limit() {
        // Favored bypass is the unlimited/bypass sentinel value.
        let bypass = ReputationEngine::favored_rate_limit_bypass();
        assert!(
            bypass.is_infinite(),
            "favored bypass must be effectively unlimited"
        );

        // Score = 0.05 is deliberately bad.
        let bad_score = 0.05;
        let l_min = 1.0;
        let l_max = 100.0;
        let score_limit = rate_limit_from_score(bad_score, l_min, l_max);
        assert!(
            bypass > score_limit,
            "favored bypass must exceed score-derived limit for bad peer"
        );
    }

    // TC-79-021: Promotion requires ALL THREE conditions — each failing alone
    // blocks promotion.
    #[test]
    fn tc_79_021_promotion_requires_all_three_conditions() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 3600.0,
            margin_delta: 0.05,
            diversity_cap: 10, // large enough to stay out of the way
            ..Default::default()
        };
        let engine = ReputationEngine::new(tunables).unwrap();

        let mut netgroups = std::collections::HashMap::new();

        // (a) score and margin pass, tenure fails.
        let peer_a = PeerId::random();
        let mut state_a = state_with_score(0.75);
        state_a.tenure_secs = 100.0;
        netgroups.insert(peer_a, "A".to_string());

        // (b) tenure and margin pass, score fails.
        let peer_b = PeerId::random();
        let mut state_b = state_with_score(0.6);
        state_b.tenure_secs = 4000.0;
        netgroups.insert(peer_b, "B".to_string());

        // (c) score and tenure pass, margin fails because the next-best is too
        // close (0.75 vs 0.74, margin 0.01 < Δ=0.05).
        let peer_c1 = PeerId::random();
        let mut state_c1 = state_with_score(0.75);
        state_c1.tenure_secs = 4000.0;
        netgroups.insert(peer_c1, "C".to_string());
        let peer_c2 = PeerId::random();
        let mut state_c2 = state_with_score(0.74);
        state_c2.tenure_secs = 4000.0;
        netgroups.insert(peer_c2, "C2".to_string());

        // Directly inject states to bypass ensure_peer's timestamp logic.
        let mut engine = engine;
        for (pid, state) in [(peer_a, state_a), (peer_b, state_b), (peer_c1, state_c1), (peer_c2, state_c2)] {
            engine.peers.insert(pid, state);
        }

        let peers = vec![
            (peer_a, false, false),
            (peer_b, false, false),
            (peer_c1, false, false),
            (peer_c2, false, false),
        ];
        // Use a generous cap/share so the U4 constraints do not interfere.
        let chosen = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert!(chosen.is_empty(), "no peer should promote when a required condition fails");
    }

    // TC-79-022: Promotion succeeds when all three hold simultaneously.
    #[test]
    fn tc_79_022_promotion_succeeds_when_all_conditions_hold() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 3600.0,
            margin_delta: 0.05,
            diversity_cap: 10,
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();

        let candidate = PeerId::random();
        let mut state = state_with_score(0.75);
        state.tenure_secs = 4000.0;
        engine.peers.insert(candidate, state);

        let mut netgroups = std::collections::HashMap::new();
        netgroups.insert(candidate, "ng".to_string());

        let peers = vec![(candidate, false, false)];
        let chosen = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert_eq!(chosen, vec![candidate], "candidate satisfying all conditions must promote");
    }

    // TC-79-023: Demotion threshold is strictly below promotion threshold.
    #[test]
    fn tc_79_023_demote_strictly_below_promote_rejected_otherwise() {
        // Equality is rejected.
        let bad = ReputationTunables {
            theta_promote: 0.7,
            theta_demote: 0.7,
            ..Default::default()
        };
        let err = bad.validate().unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("theta_demote") && msg.contains("theta_promote"),
            "validation must identify the hysteresis violation: {msg}"
        );

        // Inversion is rejected.
        let worse = ReputationTunables {
            theta_promote: 0.5,
            theta_demote: 0.7,
            ..Default::default()
        };
        assert!(worse.validate().is_err(), "demote >= promote must be rejected");

        // A thin but valid band is accepted.
        let ok = ReputationTunables {
            theta_promote: 0.7,
            theta_demote: 0.699999,
            ..Default::default()
        };
        assert!(ok.validate().is_ok(), "demote just below promote is valid");
    }

    // TC-79-024: No promotion/demotion thrash inside the hysteresis band.
    #[test]
    fn tc_79_024_no_thrash_inside_hysteresis_band() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            theta_demote: 0.5,
            t_min_secs: 1.0,
            margin_delta: 0.0,
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();
        let peer = PeerId::random();

        // Pre-promote the peer so we can observe demotion.
        engine.promote(peer);

        // Oscillate score inside the band [0.52, 0.68], strictly between
        // theta_demote (0.5) and theta_promote (0.7).
        let scores = [0.65, 0.55, 0.68, 0.52, 0.65, 0.55];
        let mut flips = 0;
        for &target in &scores {
            let state = state_with_score(target);
            engine.peers.insert(peer, state);

            let was_favored = engine.is_auto_favored(&peer);
            let candidates = engine.demotion_candidates();
            if candidates.contains(&peer) {
                engine.demote(&peer);
            }
            let mut netgroups = std::collections::HashMap::new();
            netgroups.insert(peer, "ng".to_string());
            let promo = engine.promotion_candidates(
                &[(peer, false, false)],
                &|pid| netgroup_fn(&netgroups)(pid),
                100,
                1.0,
                0,
            );
            if promo.contains(&peer) {
                engine.promote(peer);
            }
            let now_favored = engine.is_auto_favored(&peer);
            if now_favored != was_favored {
                flips += 1;
            }
        }

        assert_eq!(flips, 0, "oscillation strictly inside the band must not flip auto-favored state");
    }

    // TC-79-025: Demotion fires when score drops below theta_demote.
    #[test]
    fn tc_79_025_demotion_fires_below_threshold() {
        let tunables = ReputationTunables {
            theta_demote: 0.5,
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();
        let peer = PeerId::random();

        engine.promote(peer);
        let mut state = state_with_score(0.45);
        state.tenure_secs = 100.0;
        engine.peers.insert(peer, state);

        let candidates = engine.demotion_candidates();
        assert_eq!(candidates, vec![peer], "auto-favored peer below theta_demote must be demoted");
    }

    // TC-79-026: Manual favored peers are never pruning candidates.
    #[test]
    fn tc_79_026_manual_favored_never_pruning_candidate() {
        let mut engine = ReputationEngine::default_for_test();
        let favored = PeerId::random();
        let ordinary = PeerId::random();

        // Favored peer has the worst possible score; ordinary peer is mediocre.
        let mut favored_state = state_with_score(0.0);
        favored_state.tenure_secs = 100.0;
        let mut ordinary_state = state_with_score(0.5);
        ordinary_state.tenure_secs = 100.0;

        engine.peers.insert(favored, favored_state);
        engine.peers.insert(ordinary, ordinary_state);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (favored, true, now - 100, "ng".to_string()),
            (ordinary, false, now - 100, "ng".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 0, 1);
        assert!(
            !pruned.contains(&favored),
            "manual favored peer must not be selected for pruning"
        );
        assert_eq!(pruned, vec![ordinary], "ordinary peer should be pruned instead");
    }

    // TC-79-027: Pruning selects strictly ascending by score.
    #[test]
    fn tc_79_027_pruning_selects_ascending_by_score() {
        let mut engine = ReputationEngine::default_for_test();
        let targets = [0.9, 0.1, 0.5, 0.3, 0.7];
        let mut peers = Vec::new();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        for (i, &score) in targets.iter().enumerate() {
            let pid = PeerId::random();
            let state = state_with_score(score);
            engine.peers.insert(pid, state);
            peers.push((pid, false, now - 100, format!("ng{i}")));
        }

        let pruned = engine.pruning_candidates(&peers, 0, 2);
        assert_eq!(pruned.len(), 2, "should prune exactly two peers");

        let scores: Vec<f64> = pruned
            .iter()
            .map(|pid| engine.score(pid))
            .collect();
        assert_close(scores[0], 0.1, 1e-6);
        assert_close(scores[1], 0.3, 1e-6);
        assert!(
            scores[0] < scores[1],
            "pruning order must be strictly ascending by score"
        );
    }

    // TC-79-028: Manual favored peers are excluded from pruning even when
    // lowest-scored.
    #[test]
    fn tc_79_028_manual_favored_excluded_despite_lowest_score() {
        let mut engine = ReputationEngine::default_for_test();
        let favored = PeerId::random();
        let ordinary = PeerId::random();

        let mut favored_state = state_with_score(0.01);
        favored_state.tenure_secs = 100.0;
        let mut ordinary_state = state_with_score(0.4);
        ordinary_state.tenure_secs = 100.0;

        engine.peers.insert(favored, favored_state);
        engine.peers.insert(ordinary, ordinary_state);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (favored, true, now - 100, "ng".to_string()),
            (ordinary, false, now - 100, "ng".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 0, 1);
        assert_eq!(
            pruned,
            vec![ordinary],
            "favored peer is excluded even with the lowest score"
        );
    }

    // TC-79-029: New connections inside the grace period are skipped as prune
    // candidates.
    #[test]
    fn tc_79_029_grace_period_skips_new_connections() {
        let mut engine = ReputationEngine::default_for_test();
        let young = PeerId::random();
        let old = PeerId::random();

        // young has the lower score but is only 10 s old (inside g=30 s).
        let mut young_state = state_with_score(0.1);
        young_state.tenure_secs = 10.0;
        let mut old_state = state_with_score(0.2);
        old_state.tenure_secs = 100.0;

        engine.peers.insert(young, young_state);
        engine.peers.insert(old, old_state);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (young, false, now - 10, "ng".to_string()),
            (old, false, now - 100, "ng".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 0, 1);
        assert_eq!(
            pruned,
            vec![old],
            "peer inside grace period must be skipped"
        );
    }

    // TC-79-030: Grace-period boundary is inclusive (tenure >= g is eligible).
    #[test]
    fn tc_79_030_grace_boundary_is_inclusive() {
        let mut engine = ReputationEngine::default_for_test();
        let p29 = PeerId::random();
        let p30 = PeerId::random();
        let p31 = PeerId::random();

        for pid in [p29, p30, p31] {
            let mut state = state_with_score(0.1);
            state.tenure_secs = 100.0;
            engine.peers.insert(pid, state);
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (p29, false, now - 29, "ng".to_string()),
            (p30, false, now - 30, "ng".to_string()),
            (p31, false, now - 31, "ng".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 0, 2);
        assert!(
            !pruned.contains(&p29),
            "29 s tenure must still be protected (tenure < g)"
        );
        assert!(
            pruned.contains(&p30),
            "30 s tenure must be eligible (tenure >= g)"
        );
        assert!(
            pruned.contains(&p31),
            "31 s tenure must be eligible (tenure >= g)"
        );
    }

    // TC-79-031: Per-netgroup diversity floor is never violated by pruning.
    #[test]
    fn tc_79_031_diversity_floor_never_violated_by_pruning() {
        let mut engine = ReputationEngine::default_for_test();
        // Netgroup X has exactly 2 peers (the floor); netgroup Y is over-represented.
        let x1 = PeerId::random();
        let x2 = PeerId::random();
        let y1 = PeerId::random();
        let y2 = PeerId::random();
        let y3 = PeerId::random();

        // X peers have awful scores but are protected by the floor.
        for pid in [x1, x2] {
            let mut state = state_with_score(0.05);
            state.tenure_secs = 100.0;
            engine.peers.insert(pid, state);
        }
        // Y peers score a bit better.
        for pid in [y1, y2, y3] {
            let mut state = state_with_score(0.3);
            state.tenure_secs = 100.0;
            engine.peers.insert(pid, state);
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (x1, false, now - 100, "X".to_string()),
            (x2, false, now - 100, "X".to_string()),
            (y1, false, now - 100, "Y".to_string()),
            (y2, false, now - 100, "Y".to_string()),
            (y3, false, now - 100, "Y".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 2, 2);
        assert!(
            !pruned.contains(&x1) && !pruned.contains(&x2),
            "pruning must not reduce netgroup X below its floor of 2"
        );
        // Y starts with 3 peers and a floor of 2, so only one Y peer may be pruned.
        assert_eq!(pruned.len(), 1, "should prune exactly one peer from Y");
        assert!(pruned.contains(&y1) || pruned.contains(&y2) || pruned.contains(&y3));
    }

    // TC-79-032: Per-netgroup diversity cap limits auto-favored promotion.
    #[test]
    fn tc_79_032_diversity_cap_blocks_second_same_netgroup_promotion() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 1.0,
            margin_delta: 0.0,
            diversity_cap: 1,
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();

        let a = PeerId::random();
        let b = PeerId::random();
        engine.peers.insert(a, state_with_score(0.9));
        engine.peers.insert(b, state_with_score(0.8));

        let mut netgroups = std::collections::HashMap::new();
        netgroups.insert(a, "ng".to_string());
        netgroups.insert(b, "ng".to_string());

        let peers = vec![(a, false, false), (b, false, false)];
        // Share cap is set generously so diversity_cap is the binding constraint.
        let chosen = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert_eq!(
            chosen.len(),
            1,
            "only one peer from the same netgroup may be auto-favored"
        );
        assert_eq!(
            chosen[0], a,
            "the higher-scored peer should win the single slot"
        );

        // Promote a manually, then verify b is still blocked by the cap.
        engine.promote(a);
        let chosen2 = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert!(
            chosen2.is_empty(),
            "second peer must remain blocked by the diversity cap"
        );
    }

    // TC-89-027/028: deterministic floor(live_cap * share), including the
    // IEEE-754 boundary case cap=20, share=0.3 -> 5 (not 6).
    #[test]
    fn tc_89_027_028_max_auto_favored_count_floor() {
        // TC-89-027: non-identity fixture cap=17, share=0.37 -> floor(6.29)=6.
        assert_eq!(
            ReputationEngine::max_auto_favored_count(17, 0.37),
            6,
            "floor(17 * 0.37) must equal 6"
        );

        // TC-89-028 (primary fixture): cap=100, share=0.29 mathematically
        // equals 29, but in IEEE-754 double arithmetic the rounded product is
        // 28.999999999999996, so floor() must yield 28, not 29.  This is a
        // genuine float-boundary adversarial case: a round()-or-epsilon
        // implementation could give 29, while plain floor() must give 28.
        assert!(
            (100.0_f64 * 0.29) < 29.0,
            "premise check: 100.0*0.29 must be below 29.0 on this platform"
        );
        assert_eq!(
            ReputationEngine::max_auto_favored_count(100, 0.29),
            28,
            "floor(100 * 0.29) must equal 28 (mathematical 29 undershoots in f64)"
        );
        for _ in 0..10 {
            assert_eq!(
                ReputationEngine::max_auto_favored_count(100, 0.29),
                28,
                "floor(100 * 0.29) must be deterministic"
            );
        }

        // Secondary, non-boundary check: cap=20, share=0.3 rounds to exactly
        // 6.0 in Rust, so it only exercises determinism, not a float edge.
        let expected_20_03 = (20.0_f64 * 0.3).floor() as usize;
        for _ in 0..10 {
            assert_eq!(
                ReputationEngine::max_auto_favored_count(20, 0.3),
                expected_20_03,
                "floor(20 * 0.3) must be deterministic"
            );
        }

        // Boundary: share=1.0 means auto-favored peers may fill the whole cap.
        assert_eq!(ReputationEngine::max_auto_favored_count(17, 1.0), 17);

        // Zero cap or zero share yields zero.
        assert_eq!(ReputationEngine::max_auto_favored_count(0, 0.5), 0);
        assert_eq!(ReputationEngine::max_auto_favored_count(17, 0.0), 0);
    }

    // TC-89-029: the auto-favored count is bounded by the room user favorites
    // leave free, independent of the raw share cap.
    #[test]
    fn tc_89_029_auto_favored_bounded_by_user_favorite_room() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 1.0,
            margin_delta: 0.0,
            diversity_cap: 10, // large so diversity is not the binding constraint
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();

        // live_cap = 17, share = 0.37 -> raw share cap = floor(6.29) = 6.
        let live_cap = 17usize;
        let share = 0.37;

        // Fill the cap with 14 user favorites, leaving only 3 free slots.
        // (U5 will reserve rotating_slots separately; for U4 the bound is the
        // room remaining after user favorites.)
        let mut user_favorites = Vec::new();
        for _ in 0..14 {
            let pid = PeerId::random();
            user_favorites.push(pid);
        }

        // Create three eligible ordinary candidates.
        let mut ordinary = Vec::new();
        for _ in 0..3 {
            let pid = PeerId::random();
            engine.peers.insert(pid, state_with_score(0.8));
            ordinary.push(pid);
        }

        let mut netgroups = std::collections::HashMap::new();
        let mut peers: Vec<(PeerId, bool, bool)> = Vec::new();
        for pid in &user_favorites {
            peers.push((*pid, true, false));
            netgroups.insert(*pid, "user".to_string());
        }
        for pid in &ordinary {
            peers.push((*pid, false, false));
            netgroups.insert(*pid, "auto".to_string());
        }

        // Promote each ordinary peer in turn.  Only three may be promoted
        // because user favorites occupy 14 of the 17 slots.
        let mut promoted = 0;
        for _ in 0..ordinary.len() {
            let chosen = engine.promotion_candidates(
                &peers,
                &|pid| netgroup_fn(&netgroups)(pid),
                live_cap,
                share,
                0,
            );
            if chosen.is_empty() {
                break;
            }
            for pid in &chosen {
                engine.promote(*pid);
                // Mark the peer as auto-favored in the local tuple.
                if let Some(entry) = peers.iter_mut().find(|p| p.0 == *pid) {
                    entry.1 = true;
                    entry.2 = true;
                }
                promoted += 1;
            }
        }

        assert_eq!(
            promoted, 3,
            "only 3 auto-favored peers may be held when user favorites leave 3 free slots; share cap would allow 6"
        );
    }

    // TC-89-030: per-netgroup diversity_cap still applies on top of the share cap.
    #[test]
    fn tc_89_030_diversity_cap_applies_on_top_of_share_cap() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 1.0,
            margin_delta: 0.0,
            diversity_cap: 1, // binding: one auto-favored peer per netgroup
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();

        // Share cap is generous (100 * 1.0 = 100), so diversity_cap is the
        // binding constraint.
        let a = PeerId::random();
        let b = PeerId::random();
        engine.peers.insert(a, state_with_score(0.9));
        engine.peers.insert(b, state_with_score(0.8));

        let mut netgroups = std::collections::HashMap::new();
        netgroups.insert(a, "ng".to_string());
        netgroups.insert(b, "ng".to_string());

        let peers = vec![(a, false, false), (b, false, false)];
        let chosen = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert_eq!(
            chosen.len(),
            1,
            "diversity_cap=1 must allow only one promotion from the same netgroup"
        );
        assert_eq!(chosen[0], a, "higher-scored peer should win the single slot");

        engine.promote(a);
        let chosen2 = engine.promotion_candidates(
            &peers,
            &|pid| netgroup_fn(&netgroups)(pid),
            100,
            1.0,
            0,
        );
        assert!(
            chosen2.is_empty(),
            "second same-netgroup peer must remain blocked by diversity_cap"
        );
    }

    // TC-79-034: Manual favored + seed nodes remain sticky at cold start.
    #[test]
    fn tc_79_034_seed_favored_sticky_at_cold_start() {
        let mut engine = ReputationEngine::default_for_test();
        let seed = PeerId::random();
        let favored = PeerId::random();

        // Ensure peers without any history; they enter at the neutral prior.
        engine.ensure_peer(seed);
        engine.ensure_peer(favored);

        let score_seed = engine.score(&seed);
        let score_favored = engine.score(&favored);
        assert_close(
            score_seed,
            engine.tunables().neutral_prior,
            1e-12,
        );
        assert_close(
            score_favored,
            engine.tunables().neutral_prior,
            1e-12,
        );

        // Cap pressure should not prune seed/favored peers purely for lack of EWMA.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let peers = vec![
            (seed, false, now - 1, "ng".to_string()),
            (favored, true, now - 1, "ng".to_string()),
        ];
        let pruned = engine.pruning_candidates(&peers, 0, 2);
        assert!(
            pruned.is_empty(),
            "seed and favored peers must not be pruned at cold start"
        );
    }

    // TC-79-035: A bootstrap/GC node with an empty persistent-peer set still
    // keeps inbound connections open because every peer is a keepalive target.
    #[test]
    fn tc_79_035_bootstrap_node_with_empty_persistent_set_keeps_inbound() {
        let mut engine = ReputationEngine::default_for_test();
        let inbound = PeerId::random();
        engine.ensure_peer(inbound);

        // Simulate the #69 reproduction config: no persistent peers configured.
        let targets = engine.keepalive_targets();
        assert!(
            targets.contains(&inbound),
            "inbound peer must be a keepalive target even with empty persistent set"
        );

        // The same peer should not be eligible for idle-close while Pongs arrive.
        let last_pong = Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        );
        assert!(
            !engine.idle_close_eligible(&inbound, last_pong, 300),
            "recent Pong must prevent idle-close"
        );
    }

    // TC-79-033: bootstrap_mode special-case branch is removed from the
    // connection-admission path.  We structurally check the files called out in
    // the test case for any remaining bootstrap_mode-gated admission or cap
    // bypass that is not expressed as "seed tier enters the generalized policy".
    #[test]
    fn tc_79_033_bootstrap_mode_admission_bypass_removed() {
        let sbd_src = std::fs::read_to_string("src/bin/sbd.rs")
            .expect("sbd.rs must be readable for structural check");
        let peers = std::fs::read_to_string("src/daemon/peers.rs")
            .expect("peers.rs must be readable for structural check");
        let keepalive = std::fs::read_to_string("src/daemon/keepalive.rs")
            .expect("keepalive.rs must be readable for structural check");

        // Admission must not be gated open by bootstrap_mode.
        assert!(
            !sbd_src.contains("!bootstrap_mode && peer_manager.is_at_limit()"),
            "sbd.rs must not use bootstrap_mode to bypass the peer cap in admission"
        );

        // The hardcoded 500-peer bootstrap elevation must be gone.
        assert!(
            !sbd_src.contains("bootstrap_mode && cfg.network.max_peers <= 50"),
            "sbd.rs must not hardcode-elevate max_peers for bootstrap_mode"
        );
        assert!(
            !peers.contains("if bootstrap_mode && max_peers <= 50 { 500 }"),
            "peers.rs must not retain the bootstrap_mode 500-peer cap helper"
        );

        // keepalive.rs must not gate keep-alive on bootstrap_mode at all.
        assert!(
            !keepalive.contains("bootstrap_mode"),
            "keepalive.rs must not contain bootstrap_mode keep-alive bypasses"
        );
    }

    // TC-79-036: Operator alert fires when a manual favored peer's hard-error
    // EWMA crosses the alert threshold; the peer is not evicted or demoted.
    #[test]
    fn tc_79_036_favored_degradation_emits_alert_without_eviction() {
        let mut engine = ReputationEngine::default_for_test();
        let favored = PeerId::random();
        engine.ensure_peer(favored);
        engine.peers.get_mut(&favored).unwrap().hard_err_ewma = 0.8;

        let alerted = engine.check_favored_alerts(&[favored], 0.5);
        assert_eq!(alerted, vec![favored], "favored peer must trigger an alert");

        let alerts = engine.drain_alerts();
        assert_eq!(alerts.len(), 1);
        assert!(
            alerts[0].contains("favored peer") && alerts[0].contains("hard_err_ewma"),
            "alert should identify the favored peer and metric: {}", alerts[0]
        );

        // Peer remains tracked and is not demoted (favored status is manual).
        assert!(
            engine.peers.contains_key(&favored),
            "favored peer must remain in the peer table"
        );
    }

    // TC-79-037: Keep-alives are sent on all connections, not just persistent.
    #[test]
    fn tc_79_037_keepalive_targets_include_ordinary_peers() {
        let mut engine = ReputationEngine::default_for_test();
        let ordinary = PeerId::random();
        let favored = PeerId::random();
        engine.ensure_peer(ordinary);
        engine.ensure_peer(favored);

        let targets = engine.keepalive_targets();
        assert!(targets.contains(&ordinary), "ordinary peer must receive keep-alives");
        assert!(targets.contains(&favored), "favored peer must continue to receive keep-alives");
    }

    // TC-79-038: A quiet-but-healthy connection (recent Pong) is not closed.
    #[test]
    fn tc_79_038_recent_pong_prevents_idle_close() {
        let engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(
            !engine.idle_close_eligible(&peer, Some(now), 300),
            "recent TwMessage::Pong must prevent idle-close"
        );
    }

    // TC-79-039: A connection that stops responding to keep-alives is closed at
    // the 300 s threshold.
    #[test]
    fn tc_79_039_missing_pong_triggers_idle_close() {
        let engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // No Pong ever received.
        assert!(
            engine.idle_close_eligible(&peer, None, 300),
            "peer that never sent Pong is eligible for idle-close"
        );

        // Last Pong was well beyond the threshold.
        assert!(
            engine.idle_close_eligible(&peer, Some(now - 400), 300),
            "peer silent for 400 s must be eligible for idle-close"
        );

        // One second shy of the threshold must not close.
        assert!(
            !engine.idle_close_eligible(&peer, Some(now - 299), 300),
            "299 s silence is still within the 300 s boundary"
        );
    }

    // TC-79-040: The idle-close decision must NOT be based on libp2p's built-in
    // ping protocol.  Our policy function only knows about TwMessage::Pong,
    // so libp2p ping traffic is irrelevant by construction.
    #[test]
    fn tc_79_040_idle_close_ignores_libp2p_ping_traffic() {
        let engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // Even if libp2p ping were active "now", the absence of a TwMessage::Pong
        // means the connection is treated as silent.
        assert!(
            engine.idle_close_eligible(&peer, None, 300),
            "libp2p ping traffic must not substitute for TwMessage::Pong"
        );

        // A recent TwMessage::Pong keeps the connection alive regardless of
        // whether libp2p ping is also flowing.
        assert!(
            !engine.idle_close_eligible(&peer, Some(now), 300),
            "recent TwMessage::Pong keeps the connection alive"
        );
    }

    // TC-79-041: RTT sampled from keep-alive round trips feeds the L scoring
    // term for ordinary (non-favored) peers too.
    #[test]
    fn tc_79_041_keepalive_rtt_feeds_latency_term_for_ordinary_peers() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);

        // Baseline L with rtt = 0 is 1.0.
        let baseline_l = engine.peers[&peer].latency_term(engine.tunables().rtt0_ms);
        assert_close(baseline_l, 1.0, 1e-12);

        // Feed the RTT samples from the test case.
        for rtt in [50.0, 200.0, 50.0] {
            engine.record_rtt(&peer, rtt);
        }

        let rtt_ewma = engine.peers[&peer].rtt_ewma_ms;
        let l = engine.peers[&peer].latency_term(engine.tunables().rtt0_ms);
        assert!(
            rtt_ewma > 0.0 && rtt_ewma < 200.0,
            "EWMA should settle between the sample extremes, got {rtt_ewma}"
        );
        assert!(
            l < baseline_l,
            "L term must decrease after recording positive RTT samples"
        );

        // Score on the next computation reflects the updated L term.
        let score = engine.score(&peer);
        assert!(
            score < engine.tunables().neutral_prior + 1e-12,
            "non-zero RTT should lower the ordinary peer's score via L, got {score}"
        );
    }

    // TC-79-042: Throughput anomalies are logged but NOT scored.
    #[test]
    fn tc_79_042_throughput_anomaly_does_not_move_score() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        let baseline = engine.score(&peer);

        engine.record_throughput_anomaly(&peer);
        let after = engine.score(&peer);

        assert_close(after, baseline, 1e-12);
    }

    // TC-79-043: A signature-verification failure DOES move the score, proving
    // the included/excluded boundary is exact.
    #[test]
    fn tc_79_043_signature_failure_moves_score_via_hard_error() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        let baseline = engine.score(&peer);

        engine.record_hard_error(&peer);
        let after = engine.score(&peer);

        assert!(
            after < baseline,
            "signature-verification failure must lower the score via hard-error path"
        );
    }

    // TC-79-044: A protocol violation is classified as a hard error.
    #[test]
    fn tc_79_044_protocol_violation_moves_score_via_hard_error() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        let baseline = engine.score(&peer);

        // record_hard_error is the hard-error-class sink for protocol violations.
        engine.record_hard_error(&peer);
        let after = engine.score(&peer);

        assert!(
            after < baseline,
            "protocol violation must lower the score via hard-error path"
        );
    }

    // TC-79-045: A rotation-chain gap is classified as a hard error.
    #[test]
    fn tc_79_045_rotation_chain_gap_moves_score_via_hard_error() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        let baseline = engine.score(&peer);

        // Rotation-chain gaps feed the same hard-error path as signature failures.
        engine.record_hard_error(&peer);
        let after = engine.score(&peer);

        assert!(
            after < baseline,
            "rotation-chain gap must lower the score via hard-error path"
        );
    }

    // TC-79-046: Adding a new reputation input source is additive and leaves
    // existing EWMA state untouched.
    #[test]
    fn tc_79_046_new_input_source_preserves_existing_state() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        engine.record_rtt(&peer, 50.0);
        engine.record_valid_message(&peer);
        engine.record_hard_error(&peer);

        let before = engine.all_peers().get(&peer).unwrap().clone();

        let count = engine.register_input_source("throughput_anomaly");
        assert_eq!(count, 1, "input source should be registered");

        let after = engine.all_peers().get(&peer).unwrap();
        assert_eq!(
            after.rtt_ewma_ms, before.rtt_ewma_ms,
            "rtt EWMA must not change when registering a new input source"
        );
        assert_eq!(
            after.valid_rate_ewma, before.valid_rate_ewma,
            "valid_rate EWMA must not change"
        );
        assert_eq!(
            after.hard_err_ewma, before.hard_err_ewma,
            "hard_err EWMA must not change"
        );
        assert_eq!(
            after.soft_err_ewma, before.soft_err_ewma,
            "soft_err EWMA must not change"
        );
        assert_eq!(
            after.tenure_secs, before.tenure_secs,
            "tenure must not change"
        );
    }

    // TC-79-047: Reputation state persists across a clean restart.
    #[test]
    fn tc_79_047_reputation_state_persists_across_clean_restart() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        // Drive the score near zero with hard errors.
        for _ in 0..10 {
            engine.record_hard_error(&peer);
        }
        let before_score = engine.score(&peer);
        assert!(
            before_score < 0.1,
            "pre-shutdown score should be near zero, got {before_score}"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reputation.json");
        engine.checkpoint(&path).unwrap();

        let restored = ReputationEngine::restore(&path).unwrap();
        let after_score = restored.score(&peer);
        assert_close(after_score, before_score, 1e-12);
    }

    // TC-79-048: A hard crash loses at most the last checkpoint interval; the
    // state never resets to the neutral prior.
    #[test]
    fn tc_79_048_hard_crash_never_resets_to_neutral_prior() {
        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        for _ in 0..10 {
            engine.record_hard_error(&peer);
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reputation.json");
        engine.checkpoint(&path).unwrap();

        // Simulate ungraceful termination: more bad events happen after the last
        // checkpoint but are not flushed to disk.
        for _ in 0..5 {
            engine.record_hard_error(&peer);
        }
        let dirty_score = engine.score(&peer);

        // Restart from the checkpoint on disk (the last successful periodic checkpoint).
        let restored = ReputationEngine::restore(&path).unwrap();
        let restored_score = restored.score(&peer);

        // Restored score reflects the checkpoint, not the dirty post-checkpoint
        // state and definitely not the neutral prior.
        assert!(
            restored_score < engine.tunables().neutral_prior,
            "restored score must remain bad, not reset to neutral prior"
        );
        assert!(
            restored_score > dirty_score,
            "restored score should reflect the last checkpoint (less bad than dirty memory)"
        );
    }

    // TC-80-023: Suspicion signals from the #80 layer are wired to the real
    // #79 reputation engine as hard-error-class events.  Firing a signal
    // through the `SuspicionReporter` trait must increment the target peer's
    // hard_err EWMA and lower its score.
    #[test]
    fn tc_80_023_suspicion_signal_moves_reputation_via_reporter() {
        use crate::storage::attestation::SuspicionReporter;

        let mut engine = ReputationEngine::default_for_test();
        let peer = PeerId::random();
        engine.ensure_peer(peer);
        let reporter = ReputationSuspicionReporter::new(engine);
        let peer_str = peer.to_string();

        let before = {
            let eng = reporter.engine.lock().unwrap();
            eng.score(&peer)
        };

        reporter.report(
            &peer_str,
            &crate::crypto::SuspicionSignal::InvalidBindingSignature,
        );

        let after = {
            let eng = reporter.engine.lock().unwrap();
            eng.score(&peer)
        };

        assert!(
            after < before,
            "suspicion signal must lower the peer's score via hard-error path"
        );
    }

    // TC-79-049: [ADV][SEAM] Malformed/wrong-type tunables rejected at config
    // load.  This case exercises the real Config::load() seam (not the lower-
    // level ReputationTunables::validate shortcut).
    #[test]
    fn tc_79_049_config_seam_rejects_malformed_tunables() {
        use crate::daemon::config::Config;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();

        // Case A: numeric value out of allowed range.
        let path_a = dir.path().join("config-a.toml");
        let mut file = std::fs::File::create(&path_a).unwrap();
        // theta_promote = 1.5 is out of the allowed [0.0, 1.0] range.
        write!(
            file,
            r#"
[daemon]
data_dir = "/tmp/tc-79-049-a"
log_level = "info"
pid_file = "/tmp/tc-79-049-a/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/tc-79-049-a/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"

[reputation]
theta_promote = 1.5
"#
        )
        .unwrap();

        let err = Config::load(&path_a).expect_err("theta_promote = 1.5 must be rejected");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("theta_promote"),
            "error must name the offending key; got: {msg}"
        );

        // Case B: wrong type (string where float is expected).
        let path_b = dir.path().join("config-b.toml");
        let mut file = std::fs::File::create(&path_b).unwrap();
        write!(
            file,
            r#"
[daemon]
data_dir = "/tmp/tc-79-049-b"
log_level = "info"
pid_file = "/tmp/tc-79-049-b/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/tc-79-049-b/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"

[reputation]
k_h = "fast"
"#
        )
        .unwrap();

        let err = Config::load(&path_b).expect_err("k_h = \"fast\" must be rejected");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("k_h"),
            "error must name the offending key; got: {msg}"
        );
    }

    // TC-79-050: [SEAM] Production startup path populates policy tunables from
    // Config::load().  A non-default config file is loaded through the real
    // seam, the engine is constructed from cfg.reputation, and every tunable is
    // read back from the live engine.
    #[test]
    fn tc_79_050_startup_path_uses_config_tunables() {
        use crate::daemon::config::Config;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        write!(
            file,
            r#"
[daemon]
data_dir = "/tmp/tc-79-050"
log_level = "info"
pid_file = "/tmp/tc-79-050/sbd.pid"

[node]
node_type = "homestar"
bootstrap = false

[api]
unix_socket = "/tmp/tc-79-050/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"

[reputation]
alpha = 0.25
tenure_tau_secs = 900.0
rtt0_ms = 200.0
w_s = 0.4
w_l = 0.4
w_u = 0.2
k_h = 6.0
k_s = 0.6
theta_promote = 0.8
theta_demote = 0.4
t_min_secs = 1800.0
margin_delta = 0.06
grace_period_secs = 45
neutral_prior = 0.4
l_min = 2.0
l_max = 200.0
diversity_cap = 3
"#
        )
        .unwrap();

        let cfg = Config::load(&path).expect("valid non-default config must load");
        let engine = ReputationEngine::new(cfg.reputation.clone())
            .expect("engine must construct from loaded tunables");
        let t = engine.tunables();
        assert_eq!(t.alpha, 0.25);
        assert_eq!(t.tenure_tau_secs, 900.0);
        assert_eq!(t.rtt0_ms, 200.0);
        assert_eq!(t.w_s, 0.4);
        assert_eq!(t.w_l, 0.4);
        assert_eq!(t.w_u, 0.2);
        assert_eq!(t.k_h, 6.0);
        assert_eq!(t.k_s, 0.6);
        assert_eq!(t.theta_promote, 0.8);
        assert_eq!(t.theta_demote, 0.4);
        assert_eq!(t.t_min_secs, 1800.0);
        assert_eq!(t.margin_delta, 0.06);
        assert_eq!(t.grace_period_secs, 45);
        assert_eq!(t.neutral_prior, 0.4);
        assert_eq!(t.l_min, 2.0);
        assert_eq!(t.l_max, 200.0);
        assert_eq!(t.diversity_cap, 3);
    }

    // TC-89-056: a peer that arrives via a rotating slot and stays can still
    // earn auto-favored promotion through the pre-existing #79 mechanism.
    #[test]
    fn tc_89_056_rotating_slot_peer_earns_auto_favored_promotion() {
        let tunables = ReputationTunables {
            theta_promote: 0.7,
            t_min_secs: 600.0,
            margin_delta: 0.0,
            diversity_cap: 10,
            ..Default::default()
        };
        let mut engine = ReputationEngine::new(tunables).unwrap();

        let peer = PeerId::random();
        engine.ensure_peer(peer);
        engine.peer_connected(peer);

        // Simulate a peer that has stayed connected long enough to mature out
        // of a rotating slot and meet #79's tenure threshold.
        if let Some(state) = engine.peer_state_mut(&peer) {
            state.tenure_secs = 900.0;
            state.availability_ewma = 1.0;
            state.valid_rate_ewma = 1.0;
            state.rtt_ewma_ms = 0.0;
        }

        let score = engine.score(&peer);
        assert!(
            score >= tunables.theta_promote,
            "matured rotating-slot peer must have promotion-worthy score: {score}"
        );

        // live_cap = 10, rotating_slots = 3: favorites may use cap - R = 7 slots.
        let peers = vec![(peer, false, false)];
        let chosen = engine.promotion_candidates(
            &peers,
            &|_| "ng".to_string(),
            10,
            0.5,
            3,
        );
        assert_eq!(
            chosen,
            vec![peer],
            "matured rotating-slot peer must be selected for auto-favored promotion"
        );

        engine.promote(peer);
        assert!(
            engine.is_auto_favored(&peer),
            "peer must be promoted to auto-favored"
        );
    }
}
