import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { BrowserMcpApp, BrowserMcpStatus } from "$shared/ipc/bindings";
import { mcpApp, mcpAsking, mcpClient, mcpStatus } from "$shared/testing/browser-mcp";
import { emitNativeEvent } from "$shared/testing/native-events";

const native = vi.hoisted(() => ({
  settings: {} as Record<string, string>,
  status: vi.fn(),
  apps: vi.fn(),
  connect: vi.fn(),
  revoke: vi.fn(),
  pair: vi.fn(),
  copy: vi.fn(),
}));

vi.mock("$shared/platform", async (original) => ({
  ...(await original<typeof import("$shared/platform")>()),
  IS_WINDOWS: true,
  IS_MAC: false,
}));
vi.mock("$domain/tabs", () => ({
  tabs: { profile: () => ({ id: "profile", kind: "default" }), spaces: () => [] },
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    airspaceCuts: async () => false,
    settingGet: async (key: string) => native.settings[key] ?? null,
    settingSet: async (key: string, value: string) => {
      native.settings[key] = value;
      return { accepted: true, operation_id: null };
    },
    searchShortcutDefaults: async () => [],
    browserMcpStatus: native.status,
    browserMcpSetup: async () => ({
      url: "http://127.0.0.1:47831/mcp",
      program: String.raw`C:\Program Files\Zephium\zephium.exe`,
    }),
    browserMcpApps: native.apps,
    browserMcpConnect: native.connect,
    browserMcpRevoke: native.revoke,
    browserMcpPair: native.pair,
    browserMcpCopy: native.copy,
    workConnections: async (profile: string) => ({
      version: 1 as const,
      profile,
      clis: [],
      servers: [],
      error: null,
    }),
  });
});

import { browserMcp } from "$domain/browser-mcp";
import { preferences } from "$domain/preferences";
import ConnectionsStage from "./ConnectionsStage.svelte";

const done = { done: true, problem: null, backup: null };
let status: BrowserMcpStatus;
let apps: BrowserMcpApp[];

const ALL = [
  mcpApp({
    id: "claude-code",
    name: "Claude Code",
    state: "connected",
    file: String.raw`~\.claude.json`,
    after: "new_session",
    last_used: Math.floor(Date.now() / 1000) - 600,
  }),
  mcpApp({ id: "antigravity", name: "Antigravity", state: "not_installed" }),
  mcpApp(),
  mcpApp({ id: "codex", name: "Codex", state: "old_path", file: String.raw`~\.codex\config.toml` }),
  mcpApp({
    id: "claude-desktop",
    name: "Claude Desktop",
    state: "manual",
    file: String.raw`~\AppData\Local\Packages\Claude_pzs8sxrjxfjjc\LocalCache\Roaming\Claude\claude_desktop_config.json`,
  }),
  mcpApp({ id: "zed", name: "Zed", state: "unreadable" }),
  mcpApp({ id: "kiro", name: "Kiro", state: "not_installed" }),
];

const row = (id: string) =>
  page.getByRole("listitem").filter({
    has: page.getByRole("heading", { name: ALL.find((app) => app.id === id)!.name, exact: true }),
  });
const allow = () => page.getByRole("button", { name: "Allow a new app for 5 minutes" });
/** The visible words; the same are said once more for a screen reader. */
const shown = (text: string) => page.getByText(text, { exact: false }).first();
async function told(next: Partial<BrowserMcpStatus>) {
  status = { ...status, ...next };
  emitNativeEvent("browserMcpChanged", {});
  await expect.poll(() => browserMcp.status()).toEqual(status);
}
async function open(saved: Record<string, string> = {}) {
  native.settings = saved;
  await preferences.init();
  const screen = await render(ConnectionsStage);
  await expect.poll(() => document.querySelector("[data-app]")).not.toBeNull();
  return screen;
}

beforeEach(async () => {
  apps = ALL;
  status = mcpStatus({ state: "off" });
  native.status.mockImplementation(async () => status);
  native.apps.mockImplementation(async () => apps);
  native.connect.mockResolvedValue(done);
  native.revoke.mockResolvedValue(done);
  native.pair.mockResolvedValue(true);
  native.copy.mockResolvedValue(true);
  await page.viewport(1000, 2200);
});
afterEach(() => {
  browserMcp.dispose();
  preferences.dispose();
  delete document.documentElement.dataset.theme;
  vi.resetAllMocks();
});

test("each app shows its state, its file and its one button; the missing ones are folded", async () => {
  await open();
  await expect.element(page.getByText("Only apps you connect can use Zephium.")).toBeVisible();
  // Said before any click.
  await expect.element(page.getByText("and turns the server on", { exact: false })).toBeVisible();
  const expected = {
    "claude-code": ["Connected · Last used 10 min. ago", "Disconnect"],
    cursor: ["Not connected", "Connect"],
    codex: ["Set up for a Zephium in another folder", "Reconnect"],
    "claude-desktop": ["Has an entry named zephium that was not made here", "Replace"],
    zed: ["Its settings cannot be read", null],
  } as const;
  expect(
    [...document.querySelectorAll("[data-app]")].map((app) => app.getAttribute("data-app")),
  ).toEqual(Object.keys(expected));
  for (const [id, [state, button]] of Object.entries(expected)) {
    await expect.element(row(id).getByText(state)).toBeVisible();
    await expect.element(row(id).getByText(ALL.find((app) => app.id === id)!.file)).toBeVisible();
    expect(
      row(id)
        .getByRole("button")
        .elements()
        .map((element) => element.textContent?.trim()),
    ).toEqual(button ? [button] : []);
  }
  await expect.element(row("zed").getByText("Correct it in Zed", { exact: false })).toBeVisible();

  const fold = page.getByRole("button", { name: "Not found on this computer" });
  await expect.element(fold).toHaveAttribute("aria-expanded", "false");
  expect(page.getByText("Antigravity").elements()).toHaveLength(0);
  await fold.click();
  await expect.element(page.getByText("Antigravity")).toBeVisible();
  await expect.element(page.getByText("Kiro")).toBeVisible();
});

test("an app that is gone or unreadable but still let in says so and can be shut out", async () => {
  apps = ALL.map((app) =>
    ["antigravity", "zed"].includes(app.id) ? { ...app, has_access: true } : app,
  );
  await open({ "mcp.enabled": "true" });
  const reasons = {
    antigravity: "Still has access · Not found on this computer",
    zed: "Still has access · Its settings cannot be read",
  };
  for (const [id, reason] of Object.entries(reasons)) {
    await expect.element(row(id).getByText(reason)).toBeVisible();
    await expect.element(row(id).getByRole("button")).toHaveTextContent("Disconnect");
  }
  native.revoke.mockImplementationOnce(async () => {
    apps = ALL;
    return { ...done, problem: "not_installed" as const };
  });
  await row("antigravity").getByRole("button").click();
  expect(native.revoke).toHaveBeenCalledExactlyOnceWith("antigravity");
  // What is left in its settings is still said, though the app is gone.
  await expect
    .element(row("antigravity").getByRole("alert"))
    .toHaveTextContent("can no longer use Zephium, but its settings still");
  expect(row("antigravity").getByRole("button").elements()).toHaveLength(0);
  await page.getByRole("button", { name: "Not found on this computer" }).click();
  await expect.element(page.getByText("Kiro")).toBeVisible();
});

test("connecting turns the server on, says what is left to do and where the old file is", async () => {
  await open();
  native.connect.mockImplementationOnce(async () => {
    apps = ALL.map((app) => (app.id === "cursor" ? { ...app, state: "connected" as const } : app));
    // Not before the app is in.
    expect(native.settings["mcp.enabled"]).toBeUndefined();
    return { ...done, backup: String.raw`~\.cursor\mcp.json.zephium-backup` };
  });
  await row("cursor").getByRole("button").click();
  await expect.element(row("cursor").getByText("Restart Cursor to finish.")).toBeVisible();
  await expect
    .element(
      row("cursor").getByText(String.raw`~\.cursor\mcp.json.zephium-backup`, { exact: false }),
    )
    .toBeVisible();
  expect(native.connect).toHaveBeenCalledExactlyOnceWith("cursor");
  expect(native.settings["mcp.enabled"]).toBe("true");
  await expect.element(row("cursor").getByRole("button")).toHaveTextContent("Disconnect");
  expect(native.apps).toHaveBeenCalledTimes(2);

  await row("cursor").getByRole("button").click();
  await expect.element(row("cursor").getByText("Cursor can no longer use Zephium.")).toBeVisible();
  expect(native.revoke).toHaveBeenCalledExactlyOnceWith("cursor");
  expect(native.settings["mcp.enabled"]).toBe("true");
});

test("a failed connect says why, in its row, and does not turn the server on", async () => {
  await open();
  native.connect.mockResolvedValueOnce({ ...done, done: false, problem: "changed_meanwhile" });
  await row("cursor").getByRole("button").click();
  await expect
    .element(row("cursor").getByRole("alert"))
    .toHaveTextContent("Cursor changed its settings at the same moment");
  expect(native.settings["mcp.enabled"]).toBeUndefined();
  // Another app's row keeps its own word.
  native.revoke.mockResolvedValueOnce({ ...done, problem: "not_written" });
  await row("claude-code").getByRole("button").click();
  await expect
    .element(row("claude-code").getByRole("alert"))
    .toHaveTextContent("can no longer use Zephium, but its settings still");
  await expect.element(row("cursor").getByRole("alert")).toBeVisible();
});

test("events neither read the list again nor remount a row or move the focus", async () => {
  await open({ "mcp.enabled": "true" });
  const element = row("codex").element();
  const button = row("codex").getByRole("button").element() as HTMLElement;
  button.focus();
  await told({ state: "listening", clients: [mcpClient({ busy: true })] });
  await told({ clients: [mcpClient(), mcpClient({ name: "codex" })] });
  await told({ clients: [], grants: [{ id: "web-1", name: "Web", created: 1, last_used: null }] });
  expect(native.apps).toHaveBeenCalledTimes(1);
  expect(row("codex").element()).toBe(element);
  expect(document.activeElement).toBe(button);
});

test("the keyboard stays on the button it pressed, while the others wait", async () => {
  await open({ "mcp.enabled": "true" });
  let finish!: (result: typeof done) => void;
  native.connect.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
  const button = row("cursor").getByRole("button").element() as HTMLElement;
  await userEvent.tab();
  button.focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(row("cursor").getByRole("button")).toHaveAttribute("aria-busy", "true");
  await expect.element(row("claude-code").getByRole("button")).toBeDisabled();
  finish(done);
  await expect.element(row("cursor").getByRole("button")).toBeEnabled();
  await expect.poll(() => document.activeElement).toBe(button);
});

test("a list that could not be read says so and is asked for again", async () => {
  native.apps.mockResolvedValueOnce([]);
  await preferences.init();
  await render(ConnectionsStage);
  await expect.element(page.getByText("could not be checked", { exact: false })).toBeVisible();
  await page.getByRole("button", { name: "Try again" }).click();
  await expect.poll(() => document.querySelector("[data-app]")).not.toBeNull();
});

test("the address is copied, and a new app is allowed with the server turned on first", async () => {
  await open();
  await expect.element(page.getByText("http://127.0.0.1:47831/mcp").first()).toBeVisible();
  await page.getByRole("button", { name: "Copy · Address" }).click();
  expect(native.copy).toHaveBeenCalledExactlyOnceWith("http://127.0.0.1:47831/mcp");

  await expect.element(shown("This turns the server on.")).toBeVisible();
  native.pair.mockImplementation(async (opening: boolean) => {
    expect(native.settings["mcp.enabled"]).toBe("true");
    status = {
      ...status,
      state: "listening",
      pairing: opening ? mcpAsking({ step: "waiting", code: null, name: null }) : null,
    };
    return true;
  });
  await allow().click();
  await expect.element(shown("Waiting for an app until")).toBeVisible();
  const cancel = page.getByRole("button", { name: "Cancel" });
  await cancel.click();
  expect(native.pair.mock.calls).toEqual([[true], [false]]);
  await expect.element(allow()).toBeVisible();
});

test("the code is not in Settings, and how a sign-in ended is told once", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  await told({ state: "listening", pairing: mcpAsking() });
  await expect.element(shown("An app is asking.")).toBeVisible();
  expect(document.documentElement.outerHTML).not.toMatch(/402917|4, 0, 2/u);
  await told({ pairing: mcpAsking({ step: "two_apps", code: null }) });
  await expect.element(shown("Two apps asked at once")).toBeVisible();
  await expect.element(allow()).toBeEnabled();
  await told({ pairing: mcpAsking({ step: "connected", code: null }) });
  await expect.element(shown("The app is connected.")).toBeVisible();
  await screen.unmount();
  expect(native.pair).toHaveBeenCalledExactlyOnceWith(false);
});

test("leaving Settings does not end a sign-in that is under way", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  await told({ state: "listening", pairing: mcpAsking() });
  await screen.unmount();
  expect(native.pair).not.toHaveBeenCalled();
});

test("a server that cannot start is named as the reason", async () => {
  status = mcpStatus({ state: "failed", problem: "port_in_use" });
  native.pair.mockResolvedValue(false);
  await open({ "mcp.enabled": "true" });
  await allow().click();
  await expect.element(shown("because the server is not running")).toBeVisible();
});

test("an app that signed in by address can be shut out by itself", async () => {
  await open({ "mcp.enabled": "true" });
  const grants = [
    { id: "web-a", name: "Web app", created: Math.floor(Date.now() / 1000) - 60, last_used: null },
    { id: "web-b", name: "Other web app", created: 1, last_used: 2 },
  ];
  await told({ state: "listening", grants });
  await expect.element(page.getByText("Signed in 1 min. ago · Not used yet")).toBeVisible();
  const out = page.getByRole("button", { name: "Disconnect · Web app" });
  native.revoke.mockResolvedValueOnce({ ...done, done: false, problem: "unavailable" });
  await out.click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("could not save this");
  native.revoke.mockImplementationOnce(async () => {
    status = { ...status, grants: grants.slice(1) };
    return done;
  });
  // From the pointer to the keyboard, as Tab does it.
  await userEvent.tab();
  (out.element() as HTMLElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(out).not.toBeInTheDocument();
  expect(native.revoke).toHaveBeenLastCalledWith("web-a");
  await expect.element(page.getByRole("heading", { name: "Other web app" })).toBeVisible();
  // Its button is gone; the keyboard goes on from the group's own.
  await expect.poll(() => document.activeElement).toBe(allow().element());
});

test("the groups fit a narrow Settings page in both themes", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  await told({
    state: "listening",
    pairing: mcpAsking({ step: "waiting", code: null, name: null }),
    grants: [{ id: "web-a", name: "Web app", created: 1_700_000_000, last_used: null }],
  });
  await row("cursor").getByRole("button").click();
  await expect.element(row("cursor").getByText("Restart Cursor to finish.")).toBeVisible();
  for (const width of [1000, 560]) {
    await page.viewport(width, 2200);
    for (const theme of ["dark", "light"]) {
      document.documentElement.dataset.theme = theme;
      await new Promise((settled) => setTimeout(settled, 300));
      await page.screenshot({
        path: `../../../../../target/browser-mcp/apps-${width}-${theme}.png`,
      });
    }
    const content = screen.container.querySelector<HTMLElement>(".settings-content")!;
    expect(content.scrollWidth, `at ${width}px`).toBeLessThanOrEqual(content.clientWidth);
  }
});
