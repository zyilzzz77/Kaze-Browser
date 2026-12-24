import "$styles/global.css";
import { afterEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page, userEvent } from "vitest/browser";
import type { WorkConnectionsResponseV1 } from "$shared/ipc/bindings";
import { tabs } from "$domain/tabs";
import ConnectionsStage from "./ConnectionsStage.svelte";

type Listener = (event: { payload: unknown }) => void;
const native = vi.hoisted(() => ({
  listeners: new Map<string, Listener>(),
  list: vi.fn(),
  check: vi.fn(),
}));
const PROFILE = "00000000000000000000000001";
const listing: WorkConnectionsResponseV1 = {
  version: 1,
  profile: PROFILE,
  clis: [],
  servers: [
    {
      server: {
        id: "notes",
        name: "Notes",
        transport: { kind: "http", url: "https://example.com/mcp", auth: "oauth" },
        enabled: true,
      },
      secrets: [],
      signed_in: true,
    },
  ],
  error: null,
};

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    tabsBootstrap: () => Promise.resolve(),
    workConnections: native.list,
    workCheckConnection: native.check,
  });
});
vi.mock("$shared/ipc/native-events", () => {
  const event = (name: string) => ({
    listen: (listener: Listener) => {
      native.listeners.set(name, listener);
      return Promise.resolve(() => native.listeners.delete(name));
    },
  });
  return {
    events: {
      itemsChanged: event("items"),
      tabChanged: event("tab"),
      browserReturn: event("return"),
      presentationTab: event("presentation"),
    },
  };
});
afterEach(() => tabs.dispose());

let revision = 1;
/** A tab was opened or closed: native sends the whole window again. */
const windowChanges = () =>
  native.listeners.get("items")?.({
    payload: {
      projection_revision: (revision++).toString(16).padStart(32, "0"),
      profile: { id: PROFILE, name: "Work", kind: "default" },
      spaces: [],
      active_space_id: "space",
      nodes: [],
      tabs: [],
      active: null,
      split_group: null,
    },
  });

test("a server being edited stays open, with what was typed, while tabs open and close", async () => {
  native.list.mockResolvedValue(listing);
  native.check.mockImplementation(async (_: string, id: string) => ({
    version: 1,
    profile: PROFILE,
    id,
    outcome: "ready",
    server_name: null,
    tools: [],
    error: null,
  }));
  await page.viewport(1100, 1100);
  void tabs.init();
  windowChanges();
  const screen = await render(ConnectionsStage);
  await screen.getByRole("button", { name: /options/i }).click();
  await userEvent.click(page.getByRole("menuitem", { name: "Edit" }));
  const name = screen.getByLabelText("Name", { exact: true });
  await name.fill("Half typed");
  const [reads, checks] = [native.list.mock.calls.length, native.check.mock.calls.length];

  for (let i = 0; i < 3; i += 1) {
    windowChanges();
    await new Promise((resolve) => setTimeout(resolve, 60));
  }
  await expect.element(name).toHaveValue("Half typed");
  expect(native.list).toHaveBeenCalledTimes(reads);
  expect(native.check).toHaveBeenCalledTimes(checks);
});
