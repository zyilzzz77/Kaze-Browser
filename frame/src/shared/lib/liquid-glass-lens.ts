/**
 * Per-element Snell optical rim refraction & directional specular rim engine
 * for Chromium / Edge WebView2 Liquid Glass surfaces.
 *
 * Optical model adapted from tomacco/amazing-glass (MIT License):
 *   Copyright (c) 2026 Ivan Tomac — https://github.com/tomacco/amazing-glass
 *
 * Key invariants:
 *   - Circular-arc rounded-rect SDF matches CSS border-radius exactly.
 *   - Squircle height profile h(t) = (1 - (1 - t)^4)^0.25 with Snell's law
 *     (IOR = 1.5) bends background rays only along the curved bezel; interior
 *     pixels are strictly neutral rgb(128, 128, 128) so text stays razor-sharp.
 *   - SVG <filter> uses filterUnits="userSpaceOnUse", primitiveUnits="userSpaceOnUse",
 *     and color-interpolation-filters="sRGB" so neutral 128/255 never drifts.
 *   - Shared hidden SVG <defs> uses width="0" height="0" (never display:none).
 *   - ResizeObserver is coalesced via requestAnimationFrame, dimensions are
 *     quantized to 2px steps, and generated maps live in a bounded 24-entry LRU.
 */

const SVG_NS = "http://www.w3.org/2000/svg";
const MAX_CACHE_ENTRIES = 24;

export type LensIntensity = "subtle" | "balanced" | "deep";
export type LensProfile = "default" | "hero" | "sheet" | "sidebar";

export interface LensParams {
  blur: number;
  saturate: number;
  lum: number;
  contrast: number;
  bezel: number;
  maxBezel: number;
  depth: number;
  ior: number;
  dispersion: number;
  rim: number;
  rimWidth: number;
  light: number;
  /** Optional map resolution multiplier (e.g. 0.5 for tall ~260x1000px surfaces). */
  resolutionScale?: number;
}

export const LENS_PRESETS: Record<LensIntensity, LensParams> = {
  subtle: {
    blur: 7,
    saturate: 1.45,
    lum: 1.04,
    contrast: 1.01,
    bezel: 0.42,
    maxBezel: 26,
    depth: 0.95,
    ior: 1.5,
    dispersion: 0.015,
    rim: 0.34,
    rimWidth: 0.75,
    light: -135,
  },
  balanced: {
    blur: 10,
    saturate: 1.72,
    lum: 1.06,
    contrast: 1.02,
    bezel: 0.46,
    maxBezel: 32,
    depth: 1.18,
    ior: 1.5,
    dispersion: 0.024,
    rim: 0.44,
    rimWidth: 0.85,
    light: -135,
  },
  deep: {
    blur: 15,
    saturate: 1.85,
    lum: 1.05,
    contrast: 1.03,
    bezel: 0.49,
    maxBezel: 34,
    depth: 1.32,
    ior: 1.5,
    dispersion: 0.032,
    rim: 0.52,
    rimWidth: 0.95,
    light: -135,
  },
};

/**
 * Hero Clear Concave Glass presets for New Tab floating pills (Search Notch,
 * Weather Pill, Ads & Trackers Pill): lower blur (4-8px) keeps background lines
 * sharp enough to reveal physical Snell bezel lensing and subtle RGB dispersion
 * while the interior remains 100% neutral rgb(128, 128, 128) for razor-sharp text.
 */
export const HERO_LENS_PRESETS: Record<LensIntensity, LensParams> = {
  subtle: {
    blur: 4,
    saturate: 1.58,
    lum: 1.06,
    contrast: 1.01,
    bezel: 0.44,
    maxBezel: 26,
    depth: 1.2,
    ior: 1.5,
    dispersion: 0.026,
    rim: 0.44,
    rimWidth: 0.85,
    light: -135,
  },
  balanced: {
    blur: 5.5,
    saturate: 1.78,
    lum: 1.08,
    contrast: 1.02,
    bezel: 0.48,
    maxBezel: 30,
    depth: 1.4,
    ior: 1.5,
    dispersion: 0.036,
    rim: 0.54,
    rimWidth: 0.95,
    light: -135,
  },
  deep: {
    blur: 7.5,
    saturate: 1.88,
    lum: 1.07,
    contrast: 1.03,
    bezel: 0.5,
    maxBezel: 34,
    depth: 1.52,
    ior: 1.5,
    dispersion: 0.042,
    rim: 0.6,
    rimWidth: 1.0,
    light: -135,
  },
};

/**
 * Autocomplete sheet presets: compact bezel (<=18px) so first and last rows sit
 * entirely inside the 100% neutral interior while the outer glass rim still
 * exhibits crisp Snell curvature and dispersion once typing settles.
 */
export const SHEET_LENS_PRESETS: Record<LensIntensity, LensParams> = {
  subtle: {
    blur: 8,
    saturate: 1.58,
    lum: 1.06,
    contrast: 1.01,
    bezel: 0.28,
    maxBezel: 16,
    depth: 1.22,
    ior: 1.5,
    dispersion: 0.024,
    rim: 0.42,
    rimWidth: 0.85,
    light: -135,
  },
  balanced: {
    blur: 10,
    saturate: 1.78,
    lum: 1.08,
    contrast: 1.02,
    bezel: 0.32,
    maxBezel: 18,
    depth: 1.38,
    ior: 1.5,
    dispersion: 0.034,
    rim: 0.52,
    rimWidth: 0.9,
    light: -135,
  },
  deep: {
    blur: 12,
    saturate: 1.88,
    lum: 1.07,
    contrast: 1.03,
    bezel: 0.35,
    maxBezel: 18,
    depth: 1.48,
    ior: 1.5,
    dispersion: 0.04,
    rim: 0.58,
    rimWidth: 0.95,
    light: -135,
  },
};

/**
 * Tall vertical Left Sidebar presets (~260x1000px): generates displacement &
 * specular maps at half resolution (`resolutionScale: 0.5`, 4x faster and 4x
 * lower RAM) scaled cleanly by GPU bilinear filtering via `<feImage
 * preserveAspectRatio="none">`, while clamping bezel <= 18px so all tab titles,
 * address input text, and icons remain 100% undistorted in the neutral interior.
 */
export const SIDEBAR_LENS_PRESETS: Record<LensIntensity, LensParams> = {
  subtle: {
    blur: 4.5,
    saturate: 1.58,
    lum: 1.06,
    contrast: 1.01,
    bezel: 0.24,
    maxBezel: 16,
    depth: 1.2,
    ior: 1.5,
    dispersion: 0.024,
    rim: 0.42,
    rimWidth: 0.85,
    light: -135,
    resolutionScale: 0.5,
  },
  balanced: {
    blur: 6,
    saturate: 1.78,
    lum: 1.08,
    contrast: 1.02,
    bezel: 0.28,
    maxBezel: 18,
    depth: 1.38,
    ior: 1.5,
    dispersion: 0.032,
    rim: 0.52,
    rimWidth: 0.9,
    light: -135,
    resolutionScale: 0.5,
  },
  deep: {
    blur: 8,
    saturate: 1.88,
    lum: 1.07,
    contrast: 1.03,
    bezel: 0.32,
    maxBezel: 18,
    depth: 1.48,
    ior: 1.5,
    dispersion: 0.038,
    rim: 0.58,
    rimWidth: 0.95,
    light: -135,
    resolutionScale: 0.5,
  },
};

export function resolveLensParams(
  intensity: LensIntensity,
  profile: LensProfile = "default",
  maxBezelOverride?: number,
): LensParams {
  const table =
    profile === "hero"
      ? HERO_LENS_PRESETS
      : profile === "sheet"
        ? SHEET_LENS_PRESETS
        : profile === "sidebar"
          ? SIDEBAR_LENS_PRESETS
          : LENS_PRESETS;
  const base = table[intensity];
  if (maxBezelOverride !== undefined && maxBezelOverride > 0) {
    return { ...base, maxBezel: Math.min(base.maxBezel, maxBezelOverride) };
  }
  return base;
}

export interface ShapeSample {
  d: number;
  nx: number;
  ny: number;
}

/** Circular-arc rounded rectangle SDF and outward unit normal. */
export function roundedRectSdf(
  px: number,
  py: number,
  hw: number,
  hh: number,
  r: number,
): ShapeSample {
  const ax = Math.abs(px);
  const ay = Math.abs(py);
  const qx = ax - (hw - r);
  const qy = ay - (hh - r);
  let d: number;
  let nx: number;
  let ny: number;
  if (qx > 0 && qy > 0) {
    const len = Math.hypot(qx, qy);
    d = len - r;
    nx = qx / len;
    ny = qy / len;
  } else if (qx > qy) {
    d = qx - r;
    nx = 1;
    ny = 0;
  } else {
    d = qy - r;
    nx = 0;
    ny = 1;
  }
  return { d, nx: nx * (px < 0 ? -1 : 1), ny: ny * (py < 0 ? -1 : 1) };
}

/** Squircle bezel height profile h(t) = (1 - (1 - t)^4)^0.25. */
export function squircleHeight(t: number): number {
  if (t <= 0) return 0;
  if (t >= 1) return 1;
  return Math.pow(1 - Math.pow(1 - t, 4), 0.25);
}

/** Lateral ray shift (px) via Snell's law at normalized rim depth t in [0, 1]. */
export function snellOffset(t: number, bezelPx: number, thickness: number, ior: number): number {
  if (t >= 1 || bezelPx <= 0) return 0;
  const eps = 0.001;
  const t0 = Math.max(t, eps);
  const t1 = Math.min(t0 + eps, 1);
  const slope = (((squircleHeight(t1) - squircleHeight(t0)) / eps) * thickness) / bezelPx;
  const incidence = Math.atan(slope);
  const refracted = Math.asin(Math.sin(incidence) / ior);
  return thickness * Math.tan(incidence - refracted);
}

export function buildRimProfile(bezelPx: number, thickness: number, ior: number, samples = 64) {
  const table = new Float32Array(samples + 1);
  let max = 0;
  for (let i = 0; i <= samples; i++) {
    const off = snellOffset(i / samples, bezelPx, thickness, ior);
    table[i] = off;
    if (off > max) max = off;
  }
  const at = (depth: number): number => {
    if (depth <= 0 || depth >= bezelPx) return 0;
    const f = (depth / bezelPx) * samples;
    const i = Math.floor(f);
    if (i >= samples) return 0;
    const fr = f - i;
    return (table[i] ?? 0) * (1 - fr) + (table[i + 1] ?? 0) * fr;
  };
  return { at, max };
}

const bezelWidthFor = (w: number, h: number, bezel: number, maxBezel: number) =>
  Math.max(4, Math.min(maxBezel, Math.min(w, h) * bezel));

export const quantizePx = (value: number) => Math.max(2, Math.round(value / 2) * 2);

const clamp255 = (v: number) => (v <= 0 ? 0 : v >= 255 ? 255 : Math.round(v));

export interface LensMaps {
  displacement: string;
  specular: string;
  scale: number;
}

const mapCache = new Map<string, LensMaps>();

function cacheGet(key: string): LensMaps | undefined {
  const hit = mapCache.get(key);
  if (!hit) return undefined;
  // Refresh LRU order.
  mapCache.delete(key);
  mapCache.set(key, hit);
  return hit;
}

function cacheSet(key: string, value: LensMaps) {
  if (mapCache.has(key)) mapCache.delete(key);
  else if (mapCache.size >= MAX_CACHE_ENTRIES) {
    const oldest = mapCache.keys().next().value;
    if (oldest !== undefined) mapCache.delete(oldest);
  }
  mapCache.set(key, value);
}

/** Pure pixel buffer generator for displacement (R/G) and specular rim (RGBA). */
export function computeLensBuffers(w: number, h: number, radius: number, p: LensParams) {
  const r = Math.min(radius, w / 2, h / 2);
  const bezelPx = bezelWidthFor(w, h, p.bezel, p.maxBezel);
  const profile = buildRimProfile(bezelPx, bezelPx * p.depth, p.ior);
  const scale = Math.max(1, profile.max * 2.1);

  const resScale =
    p.resolutionScale !== undefined && p.resolutionScale > 0 && p.resolutionScale < 1
      ? p.resolutionScale
      : 1;
  const mapWidth = resScale === 1 ? w : Math.max(4, Math.round(w * resScale));
  const mapHeight = resScale === 1 ? h : Math.max(4, Math.round(h * resScale));

  const disp = new Uint8ClampedArray(mapWidth * mapHeight * 4);
  const spec = new Uint8ClampedArray(mapWidth * mapHeight * 4);
  const la = (p.light * Math.PI) / 180;
  const lx = Math.cos(la);
  const ly = Math.sin(la);
  const glow = bezelPx * 0.55;

  for (let y = 0; y < mapHeight; y++) {
    const py = resScale === 1 ? y + 0.5 - h / 2 : ((y + 0.5) / mapHeight - 0.5) * h;
    for (let x = 0; x < mapWidth; x++) {
      const px = resScale === 1 ? x + 0.5 - w / 2 : ((x + 0.5) / mapWidth - 0.5) * w;
      const s = roundedRectSdf(px, py, w / 2, h / 2, r);
      const idx = (y * mapWidth + x) * 4;
      const depth = -s.d;

      // Displacement map: strictly neutral (128, 128, 128, 255) in the interior.
      if (depth > 0 && depth < bezelPx) {
        const off = profile.at(depth);
        const ox = -s.nx * off;
        const oy = -s.ny * off;
        disp[idx] = clamp255(128 + (ox / scale) * 255);
        disp[idx + 1] = clamp255(128 + (oy / scale) * 255);
      } else {
        disp[idx] = 128;
        disp[idx + 1] = 128;
      }
      disp[idx + 2] = 128;
      disp[idx + 3] = 255;

      // Directional -135deg cool white-blue specular rim + opposite back reflection.
      if (depth > -1) {
        const facing = s.nx * lx + s.ny * ly;
        const lit = Math.pow(Math.max(0, facing), 1.6);
        const back = Math.pow(Math.max(0, -facing), 2.2) * 0.55;
        const aa = Math.min(1, depth + 1);
        const line = Math.exp(-Math.pow(depth / p.rimWidth, 2)) * (0.24 + 0.76 * (lit + back));
        const soft = Math.exp(-depth / glow) * 0.2 * (lit + back * 0.55);
        const alpha = Math.min(1, (line + soft) * aa * p.rim);
        spec[idx] = 222;
        spec[idx + 1] = 240;
        spec[idx + 2] = 255;
        spec[idx + 3] = clamp255(alpha * 255);
      }
    }
  }
  return { disp, spec, scale, mapWidth, mapHeight };
}

function encodePng(pixels: Uint8ClampedArray, w: number, h: number): string {
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d");
  if (!ctx) return "";
  const img = ctx.createImageData(w, h);
  img.data.set(pixels);
  ctx.putImageData(img, 0, 0);
  return canvas.toDataURL("image/png");
}

function getOrCreateMaps(
  w: number,
  h: number,
  radius: number,
  intensity: LensIntensity,
  profile: LensProfile,
  maxBezel?: number,
): LensMaps {
  const key = `${w}x${h}r${radius}:${profile}:${intensity}:${maxBezel ?? ""}`;
  const hit = cacheGet(key);
  if (hit) return hit;
  const p = resolveLensParams(intensity, profile, maxBezel);
  const { disp, spec, scale, mapWidth, mapHeight } = computeLensBuffers(w, h, radius, p);
  const built: LensMaps = {
    displacement: encodePng(disp, mapWidth, mapHeight),
    specular: encodePng(spec, mapWidth, mapHeight),
    scale,
  };
  cacheSet(key, built);
  return built;
}

let sharedDefs: SVGDefsElement | null = null;
let filterSeq = 0;

function ensureDefs(): SVGDefsElement {
  if (sharedDefs?.isConnected) return sharedDefs;
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("aria-hidden", "true");
  svg.style.cssText = "position:absolute;width:0;height:0;overflow:hidden;pointer-events:none";
  sharedDefs = document.createElementNS(SVG_NS, "defs");
  svg.appendChild(sharedDefs);
  document.body.appendChild(svg);
  return sharedDefs;
}

function createFilterNode(id: string): SVGFilterElement {
  const f = document.createElementNS(SVG_NS, "filter");
  f.id = id;
  f.setAttribute("filterUnits", "userSpaceOnUse");
  f.setAttribute("primitiveUnits", "userSpaceOnUse");
  f.setAttribute("color-interpolation-filters", "sRGB");
  f.innerHTML =
    `<feGaussianBlur in="SourceGraphic" stdDeviation="10" result="frost"/>` +
    `<feImage result="map" preserveAspectRatio="none"/>` +
    `<feDisplacementMap in="frost" in2="map" xChannelSelector="R" yChannelSelector="G" result="dr"/>` +
    `<feDisplacementMap in="frost" in2="map" xChannelSelector="R" yChannelSelector="G" result="dg"/>` +
    `<feDisplacementMap in="frost" in2="map" xChannelSelector="R" yChannelSelector="G" result="db"/>` +
    `<feColorMatrix in="dr" type="matrix" values="1 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 1 0" result="r"/>` +
    `<feColorMatrix in="dg" type="matrix" values="0 0 0 0 0  0 1 0 0 0  0 0 0 0 0  0 0 0 1 0" result="g"/>` +
    `<feColorMatrix in="db" type="matrix" values="0 0 0 0 0  0 0 0 0 0  0 0 1 0 0  0 0 0 1 0" result="b"/>` +
    `<feComposite in="r" in2="g" operator="arithmetic" k2="1" k3="1" result="rg"/>` +
    `<feComposite in="rg" in2="b" operator="arithmetic" k2="1" k3="1" result="rgb"/>` +
    `<feColorMatrix in="rgb" type="saturate" values="1.72" result="sat"/>` +
    `<feComponentTransfer in="sat"><feFuncR type="linear"/><feFuncG type="linear"/><feFuncB type="linear"/></feComponentTransfer>`;
  ensureDefs().appendChild(f);
  return f;
}

function updateFilterNode(
  f: SVGFilterElement,
  w: number,
  h: number,
  mapUri: string,
  scale: number,
  p: LensParams,
) {
  const kids = Array.from(f.children);
  const blur = kids[0];
  const img = kids[1];
  const dr = kids[2];
  const dg = kids[3];
  const db = kids[4];
  const sat = kids[10];
  const lumen = kids[11];
  if (!blur || !img || !dr || !dg || !db || !sat || !lumen) return;
  f.setAttribute("x", "0");
  f.setAttribute("y", "0");
  f.setAttribute("width", String(w));
  f.setAttribute("height", String(h));
  img.setAttribute("x", "0");
  img.setAttribute("y", "0");
  img.setAttribute("width", String(w));
  img.setAttribute("height", String(h));
  img.setAttribute("href", mapUri);
  blur.setAttribute("stdDeviation", String(p.blur));
  dr.setAttribute("scale", String(scale * (1 + p.dispersion)));
  dg.setAttribute("scale", String(scale));
  db.setAttribute("scale", String(scale * (1 - p.dispersion)));
  sat.setAttribute("values", String(p.saturate));
  for (const fn of Array.from(lumen.children)) {
    fn.setAttribute("slope", String(p.lum * p.contrast));
    fn.setAttribute("intercept", String(0.5 * (1 - p.contrast)));
  }
}

export interface LiquidGlassLensOptions {
  enabled: boolean;
  intensity: LensIntensity;
  /** Optical tuning profile: `"hero"` for New Tab pills, `"sheet"` for dynamic dropdowns. */
  profile?: LensProfile;
  /** Optional ceiling on bezel width in CSS pixels to protect text near edges. */
  maxBezel?: number;
  /**
   * Optional debounce (ms) for dynamic-height surfaces (e.g. autocomplete sheet):
   * falls back to 60fps CSS `backdrop-filter` while resizing and builds the Snell
   * refraction map once dimensions settle.
   */
  debounceMs?: number;
}

/**
 * Svelte action that attaches a per-dimension `amazing-glass` Snell refraction
 * filter and directional `-135deg` specular rim layer to a floating glass surface.
 */
export function liquidGlassLens(node: HTMLElement, options: LiquidGlassLensOptions) {
  let current = options;
  let layer: HTMLSpanElement | null = null;
  let filter: SVGFilterElement | null = null;
  let ro: ResizeObserver | null = null;
  let frame = 0;
  let debounceTimer: ReturnType<typeof setTimeout> | undefined;
  let lastKey = "";
  const id = `kaze-lg-${++filterSeq}`;

  function clearPending() {
    if (debounceTimer !== undefined) {
      clearTimeout(debounceTimer);
      debounceTimer = undefined;
    }
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  }

  function suspendForResize() {
    if (layer) layer.style.display = "none";
    node.style.removeProperty("backdrop-filter");
    delete node.dataset.lgActive;
  }

  function teardown() {
    clearPending();
    ro?.disconnect();
    ro = null;
    filter?.remove();
    filter = null;
    layer?.remove();
    layer = null;
    lastKey = "";
    node.style.removeProperty("backdrop-filter");
    delete node.dataset.lgActive;
  }

  function render() {
    frame = 0;
    if (!current.enabled || !node.isConnected) return;
    const rawW = node.offsetWidth;
    const rawH = node.offsetHeight;
    if (rawW < 4 || rawH < 4) return;
    const w = quantizePx(rawW);
    const h = quantizePx(rawH);
    const cs = getComputedStyle(node);
    const rawRadius = cs.borderTopLeftRadius;
    let parsedR = Number.parseFloat(rawRadius) || 0;
    if (rawRadius.includes("%")) parsedR = (Math.min(w, h) * parsedR) / 100;
    const r = quantizePx(Math.min(parsedR, w / 2, h / 2));
    const profile = current.profile ?? "default";
    const key = `${w}x${h}r${r}:${profile}:${current.intensity}:${current.maxBezel ?? ""}`;
    if (key === lastKey && layer && filter) {
      layer.style.display = "";
      node.style.backdropFilter = "none";
      node.dataset.lgActive = "true";
      return;
    }
    lastKey = key;

    const maps = getOrCreateMaps(w, h, r, current.intensity, profile, current.maxBezel);
    if (!maps.displacement) return;

    if (!layer) {
      layer = document.createElement("span");
      layer.className = "lg-refract";
      layer.setAttribute("aria-hidden", "true");
      layer.style.cssText =
        "position:absolute;inset:0;z-index:-1;border-radius:inherit;pointer-events:none;background-size:100% 100%;";
      node.prepend(layer);
    }
    layer.style.display = "";
    filter ??= createFilterNode(id);
    const params = resolveLensParams(current.intensity, profile, current.maxBezel);
    updateFilterNode(filter, w, h, maps.displacement, maps.scale, params);
    layer.style.backdropFilter = `url("#${id}")`;
    layer.style.backgroundImage = maps.specular ? `url("${maps.specular}")` : "";
    // Avoid double-blurring on the host once the single-pass SVG filter is live.
    node.style.backdropFilter = "none";
    node.dataset.lgActive = "true";
  }

  function scheduleFrame() {
    if (!current.enabled || frame || typeof requestAnimationFrame === "undefined") return;
    frame = requestAnimationFrame(render);
  }

  function schedule() {
    if (!current.enabled) return;
    const delay = current.debounceMs ?? 0;
    if (delay > 0) {
      clearPending();
      suspendForResize();
      debounceTimer = setTimeout(() => {
        debounceTimer = undefined;
        scheduleFrame();
      }, delay);
      return;
    }
    scheduleFrame();
  }

  function setup() {
    if (!current.enabled) {
      teardown();
      return;
    }
    if (!ro && typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(schedule);
      ro.observe(node);
    }
    schedule();
  }

  setup();

  return {
    update(next: LiquidGlassLensOptions) {
      const changed =
        next.enabled !== current.enabled ||
        next.intensity !== current.intensity ||
        next.profile !== current.profile ||
        next.maxBezel !== current.maxBezel ||
        next.debounceMs !== current.debounceMs;
      current = next;
      if (!current.enabled) {
        teardown();
      } else if (changed) {
        setup();
      }
    },
    destroy() {
      teardown();
    },
  };
}
