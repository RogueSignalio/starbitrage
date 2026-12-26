# Starbitrage — Star System Visualizer Design System

**DESIGN.md** — *Deep-Space Observatory & Precision Astrometric Instrument*

The visualizer's aesthetic: a scientific instrument pressed against the night
sky. Pure cosmic void canvas, spectral starlight, tracked uppercase stencil
HUD labels, crisp monospace telemetry, hairline glass panels. Zero clutter,
full-viewport canvas immersion, every pixel reporting an observation.

## Visual Theme & Atmosphere

- **Mood:** quiet, precise, awestruck. A planetarium that respects data.
- **Density:** sparse chrome; the universe fills the viewport.
- **Design philosophy:** instrument over dashboard — the galaxy *is* the
  interface; panels float over it only when they carry telemetry.
- **Contrast:** starlight-on-void only; no mid-gray blocks, no drop-in card
  grids. Panels are translucent glass so the scene never stops being
  visible behind them.

## Color Palette & Roles

### Base tokens

| Token | Hex | Role |
|---|---|---|
| `--sb-void` | `#03050a` | Cosmic void canvas background — the base layer of every tier |
| `--sb-starlight` | `#f0f2fa` | Primary text, HUD hairlines, telemetry readouts |
| `--sb-glass` | `rgba(240, 242, 250, 0.12)` | Hairline panel borders, tooltip cards, HUD drawer chrome |
| `--sb-glass-fill` | `rgba(3, 5, 10, 0.55)` | Panel fill behind glass hairlines |
| `--sb-anomaly` | `#6e7688` | Dimmed slate-gray offline halo + anomaly overlay |

### Spectral class tokens (astrophysically grounded)

Every star renders in its class color, galaxy-wide and in every tier:

| Class | Token | Hex | Description |
|---|---|---|---|
| `O` | `--sb-spec-o` | `#6fa8ff` | Blue giant |
| `B` | `--sb-spec-b` | `#9bbcff` | Blue-white |
| `A` | `--sb-spec-a` | `#dce5ff` | White |
| `F` | `--sb-spec-f` | `#fbf8e8` | Yellow-white |
| `G` | `--sb-spec-g` | `#ffe39f` | Sun-like |
| `K` | `--sb-spec-k` | `#ffb56b` | Orange |
| `M` | `--sb-spec-m` | `#ff6f52` | Red dwarf |
| `WD` | `--sb-spec-wd` | `#c7e4ff` | White dwarf |
| `NS` | `--sb-spec-ns` | `#5ef2ff` | Neutron star (pulsar cyan) |
| `BH` | `--sb-spec-bh` | `#b388ff` | Black hole (accretion violet ring around `#000000` event horizon) |
| `RG` | `--sb-spec-rg` | `#ff7b47` | Red giant |
| `SG` | `--sb-spec-sg` | `#ff9e5e` | Supergiant |
| `BD` | `--sb-spec-bd` | `#9e4758` | Brown dwarf |

### Genesis ceremony beam palette (`AC5`)

- Beam core: warm gold `#ffe39f` → cool cyan `#5ef2ff` gradient along the arc.
- Birth flare: radial white-gold pulse `#fff4d6` at the newborn star.
- Arc geometry: quadratic Bézier from each provider star's `(x, y)` to the
  newborn star, bowed perpendicular to the chord; ease-in/out over ~2.5 s.

### Offline space-time anomaly (`#7` / `AC7`)

Offline systems render on the galaxy with a desaturated `--sb-anomaly`
(`#6e7688`, 55% luminance) halo, and inside their tiers under a translucent
desaturated vignette + the HUD banner:

> `TEMPORAL TELEMETRY OFFLINE — ORBITAL EPHEMERIS EXTRAPOLATED FROM GENOME`

Orbital motion NEVER freezes — deterministic Keplerian motion continues
smoothly from the genome; the overlay clears live on `system_online`.

## Typography Rules

- **HUD labels:** tracked uppercase stencil (`letter-spacing: 0.18em`), 11 px
  minimum, `--sb-starlight` at 84% opacity.
- **Telemetry values:** monospace stack
  `ui-monospace, "JetBrains Mono", "Geist Mono", SFMono-Regular, monospace`,
  tabular numerals, 13 px body / 22 px primary readouts.
- **Star names:** the same monospace, tracked small-caps; never serif, never
  decorative — the universe is the decoration.

## Component Stylings

- **Panels/tooltip cards:** `background: var(--sb-glass-fill)`;
  `border: 1px solid var(--sb-glass)`; `border-radius: 6px`;
  `backdrop-filter: blur(8px)` — light enough to read telemetry over any sky.
- **Breadcrumb bar:** top-left, monospace, `Galaxy / <Star> / <Planet> / …`,
  each hop clickable, current hop at full starlight, ancestors at 60%.
- **HUD buttons** (time-scale, back, filter): glass hairline border, void
  fill, starlight text, 2 px radius; hover raises border opacity to 0.24.
- **Telemetry link dot:** 8 px circle in the event-log header — `#5ef2ff`
  when connected, `#ff6f52` blinking while reconnecting.

## Depth & Elevation

- The canvas has no box shadows — depth is *light*: stars glow (radial
  gradient sprites), panels float via translucency, selected objects get a
  thin `--sb-starlight` ring at 0.6 opacity.
- **Tier transitions** are the depth model: each zoom-in step is a
  continuous 350 ms eased camera flight, never a cut.

## Layout: the 4-tier HUD stack

| Tier | View | Chrome |
|---|---|---|
| `Tier 0` | Galaxy — 4-arm logarithmic spiral starfield, SMBH landmark at `(0,0,0)`, ceremony beams | breadcrumb `Galaxy`; search + spectral filter; event log; link dot |
| `Tier 1` | Star System orrery — compressed log-AU radial scale, AU guide rings, habitable-zone band, eccentric Kepler ellipses, asteroid-belt particle rings, binary companion barycentric orbit | breadcrumb `Galaxy / <Star>`; time-scale controls; LIVE SYNC badge |
| `Tier 2` | Planetary System — centered rotating planet (banding/ice/ocean shading, axial tilt), Roche-zone ring bands, Keplerian moons | breadcrumb + moon/ring legend |
| `Tier 3` | Terminal Leaf — full-body close-up + Astrometric & Elemental Survey Card | full breadcrumb; survey card; back stack |

Upward navigation: `Esc`, Back button, zoom-out past the threshold, or any
breadcrumb hop — each unwinds exactly the parent tier stack; reaching
`Tier 0` releases the watched system.

## Responsive Behavior

- Full-viewport canvas at every breakpoint; panels overlay rather than
  stack. Below 720 px the survey card docks full-width bottom sheet; the
  event log collapses to a 28 px header strip.
- High-DPI: canvas backing store scales by `devicePixelRatio`; all
  telemetry rendered in CSS pixels.

## Do's & Don'ts

- **Do** keep the void visible; the void is the instrument's dark frame.
- **Do** render every star in its spectral token, galaxy-wide.
- **Do** keep HUD labels uppercase, tracked, and monospace.
- **Don't** use mid-gray dashboard blocks, drop shadows on canvas
  sprites, or serif display type.
- **Don't** freeze orbital motion when telemetry goes offline — extrapolate
  from the genome and label the anomaly.
- **Don't** ever surface network plumbing (addresses, transports, relay
  topology) in the UI — this is a universe, not a network diagram.

## Agent Prompt Guide

> Build a page in the Deep-Space Observatory design system: a full-viewport
> `#03050a` canvas, monospace telemetry in `#f0f2fa` on
> `rgba(240, 242, 250, 0.12)` glass panels, tracked uppercase HUD labels,
> spectral-class star colors (`#ffe39f` G, `#ffb56b` K, `#ff6f52` M, `#6fa8ff`
> O, `#b388ff` BH accretion), and a bottom-left collapsible in-universe event
> log with an 8 px connection dot.