import { describe, expect, test } from "vitest";
import type { WeatherSnapshot } from "$shared/ipc/bindings";
import {
  formatTemp,
  parseStoredLocation,
  sanitizeHeroText,
  serializeLocation,
  shouldPauseGif,
  startpageAddonUrl,
  startpageBgUrl,
  startpageThumbUrl,
  weatherGlyph,
  weatherLabel,
} from "../lib/weather";

const sampleSnapshot: WeatherSnapshot = {
  location: {
    name: "Jakarta",
    admin1: "Jakarta",
    country: "Indonesia",
    countryCode: "ID",
    latitude: -6.21,
    longitude: 106.85,
    timezone: "Asia/Jakarta",
  },
  temperatureC: 27.4,
  apparentTemperatureC: 30.1,
  weatherCode: 3,
  atmosphere: "cloudy",
  labelEn: "Cloudy",
  labelId: "Berawan",
  cloudCoverPct: 80,
  humidityPct: 75,
  windSpeedKmh: 10.5,
  isDay: false,
  fetchedAtUnix: 1_700_000_000,
  stale: false,
  attribution: "Open-Meteo (CC-BY-4.0)",
};

describe("Start Page weather & GIF pause helpers", () => {
  test("formats Celsius and Fahrenheit cleanly", () => {
    expect(formatTemp(27.4, "c")).toBe("27°C");
    expect(formatTemp(0, "f")).toBe("32°F");
    expect(formatTemp(25, "f")).toBe("77°F");
  });

  test("selects Indonesian or English WMO condition label by locale", () => {
    expect(weatherLabel(sampleSnapshot, "id-ID")).toBe("Berawan");
    expect(weatherLabel(sampleSnapshot, "en-US")).toBe("Cloudy");
    expect(weatherGlyph("clear", true)).toBe("☀");
    expect(weatherGlyph("clear", false)).toBe("☾");
    expect(weatherGlyph("rain", true)).toBe("🌧");
  });

  test("serializes and parses city-level location with 2-decimal rounding", () => {
    const raw = serializeLocation({
      name: "Bandung",
      admin1: "West Java",
      country: "Indonesia",
      countryCode: "ID",
      latitude: -6.917464,
      longitude: 107.619123,
      timezone: "Asia/Jakarta",
    });
    const parsed = parseStoredLocation(raw);
    expect(parsed?.name).toBe("Bandung");
    expect(parsed?.latitude).toBe(-6.92);
    expect(parsed?.longitude).toBe(107.62);
    expect(parseStoredLocation("not-json")).toBeNull();
  });

  test("pauses animated GIF when tab hidden, window blurred, or reduced motion enabled", () => {
    expect(shouldPauseGif("visible", true, false)).toBe(false);
    expect(shouldPauseGif("hidden", true, false)).toBe(true);
    expect(shouldPauseGif("visible", false, false)).toBe(true);
    expect(shouldPauseGif("visible", true, true)).toBe(true);
  });

  test("builds safe kaze-media routes for Start Page backgrounds, addons, and thumbnails matching CSP", () => {
    const bg = startpageBgUrl("abc123.gif", false);
    expect(bg).toMatch(
      /^(kaze-media:\/\/localhost|http:\/\/kaze-media\.localhost)\/startpage\/bg\/abc123\.gif$/u,
    );
    expect(startpageBgUrl("abc123.gif", true)).toMatch(
      /^(kaze-media:\/\/localhost|http:\/\/kaze-media\.localhost)\/startpage\/bg\/abc123\.gif\?still=1$/u,
    );
    expect(startpageBgUrl("../evil.gif", false)).toBeNull();

    expect(startpageAddonUrl("ocean-breeze", "bg.png", false)).toMatch(
      /^(kaze-media:\/\/localhost|http:\/\/kaze-media\.localhost)\/startpage\/addon\/ocean-breeze\/bg\.png$/u,
    );
    expect(startpageAddonUrl("Bad_Id", "bg.png", false)).toBeNull();

    expect(startpageThumbUrl("deadbeef.webp")).toMatch(
      /^(kaze-media:\/\/localhost|http:\/\/kaze-media\.localhost)\/startpage\/thumb\/deadbeef\.webp$/u,
    );
    expect(startpageThumbUrl("a/b.webp")).toBeNull();
  });

  test("sanitizes custom hero text by stripping controls, bidi overrides, and capping length", () => {
    expect(sanitizeHeroText("  Hello\u202E\n  World\t!  ")).toBe("Hello World!");
    expect(sanitizeHeroText("a".repeat(60))).toHaveLength(48);
    expect(sanitizeHeroText("   \r\n  ")).toBe("");
  });
});
