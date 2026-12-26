// Starbitrage — Star System Visualizer client (scaffold).
//
// Placeholder bootstrap: mounts the canvas, resolves the backend origin, and
// opens the read-only event WebSocket. The full 4-tier camera state machine
// (Galaxy / Star System / Planetary System / Terminal Leaf) lands with
// issue #16 Chunk 4.
//
// Backend resolution: window.location.origin by default; overridable with
// ?backend=https://host or window.STARBITRAGE_BACKEND_URL (Chunk 4 tests
// both paths; only http/https schemes are accepted here — anything else
// falls back to the page origin).

export function resolveBackend() {
  const params = new URLSearchParams(window.location.search);
  const fromQuery = params.get("backend");
  const fromGlobal = window.STARBITRAGE_BACKEND_URL;
  for (const candidate of [fromQuery, fromGlobal]) {
    if (!candidate) continue;
    try {
      const url = new URL(candidate, window.location.origin);
      if (url.protocol === "http:" || url.protocol === "https:") {
        return url.origin;
      }
    } catch {
      // Malformed override: fall through to the default.
    }
  }
  return window.location.origin;
}

export function eventSocketUrl(backend) {
  const base = backend ?? resolveBackend();
  return base.replace(/^http:/, "ws:").replace(/^https:/, "wss:") + "/ws/v1/events";
}

function main() {
  const canvas = document.getElementById("orrery");
  if (canvas) {
    const ctx = canvas.getContext("2d");
    if (ctx) {
      // Scaffold: quiet void; the live galaxy renders with Chunk 4.
      ctx.fillStyle = "#03050a";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
    }
  }

  const ws = new WebSocket(eventSocketUrl());
  ws.addEventListener("message", (ev) => {
    // welcome / genesis_ceremony / clock_sync / system_online /
    // system_offstream handled by the Chunk 4 renderer; scaffold only
    // confirms the frame decodes.
    try {
      JSON.parse(ev.data);
    } catch {
      // Ignore malformed frames (server also rejects them).
    }
  });
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", main);
} else {
  main();
}