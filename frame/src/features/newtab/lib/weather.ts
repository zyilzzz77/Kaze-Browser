import type {
  StartPageThemeView,
  WeatherAtmosphere,
  WeatherLocation,
  WeatherSnapshot,
} from "$shared/ipc/bindings";
import { IS_MAC } from "$shared/platform";

export type HeroFont = "zephium" | "sans" | "serif" | "mono" | "rounded" | "pixel";
export type WeatherSize = "compact" | "regular" | "large";
export type WeatherGlass = "minimal" | "frosted" | "liquid";

export type StartPagePreview =
  | {
      kind: "theme";
      theme: StartPageThemeView;
    }
  | {
      kind: "media";
      id: string;
      title: string;
      sourceLabel: string;
      previewSrc: string | null;
      applyRef: string;
      localBgId: string | null;
      isGif: boolean;
      sizeBytes: number | null;
    }
  | null;

const FORBIDDEN_HERO_RE = /[\p{Cc}\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069\uFEFF]/gu;

/** Sanitize custom Start Page hero text (mirrors Rust `preferences::sanitize_hero_text`). */
export function sanitizeHeroText(raw: string): string {
  return Array.from(raw.replace(FORBIDDEN_HERO_RE, "").replace(/\s+/gu, " ").trim())
    .slice(0, 48)
    .join("")
    .trim();
}

const DIGEST = /^[0-9a-f]{64}$/;
const PROFILE = /^[0-9A-HJKMNP-TV-Z]{26}$/;
const PLAIN_FILE = /^[a-zA-Z0-9._-]{1,80}$/;
const PACK_ID = /^[a-z0-9][a-z0-9-]{0,47}$/;
const MEDIA_BASE = IS_MAC ? "zephium-media://localhost/" : "http://zephium-media.localhost/";

export function profileMediaUrl(profile: string, digest: string, width = 720): string | null {
  if (!DIGEST.test(digest) || !PROFILE.test(profile)) return null;
  return `${MEDIA_BASE}${profile}/${digest}?w=${width}`;
}

export function startpageBgUrl(bgId: string, still = false): string | null {
  if (!PLAIN_FILE.test(bgId) || bgId.includes("..")) return null;
  return `${MEDIA_BASE}startpage/bg/${bgId}${still ? "?still=1" : ""}`;
}

export function startpageAddonUrl(packId: string, assetFile: string, still = false): string | null {
  if (!PACK_ID.test(packId) || !PLAIN_FILE.test(assetFile) || assetFile.includes("..")) {
    return null;
  }
  return `${MEDIA_BASE}startpage/addon/${packId}/${assetFile}${still ? "?still=1" : ""}`;
}

export function startpageThumbUrl(thumbKey: string): string | null {
  if (!PLAIN_FILE.test(thumbKey) || thumbKey.includes("..")) return null;
  return `${MEDIA_BASE}startpage/thumb/${thumbKey}`;
}

export type TempUnit = "c" | "f";

export function parseStoredLocation(raw: string): WeatherLocation | null {
  if (!raw || raw.length > 512) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<WeatherLocation>;
    if (
      typeof parsed.name !== "string" ||
      !parsed.name.trim() ||
      typeof parsed.latitude !== "number" ||
      typeof parsed.longitude !== "number" ||
      !Number.isFinite(parsed.latitude) ||
      !Number.isFinite(parsed.longitude)
    ) {
      return null;
    }
    return {
      name: parsed.name.trim().slice(0, 64),
      admin1: typeof parsed.admin1 === "string" ? parsed.admin1.slice(0, 64) : null,
      country: typeof parsed.country === "string" ? parsed.country.slice(0, 64) : null,
      countryCode: typeof parsed.countryCode === "string" ? parsed.countryCode.slice(0, 8) : null,
      latitude: Math.round(parsed.latitude * 100) / 100,
      longitude: Math.round(parsed.longitude * 100) / 100,
      timezone: typeof parsed.timezone === "string" ? parsed.timezone.slice(0, 64) : null,
    };
  } catch {
    return null;
  }
}

export function serializeLocation(loc: WeatherLocation): string {
  return JSON.stringify({
    name: loc.name.trim().slice(0, 64),
    admin1: loc.admin1 ? loc.admin1.slice(0, 64) : null,
    country: loc.country ? loc.country.slice(0, 64) : null,
    countryCode: loc.countryCode ? loc.countryCode.slice(0, 8) : null,
    latitude: Math.round((loc.latitude ?? 0) * 100) / 100,
    longitude: Math.round((loc.longitude ?? 0) * 100) / 100,
    timezone: loc.timezone ? loc.timezone.slice(0, 64) : null,
  });
}

export function formatTemp(tempC: number | null | undefined, unit: TempUnit): string {
  const base = tempC ?? 0;
  const value = unit === "f" ? (base * 9) / 5 + 32 : base;
  return `${Math.round(value)}°${unit === "f" ? "F" : "C"}`;
}

export function weatherLabel(snapshot: WeatherSnapshot, locale = ""): string {
  const normalized = (
    locale ||
    (typeof navigator !== "undefined" ? navigator.language : "") ||
    "en"
  ).toLowerCase();
  return normalized.startsWith("id") ? snapshot.labelId : snapshot.labelEn;
}

export function weatherGlyph(atmosphere: WeatherAtmosphere, isDay: boolean): string {
  switch (atmosphere) {
    case "clear":
      return isDay ? "☀" : "☾";
    case "partly_cloudy":
      return isDay ? "⛅" : "☁";
    case "cloudy":
      return "☁";
    case "fog":
      return "〰";
    case "drizzle":
      return "🌦";
    case "rain":
      return "🌧";
    case "snow":
      return "❄";
    case "thunderstorm":
      return "⛈";
  }
}

export function shouldPauseGif(
  visibilityState: DocumentVisibilityState,
  windowFocused: boolean,
  reducedMotionEnabled: boolean,
): boolean {
  return visibilityState !== "visible" || !windowFocused || reducedMotionEnabled;
}
