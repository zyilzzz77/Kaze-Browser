import "$styles/global.css";
import { afterEach, beforeAll, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { commands as testCommands, page, userEvent } from "vitest/browser";
import { emitNativeEvent } from "$shared/testing/native-events";
import { tabFixture, revision, spaceFixture } from "$shared/testing/fixtures";
import { tabs } from "$domain/tabs";
import { preferences } from "$domain/preferences";
import { surface } from "$domain/surface";
import { uiCommands } from "$domain/ui-commands";
import Shell from "../Shell.svelte";

const native = vi.hoisted(() => ({
  back: vi.fn(async () => {}),
  forward: vi.fn(async () => {}),
  reload: vi.fn(async () => {}),
  history: vi.fn(async () => {}),
}));

// Windows: the toolbar must leave room for the native caption buttons.
vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("../WorkWorkspace.svelte", async () => await import("./StageStub.svelte"));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    addressComplete: async () => ({ status: "ok" as const, data: null }),
    captionReplay: async () => {},
    downloadIndicatorRects: async () => false,
    prismPickerTab: async () => true,
    airspaceCuts: async () => false,
    pagePermissionCardHost: async () => {},
    settingGet: async () => null,
    searchShortcutDefaults: async () => [],
    runCommand: async (id) => {
      emitNativeEvent("uiCommand", id);
      return { accepted: true, operation_id: null };
    },
    tabsBootstrap: async () => {},
    tabsBack: native.back as never,
    tabsForward: native.forward as never,
    tabsReload: native.reload as never,
    historyMenuPopup: native.history as never,
    sidebarSetHidden: async () => {},
  });
});

/** What the window was asked to do by the drag script Tauri ships. */
const windowCommands = vi.fn<(command: string) => void>();

beforeAll(async () => {
  const dragScript = await testCommands.readFile("../vendor/tauri/src/window/scripts/drag.js");
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: windowCommands });
  const script = document.createElement("script");
  script.textContent = dragScript.replace("__TEMPLATE_os_name__", JSON.stringify("windows"));
  document.head.append(script);
});

/** Presses at a point as the pointer would; answers what the window did. */
function pressAt(x: number, y: number, detail = 1): string | undefined {
  windowCommands.mockClear();
  document.elementFromPoint(x, y)?.dispatchEvent(
    new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
      composed: true,
      button: 0,
      detail,
      clientX: x,
      clientY: y,
    }),
  );
  return windowCommands.mock.calls[0]?.[0];
}

const DRAG = "plugin:window|start_dragging";
const TOGGLE_MAXIMIZE = "plugin:window|internal_toggle_maximize";

/** The unbroken stretches of a row, in pixels, that move the window. */
function dragStretches(row: Element, upTo: number): number[] {
  const rect = row.getBoundingClientRect();
  const y = rect.top + rect.height / 2;
  const stretches: number[] = [];
  let run = 0;
  for (let x = Math.ceil(rect.left); x < upTo; x += 1) {
    if (pressAt(x, y) === DRAG) run += 1;
    else if (run > 0) {
      stretches.push(run);
      run = 0;
    }
  }
  if (run > 0) stretches.push(run);
  return stretches;
}

afterEach(() => {
  uiCommands.dispose();
  preferences.dispose();
  surface.dispose();
  tabs.dispose();
  vi.clearAllMocks();
});

type Box = { name: string; left: number; right: number; top: number; bottom: number };

function box(name: string, element: Element | null | undefined): Box | null {
  if (!element) return null;
  const rect = element.getBoundingClientRect();
  if (rect.width === 0 || rect.height === 0) return null;
  return { name, left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom };
}

/** The toolbar's controls left to right, as they are actually laid out. */
function toolbarRow(container: HTMLElement): Box[] {
  const q = (selector: string) => container.querySelector(selector);
  return [
    box("space", q(".toolbar-left .space-chip")),
    box("modes", q(".top-modes")),
    box("back", q(".top-nav button:nth-of-type(1)")),
    box("forward", q(".top-nav button:nth-of-type(2)")),
    box("reload", q(".top-nav button:nth-of-type(3)")),
    box("address", q(".toolbar-center .address-field")),
    box("extensions", q(".top-extensions")),
    box("downloads", q(".top-downloads .downloads-menu-trigger")),
    box("bookmarks", q(".top-bookmarks")),
    box("account", q(".toolbar-right .account-anchor")),
    box("caption", q(".caption-reserve")),
  ].filter((entry): entry is Box => entry !== null);
}

async function showTopBar(spaceName: string) {
  await preferences.init();
  await surface.init();
  await tabs.init();
  const tab = tabFixture({ url: "https://gemini.google.com/app/some/long/path?q=1" });
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(71),
    profile: { id: "profile", name: "Personal", kind: "default" },
    spaces: [spaceFixture("space", spaceName)],
    active_space_id: "space",
    nodes: [],
    tabs: [tab],
    active: tab.id,
    split_group: null,
  });
  const screen = await render(Shell);
  emitNativeEvent("uiCommand", "preference.ui.tab-layout=horizontal");
  await expect.poll(() => screen.container.querySelector(".top-toolbar")).not.toBeNull();
  await expect
    .poll(() => screen.container.querySelector(".toolbar-right .account-anchor"))
    .not.toBeNull();
  return screen;
}

const WIDTHS = [480, 500, 544, 599, 600, 619, 620, 640, 680, 760, 900, 1024, 1280, 1920];

test("top bar controls never overlap one another or the caption buttons at any width", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("A Space with a rather long descriptive name");
  for (const width of WIDTHS) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const row = toolbarRow(screen.container);
    const names = row.map((entry) => entry.name);
    // The controls that must always be reachable stay on screen.
    for (const required of ["space", "back", "forward", "reload", "address", "account"]) {
      expect(names, `${required} at ${width}px`).toContain(required);
    }
    // Reachable at every width the window itself allows.
    if (width >= 544) expect(names, `downloads at ${width}px`).toContain("downloads");
    expect(names, `caption reserve at ${width}px`).toContain("caption");
    for (let index = 1; index < row.length; index += 1) {
      const before = row[index - 1]!;
      const after = row[index]!;
      expect(
        before.right,
        `${before.name} overlaps ${after.name} at ${width}px`,
      ).toBeLessThanOrEqual(after.left + 1);
    }
    const last = row[row.length - 1]!;
    expect(last.right, `row overflows the window at ${width}px`).toBeLessThanOrEqual(width + 1);
    expect(row[0]!.left, `row starts off screen at ${width}px`).toBeGreaterThanOrEqual(0);
    // The address keeps a usable floor.
    const address = row.find((entry) => entry.name === "address")!;
    expect(address.right - address.left, `address width at ${width}px`).toBeGreaterThanOrEqual(
      width < 600 ? 111 : 139,
    );
  }
});

test("back, forward and reload stand right after the mode switch, on its midline", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  for (const width of [680, 720, 960, 1280, 1920]) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const row = toolbarRow(screen.container);
    const at = (name: string) => row.find((entry) => entry.name === name)!;
    const middle = (name: string) => (at(name).top + at(name).bottom) / 2;
    const gap = at("back").left - at("modes").right;
    expect(gap, `mode to nav at ${width}px`).toBeGreaterThanOrEqual(4);
    expect(gap, `mode to nav at ${width}px`).toBeLessThanOrEqual(12);
    expect(at("forward").left - at("back").right, `nav gap at ${width}px`).toBeLessThanOrEqual(4);
    expect(at("reload").left - at("forward").right).toBeLessThanOrEqual(4);
    for (const name of ["back", "forward", "reload"]) {
      expect(at(name).right - at(name).left, `${name} at ${width}px`).toBe(28);
      const switcher = screen.container.querySelector(".mode-switch")!.getBoundingClientRect();
      expect(Math.abs(middle(name) - (switcher.top + switcher.bottom) / 2)).toBeLessThanOrEqual(1);
      expect(Math.abs(middle(name) - middle("address"))).toBeLessThanOrEqual(1);
    }

    // What lies between them and the address moves the window.
    const [from, to] = [at("reload").right, at("address").left];
    expect(to - from, `room before the address at ${width}px`).toBeGreaterThanOrEqual(20);
    for (const x of [from + 2, (from + to) / 2, to - 2])
      expect(pressAt(x, middle("reload")), `press at ${x} of ${width}px`).toBe(DRAG);
  }
  // With room to spare the address stands about the middle of the window.
  const address = toolbarRow(screen.container).find((entry) => entry.name === "address")!;
  expect(address.right - address.left).toBe(640);
  expect(Math.abs((address.left + address.right) / 2 - 960)).toBeLessThanOrEqual(48);
});

test("going to Work and back, or pointing at a button, moves nothing before the address", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const places = () =>
    [".mode-switch", ".top-nav", ".toolbar-center"].map((selector) => {
      const { x, y, width } = screen.container.querySelector(selector)!.getBoundingClientRect();
      return [x, y, width];
    });
  const before = places();
  await userEvent.hover(page.getByRole("button", { name: "Reload", exact: true }));
  expect(places()).toEqual(before);
  for (const on of ["work", "return"]) {
    emitNativeEvent("uiCommand", `browser.${on}`);
    await expect
      .poll(() => screen.container.querySelector(".mode-switch")?.getAttribute("data-work"))
      .toBe(String(on === "work"));
    expect(places()).toEqual(before);
  }
});

test("inside the address, the URL text and trailing buttons never overlap", async () => {
  await page.viewport(680, 720);
  const screen = await showTopBar("Home");
  for (const width of [480, 680, 1280]) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const field = screen.container.querySelector(".toolbar-center .address-field")!;
    const pill = field.getBoundingClientRect();
    // The URL is painted only inside its clip; the input box may run past it.
    const input = field.querySelector(".address-clip")!.getBoundingClientRect();
    const buttons = [...field.querySelectorAll("button")]
      .map((button) => button.getBoundingClientRect())
      .filter((rect) => rect.width > 0 && rect.left >= input.left);
    for (const rect of buttons) {
      expect(rect.left, `button inside pill at ${width}px`).toBeGreaterThanOrEqual(pill.left - 1);
      expect(rect.right, `button inside pill at ${width}px`).toBeLessThanOrEqual(pill.right + 1);
      expect(input.right, `URL text runs under a button at ${width}px`).toBeLessThanOrEqual(
        rect.left + 1,
      );
    }
  }
});

test("the top bar has one New Tab button, on the tab strip, and one address field", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const visible = [...screen.container.querySelectorAll(".top-chrome button")].filter(
    (button) =>
      button.getAttribute("aria-label") === "New tab" && button.getBoundingClientRect().width > 0,
  );
  expect(visible).toHaveLength(1);
  expect(visible[0]!.closest(".top-tabs")).not.toBeNull();
  expect(document.querySelectorAll("[data-zephium-address]")).toHaveLength(1);
});

test("New Tab stands right after the last tab until the tabs fill the row", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const add = () => screen.container.querySelector(".top-new-tab")!.getBoundingClientRect();
  const strip = () => screen.container.querySelector(".top-tabs-scroll")!;
  let projection = 72;
  const open = async (count: number, title: string) => {
    const list = Array.from({ length: count }, (_, index) =>
      tabFixture({ id: `n${index}`, title }),
    );
    emitNativeEvent("itemsChanged", {
      projection_revision: revision((projection += 1)),
      profile: { id: "profile", name: "Personal", kind: "default" },
      spaces: [spaceFixture("space", "Home")],
      active_space_id: "space",
      nodes: [],
      tabs: list,
      active: list[0]!.id,
      split_group: null,
    });
    await expect
      .poll(() => screen.container.querySelectorAll(".top-tabs .browse-tab").length)
      .toBe(count);
    await new Promise((done) => setTimeout(done, 450));
    return [...screen.container.querySelectorAll(".top-tabs .browse-tab")].map((tab) =>
      tab.getBoundingClientRect(),
    );
  };
  for (const [count, title] of [
    [1, "A"],
    [2, "A title far too long to be shown whole in any tab"],
    [4, "News"],
  ] as const) {
    const rows = await open(count, title);
    const gap = add().left - rows.at(-1)!.right;
    expect(gap, `${count} tabs`).toBeGreaterThanOrEqual(2);
    expect(gap, `${count} tabs`).toBeLessThanOrEqual(10);
    for (const row of rows) expect(row.width).toBeGreaterThanOrEqual(92);
  }
  await open(40, "News");
  expect(strip().scrollWidth).toBeGreaterThan(strip().clientWidth);
  expect(add().right).toBeLessThanOrEqual(1280 - 24);
  expect(add().right).toBeGreaterThan(1280 - 60);
});

test("no tab changes its width or place with what a title, a badge or the pointer adds", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  let projection = 200;
  const show = async (middle: Partial<ReturnType<typeof tabFixture>>, title: string) => {
    projection += 1;
    const own = { projection_revision: revision(projection) };
    emitNativeEvent("itemsChanged", {
      projection_revision: revision(projection),
      profile: { id: "profile", name: "Personal", kind: "default" },
      spaces: [spaceFixture("space", "Home")],
      active_space_id: "space",
      nodes: [],
      tabs: [
        tabFixture({ id: "one", title: "127.0.0.1:47831", ...own }),
        tabFixture({ id: "two", title, ...middle, ...own }),
        tabFixture({ id: "three", title: "New Tab", ...own }),
      ],
      active: "one",
      split_group: null,
    });
    await expect
      .poll(() => screen.container.querySelectorAll(".top-tabs .tab-label")[1]?.textContent)
      .toBe(title);
    await new Promise((done) => setTimeout(done, 450));
    return [...screen.container.querySelectorAll(".top-tabs .browse-tab, .top-new-tab")].map(
      (item) => {
        const { left, width } = item.getBoundingClientRect();
        return [Math.round(left * 10), Math.round(width * 10)];
      },
    );
  };
  const rest = await show({}, "SZA - Good Days");
  expect(rest.slice(0, 3).map(([, width]) => width)).toEqual([1720, 1720, 1720]);
  expect(await show({}, "A")).toEqual(rest);
  expect(await show({}, "(1) A title far too long to be shown whole in any tab")).toEqual(rest);
  expect(await show({ audio: { muted: false, can_mute: true } }, "Loud")).toEqual(rest);
  expect(
    await show(
      { capture: { navigation_id: "000000000000002a", camera: "active", microphone: "none" } },
      "Call",
    ),
  ).toEqual(rest);
  await userEvent.hover(screen.container.querySelectorAll(".top-tabs .browse-tab")[1]!);
  expect(await show({}, "Under the pointer")).toEqual(rest);
});

test("switching back to the left sidebar leaves no top bar behind", async () => {
  await page.viewport(1024, 720);
  const screen = await showTopBar("Home");
  emitNativeEvent("uiCommand", "preference.ui.tab-layout=vertical");
  await expect.poll(() => screen.container.querySelector(".top-chrome")).toBeNull();
  expect(screen.container.querySelector(".shell")?.getAttribute("data-layout")).toBe("sidebar");
  expect(screen.container.querySelector(".top-nav")).toBeNull();
  expect(document.querySelectorAll("[data-zephium-address]")).toHaveLength(1);
});

test("utility tray popover opens below the address bar unclipped and opaque in top bar mode", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const field = screen.container.querySelector<HTMLElement>(".toolbar-center .address-field")!;
  const trigger = field.querySelector<HTMLButtonElement>(".utilities-trigger")!;
  expect(trigger).not.toBeNull();

  await userEvent.click(trigger);

  const panel = field.querySelector<HTMLElement>('.ui-disclosure-panel[data-open="true"]');
  expect(panel).not.toBeNull();
  expect(panel!.getAttribute("data-menu-material")).toBe("opaque");

  const fieldRect = field.getBoundingClientRect();
  const triggerRect = trigger.getBoundingClientRect();
  const panelRect = panel!.getBoundingClientRect();
  expect(panelRect.width).toBeGreaterThan(100);
  expect(panelRect.height).toBeGreaterThan(20);
  expect(panelRect.top).toBeGreaterThanOrEqual(triggerRect.bottom);
  expect(panelRect.bottom).toBeGreaterThan(fieldRect.bottom + 20);

  // No ancestor in the top bar may clip the popover with overflow hidden/clip.
  for (const selector of [
    ".toolbar-center .address-field",
    ".toolbar-center",
    ".toolbar-main",
    ".top-toolbar",
    ".top-chrome",
  ]) {
    const ancestor = screen.container.querySelector<HTMLElement>(selector)!;
    expect(ancestor, selector).not.toBeNull();
    const style = getComputedStyle(ancestor);
    for (const prop of [style.overflow, style.overflowX, style.overflowY]) {
      expect(prop, `${selector} overflow`).not.toBe("hidden");
      expect(prop, `${selector} overflow`).not.toBe("clip");
    }
  }
});

test("no bare drag region cuts the top bar's own drag region short", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  emitNativeEvent("uiCommand", "preference.ui.bookmarks-bar=true");
  await expect.poll(() => screen.container.querySelector(".bookmarks-bar-scroll")).not.toBeNull();
  const chrome = screen.container.querySelector(".top-chrome")!;
  const regions = [chrome, ...chrome.querySelectorAll("[data-tauri-drag-region]")];
  expect(regions.length).toBeGreaterThan(4);
  for (const region of regions) {
    expect(["deep", "false"], region.className).toContain(
      region.getAttribute("data-tauri-drag-region"),
    );
  }
  const bar = chrome.querySelector(".bookmarks-bar-scroll")!.getBoundingClientRect();
  expect(pressAt(bar.right - 40, bar.top + bar.height / 2)).toBe(DRAG);
});

test("both rows keep a place to move the window by at any width", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("A Space with a rather long descriptive name");
  for (const width of [480, 544, 599, 680, 1280]) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const q = (selector: string) => screen.container.querySelector(selector)!;
    // The native caption buttons cover their reserve, so it does not count.
    const caption = q(".caption-reserve").getBoundingClientRect().left;
    const toolbar = dragStretches(q(".top-toolbar"), caption);
    const strip = dragStretches(q(".top-tabs"), width);
    expect(Math.max(...toolbar), `toolbar at ${width}px`).toBeGreaterThanOrEqual(24);
    expect(Math.max(...strip), `tab strip at ${width}px`).toBeGreaterThanOrEqual(24);

    for (const gap of screen.container.querySelectorAll(".top-drag-gap")) {
      const rect = gap.getBoundingClientRect();
      const [x, y] = [rect.left + rect.width / 2, rect.top + rect.height / 2];
      expect(pressAt(x, y), `press at ${width}px`).toBe(DRAG);
      expect(pressAt(x, y, 2), `double press at ${width}px`).toBe(TOGGLE_MAXIMIZE);
    }
  }
});

test("the empty tab strip beside the last tab moves and maximizes the window", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const add = screen.container.querySelector(".top-new-tab")!.getBoundingClientRect();
  const strip = screen.container.querySelector(".top-tabs")!.getBoundingClientRect();
  for (const x of [add.right + 20, (add.right + strip.right) / 2, strip.right - 20]) {
    const y = strip.top + strip.height / 2;
    expect(pressAt(x, y)).toBe(DRAG);
    expect(pressAt(x, y, 2)).toBe(TOGGLE_MAXIMIZE);
    // A tab dragged past the last one still lands in the strip.
    expect(document.elementFromPoint(x, y)?.closest("[data-tabs-drop]")).not.toBeNull();
  }
});

test("a press on a control or a tab is never taken as a window drag", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  for (const width of [544, 1280]) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const controls = [
      ...screen.container.querySelectorAll(
        ".top-chrome button, .top-chrome .address-field, .top-chrome .browse-tab",
      ),
    ]
      .map((element) => ({ element, rect: element.getBoundingClientRect() }))
      .filter(({ rect }) => rect.width > 0 && rect.height > 0);
    expect(controls.length).toBeGreaterThan(6);
    for (const { element, rect } of controls) {
      const name = `${element.getAttribute("aria-label") ?? element.className} at ${width}px`;
      for (const at of [0.25, 0.5, 0.75]) {
        const [x, y] = [rect.left + rect.width * at, rect.top + rect.height / 2];
        if (!element.contains(document.elementFromPoint(x, y))) continue;
        expect(pressAt(x, y), name).toBeUndefined();
        expect(pressAt(x, y, 2), name).toBeUndefined();
      }
    }
  }
});

test("the download button stands right before the bookmarks, alike, in either layout", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const pair = (within: string) => {
    const buttons = [...screen.container.querySelectorAll(`${within} button`)];
    const download = buttons.findIndex((on) => on.classList.contains("downloads-menu-trigger"));
    expect(buttons[download + 1]?.classList.contains("bookmarks-menu-trigger")).toBe(true);
    return [buttons[download]!, buttons[download + 1]!] as const;
  };
  const alike = ([download, bookmark]: readonly [Element, Element]) => {
    const [first, second] = [download, bookmark].map((on) => on.getBoundingClientRect());
    expect([first!.width, first!.height, first!.top]).toEqual([
      second!.width,
      second!.height,
      second!.top,
    ]);
    expect(first!.right).toBeLessThanOrEqual(second!.left);
    expect(second!.left - first!.right).toBeLessThanOrEqual(12);
    const [one, other] = [download, bookmark].map((on) => getComputedStyle(on));
    for (const part of ["color", "backgroundColor", "borderRadius", "boxShadow"] as const)
      expect(one![part], part).toBe(other![part]);
  };
  alike(pair(".toolbar-right"));

  emitNativeEvent("uiCommand", "preference.ui.tab-layout=vertical");
  await expect.poll(() => screen.container.querySelector(".sidebar-head")).not.toBeNull();
  alike(pair(".sidebar-head"));
  // Nothing floats over the page or the foot of the column any more.
  expect(document.querySelector(".download-indicator, .pill")).toBeNull();
  expect(document.querySelectorAll(".downloads-menu-trigger")).toHaveLength(1);
});

// Last: the later projection it needs is kept by the tabs, past their disposal.
test("back, forward and reload act on the page from where they stand", async () => {
  await page.viewport(1280, 720);
  const screen = await showTopBar("Home");
  const tab = tabFixture({ id: "between", can_go_back: true, can_go_forward: true });
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(900),
    profile: { id: "profile", name: "Personal", kind: "default" },
    spaces: [spaceFixture("space", "Home")],
    active_space_id: "space",
    nodes: [],
    tabs: [tab],
    active: tab.id,
    split_group: null,
  });
  for (const [name, asked] of [
    ["Back", native.back],
    ["Forward", native.forward],
    ["Reload", native.reload],
  ] as const) {
    const button = page.elementLocator(screen.container.querySelector(".top-nav")!);
    await button.getByRole("button", { name, exact: true }).click();
    expect(asked, name).toHaveBeenCalledOnce();
  }
  // A right click still lists the pages behind.
  await userEvent.click(page.getByRole("button", { name: "Back", exact: true }), {
    button: "right",
  });
  await expect.poll(() => native.history.mock.calls.length).toBe(1);
});
