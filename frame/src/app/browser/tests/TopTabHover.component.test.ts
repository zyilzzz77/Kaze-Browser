import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { SidebarNodeView, TabView } from "$shared/ipc/bindings";
import { revision, spaceFixture, tabFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";

// Tabs share the strip's room, and the strip is as wide as its titles ask for.
// A tab that asks for more under the pointer moves its neighbours, which can
// put another tab under the pointer, which moves them back, on every frame.

const settings = vi.hoisted(() => ({ close: null as string | null }));
vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    captionReplay: async () => {},
    downloadIndicatorRects: async () => false,
    prismPickerTab: async () => true,
    airspaceCuts: async () => false,
    pagePermissionCardHost: async () => {},
    settingGet: async (key: string) => (key === "tabs.close-button" ? settings.close : null),
    searchShortcutDefaults: async () => [],
    tabsBootstrap: async () => {},
    sidebarSetHidden: async () => {},
    sidebarPeek: async () => {},
    sidebarSetWidth: async () => {},
  });
});

import { preferences } from "$domain/preferences";
import { surface } from "$domain/surface";
import { tabs } from "$domain/tabs";
import { uiCommands } from "$domain/ui-commands";
import Shell from "../Shell.svelte";

const web = (id: string, title: string, more: Partial<TabView> = {}) =>
  tabFixture({ id, title, url: `https://${id}.example/`, ...more });
const mixed = [
  web("name", "Haqqi AnnaZili | IT"),
  web("long", "zzz (@hjygyzz) • Instagram photos and videos"),
  web("new", "New Tab", { url: null }),
];

let shown = 9_000;
function show(list: TabView[], active: string, split: string[] = []) {
  const nodes: SidebarNodeView[] = list.map((tab) => ({
    id: tab.id,
    parent_id: null,
    section: "today",
    kind: { type: "tab", tab_id: tab.id },
  }));
  emitNativeEvent("itemsChanged", {
    projection_revision: revision((shown += 1)),
    profile: { id: "profile", name: "Personal", kind: "default" },
    spaces: [spaceFixture("space", "Space")],
    active_space_id: "space",
    nodes,
    tabs: list,
    active,
    split_group: split.length ? { members: split } : null,
  });
}

const row = (id: string) =>
  document.querySelector<HTMLElement>(`.browse-tab[data-zephium-tab-id="${id}"]`)!;
const frame = () => new Promise(requestAnimationFrame);

async function open(
  list: TabView[],
  active: string,
  { split = [], layout = "horizontal" }: { split?: string[]; layout?: string } = {},
) {
  await preferences.init();
  await surface.init();
  await tabs.init();
  show(list, active, split);
  await render(Shell);
  emitNativeEvent("uiCommand", `preference.ui.tab-layout=${layout}`);
  await expect
    .poll(() => document.querySelector(".top-tabs-scroll") !== null)
    .toBe(layout === "horizontal");
  await expect.poll(() => list.every((tab) => row(tab.id))).toBe(true);
  await away();
}

/** Where everything in the strip stands, to the last fraction of a pixel. */
const standing = () =>
  JSON.stringify(
    [...document.querySelectorAll(".browse-tab, .split-group, .top-new-tab")].map((element) => {
      const { left, width } = element.getBoundingClientRect();
      return [element.getAttribute("data-zephium-tab-id") ?? element.className, left, width];
    }),
  );

async function away() {
  await userEvent.hover(document.body, { position: { x: 640, y: 690 }, force: true });
  await frame();
}

/** Every place things stood in while the pointer rested on a tab. */
async function rest(tab: HTMLElement, x: number) {
  await userEvent.hover(tab, { position: { x, y: 14 }, force: true });
  const seen = new Set<string>();
  for (let at = 0; at < 20; at += 1) {
    await frame();
    seen.add(standing());
  }
  return [...seen];
}

beforeEach(async () => {
  settings.close = null;
  await page.viewport(1280, 700);
});
afterEach(() => {
  document.documentElement.dir = "ltr";
  uiCommands.dispose();
  preferences.dispose();
  surface.dispose();
  tabs.dispose();
});

test.each([
  ["on hover", null, "ltr"],
  ["on hover, right to left", null, "rtl"],
  ["always", "always", "ltr"],
])("nothing in the strip moves under the pointer, close buttons %s", async (_, close, dir) => {
  settings.close = close;
  document.documentElement.dir = dir;
  await open(mixed, "new");
  const still = standing();
  for (const { id } of mixed) {
    const { width } = row(id).getBoundingClientRect();
    for (const x of [1, 4, 8, width / 2, width - 4, width - 1]) {
      expect(await rest(row(id), x), `${id} at ${x}`).toEqual([still]);
    }
    await away();
    expect(standing()).toBe(still);
  }
});

test("a split pill and its neighbours stand still as well", async () => {
  const members = ["a", "b"];
  const cell = (id: string, index: number) =>
    web(id, `Pane ${id}`, {
      split_group_id: "split:a:b",
      split_index: index,
      split_count: 2,
      is_split_focused: index === 0,
    });
  const list = [web("before", "Docs"), cell("a", 0), cell("b", 1), web("after", "Mail")];
  await open(list, "a", { split: members });
  const still = standing();
  for (const { id } of list) {
    const { width } = row(id).getBoundingClientRect();
    for (const x of [2, width / 2, width - 2])
      expect(await rest(row(id), x), `${id} at ${x}`).toEqual([still]);
  }
});

test("the keyboard's focus moves nothing either", async () => {
  await open(mixed, "long");
  const still = standing();
  for (const { id } of mixed) {
    row(id).querySelector<HTMLElement>(".tab-open")!.focus();
    await frame();
    expect(standing(), id).toBe(still);
  }
});

/** How far the title may still be seen, from its own start. */
function visible(tab: HTMLElement) {
  const label = tab.querySelector<HTMLElement>(".tab-label")!;
  const style = getComputedStyle(label);
  const box = label.getBoundingClientRect();
  // Unset it is as wide as the title; else it says how much less.
  const cut = /([\d.]+)px/.exec(style.maskSize)?.[1] ?? "0";
  const width = Math.max(0, box.width - Number(cut));
  const rtl = style.direction === "rtl";
  expect(style.maskRepeat).toBe("no-repeat");
  expect(style.maskPosition.split(" ")[0]).toBe(rtl ? "100%" : "0%");
  return rtl
    ? { left: box.right - width, right: box.right }
    : { left: box.left, right: box.left + width };
}

test.each([
  ["horizontal", "ltr"],
  ["horizontal", "rtl"],
  ["vertical", "ltr"],
  ["vertical", "rtl"],
])("a %s tab's title ends before its close button and marks, %s", async (layout, dir) => {
  document.documentElement.dir = dir;
  const long = "A title long enough to run past the end of any tab there is";
  const marked = web("marked", long, {
    audio: { muted: false, can_mute: true },
    capture: { navigation_id: "000000000000002a", camera: "active", microphone: "none" },
  });
  // Enough of them that each is as narrow as a tab gets.
  const list = [
    marked,
    ...Array.from({ length: layout === "horizontal" ? 14 : 3 }, (_, at) => web(`t${at}`, long)),
  ];
  await open(list, "t1", { layout });
  if (layout === "horizontal")
    await expect.poll(() => row("t0").getBoundingClientRect().width).toBeCloseTo(92, 0);
  for (const id of ["marked", "t0", "t1"]) {
    const tab = row(id);
    const whole = tab.querySelector(".tab-label")!.getBoundingClientRect();
    await userEvent.hover(tab, { position: { x: 12, y: 14 }, force: true });
    await frame();
    const text = visible(tab);
    const close = tab.querySelector(".tab-close")!.getBoundingClientRect();
    const [ends, starts] = dir === "rtl" ? [-text.left, -close.right] : [text.right, close.left];
    expect(ends, `${id} close`).toBeLessThanOrEqual(starts + 0.5);
    // Something of it is left to read, also in the narrowest tab.
    if (id !== "marked") expect(text.right - text.left).toBeGreaterThan(26);
    for (const mark of tab.querySelectorAll(".tab-status, .favicon")) {
      const { left, right, width } = mark.getBoundingClientRect();
      if (width > 0 && text.right > text.left)
        expect(right <= text.left + 0.5 || left >= text.right - 0.5, `${id} mark`).toBe(true);
    }
    // The room is the title's own again once the pointer is gone.
    expect(tab.querySelector(".tab-label")!.getBoundingClientRect().width).toBe(whole.width);
  }
});
