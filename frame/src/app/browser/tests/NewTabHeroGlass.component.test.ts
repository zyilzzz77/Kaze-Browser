import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import "$styles/global.css";
import { emitNativeEvent } from "$shared/testing/native-events";
import type { SearchContext, SearchResult, SearchShortcut } from "$shared/ipc/bindings";
import { preferences } from "$domain/preferences";
import { loadNewTab } from "$features/newtab";
import { loadNewTabSearch } from "$features/search";
import NewTabLook from "./NewTabLook.svelte";

const SHORTCUTS: SearchShortcut[] = [
  {
    id: "google",
    name: "Google",
    keywords: ["g", "google"],
    search_url: "https://www.google.com/search?q={searchTerms}",
    home_url: "https://www.google.com/",
    domain: "www.google.com",
    suggestions: null,
    enabled: true,
  },
  {
    id: "duckduckgo",
    name: "DuckDuckGo",
    keywords: ["d", "ddg"],
    search_url: "https://duckduckgo.com/?q={searchTerms}",
    home_url: "https://duckduckgo.com/",
    domain: "duckduckgo.com",
    suggestions: null,
    enabled: true,
  },
];

const native = vi.hoisted(() => ({
  search: vi.fn(async (_query: string, _context: SearchContext) => true),
  settings: {} as Record<string, string>,
  profile: "00000000000000000000000701",
}));

vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    captionReplay: async () => {},
    downloadIndicatorRects: async () => false,
    airspaceCuts: async () => false,
    searchShortcutDefaults: async () => SHORTCUTS,
    faviconProbe: async () => true,
    settingGet: async (key: string) => native.settings[key] ?? null,
    settingSet: async (key: string, value: string) => {
      native.settings[key] = value;
      emitNativeEvent("uiCommand", `preference.${key}=${value}`);
      return { accepted: true, operation_id: null };
    },
    newtabSearchContext: async () => ({
      window_id: "window",
      profile_id: native.profile,
      space_id: "space",
      session_id: "newtab:tab:1",
      request_id: "",
    }),
    newtabSearch: native.search,
    newtabRun: async () => ({ accepted: true, operation_id: null }),
    newtabCancel: async () => true,
    blockerStats: async () => ({
      status: "ok" as const,
      data: { today: 285, last7Days: 1420, days: [200, 210, 190, 220, 180, 135, 285] },
    }),
    weatherGetCurrent: async () => ({
      snapshot: {
        temperatureC: 26,
        apparentTemperatureC: 29,
        humidityPct: 78,
        windSpeedKmh: 14,
        cloudCoverPct: 82,
        weatherCode: 95,
        atmosphere: "thunderstorm" as const,
        labelEn: "Thunderstorm",
        labelId: "Badai petir",
        stale: false,
        isDay: true,
        fetchedAtUnix: 1735640000,
        attribution: "Open-Meteo (CC-BY-4.0)",
        location: {
          name: "East Jakarta",
          latitude: -6.225,
          longitude: 106.9,
          country: "Indonesia",
          countryCode: "ID",
          admin1: "Jakarta",
          timezone: "Asia/Jakarta",
        },
      },
      error: null,
    }),
  });
});

vi.mock("$domain/tabs", () => ({
  tabs: { profile: () => ({ id: native.profile, name: "Alex", kind: "default" }) },
}));

await Promise.all([loadNewTab(), loadNewTabSearch()]);

beforeEach(async () => {
  native.settings = {
    "ui.surface-style": "default",
    "ui.newtab-weather-enabled": "true",
    "ui.newtab-weather-glass": "liquid",
    "ui.newtab-weather-location": JSON.stringify({
      name: "East Jakarta",
      latitude: -6.225,
      longitude: 106.9,
      country: "Indonesia",
      admin1: "Jakarta",
    }),
  };
  native.search.mockClear();
  await page.viewport(1280, 820);
});

afterEach(() => {
  preferences.dispose();
  delete document.documentElement.dataset.surface;
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.reduceMotion;
});

async function mountNewTab() {
  await preferences.init();
  const screen = await render(NewTabLook, { ontasks: () => {} });
  screen.container.style.cssText = "inline-size:1200px;block-size:780px;";
  return screen;
}

test("default surface-style applies Clear Liquid Glass and Snell lens strictly to the 3 hero elements without leaking to chrome", async () => {
  const screen = await mountNewTab();

  // Global surface-style remains default (no data-surface leak onto :root).
  expect(document.documentElement.dataset.surface).toBeUndefined();

  await expect
    .poll(() => screen.container.querySelector<HTMLElement>(".newtab .page"))
    .not.toBeNull();
  const pageCanvas = screen.container.querySelector<HTMLElement>(".newtab .page")!;
  const field = screen.container.querySelector<HTMLElement>(".newtab .field")!;
  const weather = screen.container.querySelector<HTMLElement>(".newtab .weather-pill")!;
  const figure = screen.container.querySelector<HTMLElement>(".newtab .figure")!;
  const sidebar = screen.container.querySelector<HTMLElement>(".browser-sidebar")!;
  const control = screen.container.querySelector<HTMLElement>(".newtab .control")!;

  // Wallpaper canvas renders full-bleed behind the floating search capsule (no notch cutout).
  expect(pageCanvas.style.clipPath).toBe("");

  // All 3 hero elements have Clear Liquid Glass + isolation + active Snell lens by default.
  for (const el of [field, weather, figure]) {
    expect(el.dataset.heroGlass).toBe("true");
    expect(getComputedStyle(el).isolation).toBe("isolate");
    await expect.poll(() => el.dataset.lgActive).toBe("true");
    expect(el.querySelector(".lg-refract")).not.toBeNull();
  }

  // Zero leak onto sidebar or top-right control in default surface-style.
  expect(sidebar.dataset.heroGlass).toBeUndefined();
  expect(sidebar.dataset.lgActive).toBeUndefined();
  expect(control.dataset.heroGlass).toBeUndefined();
  expect(control.dataset.lgActive).toBeUndefined();

  // Clicking Weather Pill opens the Clear Liquid Glass Weather Detail Popover by default.
  await weather.click();
  await expect
    .poll(() => screen.container.querySelector<HTMLElement>(".weather-popover"))
    .not.toBeNull();
  const popover = screen.container.querySelector<HTMLElement>(".weather-popover")!;
  expect(popover.dataset.heroGlass).toBe("true");
  expect(getComputedStyle(popover).backdropFilter).not.toBe("none");
});

test("autocomplete sheet and engine menu render Clear Liquid Glass by default with debounced Snell lens and refraction opt-out", async () => {
  const screen = await mountNewTab();
  const input = screen.getByRole("combobox");
  await input.fill("git");
  await vi.waitFor(() => expect(native.search).toHaveBeenCalled());
  const context = native.search.mock.calls.at(-1)![1];
  const results: SearchResult[] = [
    {
      kind: "search",
      title: "github.com",
      detail: "Google",
      icon: null,
      action: { type: "OpenUrl", url: "https://github.com" },
    },
    {
      kind: "suggestion",
      title: "github actions",
      detail: "",
      icon: null,
      action: { type: "OpenUrl", url: "https://www.google.com/search?q=github+actions" },
    },
  ];
  emitNativeEvent("searchChanged", {
    context,
    query: "git",
    completion: null,
    pending: false,
    results,
  });

  await expect.element(screen.getByRole("option", { name: /github actions/u })).toBeVisible();
  const sheet = screen.container.querySelector<HTMLElement>(".dock .sheet")!;
  expect(sheet.dataset.heroGlass).toBe("true");
  expect(getComputedStyle(sheet).isolation).toBe("isolate");
  // Debounced Snell lens activates cleanly once height settles (~120ms).
  await expect.poll(() => sheet.dataset.lgActive, { timeout: 2000 }).toBe("true");

  // Engine picker menu renders with Clear Liquid Glass in default surface-style.
  await screen.getByRole("button", { name: "Search engine and shortcuts" }).click();
  const menu = page.getByRole("menu");
  await expect.element(menu).toBeVisible();
  expect(menu.element().classList.contains("engine-menu")).toBe(true);
  expect(getComputedStyle(menu.element()).backdropFilter).not.toBe("none");
  await userEvent.keyboard("{Escape}");

  // Respecting ui.newtab-weather-glass="minimal" turns off Snell lens only on the weather pill.
  emitNativeEvent("uiCommand", "preference.ui.newtab-weather-glass=minimal");
  const weather = screen.container.querySelector<HTMLElement>(".newtab .weather-pill")!;
  const field = screen.container.querySelector<HTMLElement>(".newtab .field")!;
  const figure = screen.container.querySelector<HTMLElement>(".newtab .figure")!;
  await expect.poll(() => weather.dataset.lgActive).toBeUndefined();
  expect(field.dataset.lgActive).toBe("true");
  expect(figure.dataset.lgActive).toBe("true");

  // Disabling ui.glass-refraction tears down Snell lenses cleanly across all hero surfaces.
  emitNativeEvent("uiCommand", "preference.ui.glass-refraction=false");
  await expect.poll(() => field.dataset.lgActive).toBeUndefined();
  await expect.poll(() => figure.dataset.lgActive).toBeUndefined();
  await expect.poll(() => sheet.dataset.lgActive).toBeUndefined();

  // Re-enabling refraction then enabling ui.reduce-motion also cleanly disables Snell lenses.
  emitNativeEvent("uiCommand", "preference.ui.glass-refraction=true");
  await expect.poll(() => field.dataset.lgActive).toBe("true");
  emitNativeEvent("uiCommand", "preference.ui.reduce-motion=true");
  await expect.poll(() => field.dataset.lgActive).toBeUndefined();
  await expect.poll(() => figure.dataset.lgActive).toBeUndefined();
  await expect.poll(() => sheet.dataset.lgActive).toBeUndefined();
});
