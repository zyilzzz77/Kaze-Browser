import { afterEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import { flushSync } from "svelte";
import "$styles/global.css";
import {
  commands,
  type ItemsState,
  type SidebarNodeView,
  type TabView,
} from "$shared/ipc/bindings";
import { emitNativeEvent } from "$shared/testing/native-events";
import { revision, spaceFixture, tabFixture } from "$shared/testing/fixtures";
import { tabs } from "$domain/tabs";
import TabList from "../components/TabList.svelte";
import { sidebarTree } from "../lib/sidebar-model";

vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  const ok = async () => ({ accepted: true, operation_id: null });
  return mockBindings({
    tabsUnsplit: ok,
    tabMenuPopup: async () => true,
    tabsBootstrap: async () => {},
    tabsActivate: ok,
    tabsClose: ok,
    tabsSetEssential: ok,
    tabSetMuted: ok,
    spacesMoveTab: ok,
    tabDragOver: async () => {},
    swipeRegion: async () => false,
  });
});

afterEach(() => {
  tabs.dispose();
  vi.clearAllMocks();
});

let sequence = 2000;
const TITLES = ["Sign in - Google", "YouTube", "GitHub", "News", "Mail"];

async function split(
  count: number,
  {
    axis = "x",
    active = "a",
    more = {},
  }: { axis?: "x" | "y"; active?: string; more?: Record<string, Partial<TabView>> } = {},
) {
  await page.viewport(900, 300);
  await tabs.init();
  const ids = ["a", "b", "c", "d", "e"].slice(0, count);
  const members = ids.map((id, index) =>
    tabFixture({
      id,
      title: TITLES[index]!,
      url: `https://${id}.example/`,
      split_group_id: "split",
      split_index: index,
      split_count: count,
      is_split_focused: id === active,
      ...more[id],
    }),
  );
  const all = [...members, tabFixture({ id: "z", title: "Alone" })];
  const nodes: SidebarNodeView[] = all.map((tab) => ({
    id: tab.id,
    parent_id: null,
    section: "today",
    kind: { type: "tab", tab_id: tab.id },
  }));
  const show = (current: string) => {
    const snapshot: ItemsState = {
      projection_revision: revision(++sequence),
      profile: null,
      spaces: [spaceFixture("home", "Home")],
      active_space_id: "home",
      nodes,
      tabs: all,
      active: current,
      split_group: { members: ids },
    };
    flushSync(() => emitNativeEvent("itemsChanged", snapshot));
  };
  show(active);
  const onSelect = vi.fn();
  const screen = await render(TabList, {
    entries: sidebarTree(nodes, all).today,
    section: "today",
    label: "Open tabs",
    splitting: false,
    axis,
    onSelect,
  });
  const group = screen.container.querySelector<HTMLElement>("li.split-group")!;
  const open = group.querySelector<HTMLButtonElement>(".pill-open")!;
  const panes = [...group.querySelectorAll<HTMLElement>(".pane")];
  return { screen, group, open, panes, onSelect, show };
}

/** The words a person sees: none that are only for a screen reader. */
const seen = (element: HTMLElement) => {
  const copy = element.cloneNode(true) as HTMLElement;
  for (const hidden of copy.querySelectorAll(".sr-only")) hidden.remove();
  return copy.textContent!.trim();
};

for (const [count, width] of [
  [2, 64],
  [3, 76],
] as const) {
  test(`a split of ${count} is one pill of marks in pane order, with no title`, async () => {
    const { screen, group, open, panes } = await split(count);
    expect(screen.container.querySelectorAll("li.split-group")).toHaveLength(1);
    // The other tab is the only full one left.
    expect(screen.container.querySelectorAll(".browse-tab")).toHaveLength(1);
    expect(seen(group)).toBe("");
    expect(group.getBoundingClientRect().width).toBe(width);
    expect(group.getBoundingClientRect().height).toBe(28);

    expect(panes.map((pane) => pane.dataset.zephiumTabId)).toEqual(["a", "b", "c"].slice(0, count));
    const lefts = panes.map((pane) => pane.getBoundingClientRect().left);
    for (let at = 1; at < lefts.length; at += 1) expect(lefts[at]! - lefts[at - 1]!).toBe(12);
    // All but the last make way for the one over them.
    expect(panes.map((pane) => pane.hasAttribute("data-covered"))).toEqual(
      panes.map((_, at) => at < count - 1),
    );
    expect(getComputedStyle(panes[0]!.querySelector(".mark")!).clipPath).toContain("path(");
    expect(getComputedStyle(panes.at(-1)!.querySelector(".mark")!).clipPath).toBe("none");

    const glyph = group.querySelector(".glyph svg")!.getBoundingClientRect();
    expect(glyph.left - panes.at(-1)!.getBoundingClientRect().right).toBeCloseTo(7, 0);

    const names = `Split view (${count}): ${TITLES.slice(0, count).join(" · ")}`;
    expect(open.getAttribute("aria-label")).toBe(names);
    expect(open.title).toBe(names);
    // What native looks up before it shows a page.
    for (const [at, pane] of panes.entries()) {
      expect(pane.dataset.zephiumTabUrl).toBe(`https://${pane.dataset.zephiumTabId}.example/`);
      expect(pane.dataset.zephiumProjectionRevision).toBeTruthy();
      expect(pane.querySelector("[data-zephium-tab-label]")!.textContent).toBe(TITLES[at]);
    }
  });
}

test("a pane without an icon, or loading, wears the plain glyph and moves nothing", async () => {
  const { group, panes } = await split(3, { more: { b: { icon: null, loading: true } } });
  expect(panes[1]!.querySelector(".favicon-fallback svg")).not.toBeNull();
  for (const pane of panes) expect(pane.getBoundingClientRect().width).toBe(16);
  expect(group.getBoundingClientRect().width).toBe(76);
});

test("more panes than fit are counted, and none loses what native looks up", async () => {
  const { group, panes } = await split(5);
  expect(panes).toHaveLength(4);
  expect(seen(group)).toBe("+1");
  expect(group.querySelectorAll("[data-zephium-tab-id]")).toHaveLength(5);
});

test("a mark goes to its pane; the rest of the pill opens the split and steps through it", async () => {
  const { open, panes, onSelect, show } = await split(3, { active: "b" });
  const picked = () => onSelect.mock.calls.at(-1)![0];
  panes[2]!.click();
  expect(picked()).toBe("c");
  open.click();
  expect(picked()).toBe("c");
  show("c");
  open.click();
  expect(picked()).toBe("a");
  // From another tab, back to the pane last worked in.
  show("z");
  expect(open.hasAttribute("aria-current")).toBe(false);
  open.click();
  expect(picked()).toBe("c");
});

test("under the pointer the split glyph gives way to Unsplit, at the same width", async () => {
  const { group } = await split(3);
  const close = group.querySelector<HTMLButtonElement>(".pill-close")!;
  const glyph = group.querySelector<HTMLElement>(".glyph")!;
  const before = group.getBoundingClientRect().width;
  expect(getComputedStyle(close).opacity).toBe("0");
  await userEvent.hover(group);
  await expect.poll(() => getComputedStyle(close).opacity).toBe("1");
  await expect.poll(() => getComputedStyle(glyph).opacity).toBe("0");
  expect(group.getBoundingClientRect().width).toBe(before);
  expect(close.getBoundingClientRect().left).toBe(glyph.getBoundingClientRect().left);
  const unsplit = vi.spyOn(commands, "tabsUnsplit");
  const closing = vi.spyOn(commands, "tabsClose");
  close.click();
  expect(unsplit).toHaveBeenCalledOnce();
  expect(closing).not.toHaveBeenCalled();
});

test("the menu and a middle press act on the pane whose mark they are on", async () => {
  const { panes } = await split(3);
  const menu = vi.spyOn(commands, "tabMenuPopup");
  const closing = vi.spyOn(commands, "tabsClose");
  panes[1]!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
  expect(menu.mock.calls[0]![0]).toBe("b");
  panes[2]!.dispatchEvent(new MouseEvent("auxclick", { bubbles: true, button: 1 }));
  expect(closing).toHaveBeenCalledExactlyOnceWith("c");
});

test("sound and a camera in use are still told", async () => {
  const { group } = await split(2, {
    more: {
      a: { audio: { muted: false, can_mute: true } },
      b: { capture: { navigation_id: "000000000000002a", camera: "active", microphone: "none" } },
    },
  });
  expect(group.querySelector(".pane [data-zephium-audio-control]")).not.toBeNull();
  expect(group.querySelector("[data-zephium-capture-control]")).not.toBeNull();
});

test("the sidebar keeps a split as its group of rows", async () => {
  const { screen, group } = await split(3, { axis: "y" });
  expect(screen.container.querySelector("[data-split-pill]")).toBeNull();
  const cells = [...group.querySelectorAll<HTMLElement>(".browse-tab")];
  expect(cells.map((cell) => cell.dataset.zephiumTabId)).toEqual(["a", "b", "c"]);
  for (const cell of cells) {
    expect(cell.dataset.split).toBe("3");
    expect(getComputedStyle(cell.querySelector(".tab-label")!).display).toBe("none");
    expect(cell.querySelector(".tab-close")).not.toBeNull();
  }
  const [first, second] = cells.map((cell) => cell.getBoundingClientRect());
  expect(first!.width).toBeCloseTo(second!.width, 0);
  expect(first!.top).toBe(second!.top);
});
