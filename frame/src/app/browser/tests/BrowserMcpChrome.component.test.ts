import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { BrowserMcpStatus } from "$shared/ipc/bindings";
import { mcpAction, mcpAsking, mcpClient, mcpStatus } from "$shared/testing/browser-mcp";
import { revision, spaceFixture, tabFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";

const native = vi.hoisted(() => ({
  settings: {} as Record<string, string>,
  status: vi.fn(),
  disconnect: vi.fn(),
  answer: vi.fn(),
  pair: vi.fn(),
  cuts: vi.fn(),
  accepts: true,
}));
vi.mock("$shared/platform", () => ({ IS_MAC: false, IS_WINDOWS: true }));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    addressComplete: async () => ({ status: "ok" as const, data: null }),
    captionReplay: async () => {},
    prismPickerTab: async () => true,
    downloadIndicatorRects: async () => false,
    airspaceCuts: native.cuts,
    pagePermissionCardHost: async () => {},
    settingGet: async (key: string) => native.settings[key] ?? null,
    settingSet: async (key: string, value: string) => {
      if (native.accepts) native.settings[key] = value;
      return { accepted: native.accepts, operation_id: null };
    },
    searchShortcutDefaults: async () => [],
    tabsBootstrap: async () => {},
    sidebarSetHidden: async () => {},
    sidebarPeek: async () => {},
    sidebarSetWidth: async () => {},
    browserMcpStatus: native.status,
    browserMcpDisconnect: native.disconnect,
    browserMcpAnswer: native.answer,
    browserMcpPair: native.pair,
  });
});

import { browserMcp } from "$domain/browser-mcp";
import { preferences } from "$domain/preferences";
import { surface } from "$domain/surface";
import { tabs } from "$domain/tabs";
import { mcpMenu } from "$features/browser-mcp";
import * as sidebar from "$session/sidebar-mode.svelte";
import * as tools from "$session/tools.svelte";
import Shell from "../Shell.svelte";

let status: BrowserMcpStatus;
const trigger = () => document.querySelector<HTMLButtonElement>(".mcp-menu-trigger");
const downloads = () => document.querySelector<HTMLButtonElement>(".downloads-menu-trigger")!;
const panel = () => page.getByRole("dialog", { name: "Connected agents" });
const lastCut = (key: string) => native.cuts.mock.calls.findLast((call) => call[0] === key)?.[1];
const shoot = (name: string) =>
  page.screenshot({ path: `../../../../../target/browser-mcp/${name}.png` });

async function told(next: Partial<BrowserMcpStatus>) {
  status = { ...status, ...next };
  emitNativeEvent("browserMcpChanged", {});
  await expect.poll(() => browserMcp.status()).toEqual(status);
}

async function open(layout: "sidebar" | "top" | "compact") {
  await preferences.init();
  await surface.init();
  await tabs.init();
  await browserMcp.init();
  browserMcp.follow(true);
  const tab = tabFixture({ url: "https://github.com/login", title: "Sign in" });
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(900),
    profile: { id: "profile", name: "Personal", kind: "default" },
    spaces: [spaceFixture("space", "A Space with a rather long descriptive name")],
    active_space_id: "space",
    nodes: [],
    tabs: [tab],
    active: tab.id,
    split_group: null,
  });
  sidebar.adoptMode("default");
  // Beside a tool the column is the narrow rail.
  if (layout === "compact") tools.open("downloads");
  const screen = await render(Shell);
  if (layout === "top") {
    emitNativeEvent("uiCommand", "preference.ui.tab-layout=horizontal");
    await expect.poll(() => screen.container.querySelector(".top-toolbar")).not.toBeNull();
  }
  return screen;
}

beforeEach(async () => {
  native.settings = { "mcp.enabled": "true" };
  native.accepts = true;
  status = mcpStatus();
  native.status.mockImplementation(async () => status);
  native.disconnect.mockResolvedValue(true);
  native.answer.mockResolvedValue(true);
  native.pair.mockResolvedValue(true);
  native.cuts.mockResolvedValue(true);
  await page.viewport(1280, 800);
});
afterEach(() => {
  mcpMenu.close();
  tools.close();
  sidebar.adoptMode("default");
  browserMcp.dispose();
  preferences.dispose();
  surface.dispose();
  tabs.dispose();
  delete document.documentElement.dataset.reduceMotion;
  vi.clearAllMocks();
});

test.each(["sidebar", "top", "compact"] as const)(
  "the %s chrome shows the agent beside the downloads only while one is connected",
  async (layout) => {
    await open(layout);
    await expect.poll(() => downloads()).not.toBeNull();
    expect(trigger()).toBeNull();
    await told({ clients: [mcpClient()] });
    // The column may still be on its way in.
    await expect.poll(() => trigger()!.getBoundingClientRect().left).toBeGreaterThanOrEqual(0);
    await expect
      .element(page.getByRole("button", { name: "MCP · claude-code", exact: true }))
      .toBeVisible();
    const own = trigger()!.getBoundingClientRect();
    const beside = downloads().getBoundingClientRect();
    expect(own.width).toBe(beside.width);
    expect(own.height).toBe(beside.height);
    const apart =
      layout === "compact"
        ? Math.abs(own.top - beside.bottom)
        : Math.min(Math.abs(own.right - beside.left), Math.abs(own.left - beside.right));
    expect(apart).toBeLessThanOrEqual(8);

    // At work it has a still dot; nothing about it moves.
    expect(document.querySelector(".mcp-button .mark")).toBeNull();
    await told({ clients: [mcpClient({ busy: true })] });
    const mark = document.querySelector(".mcp-button .mark")!;
    expect(mark.getAnimations()).toHaveLength(0);
    // On its button, also where the rail is wider than that.
    expect(mark.getBoundingClientRect().right).toBeLessThanOrEqual(own.right);
    if (layout === "sidebar")
      for (const word of document.querySelectorAll<HTMLElement>(".sidebar-head .segment .text"))
        expect(word.scrollWidth, word.textContent).toBeLessThanOrEqual(word.clientWidth);
    await shoot(`button-${layout}`);

    await told({ clients: [] });
    expect(trigger()).toBeNull();
  },
);

test("the agent's button never pushes the top bar's controls over one another", async () => {
  const screen = await open("top");
  await told({ clients: [mcpClient({ busy: true })] });
  await expect
    .poll(() => screen.container.querySelector(".toolbar-right .account-anchor"))
    .not.toBeNull();
  for (const width of [544, 600, 640, 660, 680, 720, 759, 760, 900, 1280]) {
    await page.viewport(width, 720);
    await new Promise(requestAnimationFrame);
    const row = [
      ".toolbar-left .space-chip",
      ".top-modes",
      ".top-nav",
      ".toolbar-center .address-field",
      ".mcp-menu-trigger",
      ".downloads-menu-trigger",
      ".top-bookmarks",
      ".toolbar-right .account-anchor",
      ".caption-reserve",
    ]
      .map((selector) => screen.container.querySelector(selector)!.getBoundingClientRect())
      .filter((box) => box.width > 0);
    for (let index = 1; index < row.length; index += 1)
      expect(row[index - 1]!.right, `item ${index} at ${width}px`).toBeLessThanOrEqual(
        row[index]!.left + 1,
      );
    expect(row.at(-1)!.right, `end at ${width}px`).toBeLessThanOrEqual(width + 1);
    expect(trigger()!.getBoundingClientRect().width).toBe(28);
  }
});

test("its list names the agents and what they did, in plain words", async () => {
  await open("top");
  const now = Math.floor(Date.now() / 1000);
  await told({
    clients: [mcpClient({ last_seen: now - 120 }), mcpClient({ name: "codex", busy: true })],
    actions: [
      mcpAction({ tool: "browser_click", at: now - 5 }),
      mcpAction({ tool: "browser_evaluate", client: "codex", outcome: "refused", at: now - 600 }),
      mcpAction({ tool: "browser_list_tabs", site: null, at: now - 7200 }),
    ],
  });
  trigger()!.click();
  await expect.element(panel()).toBeVisible();
  await expect.poll(() => document.activeElement?.classList.contains("mcp-panel")).toBe(true);
  const agents = panel().getByRole("list", { name: "Connected agents" });
  await expect.element(agents.getByText("Active 2 min. ago")).toBeVisible();
  await expect.element(agents.getByText("Working")).toBeVisible();
  const did = panel().getByRole("list", { name: "Recent actions" }).getByRole("listitem");
  await expect.element(did.nth(0)).toHaveTextContent(/Clicked\s+claude-code · github.com · now/u);
  await expect
    .element(did.nth(1))
    .toHaveTextContent(/Ran JavaScript\s+codex · github.com · Refused · 10 min. ago/u);
  await expect.element(did.nth(2)).toHaveTextContent(/Listed tabs\s+claude-code · 2 hr. ago/u);
  await expect
    .element(panel().getByText("A disconnected agent can come back.", { exact: false }))
    .toBeVisible();
  // The page under it is cut free, at the panel's own place.
  const box = panel().element().getBoundingClientRect();
  await expect.poll(() => lastCut("mcp-panel")?.[0]?.width).toBe(box.width);
  await shoot("panel-top");

  // News does not take the keyboard from what is under it.
  const disconnect = panel().getByRole("button", { name: "Disconnect" });
  (disconnect.element() as HTMLElement).focus();
  await told({ actions: [mcpAction({ tool: "browser_scroll", at: now })] });
  expect(document.activeElement).toBe(disconnect.element());

  await userEvent.keyboard("{Escape}");
  await expect.element(panel()).not.toBeInTheDocument();
  expect(document.activeElement).toBe(trigger());
  await expect.poll(() => lastCut("mcp-panel")).toEqual([]);
});

test("Disconnect ends the sessions; Stop server turns the server off", async () => {
  await open("sidebar");
  await told({ clients: [mcpClient()] });
  trigger()!.click();
  native.disconnect.mockResolvedValueOnce(false);
  await panel().getByRole("button", { name: "Disconnect" }).click();
  await expect.element(panel().getByRole("alert")).toHaveTextContent("could not be disconnected");
  await panel().getByRole("button", { name: "Disconnect" }).click();
  await expect.element(panel()).not.toBeInTheDocument();
  expect(native.settings["mcp.enabled"]).toBe("true");

  trigger()!.click();
  native.accepts = false;
  await panel().getByRole("button", { name: "Stop server" }).click();
  await expect.element(panel().getByRole("alert")).toHaveTextContent("could not be stopped");
  native.accepts = true;
  await panel().getByRole("button", { name: "Stop server" }).click();
  await expect.element(panel()).not.toBeInTheDocument();
  expect(native.settings["mcp.enabled"]).toBe("false");
});

test("the list closes with the last agent, and leads to its settings", async () => {
  await open("top");
  await told({ clients: [mcpClient()] });
  trigger()!.click();
  await expect.element(panel()).toBeVisible();
  await told({ clients: [] });
  await expect.element(panel()).not.toBeInTheDocument();
  expect(mcpMenu.open).toBe(false);
});

const ask = {
  id: "7",
  kind: "user_action" as const,
  client: "claude-code",
  site: "github.com",
  message: "Please sign in.\n<b>Then</b> I can open the pull request.",
  reason: null,
  has_tab: true,
  files: [],
  card_brand: null,
  card_last4: null,
  card_label: null,
  fill_cvv: false,
  sender_filter: null,
};

test("a request for the person is told in the agent's own words and takes only an answer", async () => {
  await open("top");
  const before = document.activeElement;
  await told({ asks: [ask] });
  const notice = page.getByRole("alertdialog", { name: "claude-code needs you on github.com" });
  await expect.element(notice).toBeVisible();
  await expect.element(notice.getByText("Message from claude-code")).toBeVisible();
  // Plain text: markup in it is only characters.
  await expect.element(notice.getByText("<b>Then</b>", { exact: false })).toBeVisible();
  expect(notice.element().querySelector("b, a, input, textarea, [contenteditable]")).toBeNull();
  // It appears while the person may be typing elsewhere.
  expect(document.activeElement).toBe(before);

  const box = document.querySelector(".mcp-asks")!.getBoundingClientRect();
  await expect
    .poll(() => lastCut("mcp-asks")?.[0])
    .toMatchObject({
      x: box.left,
      y: box.top,
      width: box.width,
      height: box.height,
    });
  // Below the toolbar and the window's own buttons.
  expect(box.top).toBeGreaterThanOrEqual(
    document.querySelector(".top-chrome")!.getBoundingClientRect().bottom,
  );
  await shoot("ask-top");

  // The keyboard answers it as well as the pointer.
  (notice.getByRole("button", { name: "Cancel" }).element() as HTMLElement).focus();
  await userEvent.tab();
  native.answer.mockResolvedValueOnce(false);
  await userEvent.keyboard("{Enter}");
  expect(native.answer).toHaveBeenCalledWith("7", true);
  await expect.element(notice.getByRole("alert")).toHaveTextContent("did not reach the agent");

  native.answer.mockImplementation(async () => {
    status = { ...status, asks: [] };
    return true;
  });
  await notice.getByRole("button", { name: "Cancel" }).click();
  expect(native.answer).toHaveBeenLastCalledWith("7", false);
  await expect.element(notice).not.toBeInTheDocument();
  await expect.poll(() => lastCut("mcp-asks")).toEqual([]);
});

test("an upload names every file, its folder and the site, and none of the agent's words", async () => {
  await page.viewport(680, 600);
  await open("sidebar");
  const files = ["report.pdf", `${"long-".repeat(40)}name.txt`, "c.txt", "d.txt", "e.txt"].map(
    (name) => ({ name, folder: String.raw`C:\Users\Ada\Documents`, size_bytes: 1024 }),
  );
  await told({ asks: [{ ...ask, kind: "upload", message: "The bank asked for it", files }] });
  const notice = page.getByRole("alertdialog", {
    name: "claude-code wants to upload 5 files to github.com",
  });
  await expect.element(notice).toBeVisible();
  const list = notice.getByRole("list", { name: "Files to upload" });
  expect(list.getByRole("listitem").elements()).toHaveLength(5);
  await expect.element(list.getByText("report.pdf")).toBeVisible();
  await expect.element(list.getByText(String.raw`In C:\Users\Ada\Documents`).first()).toBeVisible();
  await expect.element(notice.getByText("github.com gets a copy", { exact: false })).toBeVisible();
  expect(notice.element().textContent).not.toContain("The bank asked for it");
  const box = document.querySelector<HTMLElement>(".mcp-asks")!;
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
  expect(box.getBoundingClientRect().bottom).toBeLessThanOrEqual(600);
  await shoot("ask-upload");
  expect(notice.getByRole("button", { name: "Continue" }).elements()).toHaveLength(0);
  await notice.getByRole("button", { name: "Upload" }).click();
  expect(native.answer).toHaveBeenCalledExactlyOnceWith("7", true);
});

test("two requests stand together, a long one within its frame, and nothing moves on request", async () => {
  document.documentElement.dataset.reduceMotion = "true";
  await page.viewport(680, 600);
  await open("sidebar");
  await told({
    clients: [mcpClient(), mcpClient({ name: "codex" })],
    asks: [
      { ...ask, message: "word ".repeat(400) + "x".repeat(400) },
      { ...ask, id: "8", client: "codex", site: null },
    ],
  });
  await expect.element(page.getByRole("alertdialog", { name: "codex needs you" })).toBeVisible();
  const box = document.querySelector<HTMLElement>(".mcp-asks")!;
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
  expect(box.getBoundingClientRect().bottom).toBeLessThanOrEqual(600);
  expect(box.getAnimations({ subtree: true })).toHaveLength(0);
  await shoot("asks-sidebar");
  trigger()!.click();
  await expect.element(panel()).toBeVisible();
  expect(panel().element().getAnimations({ subtree: true })).toHaveLength(0);
  await shoot("panel-sidebar");
});

const code = () => page.getByRole("alertdialog", { name: /An app that calls itself/u });
const spoken = "4, 0, 2, 9, 1, 7";

test("an app's code stands over the page, is only to be read, and hides what agents ask", async () => {
  await open("top");
  const before = document.activeElement;
  const title = document.title;
  await told({ asks: [ask] });
  await expect.element(page.getByRole("alertdialog", { name: /needs you/u })).toBeVisible();
  await told({ pairing: mcpAsking() });
  await expect.element(code()).toBeVisible();
  expect(page.getByRole("alertdialog", { name: /needs you/u }).elements()).toHaveLength(0);

  const notice = code().element();
  expect(notice.textContent!.replace(/[\u2068\u2069]/gu, "")).toContain(
    "An app that calls itself “Some App” wants to use your signed-in tabs in the active Space.",
  );
  await expect.element(code().getByText("It returns to 127.0.0.1:51004.")).toBeVisible();
  await expect.element(code().getByText("Type this code on its page.")).toBeVisible();
  await expect.element(code().getByText("Did you not start this?")).toBeVisible();
  // Large for the eye, digit by digit for the ear.
  const digits = notice.querySelector<HTMLElement>(".digits")!;
  expect(digits.textContent!.replace(/\s/gu, "")).toBe("402917");
  expect(digits.getAttribute("aria-hidden")).toBe("true");
  expect(Number.parseFloat(getComputedStyle(digits).fontSize)).toBeGreaterThanOrEqual(28);
  await expect.element(code()).toHaveAccessibleDescription(new RegExp(spoken, "u"));
  // Nothing to type in, nothing to copy with, nothing that carries it further.
  expect(notice.querySelector("a, input, textarea, [contenteditable], [title]")).toBeNull();
  expect(code().getByRole("button").elements()).toHaveLength(1);
  expect(document.title).toBe(title);
  expect(document.activeElement).toBe(before);

  const box = document.querySelector(".mcp-asks")!.getBoundingClientRect();
  await expect
    .poll(() => lastCut("mcp-asks")?.[0])
    .toMatchObject({ x: box.left, y: box.top, width: box.width, height: box.height });
  await shoot("code-top");

  await told({ pairing: mcpAsking({ tries_left: 4 }) });
  await expect
    .element(code().getByRole("alert"))
    .toHaveTextContent("That was not the code. Tries left: 4.");

  // Let in: the notice goes and what waited behind it is back.
  await told({ pairing: mcpAsking({ step: "connected", name: null, code: null }) });
  await expect.element(code()).not.toBeInTheDocument();
  await expect.element(page.getByRole("alertdialog", { name: /needs you/u })).toBeVisible();
  await told({ asks: [] });
  await expect.poll(() => lastCut("mcp-asks")).toEqual([]);
});

test("Cancel ends the sign-in, and says so when it did not", async () => {
  native.settings["mcp.space"] = "space";
  document.documentElement.dataset.reduceMotion = "true";
  await page.viewport(680, 600);
  await open("sidebar");
  await told({ pairing: mcpAsking({ name: "W".repeat(40) }) });
  await expect.element(code()).toHaveTextContent("in A Space with a rather long descriptive name.");
  const box = document.querySelector<HTMLElement>(".mcp-asks")!;
  expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
  expect(box.getAnimations({ subtree: true })).toHaveLength(0);
  await shoot("code-sidebar");

  native.pair.mockResolvedValueOnce(false);
  const cancel = code().getByRole("button", { name: "Cancel" });
  await cancel.click();
  await expect.element(code().getByRole("alert")).toHaveTextContent("did not reach Zephium");
  native.pair.mockImplementation(async () => {
    status = { ...status, pairing: null };
    return true;
  });
  await cancel.click();
  expect(native.pair).toHaveBeenLastCalledWith(false);
  await expect.element(code()).not.toBeInTheDocument();
  await expect.poll(() => lastCut("mcp-asks")).toEqual([]);
});
