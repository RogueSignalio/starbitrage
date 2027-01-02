// Starbitrage — Galactic & Star System Visualizer client (Deep-Space Observatory).
//
// Zero-bundler ES module. 4-tier recursive camera per Ruling 5A & SE #1715 (#29, #33):
//   Tier 0 Galaxy -> Tier 1 Star System -> Tier 2 Planetary System ->
//   Tier 3 Terminal Leaf, with upward Esc/Back/breadcrumb unwinding,
//   shareable `#system=` deep links, unified multi-tier pan/focal-zoom/pinch-zoom,
//   mouse/touch/keyboard modality parity, and 3-state epistemic liveness.
//
// All math imports from the PURE web/math.js module (parity-tested against
// src/physics/orbits.rs by tests/web_visualizer.rs — TC-016-007).

import * as M from "./math.js";

// ---------------------------------------------------------------------------
// Backend resolution & portable home navigation (TC-016-029, TC-029-007)
// ---------------------------------------------------------------------------

/**
 * Resolve the active HTTP/WS backend origin using `?backend=` > global > same-origin.
 *
 * @returns {{ origin: string, scheme: string }}
 */
export function resolveBackend() {
  return M.resolveBackendConfig(
    new URLSearchParams(window.location?.search ?? ""),
    window.STARBITRAGE_BACKEND_URL,
    window.location?.origin ?? "http://127.0.0.1:8080"
  );
}

/**
 * Synchronize `#btn-home` so returning from `/galaxy` to `/` preserves any
 * `?backend=<origin>` parameter and static `.html` path convention.
 */
export function syncHomeLink() {
  const home = document.getElementById("btn-home");
  if (!home) return;
  const href = M.buildPageHref(
    "home",
    window.location?.pathname ?? "/galaxy",
    window.location?.search ?? ""
  );
  home.setAttribute?.("href", href);
  home.href = href;
}

// ---------------------------------------------------------------------------
// Canvas + high-DPI backing store
// ---------------------------------------------------------------------------

const canvas = document.getElementById("orrery");
const ctx = canvas.getContext("2d");

const W = () => window.innerWidth || 1280;
const H = () => window.innerHeight || 800;

// ---------------------------------------------------------------------------
// Spectral tokens (DESIGN.md — mirrored in styles.css custom properties)
// ---------------------------------------------------------------------------

export const SPECTRAL = {
  O: "#6fa8ff", B: "#9bbcff", A: "#dce5ff", F: "#fbf8e8", G: "#ffe39f",
  K: "#ffb56b", M: "#ff6f52", WD: "#c7e4ff", NS: "#5ef2ff", BH: "#b388ff",
  RG: "#ff7b47", SG: "#ff9e5e", BD: "#9e4758",
};
const ANOMALY = "#6e7688";

function spectralColor(cls) {
  return SPECTRAL[cls] || SPECTRAL.G;
}

/**
 * Map a 3-state `online` value (`true | false | null`) to its strict epistemic
 * HUD telemetry label (`UX_UI_DESIGN_PRINCIPLES.md` §3, `TC-029-015`).
 *
 * WHY strict `=== false` check: unprobed remote systems (`online === null`)
 * are unknown, NEVER failed anomalies.
 *
 * @param {boolean | null | undefined} online
 * @returns {'LOCKED' | 'UNPROBED' | 'OFFLINE (ANOMALY)'}
 */
export function telemetryStatusLabel(online) {
  if (online === true) return "LOCKED";
  if (online === false) return "OFFLINE (ANOMALY)";
  return "UNPROBED";
}

// ---------------------------------------------------------------------------
// State & Unified Multi-Tier Camera (Tiers 0, 1, 2 — SE #1715 #29)
// ---------------------------------------------------------------------------

const state = {
  meta: null,
  systems: [],
  systemsById: new Map(),
  nav: M.createNavState(),
  camera: { cx: 0, cy: 0, scale: 0.006, zoom: 1.0, tilt: 0.45 },
  selectedSystem: null,
  selectedPlanetIdx: null,
  selectedSubIdx: null,
  leafKind: null,
  clock: M.createClockSlew(),
  serverOffsetMs: 0,
  timeScale: 1.0,
  lapsedPreview: false,
  beams: [],
  filters: { query: "", spectral: "" },
  filterDrawerOpen: false,
  ws: null,
  wsConnected: false,
  anomaly: false,
};

let isRestoringHash = false;

const nowMs = () => Date.now() + state.clock.displayOffsetMs;

/**
 * Compute the tier-specific base pixel scale before user `camera.zoom`.
 *
 * * Tier 0 (Galaxy): fits `GALAXY_RADIUS` (50,000 ly) to 40% of `min(W, H)`.
 * * Tier 1 (Star System): `min(1.0, min(W, H) / 540)` so `1280x800` keeps
 *   `baseScale === 1.0` (`tc_16_028` parity) while `375x812` scales to `~0.694`
 *   so outer `10 AU` orbits fit cleanly inside the 375 px mobile stage (`TC-029-012`).
 * * Tier 2 (Planetary System): `1.0` (`pr0 = min(W, H) * 0.16`).
 *
 * @param {number} [tier=state.nav.tier]
 * @returns {number}
 */
export function tierBaseScale(tier = state.nav.tier) {
  if (tier === M.TIER.GALAXY) {
    return (Math.min(W(), H()) * 0.4) / M.GALAXY_RADIUS;
  }
  if (tier === M.TIER.STAR_SYSTEM) {
    return Math.min(1.0, Math.min(W(), H()) / 540);
  }
  return 1.0;
}

/**
 * Return `{ min, max }` zoom bounds for the active tier (`TC-029-010`).
 *
 * @param {number} [tier=state.nav.tier]
 * @returns {{ min: number, max: number }}
 */
export function tierZoomBounds(tier = state.nav.tier) {
  if (tier === M.TIER.GALAXY) return { min: 0.2, max: 40.0 };
  if (tier === M.TIER.STAR_SYSTEM) return { min: 0.35, max: 10.0 };
  if (tier === M.TIER.PLANETARY_SYSTEM) return { min: 0.4, max: 8.0 };
  return { min: 1.0, max: 1.0 };
}

/**
 * Synchronize and return the active effective camera scale (`baseScale * zoom`).
 *
 * @returns {number}
 */
export function effectiveScale() {
  const zoom = Number.isFinite(state.camera.zoom) && state.camera.zoom > 0
    ? state.camera.zoom
    : 1.0;
  const s = tierBaseScale() * zoom;
  state.camera.scale = s;
  return s;
}

/**
 * Reset pan and zoom (`cx = 0, cy = 0, zoom = 1.0`) for the currently active
 * tier while preserving the user's Tier-0 `3D / 2D` tilt preference (`TC-029-012`).
 */
export function fitActiveTier() {
  state.camera.cx = 0;
  state.camera.cy = 0;
  state.camera.zoom = 1.0;
  state.camera.scale = tierBaseScale();
}

/**
 * Apply focal-point zoom (and optional 2-finger midpoint translation) to
 * `state.camera` on Tiers 0, 1, and 2 (`TC-029-010`, `TC-029-011`).
 *
 * @param {number} factor
 * @param {number} [fx=W() / 2]
 * @param {number} [fy=H() / 2]
 * @param {number} [targetFx=fx]
 * @param {number} [targetFy=fy]
 */
export function zoomAt(factor, fx = W() / 2, fy = H() / 2, targetFx = fx, targetFy = fy) {
  if (state.nav.tier === M.TIER.LEAF) return;
  const bounds = tierZoomBounds();
  const base = tierBaseScale();
  state.camera = M.zoomAroundPoint(
    state.camera,
    factor,
    fx,
    fy,
    W(),
    H(),
    base,
    bounds.min,
    bounds.max,
    targetFx,
    targetFy
  );
}

/**
 * Project a tier-local 2D coordinate `(lx, ly)` onto canvas CSS pixels using
 * the unified camera transform.
 *
 * @param {number} lx
 * @param {number} ly
 * @returns {{ px: number, py: number, scale: number }}
 */
export function localToScreen(lx, ly) {
  const s = effectiveScale();
  return {
    px: W() / 2 + (lx + state.camera.cx) * s,
    py: H() / 2 + (ly + state.camera.cy) * s,
    scale: s,
  };
}

function resize() {
  const dpr = window.devicePixelRatio || 1;
  canvas.width = W() * dpr;
  canvas.height = H() * dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  effectiveScale();
}
window.addEventListener("resize", resize);
resize();

// ---------------------------------------------------------------------------
// Data fetch + WebSocket telemetry stream
// ---------------------------------------------------------------------------

async function fetchJson(path) {
  const base = resolveBackend().origin;
  const res = await fetch(base + path);
  if (!res.ok) throw new Error(path + ": " + res.status);
  return res.json();
}

/**
 * Load `/api/v1/meta` and `/api/v1/galaxy` and fit the initial Tier-0 camera.
 */
export async function loadAll() {
  state.meta = await fetchJson("/api/v1/meta");
  const gal = await fetchJson("/api/v1/galaxy");
  state.systems = Array.isArray(gal?.systems) ? gal.systems : [];
  state.systemsById = new Map(state.systems.map((s) => [s.system_id, s]));
  if (typeof gal?.server_unix_ms === "number") {
    state.serverOffsetMs = gal.server_unix_ms - Date.now();
  }
  fitActiveTier();
}

/**
 * Connect to `/ws/v1/events` with bounded exponential reconnect (1s..8s).
 */
export function connectEvents() {
  const url = M.eventSocketUrl(resolveBackend());
  let retryDelayMs = 1000;
  const open = () => {
    state.ws = new WebSocket(url);
    state.ws.onopen = () => {
      retryDelayMs = 1000;
      setLink(true);
      if (state.nav.watchedSystemId !== null) {
        watchSystem(state.nav.watchedSystemId);
      }
    };
    state.ws.onclose = () => {
      setLink(false);
      const delay = retryDelayMs;
      retryDelayMs = Math.min(8000, retryDelayMs * 2);
      setTimeout(open, delay);
    };
    state.ws.onmessage = (ev) => {
      let data;
      try {
        data = JSON.parse(ev.data);
      } catch {
        return;
      }
      handleEvent(data);
    };
  };
  open();
}

function setLink(connected) {
  state.wsConnected = connected;
  const dot = document.getElementById("link-dot");
  const label = document.getElementById("link-label");
  const compact = document.getElementById("event-log-compact-label");
  dot.classList.toggle("offline", !connected);
  label.textContent = connected ? "CONNECTED" : "RECONNECTING";
  if (compact) {
    compact.textContent = connected ? "LIVE · LOG" : "SYNC · LOG";
  }
}

function watchSystem(id) {
  if (typeof WebSocket !== "undefined" && state.ws && state.ws.readyState === WebSocket.OPEN) {
    state.ws.send(JSON.stringify({ type: "watch_system", system_id: id ?? null }));
  }
}

// ---------------------------------------------------------------------------
// Event handling (genesis_ceremony / system_online / system_offline / clock_sync)
// ---------------------------------------------------------------------------

function handleEvent(data) {
  switch (data.type) {
    case "welcome":
      state.serverOffsetMs = data.server_unix_ms - Date.now();
      break;
    case "genesis_ceremony": {
      for (const p of data.provider_systems || []) {
        state.beams.push(
          M.createCeremonyBeam(p.position, data.newborn_position, data.system_id, data.name)
        );
      }
      logUniverse(data);
      refreshGalaxy();
      break;
    }
    case "system_online": {
      const sys = state.systemsById.get(data.system_id);
      if (sys) sys.online = true;
      if (state.nav.watchedSystemId === data.system_id) setAnomaly(false);
      logUniverse(data);
      break;
    }
    case "system_offline": {
      const sys = state.systemsById.get(data.system_id);
      if (sys) sys.online = false;
      if (state.nav.watchedSystemId === data.system_id) setAnomaly(true);
      logUniverse(data);
      break;
    }
    case "clock_sync":
      if (data.offset_sample_valid) {
        state.clock.targetOffsetMs = data.clock_offset_ms;
      }
      logUniverse(data);
      break;
  }
}

function setAnomaly(on) {
  state.anomaly = Boolean(on);
  document.body.classList.toggle("anomaly", state.anomaly);
  document.getElementById("anomaly-banner").hidden = !state.anomaly;
}

function logUniverse(event) {
  const line = M.formatUniverseEvent(event);
  if (line === null) return;
  const list = document.getElementById("event-log-lines");
  const li = document.createElement("li");
  li.textContent = line;
  if (typeof list.prepend === "function") {
    list.prepend(li);
  } else {
    list.append(li);
  }
  while (list.children && list.children.length > 200) {
    list.lastChild?.remove?.();
  }
}

async function refreshGalaxy() {
  try {
    const gal = await fetchJson("/api/v1/galaxy");
    state.systems = Array.isArray(gal?.systems) ? gal.systems : [];
    state.systemsById = new Map(state.systems.map((s) => [s.system_id, s]));
  } catch {
    // Preserve last good galaxy snapshot across transient network errors.
  }
}

// ---------------------------------------------------------------------------
// Navigation (4-tier, Ruling 5A / TC-016-031) & Deep-Link Hash Sync (#29)
// ---------------------------------------------------------------------------

function renderBreadcrumb() {
  const nav = document.getElementById("breadcrumb");
  nav.innerHTML = "";
  state.nav.breadcrumb.forEach((hop, i) => {
    if (i > 0) nav.append(" / ");
    if (i === state.nav.breadcrumb.length - 1) {
      const span = document.createElement("span");
      span.className = "here";
      span.textContent = hop.label;
      nav.append(span);
    } else {
      const a = document.createElement("a");
      a.textContent = hop.label;
      a.addEventListener("click", () => jumpTo(i));
      nav.append(a);
    }
  });
}

function setFilterDrawer(open) {
  state.filterDrawerOpen = Boolean(open) && state.nav.tier === M.TIER.GALAXY;
  const drawer = document.getElementById("filter-drawer");
  const btn = document.getElementById("btn-filter-toggle");
  drawer.classList.toggle("is-open", state.filterDrawerOpen);
  document.body.classList.toggle("filter-drawer-open", state.filterDrawerOpen);
  btn.setAttribute?.("aria-expanded", state.filterDrawerOpen ? "true" : "false");
}

function syncUrlHash() {
  if (isRestoringHash) return;
  const nextHash = M.formatDeepLinkHash(
    state.nav.tier,
    state.selectedSystem,
    state.selectedPlanetIdx,
    state.selectedSubIdx,
    state.leafKind
  );
  const currentHash = window.location?.hash ?? "";
  if (nextHash !== currentHash) {
    const pathname = window.location?.pathname ?? "/galaxy";
    const search = window.location?.search ?? "";
    window.history?.replaceState?.(null, "", pathname + search + nextHash);
  }
}

/**
 * Jump upward to an ancestor breadcrumb hop while preserving ancestor body
 * selections (`tc_16_028` M13b) and resetting the target tier's camera.
 *
 * @param {number} i
 */
function jumpTo(i) {
  state.nav = M.jumpToBreadcrumb(state.nav, i);
  if (state.nav.tier === M.TIER.GALAXY) {
    state.selectedSystem = null;
    state.selectedPlanetIdx = null;
    state.selectedSubIdx = null;
    state.leafKind = null;
    setAnomaly(false);
    watchSystem(null);
  } else if (state.nav.tier === M.TIER.STAR_SYSTEM) {
    state.selectedPlanetIdx = null;
    state.selectedSubIdx = null;
    state.leafKind = null;
  } else if (state.nav.tier === M.TIER.PLANETARY_SYSTEM) {
    state.selectedSubIdx = null;
    state.leafKind = null;
  }
  fitActiveTier();
  hideTooltip();
  syncHud();
}

function upOneTier() {
  if (state.nav.breadcrumb.length >= 2) {
    jumpTo(state.nav.breadcrumb.length - 2);
  }
}

/**
 * Enter Tier 1 (Star System) for `systemId`, arming WS `watch_system` and
 * an immediate `/clock` liveness & drift probe (`TC-029-016`).
 *
 * @param {string} systemId
 */
export function selectStarSystem(systemId) {
  const sys = state.systemsById.get(systemId);
  if (!sys) return;
  state.nav = M.createNavState();
  state.nav = M.selectStar(state.nav, systemId, sys.name);
  state.selectedSystem = systemId;
  state.selectedPlanetIdx = null;
  state.selectedSubIdx = null;
  state.leafKind = null;
  // Strict 3-state epistemic rule (#33 / TC-029-016): while sys.online is
  // null (unprobed), keep the offline anomaly banner OFF until /clock settles.
  setAnomaly(sys.online === false);
  watchSystem(systemId);
  probeClockOnce(systemId);
  fitActiveTier();
  hideTooltip();
  syncHud();
}

/**
 * Issue an on-demand `GET /api/v1/systems/:id/clock` probe, transitioning
 * 3-state liveness (`null -> true | false`) and slewing clock offset (`TC-029-016`).
 *
 * @param {string} systemId
 */
export async function probeClockOnce(systemId) {
  try {
    const clock = await fetchJson("/api/v1/systems/" + systemId + "/clock");
    if (!clock || typeof clock !== "object") return;
    const sys = state.systemsById.get(systemId);
    if (typeof clock.online === "boolean") {
      if (sys) sys.online = clock.online;
      if (state.nav.watchedSystemId === systemId) {
        setAnomaly(!clock.online);
      }
    }
    if (clock.online !== false && typeof clock.clock_offset_ms === "number") {
      state.clock.targetOffsetMs = clock.clock_offset_ms;
    }
  } catch {
    // Transient probe transport error: periodic watch & WS events resync.
  }
}

/**
 * Drill from Tier 1 into Tier 2 (planet with sub-orbital moons/rings) or
 * directly into Tier 3 (satellite-free planet or asteroid belt).
 *
 * @param {number} idx
 */
export async function selectOrbitalBody(idx) {
  const sys = await currentSystemDetail();
  if (!sys) return;
  const planet = sys.planets?.[idx];
  if (!planet) return;
  state.selectedPlanetIdx = idx;
  state.selectedSubIdx = null;
  const hasSub = (planet.sub_orbital_bodies || []).length > 0;
  state.nav = M.selectOrbitalBody(
    { ...state.nav },
    { name: deriveName(sys, idx), hasSubOrbital: hasSub }
  );
  state.leafKind = hasSub ? null : "orbital";
  fitActiveTier();
  hideTooltip();
  syncHud();
}

/**
 * Drill from Tier 2 into Tier 3 for a moon or Roche ring segment.
 *
 * @param {number} subIdx
 */
export function selectSubOrbitalBody(subIdx) {
  state.selectedSubIdx = subIdx;
  state.leafKind = "sub";
  state.nav = M.selectSubOrbitalBody(
    { ...state.nav },
    deriveSubName(state.selectedPlanetIdx, subIdx)
  );
  hideTooltip();
  syncHud();
}

function selectCentralPlanetLeaf() {
  const planetName =
    state.nav.breadcrumb[2]?.label ??
    (state.nav.breadcrumb[1]?.label ?? "STAR") + " " + roman((state.selectedPlanetIdx ?? 0) + 1);
  state.selectedSubIdx = null;
  state.leafKind = "planet";
  state.nav = M.selectSubOrbitalBody({ ...state.nav }, planetName);
  hideTooltip();
  syncHud();
}

function jumpToLeafStar() {
  state.nav = M.selectOrbitalBody(
    { ...state.nav },
    { name: state.nav.breadcrumb[state.nav.breadcrumb.length - 1]?.label ?? "STAR", hasSubOrbital: false }
  );
  state.selectedPlanetIdx = null;
  state.selectedSubIdx = null;
  state.leafKind = "star";
  hideTooltip();
  syncHud();
}

/**
 * Restore 4-tier visualizer state from a shareable URL hash (`TC-029-009`).
 * Unknown systems fall back cleanly to Tier 0 (clearing the hash); out-of-range
 * planet or sub-orbital indices stop gracefully at the deepest valid ancestor.
 *
 * @param {string} hashStr
 */
export async function restoreDeepLink(hashStr) {
  if (!hashStr || hashStr === "#") {
    if (state.nav.tier !== M.TIER.GALAXY) {
      jumpTo(0);
    } else {
      syncUrlHash();
    }
    return;
  }
  const parsed = M.parseDeepLinkHash(hashStr);
  if (!parsed.systemId || !state.systemsById.has(parsed.systemId)) {
    state.nav = M.createNavState();
    state.selectedSystem = null;
    state.selectedPlanetIdx = null;
    state.selectedSubIdx = null;
    state.leafKind = null;
    setAnomaly(false);
    watchSystem(null);
    fitActiveTier();
    const pathname = window.location?.pathname ?? "/galaxy";
    const search = window.location?.search ?? "";
    window.history?.replaceState?.(null, "", pathname + search);
    syncHud();
    return;
  }

  isRestoringHash = true;
  try {
    selectStarSystem(parsed.systemId);
    if (parsed.leaf === "star") {
      jumpToLeafStar();
      return;
    }
    if (parsed.planetIdx !== null) {
      const detail = await currentSystemDetail();
      const planet = detail?.planets?.[parsed.planetIdx];
      if (!planet) {
        return;
      }
      await selectOrbitalBody(parsed.planetIdx);
      if (state.nav.tier === M.TIER.PLANETARY_SYSTEM) {
        if (parsed.leaf === "planet") {
          selectCentralPlanetLeaf();
        } else if (parsed.subIdx !== null) {
          const sub = planet.sub_orbital_bodies?.[parsed.subIdx];
          if (sub) {
            selectSubOrbitalBody(parsed.subIdx);
          }
        }
      }
    }
  } finally {
    isRestoringHash = false;
    syncUrlHash();
  }
}

function syncHud() {
  renderBreadcrumb();
  const tier = state.nav.tier;
  const isGalaxy = tier === M.TIER.GALAXY;
  const isLeaf = tier === M.TIER.LEAF;

  // Tier-0-only search & spectral filter controls.
  const filterToggle = document.getElementById("btn-filter-toggle");
  const filterDrawer = document.getElementById("filter-drawer");
  filterToggle.hidden = !isGalaxy;
  filterDrawer.hidden = !isGalaxy;
  if (!isGalaxy && state.filterDrawerOpen) {
    setFilterDrawer(false);
  }

  // Survey sheet/card at Tier 3 (auto-collapse mobile event log so only one
  // bottom overlay occupies the stage on narrow viewports).
  const survey = document.getElementById("survey");
  if (isLeaf) {
    if (W() <= 720) {
      const log = document.getElementById("event-log");
      log.classList.add("collapsed");
      document.getElementById("hud-bottom").classList.remove("log-expanded");
      document.getElementById("event-log-toggle").setAttribute?.("aria-expanded", "false");
    }
    survey.hidden = false;
    renderSurvey();
  } else {
    survey.hidden = true;
  }

  // Camera & navigation controls visibility.
  document.getElementById("btn-back").hidden = isGalaxy;
  document.getElementById("btn-live").hidden = !state.lapsedPreview;
  const tiltBtn = document.getElementById("btn-tilt");
  tiltBtn.hidden = !isGalaxy;
  tiltBtn.textContent = state.camera.tilt > 0 ? "3D" : "2D";
  document.getElementById("btn-zoom-in").hidden = isLeaf;
  document.getElementById("btn-zoom-out").hidden = isLeaf;
  document.getElementById("btn-reset").hidden = isLeaf;

  syncUrlHash();
}

// ---------------------------------------------------------------------------
// Data helpers
// ---------------------------------------------------------------------------

const detailCache = new Map();

async function currentSystemDetail() {
  const id = state.nav.watchedSystemId;
  if (!id) return null;
  if (detailCache.has(id)) return detailCache.get(id);
  try {
    const d = await fetchJson("/api/v1/systems/" + id);
    detailCache.set(id, d);
    return d;
  } catch {
    return null;
  }
}

function deriveName(sys, idx) {
  const custom = sys.names?.["planet:" + idx];
  if (custom) return custom;
  const starName = sys.name || sys.system_id.slice(0, 8);
  return starName + " " + roman(idx + 1);
}

function deriveSubName(planetIdx, subIdx) {
  const detail = detailCache.get(state.nav.watchedSystemId ?? "");
  if (detail && Number.isInteger(planetIdx) && Number.isInteger(subIdx)) {
    const custom = detail.names?.["moon:" + planetIdx + ":" + subIdx];
    if (custom) return custom;
    const planetLabel = deriveName(detail, planetIdx);
    const sub = detail.planets?.[planetIdx]?.sub_orbital_bodies?.[subIdx];
    if (sub?.body_type === "Moon") {
      const letter = String.fromCharCode(97 + (subIdx % 26));
      return planetLabel + "-" + letter;
    }
    if (sub?.body_type === "Ring segment") {
      return planetLabel + " Ring " + (subIdx + 1);
    }
  }
  return "body-" + planetIdx + "-" + subIdx;
}

function roman(n) {
  const table = ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X",
    "XI", "XII", "XIII", "XIV", "XV"];
  return table[(n - 1) % table.length] || String(n);
}

// ---------------------------------------------------------------------------
// Tier 0 — Galaxy
// ---------------------------------------------------------------------------

const starfield = (() => {
  let seed = 0x5eed_cafe;
  const rand = () => {
    seed |= 0;
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const stars = [];
  for (let i = 0; i < 2400; i++) {
    const arm = Math.floor(rand() * M.GALAXY_ARMS);
    const r = Math.pow(rand(), 0.55) * M.GALAXY_RADIUS;
    const angle = M.galaxySpiralAngle(arm, r) + (rand() - 0.5) * 0.9;
    stars.push({ r, angle, mag: 0.25 + rand() * 0.75 });
  }
  return stars;
})();

/**
 * Project a 3D galactic coordinate `(x, y, z)` in light-years onto canvas CSS pixels.
 */
export function worldToScreen(x, y, z) {
  const p = M.project3d(x, y, z, state.camera.tilt, 0, 0, 1);
  const sc = localToScreen(p.px, p.py);
  return { px: sc.px, py: sc.py, depth: p.depth };
}

function drawGalaxy(tMs) {
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());

  ctx.save();
  for (const s of starfield) {
    const x = s.r * Math.cos(s.angle);
    const y = s.r * Math.sin(s.angle);
    const p = worldToScreen(x, y, 0);
    if (p.px < -10 || p.px > W() + 10 || p.py < -10 || p.py > H() + 10) continue;
    ctx.globalAlpha = 0.18 * s.mag;
    ctx.fillStyle = "#f0f2fa";
    ctx.fillRect(p.px, p.py, 1, 1);
  }
  ctx.restore();

  const cScreen = worldToScreen(0, 0, 0);
  drawSmbh(cScreen.px, cScreen.py);

  for (const sys of state.systems) {
    if (!passesFilters(sys)) continue;
    const p = worldToScreen(sys.position.x, sys.position.y, sys.position.z);
    if (p.px < -20 || p.px > W() + 20 || p.py < -20 || p.py > H() + 20) continue;
    drawSystemSprite(sys, p.px, p.py, tMs);
    registerHit(p.px, p.py, 14, { kind: "system", sys });
  }

  drawBeams(tMs);
}

function drawSmbh(px, py) {
  const glow = ctx.createRadialGradient(px, py, 2, px, py, 22);
  glow.addColorStop(0, "rgba(179, 136, 255, 0.55)");
  glow.addColorStop(0.5, "rgba(179, 136, 255, 0.18)");
  glow.addColorStop(1, "rgba(179, 136, 255, 0)");
  ctx.fillStyle = glow;
  ctx.beginPath();
  ctx.arc(px, py, 22, 0, M.TAU);
  ctx.fill();
  ctx.strokeStyle = "rgba(94, 242, 255, 0.8)";
  ctx.lineWidth = 1.2;
  ctx.beginPath();
  ctx.arc(px, py, 5.5, 0, M.TAU);
  ctx.stroke();
  ctx.fillStyle = "#000000";
  ctx.beginPath();
  ctx.arc(px, py, 4.2, 0, M.TAU);
  ctx.fill();
}

function drawSystemSprite(sys, px, py, tMs) {
  // #33 / TC-029-015: ONLY `online === false` dims to `--sb-anomaly`;
  // both `online === true` and `online === null` (unprobed) render in their
  // normal astrophysical spectral palette.
  const color = sys.online === false ? ANOMALY : spectralColor(sys.spectral_class);
  const r = 2.6;
  const halo = ctx.createRadialGradient(px, py, 0, px, py, r * 4.2);
  halo.addColorStop(0, hexAlpha(color, 0.9));
  halo.addColorStop(1, hexAlpha(color, 0));
  ctx.fillStyle = halo;
  ctx.beginPath();
  ctx.arc(px, py, r * 4.2, 0, M.TAU);
  ctx.fill();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(px, py, r, 0, M.TAU);
  ctx.fill();
  if (sys.is_binary) {
    const orbit = M.binaryStarOrbit(1.0, Math.min(0.9, sys.companion_mass_ratio ?? 0.3), M.BINARY_SEPARATION_AU);
    const pos = M.binaryStarPositionsAt(orbit, tMs);
    ctx.fillStyle = hexAlpha(color, 0.7);
    ctx.beginPath();
    ctx.arc(px + pos.companion[0] * 120, py + pos.companion[1] * 120, 1.2, 0, M.TAU);
    ctx.fill();
  }
  if (state.nav.tier === M.TIER.GALAXY) {
    ctx.fillStyle = sys.online === false
      ? "rgba(155, 164, 184, 0.72)"
      : "rgba(240, 242, 250, 0.82)";
    ctx.font = "10px ui-monospace, monospace";
    ctx.fillText(sys.name.toUpperCase(), px + 8, py + 3);
  }
}

function drawBeams(tMs) {
  state.beams = M.stepCeremonyBeams(state.beams, tMs, 16);
  for (const beam of state.beams) {
    const a = worldToScreen(...beam.provider);
    const b = worldToScreen(...beam.newborn);
    const mx = (a.px + b.px) / 2;
    const my = (a.py + b.py) / 2;
    const dx = b.px - a.px;
    const dy = b.py - a.py;
    const bow = Math.hypot(dx, dy) * 0.18;
    const qx = mx - dy * bow * 0.01;
    const qy = my + dx * bow * 0.01;
    const grad = ctx.createLinearGradient(a.px, a.py, b.px, b.py);
    grad.addColorStop(0, "rgba(255, 227, 159, 0.85)");
    grad.addColorStop(1, "rgba(94, 242, 255, 0.85)");
    ctx.strokeStyle = grad;
    ctx.lineWidth = 1.4;
    ctx.globalAlpha = Math.sin(beam.progress * Math.PI);
    ctx.beginPath();
    ctx.moveTo(a.px, a.py);
    ctx.quadraticCurveTo(qx, qy, b.px, b.py);
    ctx.stroke();
    ctx.globalAlpha = 1;
    const flare = ctx.createRadialGradient(b.px, b.py, 0, b.px, b.py, 16);
    flare.addColorStop(0, "rgba(255, 244, 214, " + 0.7 * Math.sin(beam.progress * Math.PI) + ")");
    flare.addColorStop(1, "rgba(255, 244, 214, 0)");
    ctx.fillStyle = flare;
    ctx.beginPath();
    ctx.arc(b.px, b.py, 16, 0, M.TAU);
    ctx.fill();
    logCeremony(beam);
  }
}

function logCeremony(beam) {
  if (beam.progress > 0.02 && !beam.logged) {
    beam.logged = true;
    logUniverse({
      type: "genesis_ceremony",
      name: beam.name + " (Arm " + armOf(beam.newborn) + ")",
    });
  }
}

function armOf(pos) {
  const angle = Math.atan2(pos[1], pos[0]);
  const sector = Math.floor(((angle / M.TAU) * M.GALAXY_ARMS + M.GALAXY_ARMS) % M.GALAXY_ARMS);
  return sector + 1;
}

function passesFilters(sys) {
  if (state.filters.spectral && sys.spectral_class !== state.filters.spectral) return false;
  if (state.filters.query) {
    const q = state.filters.query.toLowerCase();
    if (!sys.name.toLowerCase().includes(q) && !sys.system_id.includes(q)) return false;
  }
  return true;
}

function hexAlpha(hex, alpha) {
  const n = parseInt(hex.slice(1), 16);
  return "rgba(" + ((n >> 16) & 255) + ", " + ((n >> 8) & 255) + ", " + (n & 255) + ", " + alpha + ")";
}

// ---------------------------------------------------------------------------
// Tier 1 — Star System orrery (unified camera pan + zoom, TC-029-010..012)
// ---------------------------------------------------------------------------

const AU_PX = 70;

function logAU(rAU) {
  return Math.log10(1 + Math.max(0, rAU)) * AU_PX * 2;
}

async function drawStarSystem(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys) return;

  const origin = localToScreen(0, 0);
  const cx = origin.px;
  const cy = origin.py;
  const eff = origin.scale;

  registerHit(cx, cy, Math.max(16, 16 * eff), { kind: "star-leaf" });

  ctx.strokeStyle = "rgba(240, 242, 250, 0.10)";
  ctx.lineWidth = 1;
  ctx.font = "9px ui-monospace, monospace";
  for (let au = 1; au <= 10; au++) {
    const r = logAU(au) * eff;
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, M.TAU);
    ctx.stroke();
    if (r >= 22 && (au <= 3 || au === 5 || au === 10 || eff >= 1.2)) {
      ctx.fillStyle = "rgba(240, 242, 250, 0.30)";
      ctx.fillText(au + " AU", cx + r * 0.707, cy - r * 0.707 - 4);
    }
  }
  if (sys.star && sys.star.habitable_zone_inner_au) {
    const hz0 = logAU(sys.star.habitable_zone_inner_au) * eff;
    const hz1 = logAU(sys.star.habitable_zone_outer_au) * eff;
    if (hz1 > hz0) {
      const band = ctx.createRadialGradient(cx, cy, hz0, cx, cy, hz1);
      band.addColorStop(0, "rgba(94, 242, 255, 0.10)");
      band.addColorStop(1, "rgba(94, 242, 255, 0.02)");
      ctx.fillStyle = band;
      ctx.beginPath();
      ctx.arc(cx, cy, hz1, 0, M.TAU);
      ctx.arc(cx, cy, hz0, 0, M.TAU, true);
      ctx.fill();
    }
  }

  const starColor = spectralColor(sys.star?.spectral_class);
  const glowR = Math.max(12, 30 * eff);
  const coreR = Math.max(3.5, 7 * eff);
  const glow = ctx.createRadialGradient(cx, cy, 2, cx, cy, glowR);
  glow.addColorStop(0, hexAlpha(starColor, 0.9));
  glow.addColorStop(1, hexAlpha(starColor, 0));
  ctx.fillStyle = glow;
  ctx.beginPath();
  ctx.arc(cx, cy, glowR, 0, M.TAU);
  ctx.fill();
  ctx.fillStyle = starColor;
  ctx.beginPath();
  ctx.arc(cx, cy, coreR, 0, M.TAU);
  ctx.fill();
  if (sys.star?.is_binary) {
    const orbit = M.binaryStarOrbit(
      sys.star.mass_solar ?? 1,
      sys.star.companion_mass_solar ?? 0.5,
      M.BINARY_SEPARATION_AU
    );
    const pos = M.binaryStarPositionsAt(orbit, tMs);
    ctx.fillStyle = hexAlpha(starColor, 0.75);
    ctx.beginPath();
    ctx.arc(cx + pos.primary[0] * 600 * eff, cy + pos.primary[1] * 600 * eff, Math.max(2, 3 * eff), 0, M.TAU);
    ctx.fill();
    ctx.strokeStyle = "rgba(240, 242, 250, 0.18)";
    ctx.beginPath();
    ctx.arc(cx, cy, orbit.primaryOrbitRadiusAU * 600 * eff, 0, M.TAU);
    ctx.stroke();
  }

  (sys.planets || []).forEach((p, idx) => {
    drawPlanetOrbit(sys, p, idx, cx, cy, eff, tMs);
  });

  (sys.planets || []).forEach((p, idx) => {
    const e = p.orbital_eccentricity ?? 0;
    const aPx = logAU(p.orbital_radius_au ?? 1);
    const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
    const s = M.keplerOrbitPosition2d(
      aPx, e, p.orbital_period_days ?? 365.25, p.m0_rad ?? 0, p.omega_rad ?? 0, t
    );
    const px = cx + s.x * eff;
    const py2 = cy + s.y * eff;
    const pr = Math.max(2.5, Math.log10(1 + (p.radius_earth ?? 1)) * 6) * Math.min(2.2, Math.max(0.75, Math.sqrt(eff)));
    registerHit(px, py2, Math.max(10, pr + 6), { kind: "orbital-body", idx });
  });
}

function drawPlanetOrbit(sys, p, idx, cx, cy, eff, tMs) {
  const name = deriveName(sys, idx);
  const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
  const e = p.orbital_eccentricity ?? 0;
  const aPx = logAU(p.orbital_radius_au ?? 1);
  const periodDays = p.orbital_period_days ?? 365.25;
  const state1 = M.keplerOrbitPosition2d(
    aPx, e, periodDays, p.m0_rad ?? 0, p.omega_rad ?? 0, t
  );

  ctx.strokeStyle = idx === state.selectedPlanetIdx
    ? "rgba(240, 242, 250, 0.55)"
    : "rgba(240, 242, 250, 0.16)";
  ctx.lineWidth = 1;
  ctx.beginPath();
  for (let k = 0; k <= 64; k++) {
    const ang = (k / 64) * M.TAU;
    const r = aPx * (1 - e * Math.cos(ang)) * eff;
    const th = ang + (p.omega_rad ?? 0);
    const x = cx + r * Math.cos(th);
    const y = cy + r * Math.sin(th);
    if (k === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  ctx.closePath();
  ctx.stroke();

  const bodyColor = p.body_type === "Asteroid belt" ? "#8a7f6a" : "#dce5ff";
  if (p.body_type === "Asteroid belt") {
    const belt = M.asteroidBeltGeometry(
      p.orbital_radius_au ?? 2.2, ((p.m0_rad ?? 0) * 10000) & 0xffff, periodDays
    );
    for (let k = 0; k < 90; k++) {
      const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
      const spread = belt.radialHalfWidthAU * aPx / Math.max(0.001, p.orbital_radius_au ?? 1) * 0.5;
      const r = (aPx + jitter * spread) * eff;
      const th = (k / 90) * M.TAU + (p.m0_rad ?? 0) + (tMs * belt.angularVelocityRadPerMs) % M.TAU;
      ctx.fillStyle = "rgba(138, 127, 106, 0.7)";
      ctx.fillRect(cx + r * Math.cos(th), cy + r * Math.sin(th), 1.3, 1.3);
    }
    return;
  }

  const px = cx + state1.x * eff;
  const py = cy + state1.y * eff;
  const pr = Math.max(2.5, Math.log10(1 + (p.radius_earth ?? 1)) * 6) * Math.min(2.2, Math.max(0.75, Math.sqrt(eff)));
  ctx.fillStyle = bodyColor;
  ctx.beginPath();
  ctx.arc(px, py, pr, 0, M.TAU);
  ctx.fill();

  if ((p.max_rings ?? 0) > 0 && (p.sub_orbital_bodies || []).some((s) => s.body_type === "Ring segment")) {
    ctx.strokeStyle = "rgba(240, 242, 250, 0.4)";
    ctx.beginPath();
    ctx.ellipse(px, py, pr * 1.9, pr * 0.7, -0.4, 0, M.TAU);
    ctx.stroke();
  }
  for (const [si, sub] of (p.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Moon") continue;
    const mo = 0.9 + si * 0.55;
    const mth = M.TAU * ((t / (86_400_000 * (7 + si * 3))) % 1);
    ctx.fillStyle = "rgba(240, 242, 250, 0.7)";
    ctx.beginPath();
    ctx.arc(px + mo * pr * Math.cos(mth), py + mo * pr * Math.sin(mth), 1.2, 0, M.TAU);
    ctx.fill();
  }

  ctx.fillStyle = "rgba(240, 242, 250, 0.68)";
  ctx.font = "9px ui-monospace, monospace";
  ctx.fillText(name.toUpperCase(), px + pr + 4, py + 3);
}

// ---------------------------------------------------------------------------
// Tier 2 — Planetary System (unified camera pan + zoom, TC-029-010..012)
// ---------------------------------------------------------------------------

async function drawPlanetarySystem(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys || state.selectedPlanetIdx === null) return;
  const planet = sys.planets[state.selectedPlanetIdx];
  if (!planet) return;

  const origin = localToScreen(0, 0);
  const cx = origin.px;
  const cy = origin.py;
  const eff = origin.scale;
  const pr0 = Math.min(W(), H()) * 0.16;
  const pr = pr0 * eff;

  registerHit(cx, cy, pr + 6, { kind: "central-planet-leaf" });

  const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
  const spin = (t / (86_400_000 * ((planet.rotation_period_hours ?? 24) / 24))) % 1;
  const grad = ctx.createRadialGradient(cx - pr * 0.3, cy - pr * 0.3, pr * 0.2, cx, cy, Math.max(1, pr));
  if (planet.body_type === "Gas giant" || planet.body_type === "Ice giant") {
    grad.addColorStop(0, "#e8d9b0");
    grad.addColorStop(0.55, "#c7a97e");
    grad.addColorStop(1, "#7d6b4d");
  } else if (planet.body_type === "Ocean world") {
    grad.addColorStop(0, "#9fd4ff");
    grad.addColorStop(1, "#2a5f8f");
  } else {
    grad.addColorStop(0, "#b9b2a6");
    grad.addColorStop(1, "#6e685e");
  }
  ctx.fillStyle = grad;
  ctx.beginPath();
  ctx.arc(cx, cy, pr, 0, M.TAU);
  ctx.fill();

  if (planet.body_type === "Gas giant" || planet.body_type === "Ice giant") {
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, pr, 0, M.TAU);
    ctx.clip();
    for (let b = -3; b <= 3; b++) {
      const yOff = cy + b * pr * 0.22;
      ctx.fillStyle = "rgba(60, 45, 25, " + (0.16 + 0.05 * Math.abs(b)) + ")";
      ctx.fillRect(cx - pr, yOff + Math.sin(spin * M.TAU + b) * 2 * eff, pr * 2, pr * 0.1);
    }
    ctx.restore();
  }

  ctx.strokeStyle = "rgba(240, 242, 250, 0.22)";
  ctx.beginPath();
  ctx.save();
  ctx.translate(cx, cy);
  ctx.rotate(((planet.axial_tilt ?? 0) * Math.PI) / 180);
  ctx.moveTo(0, -pr * 1.25);
  ctx.lineTo(0, pr * 1.25);
  ctx.stroke();
  ctx.restore();

  for (const [si, sub] of (planet.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Ring segment") continue;
    const innerRp = sub.r_inner_rp ?? M.RING_INNER_EDGE_RP;
    const outerRp = sub.r_outer_rp ?? innerRp + 0.28;
    const tau = sub.tau ?? 0.45;
    const mid = innerRp + (outerRp - innerRp) / 2;
    const rx = Math.max(pr * 1.15, mid * pr * 0.18);
    ctx.save();
    ctx.globalAlpha = Math.min(0.85, Math.max(0.15, tau));
    ctx.strokeStyle = "rgba(240, 242, 250, 0.9)";
    ctx.beginPath();
    ctx.ellipse(cx, cy, rx, rx * 0.35, -0.4, 0, M.TAU);
    ctx.stroke();
    ctx.restore();
    registerRingHit(
      cx, cy, rx, rx * 0.35,
      0.55,
      { kind: "sub-orbital-body", subIdx: si }
    );
  }

  for (const [si, sub] of (planet.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Moon") continue;
    const aMRp = sub.a_m_rp ?? M.MOON_MIN_SEMI_MAJOR_AXIS_RP;
    const e = sub.e_m ?? 0;
    const m0 = sub.m0_rad ?? 0;
    const omega = sub.omega_rad ?? 0;
    const periodDays = sub.period_days ?? 7;
    const mState = M.keplerOrbitPosition2d(aMRp, e, periodDays, m0, omega, t);
    const mScale0 = (pr0 / Math.max(1, aMRp)) * 3.2;
    const mScale = mScale0 * eff;
    const mx = cx + mState.x * mScale;
    const my = cy + mState.y * mScale;
    const moonR = Math.max(2.6, 3.2 * Math.min(2.0, Math.sqrt(eff)));
    ctx.fillStyle = "#dce5ff";
    ctx.beginPath();
    ctx.arc(mx, my, moonR, 0, M.TAU);
    ctx.fill();
    ctx.strokeStyle = "rgba(240, 242, 250, 0.14)";
    ctx.beginPath();
    ctx.ellipse(cx, cy, aMRp * mScale, aMRp * mScale * 0.35, -0.4, 0, M.TAU);
    ctx.stroke();
    registerHit(mx, my, Math.max(10, moonR + 7), { kind: "sub-orbital-body", subIdx: si });
  }
}

// ---------------------------------------------------------------------------
// Tier 3 — Terminal Leaf Survey Card & Close-Up Renderer (TC-029-019)
// ---------------------------------------------------------------------------

async function renderSurvey() {
  const sys = await currentSystemDetail();
  const el = document.getElementById("survey");
  if (!sys) {
    el.innerHTML =
      '<div class="survey-header"><h2>SURVEY</h2>' +
      '<button id="btn-survey-close" type="button" class="survey-close-btn" aria-label="Close survey">✕</button></div>' +
      "<p>No observation selected.</p>";
    return;
  }
  const at =
    state.selectedPlanetIdx === null || state.selectedPlanetIdx === undefined
      ? null
      : sys.planets[state.selectedPlanetIdx];
  const sub =
    at && state.selectedSubIdx !== null && state.selectedSubIdx !== undefined
      ? at.sub_orbital_bodies[state.selectedSubIdx]
      : null;
  const name = state.nav.breadcrumb[state.nav.breadcrumb.length - 1]?.label ?? sys.name;
  const scores = sys.scores || {};
  const bits = [];
  const dl = (pairs) =>
    "<dl>" +
    pairs.map(([k, v]) => "<dt>" + k + "</dt><dd>" + v + "</dd>").join("") +
    "</dl>";
  bits.push(
    '<div class="survey-header">' +
      "<h2>" + escapeHtml(name) + "</h2>" +
      '<button id="btn-survey-close" type="button" class="survey-close-btn" aria-label="Close survey">✕</button>' +
    "</div>"
  );
  bits.push("<h3>ASTROMETRY</h3>");
  if (at) {
    bits.push(
      dl([
        ["MASS", (at.mass_earth?.toFixed?.(3) ?? "—") + " M⊕"],
        ["RADIUS", (at.radius_earth?.toFixed?.(3) ?? "—") + " R⊕"],
        ["DENSITY", (at.density_gcc ?? "—") + " g/cm³"],
        ["GRAVITY", (at.surface_gravity ?? "—") + " g"],
        ["ESCAPE VEL", (at.escape_velocity_kms ?? "—") + " km/s"],
        ["ROTATION", (at.rotation_period_hours ?? "—") + " h"],
        ["AXIAL TILT", (at.axial_tilt ?? "—") + "°"],
        ["ORBIT (a / e / T)", at.orbital_radius_au + " AU / " + at.orbital_eccentricity + " / " + at.orbital_period_days + " d"],
        ["SURFACE T", (at.surface_temp_avg ?? "—") + " K"],
        ["PRESSURE", (at.atmospheric_pressure ?? "—") + " atm"],
      ])
    );
    bits.push("<h3>ELEMENTAL SURVEY</h3>");
    bits.push(renderElements(at.elements || []));
  } else {
    bits.push(
      dl([
        ["SPECTRAL", (sys.star?.spectral_class ?? "—") + " (" + (sys.star?.spectral_name ?? "") + ")"],
        ["MASS", (sys.star?.mass_solar ?? "—") + " M☉"],
        ["LUMINOSITY", (sys.star?.luminosity_solar ?? "—") + " L☉"],
        ["AGE", (sys.star?.age_myr ?? "—") + " Myr"],
        ["ORBITAL SLOTS", String(sys.star?.orbital_slots ?? "—")],
      ])
    );
    bits.push("<h3>SYSTEM SCORES</h3>");
    bits.push(
      dl([
        ["HABITABILITY", scores.habitability ?? "—"],
        ["RESOURCES", scores.resources ?? "—"],
        ["STRATEGIC", scores.strategic ?? "—"],
        ["OVERALL", (scores.overall ?? "—") + " " + (scores.label ?? "")],
      ])
    );
  }
  if (sub) {
    bits.push("<h3>SUB-ORBITAL BODY</h3>");
    bits.push(
      dl([
        ["TYPE", sub.body_type ?? "—"],
        ["MASS", (sub.mass_earth ?? "—") + " M⊕"],
        ["RADIUS", (sub.radius_earth ?? "—") + " R⊕"],
        ["TIDALLY LOCKED", sub.tidally_locked ? "YES" : "NO"],
      ])
    );
    if (Array.isArray(sub.elements)) {
      bits.push("<h3>ELEMENTAL SURVEY (SUB-ORBITAL)</h3>");
      bits.push(renderElements(sub.elements));
    }
  }
  if (sys.genesis_lineage) {
    bits.push("<h3>GENESIS LINEAGE</h3>");
    bits.push(
      dl([
        ["CERT STRENGTH", sys.genesis_lineage.cert_strength ?? "—"],
        ["COMMIT TIME", sys.genesis_lineage.created_at ?? "—"],
        ["PROVIDERS", (sys.genesis_lineage.provider_systems || []).length],
      ])
    );
  }
  el.innerHTML = bits.join("");
}

function renderElements(elements) {
  const shown = elements.filter((e) => e.present).slice(0, 40);
  return '<div class="elem-list">' + shown
    .map((e) => {
      const cls =
        (e.abundance_label ?? "").toLowerCase().includes("dominant")
          ? "elem-dom"
          : (e.abundance_label ?? "").toLowerCase().includes("exotic")
          ? "elem-exotic"
          : "";
      const pct = Math.min(100, ((e.abundance ?? 0) / 127) * 100);
      return '<div class="elem-bar ' + cls + '">' +
        '<span class="sym">' + escapeHtml(e.symbol ?? e.element_id) + "</span>" +
        '<span class="bar"><i style="width:' + pct + '%"></i></span>' +
        "<span>" + escapeHtml(e.abundance_label ?? "") + "</span>" +
      "</div>";
    })
    .join("") + "</div>";
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );
}

async function drawLeafObject(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys) return;
  const isMobile = W() <= 720;
  // TC-029-019: on mobile (`<= 720px`), center the celestial close-up at
  // `cy = 0.28 * H()` so it sits cleanly in the unobstructed upper stage
  // between `#hud-header` and the `45dvh` `#survey` bottom sheet. On desktop,
  // center horizontally in the open stage left of the `#survey` side panel.
  const cx = isMobile ? W() / 2 : (W() - Math.min(360, W() * 0.42)) * 0.5;
  const cy = isMobile ? H() * 0.28 : H() / 2;
  const stageSpan = isMobile ? Math.min(W(), H() * 0.46) : Math.min(W(), H());

  const crumb = state.nav.breadcrumb[state.nav.breadcrumb.length - 1];
  const leafLabel = crumb?.label ?? sys.name;

  if (state.selectedPlanetIdx === null || state.selectedPlanetIdx === undefined) {
    const starColor = spectralColor(sys.star?.spectral_class ?? "G");
    const glow = ctx.createRadialGradient(cx, cy, 4, cx, cy, stageSpan * 0.22);
    glow.addColorStop(0, hexAlpha(starColor, 0.95));
    glow.addColorStop(1, hexAlpha(starColor, 0));
    ctx.fillStyle = glow;
    ctx.beginPath();
    ctx.arc(cx, cy, stageSpan * 0.22, 0, M.TAU);
    ctx.fill();
    ctx.fillStyle = starColor;
    ctx.beginPath();
    ctx.arc(cx, cy, stageSpan * 0.075, 0, M.TAU);
    ctx.fill();
  } else {
    const planet = sys.planets[state.selectedPlanetIdx];
    if (planet) {
      const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
      const sub = planet.sub_orbital_bodies?.[state.selectedSubIdx ?? -1];

      if (planet.body_type === "Asteroid belt") {
        for (let k = 0; k < 400; k++) {
          const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
          const ang = (k / 400) * M.TAU + ((t / 86_400_000) % M.TAU);
          const rad = stageSpan * (0.18 + Math.abs(jitter) * 0.22);
          ctx.fillStyle = "rgba(138, 127, 106, 0.75)";
          ctx.fillRect(
            cx + rad * Math.cos(ang),
            cy + rad * 0.35 * Math.sin(ang),
            1.6, 1.6
          );
        }
      } else if (sub && sub.body_type === "Moon") {
        const mr = stageSpan * 0.15;
        const grad = ctx.createRadialGradient(
          cx - mr * 0.3, cy - mr * 0.3, mr * 0.2, cx, cy, mr
        );
        const heat = sub.tidal_heating ?? 0;
        grad.addColorStop(0, heat > 50 ? "#ffb090" : "#cfc9be");
        grad.addColorStop(1, "#6e685e");
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.arc(cx, cy, mr, 0, M.TAU);
        ctx.fill();
      } else if (sub && sub.body_type === "Ring segment") {
        const innerRp = sub.r_inner_rp ?? M.RING_INNER_EDGE_RP;
        const tau = sub.tau ?? 0.45;
        const _ = innerRp;
        for (let k = 0; k < 600; k++) {
          const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
          const r = stageSpan * (0.2 + Math.abs(jitter) * 0.14);
          const ang = (k / 600) * M.TAU + ((t / 86_400_000) % M.TAU);
          ctx.fillStyle = "rgba(240, 242, 250, " + Math.min(0.9, tau) + ")";
          ctx.fillRect(
            cx + r * Math.cos(ang),
            cy + r * 0.3 * Math.sin(ang),
            1.4, 1.4
          );
        }
      } else {
        const pr = stageSpan * 0.18;
        const grad = ctx.createRadialGradient(
          cx - pr * 0.3, cy - pr * 0.3, pr * 0.2, cx, cy, pr
        );
        if (planet.body_type === "Gas giant" || planet.body_type === "Ice giant") {
          grad.addColorStop(0, "#e8d9b0");
          grad.addColorStop(0.55, "#c7a97e");
          grad.addColorStop(1, "#7d6b4d");
        } else if (planet.body_type === "Ocean world") {
          grad.addColorStop(0, "#9fd4ff");
          grad.addColorStop(1, "#2a5f8f");
        } else {
          grad.addColorStop(0, "#b9b2a6");
          grad.addColorStop(1, "#6e685e");
        }
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.arc(cx, cy, pr, 0, M.TAU);
        ctx.fill();
        if (planet.body_type === "Gas giant" || planet.body_type === "Ice giant") {
          ctx.save();
          ctx.beginPath();
          ctx.arc(cx, cy, pr, 0, M.TAU);
          ctx.clip();
          for (let b = -3; b <= 3; b++) {
            ctx.fillStyle = "rgba(60, 45, 25, " + (0.16 + 0.05 * Math.abs(b)) + ")";
            ctx.fillRect(cx - pr, cy + b * pr * 0.22, pr * 2, pr * 0.1);
          }
          ctx.restore();
        }
      }
    }
  }
  ctx.save();
  ctx.fillStyle = "rgba(240, 242, 250, 0.78)";
  ctx.font = "11px ui-monospace, monospace";
  const labelText = leafLabel.toUpperCase();
  const approxHalf = labelText.length * 3.4;
  ctx.fillText(labelText, Math.max(16, cx - approxHalf), cy + stageSpan * 0.24 + 20);
  ctx.restore();
}

// ---------------------------------------------------------------------------
// Hit-Testing Registry & Touch Halo Parity (TC-029-013, TC-029-014)
// ---------------------------------------------------------------------------

const TOUCH_MIN_HALO_RADIUS_PX = 22;

const hitRegistry = { entries: [] };

function registerHit(mx, my, radius, dispatch) {
  hitRegistry.entries.push({ shape: "circle", mx, my, radius, dispatch });
}

function registerRingHit(cx, cy, rx, ry, innerRatio, dispatch) {
  hitRegistry.entries.push({
    shape: "ring",
    mx: cx,
    my: cy,
    radius: rx,
    ry,
    innerRatio,
    dispatch,
  });
}

function pointHitsShape(shape, mx, my, touchPad = false) {
  const dx = mx - shape.mx;
  const dy = my - shape.my;
  if (shape.shape === "ring") {
    const ry_ = shape.ry ?? shape.radius * 0.35;
    const nx = dx / Math.max(1e-9, shape.radius);
    const ny = dy / Math.max(1e-9, ry_);
    const norm = nx * nx + ny * ny;
    const inner = touchPad ? shape.innerRatio * 0.9 : shape.innerRatio;
    const outer = touchPad ? 1.24 : 1.15;
    return norm >= inner * inner && norm <= outer;
  }
  const r = touchPad ? Math.max(shape.radius, TOUCH_MIN_HALO_RADIUS_PX) : shape.radius;
  return Math.hypot(dx, dy) <= r;
}

function hitRegistryEntries() {
  return hitRegistry.entries;
}

/**
 * Hit-test live screen-space shapes.
 *
 * * Mouse (`pointerType === 'mouse'`): reverse-order topmost exact shape match
 *   (`tc_16_028` parity).
 * * Touch / pen: `>= 22px` minimum circle halo (`>= 44x44px` target) with
 *   nearest-center Euclidean tie-breaking so closely spaced moons/planets stay
 *   individually selectable (`TC-029-014`).
 *
 * @param {number} mx
 * @param {number} my
 * @param {string} [pointerType='mouse']
 */
function hitTest(mx, my, pointerType = "mouse") {
  if (pointerType === "mouse") {
    for (let i = hitRegistry.entries.length - 1; i >= 0; i--) {
      const e = hitRegistry.entries[i];
      if (pointHitsShape(e, mx, my, false)) {
        return { kind: e.dispatch.kind, ...e.dispatch };
      }
    }
    return null;
  }

  let bestCircle = null;
  let bestDist = Infinity;
  for (let i = hitRegistry.entries.length - 1; i >= 0; i--) {
    const e = hitRegistry.entries[i];
    if (e.shape !== "circle") continue;
    if (pointHitsShape(e, mx, my, true)) {
      const dist = Math.hypot(mx - e.mx, my - e.my);
      // Prefer smaller/topmost bodies on exact center ties (< 0.5 px).
      if (dist + 0.5 < bestDist) {
        bestDist = dist;
        bestCircle = e;
      }
    }
  }
  if (bestCircle) {
    return { kind: bestCircle.dispatch.kind, ...bestCircle.dispatch };
  }
  for (let i = hitRegistry.entries.length - 1; i >= 0; i--) {
    const e = hitRegistry.entries[i];
    if (e.shape === "ring" && pointHitsShape(e, mx, my, true)) {
      return { kind: e.dispatch.kind, ...e.dispatch };
    }
  }
  return null;
}

// ---------------------------------------------------------------------------
// Astrometric Tooltip (Mouse Hover + Touch Stationary Long-Press)
// ---------------------------------------------------------------------------

function hideTooltip() {
  const tip = document.getElementById("tooltip");
  if (tip) tip.hidden = true;
}

function showTooltipAt(mx, my, pointerType = "mouse") {
  const tip = document.getElementById("tooltip");
  const hit = hitTest(mx, my, pointerType);
  if (!hit) {
    tip.hidden = true;
    return false;
  }
  switch (hit.kind) {
    case "system": {
      const s = hit.sys;
      tip.innerHTML = '<div class="t-name">' + escapeHtml(s.name) + "</div>" +
        "<dl>" +
        '<div class="t-row"><dt>CLASS</dt><dd>' + (s.spectral_class ?? "—") + "</dd></div>" +
        '<div class="t-row"><dt>SCORE</dt><dd>' + (s.scores?.overall ?? "—") + "</dd></div>" +
        '<div class="t-row"><dt>TELEMETRY</dt><dd>' + telemetryStatusLabel(s.online) + "</dd></div>" +
        "</dl>";
      break;
    }
    case "orbital-body": {
      const p = planetByIndex(hit.idx);
      tip.innerHTML = '<div class="t-name">' + escapeHtml(p ? bodyDisplayName(p) : "ORBITAL BODY") + "</div>" +
        "<dl>" +
        '<div class="t-row"><dt>TYPE</dt><dd>' + (p?.body_type ?? "—") + "</dd></div>" +
        '<div class="t-row"><dt>ORBIT</dt><dd>' + (p ? p.orbital_radius_au + " AU" : "—") + "</dd></div>" +
        '<div class="t-row"><dt>PERIOD</dt><dd>' + (p ? p.orbital_period_days + " d" : "—") + "</dd></div>" +
        "</dl>";
      break;
    }
    case "sub-orbital-body": {
      const sub = subBodyByIndex(hit.subIdx);
      const rows =
        sub?.body_type === "Moon"
          ? '<div class="t-row"><dt>ORBIT</dt><dd>' + (sub.a_m_rp ?? "—") + " R<sub>p</sub></dd></div>" +
            '<div class="t-row"><dt>PERIOD</dt><dd>' + (sub.period_days ?? "—") + " d</dd></div>"
          : sub?.body_type === "Ring segment"
          ? '<div class="t-row"><dt>BAND</dt><dd>' + (sub.r_inner_rp ?? "—") + " – " + (sub.r_outer_rp ?? "—") + " R<sub>p</sub></dd></div>" +
            '<div class="t-row"><dt>OPTICAL DEPTH</dt><dd>' + (sub.tau ?? "—") + "</dd></div>"
          : "";
      tip.innerHTML = '<div class="t-name">' + escapeHtml(sub ? sub.body_type.toUpperCase() : "SUB-ORBITAL BODY") + "</div>" +
        "<dl>" + rows + "</dl>";
      break;
    }
    case "central-planet-leaf":
    case "star-leaf": {
      const name =
        hit.kind === "star-leaf"
          ? state.nav.breadcrumb[1]?.label ?? "STAR"
          : state.nav.breadcrumb[2]?.label ?? "PLANET";
      tip.innerHTML = '<div class="t-name">' + escapeHtml(name) + "</div>" +
        "<dl>" +
        '<div class="t-row"><dt>VIEW</dt><dd>TERMINAL LEAF</dd></div>' +
        '<div class="t-row"><dt>ACTION</dt><dd>OPEN SURVEY</dd></div>' +
        "</dl>";
      break;
    }
    default:
      tip.innerHTML = "";
      break;
  }
  tip.classList.add("glass-card");
  tip.hidden = false;

  // Clamp tooltip inside 8 px viewport margins (`TC-029-014`).
  const rect = tip.getBoundingClientRect?.();
  const tipW = rect?.width > 0 ? rect.width : 230;
  const tipH = rect?.height > 0 ? rect.height : 96;
  const rawLeft = mx + 14;
  const rawTop = pointerType === "mouse" ? my + 14 : my - tipH - 14;
  const clampedLeft = Math.max(8, Math.min(rawLeft, W() - tipW - 8));
  const preferredTop = rawTop < 8 ? my + 18 : rawTop;
  const clampedTop = Math.max(8, Math.min(preferredTop, H() - tipH - 8));
  tip.style.left = clampedLeft + "px";
  tip.style.top = clampedTop + "px";
  return true;
}

function hover(ev) {
  showTooltipAt(ev.clientX, ev.clientY, ev.pointerType || "mouse");
}

function planetByIndex(idx) {
  const detail = detailCache.get(state.nav.watchedSystemId ?? "");
  return detail?.planets?.[idx] ?? null;
}

function subBodyByIndex(subIdx) {
  const detail = detailCache.get(state.nav.watchedSystemId ?? "");
  return detail?.planets?.[state.selectedPlanetIdx ?? -1]?.sub_orbital_bodies?.[subIdx] ?? null;
}

function bodyDisplayName(p) {
  const sysName = state.nav.breadcrumb[1]?.label ?? "";
  return (sysName ? sysName + " " : "") + roman((p.orbital_index ?? 0) + 1);
}

async function click(ev) {
  const pType = ev.pointerType || "mouse";
  const hit = hitTest(ev.clientX, ev.clientY, pType);
  if (!hit) {
    hideTooltip();
    return;
  }
  switch (hit.kind) {
    case "system":
      selectStarSystem(hit.sys.system_id);
      break;
    case "orbital-body":
      await selectOrbitalBody(hit.idx);
      break;
    case "sub-orbital-body":
      selectSubOrbitalBody(hit.subIdx);
      break;
    case "star-leaf":
      jumpToLeafStar();
      break;
    case "central-planet-leaf":
      selectCentralPlanetLeaf();
      break;
    default:
      break;
  }
}

// ---------------------------------------------------------------------------
// Unified Multi-Pointer & Gesture State Machine (TC-029-010..014)
// ---------------------------------------------------------------------------

const MOUSE_DRAG_SLOP_PX = 6;
const TOUCH_TAP_SLOP_PX = 12;
const LONG_PRESS_DRIFT_MAX_PX = 10;
const LONG_PRESS_DELAY_MS = 420;

const activePointers = new Map();
let panAnchor = null;
let pinchPrev = null;
let wasMultiTouch = false;
let longPressTimer = null;
let longPressFired = false;

function clearLongPress() {
  if (longPressTimer !== null) {
    clearTimeout(longPressTimer);
    longPressTimer = null;
  }
}

function eventCanvasPoint(ev) {
  const rect = canvas.getBoundingClientRect?.();
  if (rect && Number.isFinite(rect.left) && Number.isFinite(rect.top)) {
    return { x: ev.clientX - rect.left, y: ev.clientY - rect.top };
  }
  return { x: ev.clientX, y: ev.clientY };
}

function computeTwoPointerMetrics(map) {
  const pts = Array.from(map.values());
  const a = pts[0];
  const b = pts[1];
  return {
    midX: (a.x + b.x) / 2,
    midY: (a.y + b.y) / 2,
    span: Math.hypot(b.x - a.x, b.y - a.y),
  };
}

canvas.addEventListener("contextmenu", (ev) => {
  ev.preventDefault();
});

canvas.addEventListener("pointerdown", (ev) => {
  const pType = ev.pointerType || "mouse";
  if (pType === "mouse" && ev.button !== undefined && ev.button !== 0) return;
  const pt = eventCanvasPoint(ev);
  try {
    canvas.setPointerCapture?.(ev.pointerId);
  } catch {
    // Synthetic PointerEvents without active browser pointerId may throw.
  }
  activePointers.set(ev.pointerId, {
    x: pt.x,
    y: pt.y,
    startX: pt.x,
    startY: pt.y,
    pointerType: pType,
  });

  if (activePointers.size === 1) {
    wasMultiTouch = false;
    longPressFired = false;
    panAnchor = {
      x: pt.x,
      y: pt.y,
      cx: state.camera.cx,
      cy: state.camera.cy,
      panning: false,
    };
    clearLongPress();
    if (pType !== "mouse") {
      longPressTimer = setTimeout(() => {
        longPressTimer = null;
        if (activePointers.size !== 1 || wasMultiTouch) return;
        const cur = activePointers.values().next().value;
        if (!cur) return;
        if (Math.hypot(cur.x - cur.startX, cur.y - cur.startY) <= LONG_PRESS_DRIFT_MAX_PX) {
          longPressFired = true;
          showTooltipAt(cur.x, cur.y, cur.pointerType);
        }
      }, LONG_PRESS_DELAY_MS);
    }
  } else if (activePointers.size >= 2) {
    clearLongPress();
    wasMultiTouch = true;
    panAnchor = null;
    hideTooltip();
    pinchPrev = computeTwoPointerMetrics(activePointers);
  }
});

canvas.addEventListener("pointermove", (ev) => {
  const pt = eventCanvasPoint(ev);
  const pType = ev.pointerType || "mouse";
  if (!activePointers.has(ev.pointerId)) {
    if (pType === "mouse") {
      hover({ clientX: pt.x, clientY: pt.y, pointerType: "mouse" });
    }
    return;
  }

  const entry = activePointers.get(ev.pointerId);
  entry.x = pt.x;
  entry.y = pt.y;
  const drift = Math.hypot(entry.x - entry.startX, entry.y - entry.startY);

  if (pType !== "mouse" && drift > LONG_PRESS_DRIFT_MAX_PX) {
    clearLongPress();
  }

  if (activePointers.size === 1 && panAnchor) {
    if (!panAnchor.panning) {
      const threshold = pType === "mouse" ? MOUSE_DRAG_SLOP_PX : LONG_PRESS_DRIFT_MAX_PX + 0.01;
      if (drift >= threshold) {
        panAnchor.panning = true;
        clearLongPress();
        hideTooltip();
      }
    }
    if (panAnchor.panning && state.nav.tier !== M.TIER.LEAF) {
      const s = effectiveScale();
      state.camera.cx = panAnchor.cx + (pt.x - panAnchor.x) / s;
      state.camera.cy = panAnchor.cy + (pt.y - panAnchor.y) / s;
    }
  } else if (activePointers.size >= 2) {
    clearLongPress();
    const curr = computeTwoPointerMetrics(activePointers);
    if (pinchPrev && state.nav.tier !== M.TIER.LEAF) {
      const factor =
        pinchPrev.span >= 8 && curr.span >= 8 ? curr.span / pinchPrev.span : 1.0;
      zoomAt(factor, pinchPrev.midX, pinchPrev.midY, curr.midX, curr.midY);
    }
    pinchPrev = curr;
  }
});

function finishPointer(ev, cancelled) {
  const pt = eventCanvasPoint(ev);
  const removed = activePointers.get(ev.pointerId);
  activePointers.delete(ev.pointerId);
  try {
    canvas.releasePointerCapture?.(ev.pointerId);
  } catch {
    // Ignore synthetic uncaptured release.
  }
  clearLongPress();

  if (activePointers.size === 1) {
    // 2 -> 1 finger lift: re-anchor surviving finger baseline so continuing
    // drag has zero camera jump (`TC-029-011`).
    const rem = activePointers.values().next().value;
    panAnchor = {
      x: rem.x,
      y: rem.y,
      cx: state.camera.cx,
      cy: state.camera.cy,
      panning: true,
    };
    pinchPrev = null;
    return;
  }
  if (activePointers.size >= 2) {
    pinchPrev = computeTwoPointerMetrics(activePointers);
    return;
  }

  if (!cancelled && removed && !wasMultiTouch && !longPressFired) {
    const pType = removed.pointerType || ev.pointerType || "mouse";
    const drift = Math.hypot(pt.x - removed.startX, pt.y - removed.startY);
    const slop = pType === "mouse" ? MOUSE_DRAG_SLOP_PX : TOUCH_TAP_SLOP_PX;
    if (drift < slop && !(panAnchor && panAnchor.panning)) {
      const tip = document.getElementById("tooltip");
      if (pType !== "mouse" && !tip.hidden && !hitTest(pt.x, pt.y, pType)) {
        hideTooltip();
      } else {
        click({ clientX: pt.x, clientY: pt.y, pointerType: pType });
      }
    }
  }
  panAnchor = null;
  pinchPrev = null;
  wasMultiTouch = false;
  longPressFired = false;
}

canvas.addEventListener("pointerup", (ev) => finishPointer(ev, false));
canvas.addEventListener("pointercancel", (ev) => finishPointer(ev, true));

canvas.addEventListener(
  "wheel",
  (ev) => {
    ev.preventDefault();
    const pt = eventCanvasPoint(ev);
    const factor = Math.exp(-ev.deltaY * 0.0012);
    zoomAt(factor, pt.x, pt.y);
  },
  { passive: false }
);

// ---------------------------------------------------------------------------
// HUD Controls & Input-Safe Keyboard Shortcuts (TC-029-012)
// ---------------------------------------------------------------------------

document.getElementById("btn-back").addEventListener("click", upOneTier);
document.getElementById("btn-live").addEventListener("click", () => {
  state.lapsedPreview = false;
  state.timeScale = 1.0;
  syncHud();
});
document.getElementById("btn-tilt").addEventListener("click", () => {
  state.camera.tilt = state.camera.tilt > 0 ? 0.0 : 0.45;
  syncHud();
});
document.getElementById("btn-zoom-in").addEventListener("click", () => {
  zoomAt(1.3);
});
document.getElementById("btn-zoom-out").addEventListener("click", () => {
  zoomAt(1 / 1.3);
});
document.getElementById("btn-reset").addEventListener("click", () => {
  fitActiveTier();
});
document.getElementById("btn-filter-toggle").addEventListener("click", () => {
  setFilterDrawer(!state.filterDrawerOpen);
});
document.getElementById("star-search").addEventListener("input", (ev) => {
  state.filters.query = ev.target.value.trim();
});
document.getElementById("spectral-filter").addEventListener("change", (ev) => {
  state.filters.spectral = ev.target.value;
});
document.getElementById("event-log-toggle").addEventListener("click", () => {
  const log = document.getElementById("event-log");
  const collapsed = log.classList.toggle("collapsed");
  document.getElementById("hud-bottom").classList.toggle("log-expanded", !collapsed);
  document.getElementById("event-log-toggle").setAttribute?.(
    "aria-expanded",
    collapsed ? "false" : "true"
  );
});
document.getElementById("survey").addEventListener("click", (ev) => {
  const target = ev.target;
  if (target && (target.id === "btn-survey-close" || target.closest?.("#btn-survey-close"))) {
    upOneTier();
  }
});

window.addEventListener("hashchange", () => {
  restoreDeepLink(window.location?.hash ?? "");
});

window.addEventListener("keydown", (ev) => {
  const tag = ev.target?.tagName ? String(ev.target.tagName).toUpperCase() : "";
  if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA" || ev.target?.isContentEditable) {
    return;
  }
  if (ev.ctrlKey || ev.metaKey || ev.altKey) return;

  if (ev.key === "Escape") {
    const tip = document.getElementById("tooltip");
    if (tip && !tip.hidden) {
      hideTooltip();
      return;
    }
    if (state.filterDrawerOpen) {
      setFilterDrawer(false);
      return;
    }
    upOneTier();
    return;
  }
  if (ev.key === "+" || ev.key === "=") {
    ev.preventDefault?.();
    zoomAt(1.25);
    return;
  }
  if (ev.key === "-" || ev.key === "_") {
    ev.preventDefault?.();
    zoomAt(1 / 1.25);
    return;
  }
  if (ev.key === "0") {
    ev.preventDefault?.();
    fitActiveTier();
    return;
  }
  if (state.nav.tier !== M.TIER.LEAF) {
    const panStep = 48 / effectiveScale();
    if (ev.key === "ArrowLeft") {
      ev.preventDefault?.();
      state.camera.cx += panStep;
    } else if (ev.key === "ArrowRight") {
      ev.preventDefault?.();
      state.camera.cx -= panStep;
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault?.();
      state.camera.cy += panStep;
    } else if (ev.key === "ArrowDown") {
      ev.preventDefault?.();
      state.camera.cy -= panStep;
    }
  }
});

// ---------------------------------------------------------------------------
// Main render loop & boot
// ---------------------------------------------------------------------------

let lastFrame = typeof performance !== "undefined" ? performance.now() : Date.now();
async function frame() {
  const now = typeof performance !== "undefined" ? performance.now() : Date.now();
  const dt = now - lastFrame;
  lastFrame = now;
  M.stepClockSlew(state.clock, dt);
  const tMs = nowMs();

  hitRegistry.entries.length = 0;

  switch (state.nav.tier) {
    case M.TIER.GALAXY:
      drawGalaxy(tMs);
      break;
    case M.TIER.STAR_SYSTEM:
      await drawStarSystem(tMs);
      break;
    case M.TIER.PLANETARY_SYSTEM:
      await drawPlanetarySystem(tMs);
      break;
    case M.TIER.LEAF:
      await drawLeafObject(tMs);
      break;
  }
  requestAnimationFrame(frame);
}

export async function main() {
  syncHomeLink();
  await loadAll();
  if (window.location?.hash) {
    await restoreDeepLink(window.location.hash);
  } else {
    syncHud();
  }
  connectEvents();
  requestAnimationFrame(frame);
}

if (
  typeof globalThis !== "undefined" &&
  !globalThis.__STARBITRAGE_NO_BOOT__
) {
  main().catch((e) => {
    console.error("visualizer boot failed", e);
  });
}

export {
  state,
  hitTest,
  hitRegistryEntries,
  hover,
  click,
  jumpTo,
  drawGalaxy,
  drawStarSystem,
  drawPlanetarySystem,
  drawLeafObject,
  renderSurvey,
  planetByIndex,
  subBodyByIndex,
  bodyDisplayName,
};
