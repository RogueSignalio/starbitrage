// Starbitrage — Star System Visualizer client (Deep-Space Observatory).
//
// Zero-bundler ES module. 4-tier recursive camera per Ruling 5A:
//   Tier 0 Galaxy -> Tier 1 Star System -> Tier 2 Planetary System ->
//   Tier 3 Terminal Leaf, with upward Esc/Back/zoom/breadcrumb unwinding.
//
// All math imports from the PURE web/math.js module (parity-tested against
// src/physics/orbits.rs by tests/web_visualizer.rs — TC-016-007).

import * as M from "./math.js";

// ---------------------------------------------------------------------------
// Backend resolution (TC-016-029)
// ---------------------------------------------------------------------------

export function resolveBackend() {
  return M.resolveBackendConfig(
    new URLSearchParams(window.location.search),
    window.STARBITRAGE_BACKEND_URL,
    window.location.origin
  );
}

// ---------------------------------------------------------------------------
// Canvas + DPI
// ---------------------------------------------------------------------------

const canvas = document.getElementById("orrery");
const ctx = canvas.getContext("2d");

function resize() {
  const dpr = window.devicePixelRatio || 1;
  canvas.width = window.innerWidth * dpr;
  canvas.height = window.innerHeight * dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
}
window.addEventListener("resize", resize);
resize();

const W = () => window.innerWidth;
const H = () => window.innerHeight;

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

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

const state = {
  meta: null,
  systems: [],
  systemsById: new Map(),
  nav: M.createNavState(),
  camera: { cx: 0, cy: 0, scale: 0.006, tilt: 0.45 },
  selectedSystem: null,
  selectedPlanetIdx: null,
  selectedSubIdx: null,
  clock: M.createClockSlew(),
  serverOffsetMs: 0,
  timeScale: 1.0,
  lapsedPreview: false,
  beams: [],
  filters: { query: "", spectral: "" },
  ws: null,
  wsConnected: false,
  dragging: null,
  anomaly: false,
};

const nowMs = () => Date.now() + state.clock.displayOffsetMs;

// ---------------------------------------------------------------------------
// Data fetch + WS
// ---------------------------------------------------------------------------

async function fetchJson(path) {
  const base = resolveBackend().origin;
  const res = await fetch(base + path);
  if (!res.ok) throw new Error(`${path}: ${res.status}`);
  return res.json();
}

export async function loadAll() {
  state.meta = await fetchJson("/api/v1/meta");
  // B1 fix: /api/v1/galaxy returns { server_unix_ms, systems: [...] }.
  const gal = await fetchJson("/api/v1/galaxy");
  state.systems = Array.isArray(gal?.systems) ? gal.systems : [];
  state.systemsById = new Map(state.systems.map((s) => [s.system_id, s]));
  if (typeof gal?.server_unix_ms === "number") {
    state.serverOffsetMs = gal.server_unix_ms - Date.now();
  }
  fitGalaxy();
}

function fitGalaxy() {
  // Fit the galaxy radius (50,000 ly) to ~40% of the viewport.
  state.camera.scale = (Math.min(W(), H()) * 0.4) / M.GALAXY_RADIUS;
  state.camera.cx = 0;
  state.camera.cy = 0;
}

export function connectEvents() {
  const url = M.eventSocketUrl(resolveBackend());
  // B2 fix: CONTINUOUS bounded exponential reconnect (1s -> 2s -> 4s -> 8s
  // cap), resetting on every successful open — not a one-shot retry.
  let retryDelayMs = 1000;
  const open = () => {
    state.ws = new WebSocket(url);
    state.ws.onopen = () => {
      retryDelayMs = 1000; // reset the ladder on success
      setLink(true);
      // Re-assert the current watch after a reconnect.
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
        return; // malformed frame: ignored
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
  dot.classList.toggle("offline", !connected);
  label.textContent = connected ? "CONNECTED" : "RECONNECTING";
}

function watchSystem(id) {
  if (state.ws && state.ws.readyState === WebSocket.OPEN) {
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
  state.anomaly = on;
  document.body.classList.toggle("anomaly", on);
  document.getElementById("anomaly-banner").hidden = !on;
}

function logUniverse(event) {
  const line = M.formatUniverseEvent(event);
  if (line === null) return;
  const list = document.getElementById("event-log-lines");
  const li = document.createElement("li");
  li.textContent = line;
  list.prepend(li);
  while (list.children.length > 200) list.lastChild.remove();
}

async function refreshGalaxy() {
  try {
    const gal = await fetchJson("/api/v1/galaxy");
    state.systems = Array.isArray(gal?.systems) ? gal.systems : [];
    state.systemsById = new Map(state.systems.map((s) => [s.system_id, s]));
  } catch {
    // The galaxy stays rendered from the last good fetch.
  }
}

// ---------------------------------------------------------------------------
// Navigation (4-tier, Ruling 5A / TC-016-031)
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

function jumpTo(i) {
  // B2 fix: preserve ancestor selections while unwinding — stepping up
  // from a leaf to Tier 2 keeps selectedSystem + selectedPlanetIdx, and
  // Tier 2 -> Tier 1 keeps selectedSystem. Only reaching Tier 0 clears.
  state.nav = M.jumpToBreadcrumb(state.nav, i);
  if (state.nav.tier === M.TIER.GALAXY) {
    state.selectedSystem = null;
    state.selectedPlanetIdx = null;
    state.selectedSubIdx = null;
    fitGalaxy();
    watchSystem(null);
  } else if (state.nav.tier === M.TIER.STAR_SYSTEM) {
    state.selectedPlanetIdx = null;
    state.selectedSubIdx = null;
    // selectedSystem preserved: Tier 1 renders this system's orrery.
  } else if (state.nav.tier === M.TIER.PLANETARY_SYSTEM) {
    state.selectedSubIdx = null;
    // selectedSystem + selectedPlanetIdx preserved.
  }
  syncHud();
}

function upOneTier() {
  jumpTo(state.nav.breadcrumb.length - 2);
}

export function selectStarSystem(systemId) {
  const sys = state.systemsById.get(systemId);
  if (!sys) return;
  state.nav = M.createNavState();
  state.nav = M.selectStar(state.nav, systemId, sys.name);
  state.selectedSystem = systemId;
  state.selectedPlanetIdx = null;
  state.selectedSubIdx = null;
  setAnomaly(sys.online === false);
  watchSystem(systemId);
  // B2 fix: fire an IMMEDIATE /clock probe on system entry so the clock
  // offset initializes right away instead of waiting for the first 30s
  // periodic probe.
  probeClockOnce(systemId);
  // Frame the star system.
  state.camera.scale = Math.min(W(), H()) / 6;
  state.camera.cx = 0;
  state.camera.cy = 0;
  syncHud();
}

async function probeClockOnce(systemId) {
  try {
    const clock = await fetchJson(`/api/v1/systems/${systemId}/clock`);
    if (clock && typeof clock.clock_offset_ms === "number") {
      state.clock.targetOffsetMs = clock.clock_offset_ms;
    }
  } catch {
    // Offline or unavailable: the periodic probe and WS events resync.
  }
}

export async function selectOrbitalBody(idx) {
  // B2 fix: currentSystemDetail is async — AWAIT it (indexing a Promise
  // throws TypeError and kills the drill-down).
  const sys = await currentSystemDetail();
  if (!sys) return;
  const planet = sys.planets?.[idx];
  if (!planet) return;
  state.selectedPlanetIdx = idx;
  const hasSub = (planet.sub_orbital_bodies || []).length > 0;
  state.nav = M.selectOrbitalBody(
    { ...state.nav },
    { name: deriveName(sys, idx), hasSubOrbital: hasSub }
  );
  if (!hasSub) {
    state.selectedSubIdx = null;
  }
  syncHud();
}

export function selectSubOrbitalBody(subIdx) {
  state.selectedSubIdx = subIdx;
  state.nav = M.selectSubOrbitalBody(
    { ...state.nav },
    deriveSubName(state.selectedPlanetIdx, subIdx)
  );
  syncHud();
}

function stepUpNav() {
  state.nav = M.stepUp({ ...state.nav });
}

function syncHud() {
  renderBreadcrumb();
  const survey = document.getElementById("survey");
  if (state.nav.tier === M.TIER.LEAF) {
    survey.hidden = false;
    renderSurvey();
  } else {
    survey.hidden = true;
  }
  document.getElementById("btn-back").hidden = state.nav.tier === M.TIER.GALAXY;
  document.getElementById("btn-live").hidden = !state.lapsedPreview;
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
    const d = await fetchJson(`/api/v1/systems/${id}`);
    detailCache.set(id, d);
    return d;
  } catch {
    return null;
  }
}

function deriveName(sys, idx) {
  // Derivative designation: Star + Roman numeral (server-side naming).
  const starName = sys.name || sys.system_id.slice(0, 8);
  return `${starName} ${roman(idx + 1)}`;
}

function deriveSubName(planetIdx, subIdx) {
  return `body-${planetIdx}-${subIdx}`;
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
  // Deterministic background starfield (fixed seed PRNG — mulberry32).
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

function worldToScreen(x, y, z) {
  const c = state.camera;
  const p = M.project3d(x, y, z, c.tilt, 0, 0, 1);
  return { px: W() / 2 + (p.px + c.cx) * c.scale, py: H() / 2 + (p.py + c.cy) * c.scale, depth: p.depth };
}

function drawGalaxy(tMs) {
  const c = state.camera;
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());

  // Dust lanes + background starfield along the 4 spiral arms.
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

  // Supermassive Black Hole landmark at (0,0,0) — ALWAYS rendered
  // (TC-016-030 step 2), even when systems = [].
  const cScreen = worldToScreen(0, 0, 0);
  drawSmbh(cScreen.px, cScreen.py);

  // Commit (verified) systems only — the API carries no others (Ruling 4A).
  for (const sys of state.systems) {
    if (!passesFilters(sys)) continue;
    const p = worldToScreen(sys.position.x, sys.position.y, sys.position.z);
    if (p.px < -20 || p.px > W() + 20 || p.py < -20 || p.py > H() + 20) continue;
    drawSystemSprite(sys, p.px, p.py, tMs);
    registerHit(p.px, p.py, 14, { kind: "system", sys });
  }

  // Genesis ceremony beams (AC5).
  drawBeams(tMs);
}

function drawSmbh(px, py) {
  // Dark event horizon + photon ring + relativistic accretion glow (DESIGN.md).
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
  const color = sys.online === false ? ANOMALY : spectralColor(sys.spectral_class);
  const r = 2.4;
  const halo = ctx.createRadialGradient(px, py, 0, px, py, r * 4);
  halo.addColorStop(0, hexAlpha(color, 0.9));
  halo.addColorStop(1, hexAlpha(color, 0));
  ctx.fillStyle = halo;
  ctx.beginPath();
  ctx.arc(px, py, r * 4, 0, M.TAU);
  ctx.fill();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(px, py, r, 0, M.TAU);
  ctx.fill();
  if (sys.is_binary) {
    // Companion: tiny counter-orbiting spark at 4 px.
    const orbit = M.binaryStarOrbit(1.0, Math.min(0.9, sys.companion_mass_ratio ?? 0.3), M.BINARY_SEPARATION_AU);
    const pos = M.binaryStarPositionsAt(orbit, tMs);
    ctx.fillStyle = hexAlpha(color, 0.7);
    ctx.beginPath();
    ctx.arc(px + pos.companion[0] * 120, py + pos.companion[1] * 120, 1.1, 0, M.TAU);
    ctx.fill();
  }
  if (state.nav.tier === M.TIER.GALAXY) {
    ctx.fillStyle = "rgba(240, 242, 250, 0.75)";
    ctx.font = "9px ui-monospace, monospace";
    ctx.fillText(sys.name.toUpperCase(), px + 8, py + 3);
  }
}

function drawBeams(tMs) {
  state.beams = M.stepCeremonyBeams(state.beams, tMs, 16);
  for (const beam of state.beams) {
    const a = worldToScreen(...beam.provider);
    const b = worldToScreen(...beam.newborn);
    // Quadratic Bézier bowed perpendicular to the chord (DESIGN.md).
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
    // Birth flare at the newborn star.
    const flare = ctx.createRadialGradient(b.px, b.py, 0, b.px, b.py, 16);
    flare.addColorStop(0, `rgba(255, 244, 214, ${0.7 * Math.sin(beam.progress * Math.PI)})`);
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
      name: `${beam.name} (Arm ${armOf(beam.newborn)})`,
    });
  }
}

function armOf(pos) {
  // 4-arm angular sector of a galactic position.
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
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${alpha})`;
}

// ---------------------------------------------------------------------------
// Tier 1 — Star System orrery
// ---------------------------------------------------------------------------

const AU_PX = 70; // pixels per AU at scale 1 (compressed log scale below)

function logAU(rAU) {
  // Compressed radial scale: log10 so outer systems stay on canvas.
  return Math.log10(1 + Math.max(0, rAU)) * AU_PX * 2;
}

async function drawStarSystem(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys) return;

  const cx = W() / 2;
  const cy = H() / 2;

  // B2 fix: register the star (and companion) as clickable leaf bodies.
  registerHit(cx, cy, 16, { kind: "star-leaf" });

  // AU guide rings + habitable-zone band.
  ctx.strokeStyle = "rgba(240, 242, 250, 0.10)";
  ctx.font = "9px ui-monospace, monospace";
  for (let au = 1; au <= 10; au++) {
    const r = logAU(au);
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, M.TAU);
    ctx.stroke();
    ctx.fillStyle = "rgba(240, 242, 250, 0.30)";
    ctx.fillText(`${au} AU`, cx + r * 0.707, cy - r * 0.707 - 4);
  }
  if (sys.star && sys.star.habitable_zone_inner_au) {
    const hz0 = logAU(sys.star.habitable_zone_inner_au);
    const hz1 = logAU(sys.star.habitable_zone_outer_au);
    const band = ctx.createRadialGradient(cx, cy, hz0, cx, cy, hz1);
    band.addColorStop(0, "rgba(94, 242, 255, 0.10)");
    band.addColorStop(1, "rgba(94, 242, 255, 0.02)");
    ctx.fillStyle = band;
    ctx.beginPath();
    ctx.arc(cx, cy, hz1, 0, M.TAU);
    ctx.arc(cx, cy, hz0, 0, M.TAU, true);
    ctx.fill();
  }

  // Primary star (+ binary companion barycentric orbit).
  const starColor = spectralColor(sys.star?.spectral_class);
  const glow = ctx.createRadialGradient(cx, cy, 2, cx, cy, 30);
  glow.addColorStop(0, hexAlpha(starColor, 0.9));
  glow.addColorStop(1, hexAlpha(starColor, 0));
  ctx.fillStyle = glow;
  ctx.beginPath();
  ctx.arc(cx, cy, 30, 0, M.TAU);
  ctx.fill();
  ctx.fillStyle = starColor;
  ctx.beginPath();
  ctx.arc(cx, cy, 7, 0, M.TAU);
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
    ctx.arc(cx + pos.primary[0] * 600, cy + pos.primary[1] * 600, 3, 0, M.TAU);
    ctx.fill();
    ctx.strokeStyle = "rgba(240, 242, 250, 0.18)";
    ctx.beginPath();
    ctx.arc(cx, cy, orbit.primaryOrbitRadiusAU * 600, 0, M.TAU);
    ctx.stroke();
  }

  // Planets: true eccentric Kepler ellipses rotated by omega_rad.
  (sys.planets || []).forEach((p, idx) => {
    drawPlanetOrbit(sys, p, idx, cx, cy, tMs);
  });

  // B2 fix: register every planet/belt at its LIVE rendered position.
  // WHY a second pass: drawPlanetOrbit computes positions internally;
  // recompute cheaply here (the same pure math) for the hit shapes.
  (sys.planets || []).forEach((p, idx) => {
    const e = p.orbital_eccentricity ?? 0;
    const aPx = logAU(p.orbital_radius_au ?? 1);
    const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
    const s = M.keplerOrbitPosition2d(
      aPx, e, p.orbital_period_days ?? 365.25, p.m0_rad ?? 0, p.omega_rad ?? 0, t
    );
    const px = cx + s.x;
    const py2 = cy + s.y;
    const pr = Math.max(2.5, Math.log10(1 + (p.radius_earth ?? 1)) * 6);
    registerHit(px, py2, Math.max(10, pr + 6), { kind: "orbital-body", idx });
  });
}

function drawPlanetOrbit(sys, p, idx, cx, cy, tMs) {
  const name = deriveName(sys, idx);
  const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
  const e = p.orbital_eccentricity ?? 0;
  const aPx = logAU(p.orbital_radius_au ?? 1);
  const periodDays = p.orbital_period_days ?? 365.25;
  const state1 = M.keplerOrbitPosition2d(
    aPx, e, periodDays, p.m0_rad ?? 0, p.omega_rad ?? 0, t
  );

  // Orbit ellipse path (sampled through one full period).
  ctx.strokeStyle = idx === state.selectedPlanetIdx
    ? "rgba(240, 242, 250, 0.55)"
    : "rgba(240, 242, 250, 0.16)";
  ctx.lineWidth = 1;
  ctx.beginPath();
  for (let k = 0; k <= 64; k++) {
    const ang = (k / 64) * M.TAU;
    const r = aPx * (1 - e * Math.cos(ang));
    const th = ang + (p.omega_rad ?? 0);
    const x = cx + r * Math.cos(th);
    const y = cy + r * Math.sin(th);
    if (k === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  ctx.closePath();
  ctx.stroke();

  // Belt vs planet rendering.
  const bodyColor = p.body_type === "Asteroid belt" ? "#8a7f6a" : "#dce5ff";
  if (p.body_type === "Asteroid belt") {
    // Animated particle ring: deterministic angular offset per particle.
    const belt = M.asteroidBeltGeometry(
      p.orbital_radius_au ?? 2.2, (p.m0_rad ?? 0) * 10000 & 0xffff, periodDays
    );
    for (let k = 0; k < 90; k++) {
      const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
      const spread = belt.radialHalfWidthAU * aPx / Math.max(0.001, p.orbital_radius_au ?? 1) * 0.5;
      const r = aPx + jitter * spread;
      const th = (k / 90) * M.TAU + (p.m0_rad ?? 0) + tMs * belt.angularVelocityRadPerMs % M.TAU;
      ctx.fillStyle = "rgba(138, 127, 106, 0.7)";
      ctx.fillRect(cx + r * Math.cos(th), cy + r * Math.sin(th), 1.3, 1.3);
    }
    return;
  }

  // Planet sprite at the Keplerian position.
  const px = cx + state1.x;
  const py = cy + state1.y;
  const pr = Math.max(2.5, Math.log10(1 + (p.radius_earth ?? 1)) * 6);
  ctx.fillStyle = bodyColor;
  ctx.beginPath();
  ctx.arc(px, py, pr, 0, M.TAU);
  ctx.fill();

  // Miniature ring indicator.
  if ((p.max_rings ?? 0) > 0 && (p.sub_orbital_bodies || []).some((s) => s.body_type === "Ring segment")) {
    ctx.strokeStyle = "rgba(240, 242, 250, 0.4)";
    ctx.beginPath();
    ctx.ellipse(px, py, pr * 1.9, pr * 0.7, -0.4, 0, M.TAU);
    ctx.stroke();
  }
  // Miniature moon dots.
  for (const [si, sub] of (p.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Moon") continue;
    const mo = 0.9 + si * 0.55;
    const mth = M.TAU * ((t / (86_400_000 * (7 + si * 3))) % 1);
    ctx.fillStyle = "rgba(240, 242, 250, 0.7)";
    ctx.beginPath();
    ctx.arc(px + mo * pr * Math.cos(mth), py + mo * pr * Math.sin(mth), 1.2, 0, M.TAU);
    ctx.fill();
  }

  ctx.fillStyle = "rgba(240, 242, 250, 0.6)";
  ctx.font = "9px ui-monospace, monospace";
  ctx.fillText(name.toUpperCase(), px + pr + 4, py + 3);
}

// ---------------------------------------------------------------------------
// Tier 2 — Planetary System
// ---------------------------------------------------------------------------

async function drawPlanetarySystem(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys || state.selectedPlanetIdx === null) return;
  const planet = sys.planets[state.selectedPlanetIdx];
  if (!planet) return;

  const cx = W() / 2;
  const cy = H() / 2;
  const pr = Math.min(W(), H()) * 0.16;

  // B2 fix: the central planet disc is a clickable leaf.
  registerHit(cx, cy, pr + 6, { kind: "central-planet-leaf" });

  // Central rotating planet: shading by type, axial tilt axis.
  const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
  const spin = (t / (86_400_000 * (planet.rotation_period_hours ?? 24) / 24)) % 1;
  const grad = ctx.createRadialGradient(cx - pr * 0.3, cy - pr * 0.3, pr * 0.2, cx, cy, pr);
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

  // Giant banding.
  if (planet.body_type === "Gas giant" || planet.body_type === "Ice giant") {
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, pr, 0, M.TAU);
    ctx.clip();
    for (let b = -3; b <= 3; b++) {
      const yOff = cy + b * pr * 0.22;
      ctx.fillStyle = `rgba(60, 45, 25, ${0.16 + 0.05 * Math.abs(b)})`;
      ctx.fillRect(cx - pr, yOff + Math.sin(spin * M.TAU + b) * 2, pr * 2, pr * 0.1);
    }
    ctx.restore();
  }

  // Axial tilt axis.
  ctx.strokeStyle = "rgba(240, 242, 250, 0.22)";
  ctx.beginPath();
  ctx.save();
  ctx.translate(cx, cy);
  ctx.rotate(((planet.axial_tilt ?? 0) * Math.PI) / 180);
  ctx.moveTo(0, -pr * 1.25);
  ctx.lineTo(0, pr * 1.25);
  ctx.stroke();
  ctx.restore();

  // Roche-zone concentric ring bands — B3 fix: AUTHORITATIVE genome-derived
  // geometry from the API (r_inner_rp / r_outer_rp / tau), never fabricated.
  let ringVisual = 0;
  for (const [si, sub] of (planet.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Ring segment") continue;
    const innerRp = sub.r_inner_rp ?? M.RING_INNER_EDGE_RP;
    const outerRp = sub.r_outer_rp ?? innerRp + 0.28;
    const tau = sub.tau ?? 0.45;
    const mid = (innerRp + (outerRp - innerRp) / 2);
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
      0.55, // innerRatio: band clicks stay near the drawn stroke
      { kind: "sub-orbital-body", subIdx: si }
    );
    ringVisual += 1;
  }

  // Real-time Keplerian moons — B3 fix: AUTHORITATIVE genome-derived lunar
  // orbital elements from the API (a_m_rp / e_m / m0_rad / omega_rad /
  // period_days), never a fabricated JS hash genome.

  for (const [si, sub] of (planet.sub_orbital_bodies || []).entries()) {
    if (sub.body_type !== "Moon") continue;
    const aMRp = sub.a_m_rp ?? M.MOON_MIN_SEMI_MAJOR_AXIS_RP;
    const e = sub.e_m ?? 0;
    const m0 = sub.m0_rad ?? 0;
    const omega = sub.omega_rad ?? 0;
    const periodDays = sub.period_days ?? 7;
    const mState = M.keplerOrbitPosition2d(aMRp, e, periodDays, m0, omega, t);
    const mScale = pr / Math.max(1, aMRp) * 3.2;
    const mx = cx + mState.x * mScale;
    const my = cy + mState.y * mScale;
    ctx.fillStyle = "#dce5ff";
    ctx.beginPath();
    ctx.arc(mx, my, 3, 0, M.TAU);
    ctx.fill();
    ctx.strokeStyle = "rgba(240, 242, 250, 0.14)";
    ctx.beginPath();
    ctx.ellipse(cx, cy, aMRp * mScale, aMRp * mScale * 0.35, -0.4, 0, M.TAU);
    ctx.stroke();
    registerHit(mx, my, 10, { kind: "sub-orbital-body", subIdx: si });
  }
}

// B3 fix: ringFor / moonGenome / countMoonsBefore were FABRICATION
// placeholders (hardcoded ring geometry + a JS string-hash pseudo-genome).
// They are deleted: the Tier-2 renderer consumes the AUTHORITATIVE
// genome-derived API fields (r_inner_rp / r_outer_rp / tau / a_m_rp /
// e_m / m0_rad / omega_rad / period_days) directly.

// ---------------------------------------------------------------------------
// Tier 0 — Galaxy
// ---------------------------------------------------------------------------
// Terminal leaf — survey card
// ---------------------------------------------------------------------------

async function renderSurvey() {
  const sys = await currentSystemDetail();
  const el = document.getElementById("survey");
  if (!sys) {
    el.innerHTML = "<h2>SURVEY</h2><p>No observation selected.</p>";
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
    `<dl>${pairs
      .map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`)
      .join("")}</dl>`;
  bits.push(`<h2>${escapeHtml(name)}</h2>`);
  bits.push(`<h3>ASTROMETRY</h3>`);
  if (at) {
    bits.push(
      dl([
        ["MASS", `${at.mass_earth?.toFixed?.(3) ?? "—"} M⊕`],
        ["RADIUS", `${at.radius_earth?.toFixed?.(3) ?? "—"} R⊕`],
        ["DENSITY", `${at.density_gcc ?? "—"} g/cm³`],
        ["GRAVITY", `${at.surface_gravity ?? "—"} g`],
        ["ESCAPE VEL", `${at.escape_velocity_kms ?? "—"} km/s`],
        ["ROTATION", `${at.rotation_period_hours ?? "—"} h`],
        ["AXIAL TILT", `${at.axial_tilt ?? "—"}°`],
        ["ORBIT (a / e / T)", `${at.orbital_radius_au} AU / ${at.orbital_eccentricity} / ${at.orbital_period_days} d`],
        ["SURFACE T", `${at.surface_temp_avg ?? "—"} K`],
        ["PRESSURE", `${at.atmospheric_pressure ?? "—"} atm`],
      ])
    );
    bits.push(`<h3>ELEMENTAL SURVEY</h3>`);
    bits.push(renderElements(at.elements || []));
  } else {
    bits.push(
      dl([
        // B2 fix: the detail payload nests spectral fields under `star`.
        ["SPECTRAL", `${sys.star?.spectral_class ?? "—"} (${sys.star?.spectral_name ?? ""})`],
        ["MASS", `${sys.star?.mass_solar ?? "—"} M☉`],
        ["LUMINOSITY", `${sys.star?.luminosity_solar ?? "—"} L☉`],
        ["AGE", `${sys.star?.age_myr ?? "—"} Myr`],
        ["ORBITAL SLOTS", `${sys.star?.orbital_slots ?? "—"}`],
      ])
    );
    bits.push(`<h3>SYSTEM SCORES</h3>`);
    bits.push(
      dl([
        ["HABITABILITY", scores.habitability ?? "—"],
        ["RESOURCES", scores.resources ?? "—"],
        ["STRATEGIC", scores.strategic ?? "—"],
        ["OVERALL", `${scores.overall ?? "—"} ${scores.label ?? ""}`],
      ])
    );
  }
  if (sub) {
    bits.push(`<h3>SUB-ORBITAL BODY</h3>`);
    bits.push(
      dl([
        ["TYPE", sub.body_type ?? "—"],
        ["MASS", `${sub.mass_earth ?? "—"} M⊕`],
        ["RADIUS", `${sub.radius_earth ?? "—"} R⊕`],
        ["TIDALLY LOCKED", sub.tidally_locked ? "YES" : "NO"],
      ])
    );
    // B2 fix: moons/rings carry their own 54-element survey.
    if (Array.isArray(sub.elements)) {
      bits.push(`<h3>ELEMENTAL SURVEY (SUB-ORBITAL)</h3>`);
      bits.push(renderElements(sub.elements));
    }
  }
  // B3 fix: genesis lineage (cert strength + commit time + providers).
  if (sys.genesis_lineage) {
    bits.push(`<h3>GENESIS LINEAGE</h3>`);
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
  return `<div class="elem-list">${shown
    .map((e) => {
      const cls =
        (e.abundance_label ?? "").toLowerCase().includes("dominant")
          ? "elem-dom"
          : (e.abundance_label ?? "").toLowerCase().includes("exotic")
          ? "elem-exotic"
          : "";
      const pct = Math.min(100, ((e.abundance ?? 0) / 127) * 100);
      return `<div class="elem-bar ${cls}">
        <span class="sym">${escapeHtml(e.symbol ?? e.element_id)}</span>
        <span class="bar"><i style="width:${pct}%"></i></span>
        <span>${escapeHtml(e.abundance_label ?? "")}</span>
      </div>`;
    })
    .join("")}</div>`;
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) =>
    ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );
}

// ---------------------------------------------------------------------------
// Terminal Leaf renderer (B2 fix): all 5 leaf kinds — Star, Planet, Moon,
// RingSegment, AsteroidBelt — plus the survey card sync.
// ---------------------------------------------------------------------------

async function drawLeafObject(tMs) {
  const sys = await currentSystemDetail();
  ctx.fillStyle = "#03050a";
  ctx.fillRect(0, 0, W(), H());
  if (!sys) return;
  const cx = W() / 2;
  const cy = H() / 2;

  const crumb = state.nav.breadcrumb[state.nav.breadcrumb.length - 1];
  const leafLabel = crumb?.label ?? sys.name;

  // WHICH leaf kind are we on?
  if (state.selectedPlanetIdx === null || state.selectedPlanetIdx === undefined) {
    // Star leaf (or belt reached via the Tier-1 bypass with no index —
    // the star itself).
    const starColor = spectralColor(sys.star?.spectral_class ?? "G");
    const glow = ctx.createRadialGradient(cx, cy, 4, cx, cy, Math.min(W(), H()) * 0.22);
    glow.addColorStop(0, hexAlpha(starColor, 0.95));
    glow.addColorStop(1, hexAlpha(starColor, 0));
    ctx.fillStyle = glow;
    ctx.beginPath();
    ctx.arc(cx, cy, Math.min(W(), H()) * 0.22, 0, M.TAU);
    ctx.fill();
    ctx.fillStyle = starColor;
    ctx.beginPath();
    ctx.arc(cx, cy, Math.min(W(), H()) * 0.07, 0, M.TAU);
    ctx.fill();
  } else {
    const planet = sys.planets[state.selectedPlanetIdx];
    if (planet) {
      const t = state.lapsedPreview ? tMs * state.timeScale : tMs;
      const sub = planet.sub_orbital_bodies?.[state.selectedSubIdx ?? -1];

      if (planet.body_type === "Asteroid belt") {
        // Asteroid belt leaf: a wide particle band close-up.
        for (let k = 0; k < 400; k++) {
          const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
          const ang = (k / 400) * M.TAU + (t / 86_400_000) % M.TAU;
          const rad = Math.min(W(), H()) * (0.18 + Math.abs(jitter) * 0.24);
          ctx.fillStyle = "rgba(138, 127, 106, 0.75)";
          ctx.fillRect(
            cx + rad * Math.cos(ang),
            cy + rad * 0.35 * Math.sin(ang),
            1.6, 1.6
          );
        }
      } else if (sub && sub.body_type === "Moon") {
        // Moon leaf close-up (cratered / tidally heated shading).
        const mr = Math.min(W(), H()) * 0.14;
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
        // Ring segment leaf: a full-width particle band.
        const innerRp = sub.r_inner_rp ?? M.RING_INNER_EDGE_RP;
        const outerRp = sub.r_outer_rp ?? innerRp + 0.28;
        const tau = sub.tau ?? 0.45;
        for (let k = 0; k < 600; k++) {
          const jitter = (Math.sin(k * 12.9898) * 43758.5453) % 1;
          const r = Math.min(W(), H()) * (0.2 + Math.abs(jitter) * 0.14);
          const ang = (k / 600) * M.TAU + (t / 86_400_000) % M.TAU;
          ctx.fillStyle = `rgba(240, 242, 250, ${Math.min(0.9, tau)})`;
          ctx.fillRect(
            cx + r * Math.cos(ang),
            cy + r * 0.3 * Math.sin(ang),
            1.4, 1.4
          );
        }
      } else {
        // Planet leaf close-up: reuse the Tier-2 shading language.
        const pr = Math.min(W(), H()) * 0.18;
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
            ctx.fillStyle = `rgba(60, 45, 25, ${0.16 + 0.05 * Math.abs(b)})`;
            ctx.fillRect(cx - pr, cy + b * pr * 0.22, pr * 2, pr * 0.1);
          }
          ctx.restore();
        }
      }
    }
  }
  // Leaf label.
  ctx.fillStyle = "rgba(240, 242, 250, 0.75)";
  ctx.font = "11px ui-monospace, monospace";
  ctx.fillText(leafLabel.toUpperCase(), 16, H() - 40);
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

canvas.addEventListener("pointerdown", (ev) => {
  state.dragging = { x: ev.clientX, y: ev.clientY, cx: state.camera.cx, cy: state.camera.cy };
  canvas.setPointerCapture(ev.pointerId);
});
canvas.addEventListener("pointermove", (ev) => {
  if (state.dragging) {
    const dx = (ev.clientX - state.dragging.x) / state.camera.scale;
    const dy = (ev.clientY - state.dragging.y) / state.camera.scale;
    state.camera.cx = state.dragging.cx - dx;
    state.camera.cy = state.dragging.cy - dy;
  } else {
    hover(ev);
  }
});
canvas.addEventListener("pointerup", (ev) => {
  if (
    state.dragging &&
    Math.abs(ev.clientX - state.dragging.x) < 4 &&
    Math.abs(ev.clientY - state.dragging.y) < 4
  ) {
    click(ev);
  }
  state.dragging = null;
});
canvas.addEventListener(
  "wheel",
  (ev) => {
    ev.preventDefault();
    const factor = Math.exp(-ev.deltaY * 0.001);
    state.camera.scale = Math.min(0.08, Math.max(0.00005, state.camera.scale * factor));
  },
  { passive: false }
);

// Live screen-space registry filled by the tier renderers each frame —
// hit-testing reads the ACTUAL rendered positions, never recomputes them.
const hitRegistry = { entries: [] };

/// Register a filled circular hit shape (stars, planets, moons).
function registerHit(mx, my, radius, dispatch) {
  hitRegistry.entries.push({ shape: "circle", mx, my, radius, dispatch });
}

/// R2-B1 fix: register an ANNULAR (elliptical band) hit shape for rings.
/// A click inside the inner hole must NOT hit the ring — only clicks in
/// the band `[innerScale .. 1.0]` of the scaled ellipse do.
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

function pointHitsShape(shape, mx, my) {
  const dx = mx - shape.mx;
  const dy = my - shape.my;
  if (shape.shape === "ring") {
    // Elliptical annulus: normalize by the (rx, ry) radii; the band is
    // [innerRatio .. 1.0] (a small click tolerance pads the outer edge).
    const ry_ = shape.ry ?? shape.radius * 0.35;
    const nx = dx / Math.max(1e-9, shape.radius);
    const ny = dy / Math.max(1e-9, ry_);
    const norm = nx * nx + ny * ny;
    return norm >= shape.innerRatio * shape.innerRatio && norm <= 1.15;
  }
  // Circle.
  return Math.hypot(dx, dy) <= shape.radius;
}

/// Test/controller accessor: the live hit registry (R2-B2).
function hitRegistryEntries() {
  return hitRegistry.entries;
}

function hitTest(mx, my) {
  // R2-B1 fix: hit-test EVERY interactive tier from the live registry,
  // scanning in REVERSE registration order — later-registered shapes are
  // drawn on top (moons register after rings; rings after the planet),
  // so reverse order lets topmost bodies win.
  for (let i = hitRegistry.entries.length - 1; i >= 0; i--) {
    const e = hitRegistry.entries[i];
    if (pointHitsShape(e, mx, my)) {
      return { kind: e.dispatch.kind, ...e.dispatch };
    }
  }
  return null;
}

function hover(ev) {
  const tip = document.getElementById("tooltip");
  const hit = hitTest(ev.clientX, ev.clientY);
  if (!hit) {
    tip.hidden = true;
    return;
  }
  tip.hidden = false;
  tip.style.left = `${Math.min(ev.clientX + 14, W() - 300)}px`;
  tip.style.top = `${ev.clientY + 14}px`;
  // R2-B1 fix: branch on hit.kind — Tier 1/2 body hits NEVER
  // dereference hit.sys (it is undefined for orbital/sub-orbital/star
  // kinds, which used to throw on every pointermove).
  switch (hit.kind) {
    case "system": {
      const s = hit.sys;
      tip.innerHTML = `<div class="t-name">${escapeHtml(s.name)}</div>
        <dl>
        <div class="t-row"><dt>CLASS</dt><dd>${s.spectral_class ?? "—"}</dd></div>
        <div class="t-row"><dt>SCORE</dt><dd>${s.scores?.overall ?? "—"}</dd></div>
        <div class="t-row"><dt>TELEMETRY</dt><dd>${s.online ? "LOCKED" : "ANOMALY"}</dd></div>
        </dl>`;
      break;
    }
    case "orbital-body": {
      // Tier 1 planet/belt tooltip: body type + orbit readout.
      const p = planetByIndex(hit.idx);
      tip.innerHTML = `<div class="t-name">${escapeHtml(
        p ? bodyDisplayName(p) : "ORBITAL BODY"
      )}</div>
        <dl>
        <div class="t-row"><dt>TYPE</dt><dd>${p?.body_type ?? "—"}</dd></div>
        <div class="t-row"><dt>ORBIT</dt><dd>${p ? `${p.orbital_radius_au} AU` : "—"}</dd></div>
        <div class="t-row"><dt>PERIOD</dt><dd>${p ? `${p.orbital_period_days} d` : "—"}</dd></div>
        </dl>`;
      break;
    }
    case "sub-orbital-body": {
      // Tier 2 moon/ring tooltip: real genome-derived params.
      const sub = subBodyByIndex(hit.subIdx);
      tip.innerHTML = `<div class="t-name">${escapeHtml(
        sub ? sub.body_type.toUpperCase() : "SUB-ORBITAL BODY"
      )}</div>
        <dl>
        ${
          sub?.body_type === "Moon"
            ? `<div class="t-row"><dt>ORBIT</dt><dd>${sub.a_m_rp ?? "—"} R<sub>p</sub></dd></div>
               <div class="t-row"><dt>PERIOD</dt><dd>${sub.period_days ?? "—"} d</dd></div>`
            : sub?.body_type === "Ring segment"
            ? `<div class="t-row"><dt>BAND</dt><dd>${sub.r_inner_rp ?? "—"} – ${sub.r_outer_rp ?? "—"} R<sub>p</sub></dd></div>
               <div class="t-row"><dt>OPTICAL DEPTH</dt><dd>${sub.tau ?? "—"}</dd></div>`
            : ""
        }
        </dl>`;
      break;
    }
    case "central-planet-leaf":
    case "star-leaf": {
      const name =
        hit.kind === "star-leaf"
          ? state.nav.breadcrumb[1]?.label ?? "STAR"
          : state.nav.breadcrumb[2]?.label ?? "PLANET";
      tip.innerHTML = `<div class="t-name">${escapeHtml(name)}</div>
        <dl>
        <div class="t-row"><dt>VIEW</dt><dd>TERMINAL LEAF</dd></div>
        <div class="t-row"><dt>CLICK</dt><dd>OPEN SURVEY</dd></div>
        </dl>`;
      break;
    }
    default:
      tip.innerHTML = "";
      break;
  }
  tip.classList.add("glass-card");
}

/// Detail-cache helper: the planet at orbital index (Tier 1 hover).
function planetByIndex(idx) {
  const detail = detailCache.get(state.nav.watchedSystemId ?? "");
  return detail?.planets?.[idx] ?? null;
}

/// Detail-cache helper: the sub-orbital body at raw index (Tier 2 hover).
function subBodyByIndex(subIdx) {
  const detail = detailCache.get(state.nav.watchedSystemId ?? "");
  return detail?.planets?.[state.selectedPlanetIdx ?? -1]?.sub_orbital_bodies?.[subIdx] ?? null;
}

/// Tier 1 display name for a planet/belt (breadcrumb-consistent).
function bodyDisplayName(p) {
  const sysName = state.nav.breadcrumb[1]?.label ?? "";
  return `${sysName ? sysName + " " : ""}${roman((p.orbital_index ?? 0) + 1)}`;
}

async function click(ev) {
  const hit = hitTest(ev.clientX, ev.clientY);
  if (!hit) return;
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
    case "central-planet-leaf": {
      // R2-B1 fix: Tier 2 -> Tier 3 leaf for the currently selected
      // planet (TC-016-031 step 4: the central planet is a leaf body).
      const planetName =
        state.nav.breadcrumb[2]?.label ??
        `${state.nav.breadcrumb[1]?.label ?? "STAR"} ${roman((state.selectedPlanetIdx ?? 0) + 1)}`;
      state.selectedSubIdx = null;
      state.nav = M.selectSubOrbitalBody({ ...state.nav }, planetName);
      syncHud();
      break;
    }
    default:
      break;
  }
}

function jumpToLeafStar() {
  // Tier 1 -> star leaf: breadcrumb entry without a planet.
  state.nav = M.selectOrbitalBody(
    { ...state.nav },
    { name: state.nav.breadcrumb[state.nav.breadcrumb.length - 1]?.label ?? "STAR", hasSubOrbital: false }
  );
  state.selectedPlanetIdx = null;
  state.selectedSubIdx = null;
  syncHud();
}

// ---------------------------------------------------------------------------
// Controls wiring
// ---------------------------------------------------------------------------

document.getElementById("btn-back").addEventListener("click", upOneTier);
document.getElementById("btn-live").addEventListener("click", () => {
  state.lapsedPreview = false;
  state.timeScale = 1.0;
  syncHud();
});
document.getElementById("star-search").addEventListener("input", (ev) => {
  state.filters.query = ev.target.value.trim();
});
document.getElementById("spectral-filter").addEventListener("change", (ev) => {
  state.filters.spectral = ev.target.value;
});
document.getElementById("event-log-toggle").addEventListener("click", () => {
  const log = document.getElementById("event-log");
  log.classList.toggle("collapsed");
});
window.addEventListener("keydown", (ev) => {
  if (ev.key === "Escape") upOneTier();
});

// ---------------------------------------------------------------------------
// Main render loop
// ---------------------------------------------------------------------------

let lastFrame = performance.now();
async function frame() {
  const now = performance.now();
  const dt = now - lastFrame;
  lastFrame = now;
  M.stepClockSlew(state.clock, dt);
  const tMs = nowMs();

  // B2 fix: the hit registry is rebuilt EVERY frame from the live
  // rendered positions (renderers register what they drew).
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

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

export async function main() {
  await loadAll();
  connectEvents();
  renderBreadcrumb();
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

// R2-B2 fix: export the live controller/hit-test/render surface so the
// Node seam test (tests/web_visualizer.rs) drives THIS module directly.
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