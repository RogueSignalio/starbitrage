// Starbitrage — Deep-Space Observatory landing-page controller (SE #1715, #29).
//
// Responsibilities:
//   1. Preserve `?backend=<origin>` and static `.html` compatibility across
//      every link pointing to the `/galaxy` visualizer (`TC-029-007`).
//   2. Query `GET /api/v1/meta` to populate the live galaxy telemetry pulse
//      pill (`● LIVE GALAXY · <N> CHARTED SYSTEMS · v<version>`), degrading
//      cleanly to `● DEEP-SPACE OBSERVATORY · DECENTRALIZED GALAXY` when
//      offline (`TC-029-006`).
//   3. Handle the quick-start install snippet `COPY` control with accessible
//      `aria-live="polite"` confirmation (`TC-029-007`).
//   4. Render a deterministic spectral starfield backdrop respecting
//      `prefers-reduced-motion: reduce` (`TC-029-005`).

import { buildPageHref, resolveBackendConfig, TAU } from "./math.js";

const OFFLINE_PILL_TEXT =
  "● DEEP-SPACE OBSERVATORY · DECENTRALIZED GALAXY";

const SPECTRAL_PALETTE = [
  "#6fa8ff",
  "#9bbcff",
  "#dce5ff",
  "#fbf8e8",
  "#ffe39f",
  "#ffb56b",
  "#ff6f52",
];

/**
 * Resolve the active backend origin using the shared portability contract.
 *
 * @returns {{ origin: string, scheme: string }}
 */
export function resolveLandingBackend() {
  return resolveBackendConfig(
    new URLSearchParams(window.location?.search ?? ""),
    window.STARBITRAGE_BACKEND_URL,
    window.location?.origin ?? "http://127.0.0.1:8080"
  );
}

/**
 * Rewrite every `[data-galaxy-link]` anchor so `?backend=<origin>` and
 * static `.html` paths propagate seamlessly into the visualizer.
 */
export function syncGalaxyLinks() {
  const href = buildPageHref(
    "galaxy",
    window.location?.pathname ?? "/",
    window.location?.search ?? ""
  );
  const links = document.querySelectorAll?.("[data-galaxy-link]") ?? [];
  for (const link of links) {
    link.setAttribute?.("href", href);
    link.href = href;
  }
}

/**
 * Format the live galaxy status pill text from a `/api/v1/meta` payload.
 *
 * @param {{ committed_system_count?: number, version?: string } | null | undefined} meta
 * @returns {string}
 */
export function formatLiveGalaxyPill(meta) {
  if (!meta || typeof meta !== "object") return OFFLINE_PILL_TEXT;
  const count =
    typeof meta.committed_system_count === "number" &&
    Number.isFinite(meta.committed_system_count) &&
    meta.committed_system_count >= 0
      ? Math.trunc(meta.committed_system_count)
      : null;
  const version =
    typeof meta.version === "string" && meta.version.trim().length > 0
      ? meta.version.trim()
      : null;
  if (count === null || version === null) return OFFLINE_PILL_TEXT;
  const noun = count === 1 ? "CHARTED SYSTEM" : "CHARTED SYSTEMS";
  return "● LIVE GALAXY · " + count + " " + noun + " · v" + version;
}

/**
 * Fetch `/api/v1/meta` with a bounded timeout and update `#galaxy-status-pill`.
 * Never throws or emits unhandled rejections when the backend is unreachable.
 */
export async function refreshStatusPill() {
  const pill = document.getElementById("galaxy-status-pill");
  if (!pill) return;
  const backend = resolveLandingBackend();
  const controller =
    typeof AbortController !== "undefined" ? new AbortController() : null;
  const timer = controller ? setTimeout(() => controller.abort(), 3500) : null;
  try {
    const res = await fetch(backend.origin + "/api/v1/meta", {
      signal: controller?.signal,
      headers: { Accept: "application/json" },
    });
    if (!res.ok) throw new Error("meta status " + res.status);
    const meta = await res.json();
    const text = formatLiveGalaxyPill(meta);
    pill.textContent = text;
    pill.classList.toggle("is-live", text !== OFFLINE_PILL_TEXT);
  } catch {
    // WHY silent fallback: standalone static landing hosts or stopped local
    // daemons are an expected deployment state, not a runtime error.
    pill.textContent = OFFLINE_PILL_TEXT;
    pill.classList.remove("is-live");
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

/**
 * Copy text to the system clipboard with a DOM textarea fallback for
 * non-HTTPS loopback contexts where `navigator.clipboard` may be gated.
 *
 * @param {string} value
 * @returns {Promise<boolean>}
 */
async function writeClipboardText(value) {
  try {
    if (navigator?.clipboard?.writeText) {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch {
    // Fall through to execCommand fallback below.
  }
  try {
    const area = document.createElement("textarea");
    area.value = value;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "-9999px";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand ? document.execCommand("copy") : false;
    area.remove();
    return Boolean(ok);
  } catch {
    return false;
  }
}

/**
 * Wire the quick-start `COPY` button and polite live confirmation banner.
 */
export function wireQuickstartCopy() {
  const btn = document.getElementById("btn-copy-install");
  const cmdEl = document.getElementById("quickstart-cmd");
  const feedback = document.getElementById("copy-feedback");
  if (!btn || !cmdEl) return;
  let clearTimer = null;
  btn.addEventListener("click", async () => {
    const raw = (cmdEl.textContent || "").trim();
    if (!raw) return;
    const copied = await writeClipboardText(raw);
    if (feedback) {
      feedback.textContent = copied ? "COPIED TO CLIPBOARD" : "COMMAND SELECTED — PRESS CTRL+C";
    }
    btn.textContent = copied ? "COPIED" : "COPY";
    if (clearTimer !== null) clearTimeout(clearTimer);
    clearTimer = setTimeout(() => {
      btn.textContent = "COPY";
      if (feedback) feedback.textContent = "";
    }, 2600);
  });
}

/**
 * Render the deterministic Deep-Space Observatory ambient starfield backdrop.
 * Respects `prefers-reduced-motion: reduce` by rendering a single static sky
 * without starting an animation loop.
 */
export function startLandingStarfield() {
  const canvas = document.getElementById("landing-starfield");
  if (!canvas || typeof canvas.getContext !== "function") return;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;

  // Deterministic Mulberry32 PRNG so the starfield never flickers across loads.
  let seed = 0x51a7_b17e;
  const rand = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };

  const stars = [];
  for (let i = 0; i < 240; i++) {
    stars.push({
      nx: rand(),
      ny: rand(),
      radius: 0.55 + rand() * 1.45,
      alpha: 0.2 + rand() * 0.65,
      phase: rand() * TAU,
      color: SPECTRAL_PALETTE[Math.floor(rand() * SPECTRAL_PALETTE.length)],
    });
  }

  const renderFrame = (timeMs) => {
    const w = window.innerWidth || 1280;
    const h = window.innerHeight || 800;
    const dpr = window.devicePixelRatio || 1;
    if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
      canvas.width = Math.floor(w * dpr);
      canvas.height = Math.floor(h * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    }
    ctx.fillStyle = "#03050a";
    ctx.fillRect(0, 0, w, h);

    // Subtle galactic core glow behind the hero title.
    const cx = w * 0.5;
    const cy = Math.min(h * 0.32, 290);
    const rad = Math.max(w, h) * 0.46;
    const glow = ctx.createRadialGradient(cx, cy, 4, cx, cy, rad);
    glow.addColorStop(0, "rgba(179, 136, 255, 0.11)");
    glow.addColorStop(0.42, "rgba(94, 242, 255, 0.045)");
    glow.addColorStop(1, "rgba(3, 5, 10, 0)");
    ctx.fillStyle = glow;
    ctx.fillRect(0, 0, w, h);

    for (const s of stars) {
      const twinkle = timeMs > 0 ? 0.86 + 0.14 * Math.sin(timeMs * 0.0009 + s.phase) : 1.0;
      ctx.globalAlpha = s.alpha * twinkle;
      ctx.fillStyle = s.color;
      ctx.beginPath();
      ctx.arc(s.nx * w, s.ny * h, s.radius, 0, TAU);
      ctx.fill();
    }
    ctx.globalAlpha = 1.0;
  };

  renderFrame(0);
  window.addEventListener("resize", () => renderFrame(0));

  const reducedMotion = Boolean(
    window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches
  );
  if (!reducedMotion && typeof requestAnimationFrame === "function") {
    const tick = (ts) => {
      renderFrame(ts);
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }
}

/**
 * Boot the landing page controller.
 */
export async function bootLanding() {
  syncGalaxyLinks();
  wireQuickstartCopy();
  startLandingStarfield();
  await refreshStatusPill();
}

if (typeof globalThis !== "undefined" && !globalThis.__STARBITRAGE_NO_BOOT__) {
  bootLanding();
}
