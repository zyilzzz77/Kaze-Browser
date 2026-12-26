import "$styles/global.css";
import { flushSync } from "svelte";
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { commands as testCommands, page } from "vitest/browser";
import type { SidebarNodeView } from "$shared/ipc/bindings";
import { emitNativeEvent } from "$shared/testing/native-events";
import { tabFixture, revision, spaceFixture } from "$shared/testing/fixtures";
import { tabs } from "$domain/tabs";
import { preferences } from "$domain/preferences";
import { surface } from "$domain/surface";
import { uiCommands } from "$domain/ui-commands";
import Shell from "../Shell.svelte";

const native = vi.hoisted(() => ({
  activate: vi.fn(async (_id: string) => ({ accepted: true, operation_id: null })),
  open: vi.fn(async () => ({ accepted: true, operation_id: null })),
}));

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
    tabsActivate: native.activate,
    tabsOpen: native.open,
    sidebarSetHidden: async () => {},
  });
});

/** The script `restore_browser_chrome` runs, as native writes it: a browser
 *  page is left, and any tab opened from it, only when this accepts. */
let returnScript: string;
beforeAll(async () => {
  const rust = await testCommands.readFile("../desktop/src/lib.rs");
  const at = rust.indexOf("const items = {payload};");
  expect(at).toBeGreaterThan(0);
  returnScript = rust
    .slice(rust.lastIndexOf('r#"', at) + 3, rust.indexOf('"#', at))
    .replaceAll("{{", "{")
    .replaceAll("}}", "}");
});

beforeEach(() => page.viewport(1280, 720));
afterEach(() => {
  uiCommands.dispose();
  preferences.dispose();
  surface.dispose();
  tabs.dispose();
  vi.clearAllMocks();
});

let projection = 500;
type Kind = "today" | "pinned" | "favorites" | "folder" | "split";

function itemsOf(kind: Kind) {
  const list = ["a", "b", "c"].map((id) =>
    tabFixture({ id, title: `Tab ${id}`, url: `https://${id}.example/` }),
  );
  const nodes: SidebarNodeView[] = list.map((tab) => ({
    id: tab.id,
    parent_id: null,
    section: "today",
    kind: { type: "tab", tab_id: tab.id },
  }));
  if (kind === "pinned" || kind === "favorites") nodes[0]!.section = kind;
  if (kind === "folder") {
    nodes[0] = { ...nodes[0]!, section: "pinned", parent_id: "folder" };
    nodes.unshift({
      id: "folder",
      parent_id: null,
      section: "pinned",
      kind: { type: "folder", name: "Folder" },
    });
  }
  return {
    projection_revision: revision((projection += 1)),
    profile: { id: "profile", name: "Personal", kind: "default" as const },
    spaces: [spaceFixture("space", "Home")],
    active_space_id: "space",
    nodes,
    tabs: list,
    active: "a",
    split_group: kind === "split" ? { members: ["a", "b"], focused: "a" } : null,
  };
}

/** What native hears back when it asks to leave the browser page. */
function returnToBrowse(kind: Kind): unknown {
  const items = itemsOf(kind);
  emitNativeEvent("browserReturn", items);
  const script = returnScript
    .replace("{payload}", () => JSON.stringify(items))
    .replace("{expected}", '"returned"');
  return (0, eval)(script);
}

async function showShell(kind: Kind) {
  await preferences.init();
  await surface.init();
  await tabs.init();
  emitNativeEvent("itemsChanged", itemsOf(kind));
  return render(Shell);
}

function layout(next: "horizontal" | "vertical") {
  emitNativeEvent("uiCommand", `preference.ui.tab-layout=${next}`);
  flushSync();
}

for (const kind of ["today", "pinned", "favorites", "folder", "split"] as const) {
  test(`Settings gives way after every layout switch with a ${kind} tab in front`, async () => {
    const screen = await showShell(kind);
    for (const next of ["horizontal", "vertical", "horizontal", "vertical"] as const) {
      emitNativeEvent("uiCommand", "browser.settings");
      flushSync();
      layout(next);
      const shell = screen.container.querySelector<HTMLElement>(".shell")!;
      expect(shell.dataset.layout).toBe(next === "horizontal" ? "top" : "sidebar");
      expect(shell.dataset.zephiumSurface).toBe("settings");
      expect(returnToBrowse(kind), next).toBe("returned");
      expect(shell.dataset.zephiumSurface).toBe("browse");
      expect(document.querySelectorAll('[data-zephium-tab-id="a"]'), next).toHaveLength(1);
    }
  });
}

test("every tab and New Tab answers a click right after a switch to the top bar", async () => {
  for (const kind of ["pinned", "favorites", "folder"] as const) {
    const screen = await showShell(kind);
    layout("horizontal");
    for (const id of ["a", "b"]) {
      const row = screen.container.querySelector<HTMLElement>(`[data-zephium-tab-id="${id}"]`)!;
      const rect = row.getBoundingClientRect();
      // What is under the pointer is the tab itself, not something left over it.
      const hit = document.elementFromPoint(
        rect.left + rect.width / 2,
        rect.top + rect.height / 2,
      )!;
      expect(row.contains(hit), `${kind} ${id}`).toBe(true);
      hit.closest("button")!.click();
      if (id !== "a") expect(native.activate).toHaveBeenCalledWith(id);
    }
    screen.container.querySelector<HTMLButtonElement>(".top-new-tab")!.click();
    expect(native.open).toHaveBeenCalledOnce();
    screen.unmount();
    native.open.mockClear();
    tabs.dispose();
    surface.dispose();
    preferences.dispose();
  }
});

test("a pin keeps the site, its name and no sentinel of its own in either layout", async () => {
  const screen = await showShell("favorites");
  layout("horizontal");
  const pin = screen.container.querySelector<HTMLElement>(".top-pin")!;
  expect(pin.dataset.zephiumTabId).toBe("a");
  expect(pin.querySelector("[data-zephium-tab-label]")!.textContent).toBe("Tab a");
  expect(pin.getAttribute("aria-label")).toBe("Tab a");
  layout("vertical");
  expect(screen.container.querySelector(".top-pin")).toBeNull();
});
