import "$styles/global.css";
import "$styles/browser.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { cleanup, render } from "vitest-browser-svelte";
import * as sidebar from "$session/sidebar-mode.svelte";
import { preferences } from "$domain/preferences";
import { tabs } from "$domain/tabs";
import { emitNativeEvent } from "$shared/testing/native-events";
import { revision, spaceFixture, tabFixture } from "$shared/testing/fixtures";
import SidebarHost from "./SidebarHost.svelte";

vi.mock("$shared/platform", () => ({ IS_WINDOWS: true, IS_MAC: false }));
vi.mock("$shared/lib/motion", async (original) => ({
  ...(await original<typeof import("$shared/lib/motion")>()),
  duration: () => 120,
  reducedMotion: () => false,
}));

const native = vi.hoisted(() => ({
  settings: {} as Record<string, string>,
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    settingGet: async (key: string) => native.settings[key] ?? null,
    sidebarPeek: async () => {},
    sidebarSetWidth: async () => {},
    sidebarSetHidden: async () => {},
    sidebarResize: async () => false,
    tabsBootstrap: async () => {},
  });
});

beforeEach(async () => {
  native.settings = {
    "ui.surface-style": "default",
    "ui.glass-refraction": "true",
    "ui.reduce-motion": "false",
  };
  document.documentElement.dataset.material = "acrylic";
  await preferences.init();
  await tabs.init();
});

afterEach(async () => {
  await cleanup();
  tabs.dispose();
  preferences.dispose();
  delete document.documentElement.dataset.material;
  delete document.documentElement.dataset.surface;
  delete document.documentElement.dataset.reduceMotion;
});

let rev = 1;

function emitActiveTab(url: string | null) {
  const nextRev = revision(++rev);
  const tab = tabFixture({
    id: "tab-1",
    url,
    title: url ? "Example" : "New Tab",
    loading: false,
    projection_revision: nextRev,
  });
  emitNativeEvent("itemsChanged", {
    profile: { id: "00000000000000000000000801", name: "Personal", kind: "default" },
    spaces: [spaceFixture("space-1", "Work")],
    active_space_id: "space-1",
    nodes: [],
    split_group: null,
    projection_revision: nextRev,
    tabs: [tab],
    active: tab.id,
  });
}

const edge = (near: boolean, over: boolean) =>
  window.dispatchEvent(new CustomEvent("zephium:sidebar-edge", { detail: { near, over } }));

test("docked Left Sidebar uses default Clear Liquid Glass without Snell overhead or global surface leak", async () => {
  emitActiveTab(null);
  await sidebar.init("default");
  const screen = await render(SidebarHost);
  screen.container.style.cssText = "inline-size:1200px;block-size:780px;";
  const aside = document.querySelector<HTMLElement>(".browser-sidebar")!;

  expect(document.documentElement.dataset.surface).toBeUndefined();
  expect(aside.dataset.heroGlass).toBe("true");
  expect(aside.dataset.hidden).toBeUndefined();
  expect(getComputedStyle(aside).isolation).toBe("isolate");
  expect(getComputedStyle(aside).boxShadow).not.toBe("none");
  expect(aside.dataset.lgActive).toBeUndefined();
  expect(aside.style.opacity).toBe("");

  // Favicons inside Clear Liquid Glass keep 100% original brightness & color (never dimmed/desaturated).
  const cs = getComputedStyle(aside);
  expect(cs.getPropertyValue("--favicon-rest-opacity").trim()).toBe("1");
  expect(cs.getPropertyValue("--favicon-rest-saturation").trim()).toBe("1");

  const plate = document.createElement("span");
  plate.className = "favicon-plate";
  aside.appendChild(plate);
  const plateStyle = getComputedStyle(plate);
  expect(plateStyle.opacity).toBe("1");
  expect(plateStyle.filter).not.toContain("drop-shadow");
  plate.remove();
});

test("auto-hide Left Sidebar activates half-res Snell lens over New Tab, skips opacity on glass shell, and disables lens over external WebView2 or opt-out", async () => {
  emitActiveTab(null);
  await sidebar.init("hidden");
  const screen = await render(SidebarHost);
  screen.container.style.cssText = "inline-size:1200px;block-size:780px;";
  const aside = document.querySelector<HTMLElement>(".browser-sidebar")!;

  // Collapsed/hidden: 0% idle lens work and resting card hides shadow/rim slivers.
  expect(aside.dataset.hidden).toBe("true");
  expect(aside.dataset.peek).toBeUndefined();
  expect(aside.dataset.cardResting).toBe("true");
  expect(getComputedStyle(aside).visibility).toBe("hidden");
  expect(getComputedStyle(aside).boxShadow).toBe("none");
  expect(aside.dataset.lgActive).toBeUndefined();

  // State A: peeking over New Tab activates Clear Liquid Glass + debounced Snell lens.
  edge(true, true);
  await expect.poll(() => aside.dataset.peek).toBe("true");
  expect(aside.dataset.cardResting).toBeUndefined();
  expect(getComputedStyle(aside).visibility).toBe("visible");
  // Anti-blink: opacity is NEVER animated on the glass shell itself, only on inner children via custom property.
  expect(aside.style.opacity).toBe("");
  expect(aside.style.getPropertyValue("--sidebar-card-opacity")).not.toBe("");
  await expect.poll(() => aside.dataset.lgActive, { timeout: 2000 }).toBe("true");
  const refract = aside.querySelector<HTMLElement>(".lg-refract")!;
  expect(refract).not.toBeNull();
  expect(getComputedStyle(refract).pointerEvents).toBe("none");

  // Opt-out via ui.glass-refraction=false tears down Snell lens cleanly.
  emitNativeEvent("uiCommand", "preference.ui.glass-refraction=false");
  await expect.poll(() => aside.dataset.lgActive).toBeUndefined();
  emitNativeEvent("uiCommand", "preference.ui.glass-refraction=true");
  await expect.poll(() => aside.dataset.lgActive, { timeout: 2000 }).toBe("true");

  // Opt-out via ui.reduce-motion=true also disables Snell lens cleanly.
  emitNativeEvent("uiCommand", "preference.ui.reduce-motion=true");
  await expect.poll(() => aside.dataset.lgActive).toBeUndefined();
  emitNativeEvent("uiCommand", "preference.ui.reduce-motion=false");
  await expect.poll(() => aside.dataset.lgActive, { timeout: 2000 }).toBe("true");

  // State B: switching to an external web page disables Snell lens & DOM blur while keeping opaque menu policy + clear rim.
  emitActiveTab("https://example.com");
  await expect.poll(() => aside.dataset.overPage).toBe("true");
  expect(aside.dataset.menuMaterial).toBe("opaque");
  await expect.poll(() => aside.dataset.lgActive).toBeUndefined();
  expect(getComputedStyle(aside).backdropFilter).toBe("none");
  expect(getComputedStyle(aside).boxShadow).not.toBe("none");
});
