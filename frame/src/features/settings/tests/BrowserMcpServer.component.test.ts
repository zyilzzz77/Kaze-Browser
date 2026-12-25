import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { BrowserMcpStatus, WorkConnectionsResponseV1 } from "$shared/ipc/bindings";
import { mcpApp, mcpClient, mcpStatus } from "$shared/testing/browser-mcp";
import { revision, spaceFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";

const native = vi.hoisted(() => ({
  settings: {} as Record<string, string>,
  accepts: true,
  status: vi.fn(),
  setup: vi.fn(),
  token: vi.fn(),
  newToken: vi.fn(),
  copy: vi.fn(),
  connections: vi.fn(),
}));

vi.mock("$shared/platform", async (original) => ({
  ...(await original<typeof import("$shared/platform")>()),
  IS_WINDOWS: true,
  IS_MAC: false,
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    airspaceCuts: async () => false,
    settingGet: async (key: string) => native.settings[key] ?? null,
    settingSet: async (key: string, value: string) => {
      if (native.accepts) native.settings[key] = value;
      return { accepted: native.accepts, operation_id: null };
    },
    searchShortcutDefaults: async () => [],
    tabsBootstrap: async () => {},
    browserMcpStatus: native.status,
    browserMcpSetup: native.setup,
    browserMcpToken: native.token,
    browserMcpNewToken: native.newToken,
    browserMcpCopy: native.copy,
    browserMcpApps: async () => [mcpApp()],
    workConnections: native.connections,
  });
});

import { browserMcp } from "$domain/browser-mcp";
import { preferences } from "$domain/preferences";
import { tabs } from "$domain/tabs";
import ConnectionsStage from "./ConnectionsStage.svelte";
import { searchSettings, shownSections } from "../lib/settings-model";
import * as settings from "../lib/settings-state.svelte";

const SECRET = "zph_mcp_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
const PROGRAM = String.raw`C:\Program Files\Zephium\zephium.exe`;
let status: BrowserMcpStatus;

function showProfile(kind: "default" | "incognito", id = "profile") {
  revisions += 1;
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(revisions),
    profile: { id, name: "Personal", kind },
    spaces:
      kind === "incognito"
        ? [spaceFixture("private", "Private")]
        : [spaceFixture("home", "Home"), spaceFixture("office", "Office")],
    active_space_id: kind === "incognito" ? "private" : "home",
    nodes: [],
    tabs: [],
    active: null,
    split_group: null,
  });
}
let revisions = 100;
const told = async (next: Partial<BrowserMcpStatus>) => {
  status = { ...status, ...next };
  emitNativeEvent("browserMcpChanged", {});
  await expect.poll(() => browserMcp.status()).toEqual(status);
};
const port = () => page.getByRole("textbox", { name: "Port" });
const heading = () => page.getByRole("heading", { name: "Browser MCP server" });

async function open(saved: Record<string, string> = {}) {
  native.settings = saved;
  await preferences.init();
  await tabs.init();
  showProfile("default");
  const screen = await render(ConnectionsStage);
  await expect.element(heading()).toBeVisible();
  return screen;
}

beforeEach(async () => {
  native.accepts = true;
  status = mcpStatus({ state: "off" });
  native.status.mockImplementation(async () => status);
  native.setup.mockImplementation(async () => ({
    url: `http://127.0.0.1:${status.port}/mcp`,
    program: PROGRAM,
  }));
  native.token.mockResolvedValue(SECRET);
  native.newToken.mockResolvedValue(true);
  native.copy.mockResolvedValue(true);
  native.connections.mockImplementation(
    async (profile: string): Promise<WorkConnectionsResponseV1> => ({
      version: 1,
      profile,
      clis: [],
      servers: [],
      error: null,
    }),
  );
  await page.viewport(1000, 2200);
});
afterEach(() => {
  browserMcp.dispose();
  preferences.dispose();
  tabs.dispose();
  settings.select("general");
  delete document.documentElement.dataset.reduceMotion;
  vi.clearAllMocks();
});

test("the server is off at first, says what turning it on gives, and saves the switch", async () => {
  await open();
  const toggle = page.getByRole("switch", { name: "Let agents use this browser" });
  await expect.element(toggle).not.toBeChecked();
  await expect.element(page.getByText("including sites you are signed in to")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Reveal" })).toBeDisabled();
  await expect.element(page.getByText("Turn the server on first")).toBeVisible();
  expect(native.token).not.toHaveBeenCalled();
  await toggle.click();
  await expect.poll(() => native.settings["mcp.enabled"]).toBe("true");
  await expect.element(page.getByRole("button", { name: "Reveal" })).toBeEnabled();
});

test("starting Zephium for an app is on at first and can be turned off with the server off", async () => {
  await open();
  const toggle = page.getByRole("switch", { name: "Start Zephium when a connected app needs it" });
  await expect.element(toggle).toBeChecked();
  await toggle.click();
  await expect.poll(() => native.settings["mcp.auto-start"]).toBe("false");
  expect(native.settings["mcp.enabled"]).toBeUndefined();
});

test("each state is told with what to do about it", async () => {
  await open({ "mcp.enabled": "true" });
  await told({ state: "listening" });
  await expect.element(page.getByText("Running", { exact: true })).toBeVisible();
  await told({ clients: [mcpClient(), mcpClient({ name: "codex" })] });
  await expect.element(page.getByText("Connected: claude-code, codex").first()).toBeVisible();
  await told({ clients: [], state: "failed", problem: "port_in_use" });
  await expect
    .element(page.getByText("Another program uses port 47831. Enter a different port").first())
    .toBeVisible();
  await told({ problem: "token_unreadable" });
  await expect.element(page.getByText("Make a new token below").first()).toBeVisible();
  await told({ problem: "unavailable" });
  await expect.element(page.getByText("Turn it off and on again").first()).toBeVisible();
});

test("neither status events nor a reloading session reset a port half typed", async () => {
  await open({ "mcp.enabled": "true" });
  await told({ state: "listening" });
  await port().fill("201");
  const field = port().element();
  (field as HTMLInputElement).setSelectionRange(1, 1);
  await told({ clients: [mcpClient({ busy: true })] });
  await told({ clients: [mcpClient()], port: 47831 });
  emitNativeEvent("uiCommand", "preference.mcp.allow-js=true");
  emitNativeEvent("uiCommand", "preference.mcp.port=47831");
  // Another profile's session, then the private window: all below is new.
  showProfile("default", "other");
  showProfile("incognito");
  await expect.element(page.getByText("regular profile", { exact: false }).first()).toBeVisible();
  showProfile("default");
  await expect.element(page.getByRole("button", { name: "Add…" })).toBeVisible();
  expect(port().element()).toBe(field);
  expect(document.activeElement).toBe(field);
  expect((field as HTMLInputElement).selectionStart).toBe(1);
  await expect.element(port()).toHaveValue("201");
});

test("a port is checked, kept as typed when it is wrong, and saved with Enter or on leaving", async () => {
  await open({ "mcp.enabled": "true" });
  await expect.element(port()).toHaveValue("47831");
  await port().fill("80");
  await userEvent.keyboard("{Enter}");
  await expect.element(page.getByText("Enter a number from 1024 to 65535.")).toBeVisible();
  await expect.element(port()).toHaveValue("80");
  await expect.element(port()).toHaveAttribute("aria-invalid", "true");
  expect(native.settings["mcp.port"]).toBeUndefined();

  await port().fill("20100");
  await expect.element(port()).not.toHaveAttribute("aria-invalid");
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => native.settings["mcp.port"]).toBe("20100");
  await port().fill("20200");
  await userEvent.tab();
  await expect.poll(() => native.settings["mcp.port"]).toBe("20200");

  native.accepts = false;
  await port().fill("20300");
  await userEvent.keyboard("{Enter}");
  await expect
    .element(page.getByText("The port could not be saved.", { exact: false }))
    .toBeVisible();
  await expect.element(port()).toHaveValue("20300");
});

test("the token is dots until it is revealed, and copied without being shown", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  const token = page.getByRole("textbox", { name: "Token", exact: true });
  await expect.element(token).toHaveValue("zph_mcp_••••••••");
  expect(native.token).not.toHaveBeenCalled();
  const row = page.elementLocator(screen.container.querySelector(".token")!);
  await row.getByRole("button", { name: "Copy", exact: true }).click();
  await expect.element(row.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(native.copy).toHaveBeenCalledExactlyOnceWith(SECRET);
  expect(screen.container.innerHTML).not.toContain(SECRET);

  await row.getByRole("button", { name: "Reveal" }).click();
  await expect.element(token).toHaveValue(SECRET);
  await row.getByRole("button", { name: "Hide" }).click();
  await expect.element(token).toHaveValue("zph_mcp_••••••••");
  expect(screen.container.innerHTML).not.toContain(SECRET);

  native.token.mockResolvedValueOnce(null);
  await row.getByRole("button", { name: "Reveal" }).click();
  await expect.element(row.getByRole("alert")).toHaveTextContent("The token could not be read.");
});

test("a new token is made only after saying whom it signs out", async () => {
  await open({ "mcp.enabled": "true" });
  await page.getByRole("button", { name: "Reveal" }).click();
  await page.getByRole("button", { name: "New token" }).click();
  await expect
    .element(page.getByText("only the apps you set up by hand", { exact: false }))
    .toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  expect(native.newToken).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "New token" }).click();
  await page.getByRole("button", { name: "Make new token" }).click();
  await expect.poll(() => native.newToken.mock.calls.length).toBe(1);
  // The old one is no longer the token, so it is not left on the page.
  await expect
    .element(page.getByRole("textbox", { name: "Token", exact: true }))
    .toHaveValue("zph_mcp_••••••••");
});

test("only the regular Spaces are offered, never the private window's", async () => {
  await open({ "mcp.enabled": "true", "mcp.space": "gone" });
  const space = page.getByLabelText("Space agents can use");
  await expect.element(space).toHaveTextContent("A Space not in this profile");
  await space.click();
  await expect.element(page.getByRole("option", { name: "Active Space" })).toBeVisible();
  await expect.element(page.getByRole("option", { name: "Home" })).toBeVisible();
  await page.getByRole("option", { name: "Office" }).click();
  await expect.poll(() => native.settings["mcp.space"]).toBe("office");
  await expect
    .element(page.getByText("Private tabs are never available to them.", { exact: false }))
    .toBeVisible();

  showProfile("incognito");
  await space.click();
  await expect.element(page.getByRole("option", { name: "Active Space" })).toBeVisible();
  expect(page.getByRole("option", { name: "Private" }).elements()).toHaveLength(0);
  await userEvent.keyboard("{Escape}");
});

test("network requests are off at first, and only whole sites the person adds are open", async () => {
  await open({ "mcp.enabled": "true", "mcp.devtools-sites": "old.example" });
  const toggle = page.getByRole("switch", { name: "Show network requests to agents" });
  await expect.element(toggle).not.toBeChecked();
  await expect
    .element(page.getByText("requests can still show personal data", { exact: false }))
    .toBeVisible();
  await toggle.click();
  await expect.poll(() => native.settings["mcp.devtools"]).toBe("true");

  const site = page.getByRole("textbox", { name: "Site", exact: true });
  const saved = () => native.settings["mcp.devtools-sites"];
  await site.fill("*.example.com");
  await userEvent.keyboard("{Enter}");
  await expect.element(page.getByText("Enter one site", { exact: false })).toBeVisible();
  await expect.element(site).toHaveValue("*.example.com");
  await site.fill("http://localhost:5173");
  await userEvent.keyboard("{Enter}");
  await expect.element(page.getByText("always included", { exact: false })).toBeVisible();
  expect(saved()).toBe("old.example");

  await site.fill("https://Staging.example.com/a?b=c");
  await userEvent.keyboard("{Enter}");
  await expect.poll(saved).toBe("old.example\nstaging.example.com");
  await expect.element(site).toHaveValue("");
  await page.getByRole("button", { name: "Remove old.example" }).click();
  await expect.poll(saved).toBe("staging.example.com");

  native.accepts = false;
  await site.fill("other.example");
  await userEvent.keyboard("{Enter}");
  await expect
    .element(page.getByText("The list could not be saved.", { exact: false }))
    .toBeVisible();
  await expect.element(site).toHaveValue("other.example");
});

test("a setup snippet shows dots for the token and copies the real one", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  await told({ state: "listening" });
  const http = page.getByRole("region", { name: "Over HTTP" });
  await expect.element(http).toHaveTextContent('"Authorization: Bearer zph_mcp_••••••••"');
  await http.getByRole("button").click();
  await expect.poll(() => native.copy.mock.calls.length).toBe(1);
  expect(native.copy.mock.calls[0]![0]).toContain(`Bearer ${SECRET}"`);
  expect(screen.container.innerHTML).not.toContain(SECRET);

  await page.getByRole("radio", { name: "Codex CLI" }).click();
  native.token.mockClear();
  const program = page.getByRole("region", { name: "Through the Zephium program" });
  await expect.element(program.getByText("Recommended")).toBeVisible();
  await program.getByRole("button").click();
  await expect.poll(() => native.copy.mock.calls.length).toBe(2);
  expect(native.copy.mock.calls[1]![0]).toContain(`command = '${PROGRAM}'`);
  expect(native.token).not.toHaveBeenCalled();

  native.copy.mockResolvedValueOnce(false);
  await page.getByRole("radio", { name: "Any other" }).click();
  await program.getByRole("button").click();
  await expect.element(program.getByRole("alert")).toHaveTextContent("could not be copied");

  // The address in the text follows the port the server moved to.
  await page.getByRole("radio", { name: "Claude Code" }).click();
  await told({ port: 20500 });
  await expect.element(http).toHaveTextContent("http://127.0.0.1:20500/mcp");
});

test("search and links lead to its rows, and it is in reach without AI, on or off", async () => {
  const found = (query: string) => searchSettings(query).map((result) => result.target);
  expect(found("mcp server")).toContain("mcp.enabled");
  expect(found("access token")).toContain("mcp.token");
  expect(found("codex")).toContain("mcp.enabled");
  expect(found("connect an app")).toContain("mcp.apps");
  expect(found("connect by address")).toContain("mcp.address");
  expect(found("start zephium when")).toContain("mcp.auto-start");
  expect(found("network requests")).toContain("mcp.devtools");
  expect(found("inspect")).toContain("mcp.devtools-sites");
  settings.handleNativeSection("settings.section.mcp.server");
  expect(settings.section()).toBe("mcp");
  expect(settings.highlighted()).toBe("mcp.enabled");

  await open({ "ai.enabled": "false" });
  const section = shownSections().find((shown) => shown.id === "mcp");
  expect(section?.description()).toBe("The apps on this computer that may use Zephium as you.");
  expect(found("connect an app")).toContain("mcp.apps");
  await expect.element(page.getByRole("switch").first()).toBeVisible();
  expect(page.getByRole("button", { name: "Add…" }).elements()).toHaveLength(0);
  expect(page.getByRole("heading", { name: "On this computer" }).elements()).toHaveLength(0);
});

test("the group fits a narrow Settings page in both themes", async () => {
  const screen = await open({ "mcp.enabled": "true" });
  await told({ state: "listening", clients: [mcpClient()] });
  for (const width of [1000, 560]) {
    await page.viewport(width, 2200);
    for (const theme of ["dark", "light"]) {
      document.documentElement.dataset.theme = theme;
      await new Promise((done) => setTimeout(done, 300));
      await page.screenshot({
        path: `../../../../../target/browser-mcp/settings-${width}-${theme}.png`,
      });
    }
    const content = screen.container.querySelector<HTMLElement>(".settings-content")!;
    expect(content.scrollWidth, `at ${width}px`).toBeLessThanOrEqual(content.clientWidth);
  }
  delete document.documentElement.dataset.theme;
});
