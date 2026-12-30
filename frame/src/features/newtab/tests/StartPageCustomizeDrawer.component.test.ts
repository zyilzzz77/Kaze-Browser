import { afterEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import "$styles/global.css";
import { preferences } from "$domain/preferences";
import StartPageCustomizeDrawer from "../components/StartPageCustomizeDrawer.svelte";
import type { StartPagePreview } from "../lib/weather";

const native = vi.hoisted(() => ({
  settings: {} as Record<string, string>,
  bingCalls: 0,
  searchAllCalls: 0,
  setCalls: [] as Array<[string, string]>,
}));

vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    airspaceCuts: async () => false,
    searchShortcutDefaults: async () => [],
    settingGet: async (key: string) => native.settings[key] ?? null,
    settingSet: async (key: string, value: string) => {
      native.setCalls.push([key, value]);
      native.settings[key] = value;
      return { accepted: true, operation_id: null };
    },
    startpageListThemes: async () => [
      {
        id: "midnight-clouds",
        name: "Midnight Clouds",
        source: "builtin",
        author: "Zephium",
        description: null,
        scene: "auto",
        backgroundKind: "sky",
        gradientStops: ["#0a1e36", "#162d4d"],
        gradientAngleDeg: 180,
        accentHex: "#7fb3f5",
        fgHex: "#f4f4f6",
        addonPackId: null,
        addonAssetFile: null,
        addonAssetIsGif: false,
        scrim: { dimPct: 0, blurPx: 0, vignettePct: 0 },
        weatherAtmosphere: false,
        removable: false,
      },
      {
        id: "deep-space",
        name: "Deep Space",
        source: "builtin",
        author: "Zephium",
        description: null,
        scene: "night",
        backgroundKind: "gradient",
        gradientStops: ["#070914", "#1b1c36"],
        gradientAngleDeg: 150,
        accentHex: "#9da8ff",
        fgHex: "#f0f2ff",
        addonPackId: null,
        addonAssetFile: null,
        addonAssetIsGif: false,
        scrim: { dimPct: 0, blurPx: 0, vignettePct: 25 },
        weatherAtmosphere: false,
        removable: false,
      },
    ],
    startpageCatalogQuery: async () => ({
      items: [],
      total: 844,
      page: 0,
      hasMore: false,
    }),
    startpageGalleryBing: async () => {
      native.bingCalls += 1;
      return { items: [], total: 0, page: 1, hasMore: false, error: null };
    },
    startpageGallerySearchAll: async () => {
      native.searchAllCalls += 1;
      return {
        items: [
          {
            id: "aj-kyoto-andon",
            title: "Kyoto Andon Night",
            source: "anime_japan",
            mediaKind: "image",
            thumbUrl:
              "https://raw.githubusercontent.com/devgtv/omarchy-japan-night-theme/ec537318c944e4931f187cf1b8ad1448cb1ff994/.github/previews/kyoto-andon.jpg",
            localBgId: null,
            applyRef:
              "https://raw.githubusercontent.com/devgtv/omarchy-japan-night-theme/ec537318c944e4931f187cf1b8ad1448cb1ff994/.variants/japan-night-kyoto-andon/backgrounds/kyoto-andon.jpg",
            attribution: "devgtv/omarchy-japan-night-theme",
            sourceUrl: "https://github.com/devgtv/omarchy-japan-night-theme",
            license: "Community (GitHub)",
            sizeBytes: 2259746,
            resolution: "3840x2160",
            copyright: null,
          },
        ],
        total: 1,
        page: 0,
        hasMore: false,
        sourceCounts: {
          all: 1,
          local: 0,
          animeJapan: 1,
          webp: 0,
          gif: 0,
          bing: 0,
          wallhaven: 0,
        },
        sourceWarnings: [
          {
            source: "bing",
            message: "Couldn't reach Bing Daily right now. Check your connection or try again.",
          },
        ],
      };
    },
    startpageGalleryCacheThumb: async () => ({ ok: false, thumbKey: null, tooLarge: false }),
  });
});

afterEach(() => {
  preferences.dispose();
  native.settings = {};
  native.bingCalls = 0;
  native.searchAllCalls = 0;
  native.setCalls = [];
});

test("lazy-loads Gallery, scopes Bing errors to Gallery, previews without saving, and exposes Layout & Weather Glass tabs", async () => {
  await preferences.init();
  let currentPreview: StartPagePreview = null;
  const screen = await render(StartPageCustomizeDrawer, {
    preview: currentPreview,
    onpreview: (next: StartPagePreview) => {
      currentPreview = next;
      void screen.rerender({
        preview: next,
        onpreview: (n: StartPagePreview) => {
          currentPreview = n;
        },
        onclose: () => {},
        onthemechange: () => {},
        onweatherlocation: () => {},
      });
    },
    onclose: () => {},
    onthemechange: () => {},
    onweatherlocation: () => {},
  });

  // 1. Themes tab MUST NOT fetch Bing or Gallery APIs on mount
  await expect.element(screen.getByText("Deep Space")).toBeVisible();
  expect(native.bingCalls).toBe(0);
  expect(native.searchAllCalls).toBe(0);

  // 2. Clicking a theme enters Preview Mode with 0 preference writes
  await screen.getByRole("button", { name: "Deep Space" }).click();
  expect((currentPreview as StartPagePreview)?.kind).toBe("theme");
  expect(native.setCalls).toHaveLength(0);
  await expect.element(screen.getByRole("button", { name: "Apply" })).toBeVisible();
  await expect.element(screen.getByRole("button", { name: "Cancel" })).toBeVisible();

  // 3. Switching to Gallery lazily runs unified search, renders compact single-row
  //    [Search] [Category] [Upload] toolbar without clipping, & scopes Bing warning to Gallery only
  await screen.getByRole("tab", { name: "Gallery" }).click();
  await expect.poll(() => native.searchAllCalls).toBe(1);
  await expect.element(screen.getByText("Kyoto Andon Night")).toBeVisible();
  await expect.element(screen.getByText(/Couldn't reach Bing Daily/u)).toBeVisible();
  await expect.element(screen.getByRole("button", { name: "Retry" })).toBeVisible();

  const categoryTrigger = screen.getByRole("button", { name: "Source" });
  const uploadButton = screen.getByRole("button", { name: "Upload" });
  await expect.element(categoryTrigger).toBeVisible();
  await expect.element(uploadButton).toBeVisible();
  const triggerRect = categoryTrigger.element().getBoundingClientRect();
  const uploadRect = uploadButton.element().getBoundingClientRect();
  expect(triggerRect.height).toBeGreaterThanOrEqual(28);
  expect(Math.abs(triggerRect.top - uploadRect.top)).toBeLessThanOrEqual(2);

  // Opening the category dropdown reveals full labels + counts and switches to Wallhaven
  await categoryTrigger.click();
  await expect.element(screen.getByRole("option", { name: /Wallhaven/u })).toBeVisible();
  await screen.getByRole("option", { name: /Wallhaven/u }).click();
  await expect.poll(() => native.searchAllCalls).toBe(2);
  await expect.element(screen.getByRole("button", { name: "Minimal" })).toBeVisible();

  // 4. Switching back to Themes hides the Gallery warning
  await screen.getByRole("tab", { name: "Themes" }).click();
  await expect.element(screen.getByText(/Couldn't reach Bing Daily/u)).not.toBeInTheDocument();

  // 5. Layout and Weather tabs expose hero text and Liquid Glass controls
  await screen.getByRole("tab", { name: "Layout" }).click();
  await expect.element(screen.getByRole("heading", { name: "Hero text" })).toBeVisible();

  await screen.getByRole("tab", { name: "Weather" }).click();
  await expect.element(screen.getByText("Liquid Glass")).toBeVisible();
});
