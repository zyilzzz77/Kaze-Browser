import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { BrowserMcpStatus } from "$shared/ipc/bindings";
import { mcpAction, mcpApp, mcpAsking, mcpClient, mcpStatus } from "$shared/testing/browser-mcp";

const native = vi.hoisted(() => ({
  status: vi.fn(),
  answer: vi.fn(),
  token: vi.fn(),
  listen: vi.fn(),
  set: vi.fn(),
  saving: vi.fn(),
  apps: vi.fn(),
  connect: vi.fn(),
  revoke: vi.fn(),
  pair: vi.fn(),
  saved: "true",
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    browserMcpStatus: native.status,
    browserMcpAnswer: native.answer,
    browserMcpToken: native.token,
    browserMcpApps: native.apps,
    browserMcpConnect: native.connect,
    browserMcpRevoke: native.revoke,
    browserMcpPair: native.pair,
  });
});
vi.mock("$shared/ipc/native-events", () => ({
  events: { browserMcpChanged: { listen: native.listen } },
}));
vi.mock("$domain/preferences", () => ({
  preferences: { set: native.set, saving: native.saving, value: () => native.saved },
}));

import { browserMcp } from "..";

let changed: () => void;
const unlisten = vi.fn();
const flush = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
  vi.useFakeTimers();
  native.saved = "true";
  native.listen.mockImplementation(async (listener: () => void) => {
    changed = listener;
    return unlisten;
  });
  native.status.mockResolvedValue(mcpStatus());
  native.saving.mockReturnValue(false);
  native.set.mockImplementation(async (_key: string, value: string) => {
    native.saved = value;
  });
});
afterEach(() => {
  browserMcp.dispose();
  vi.useRealTimers();
  vi.clearAllMocks();
});

test("nothing is asked at startup while the server is off, not even after an event", async () => {
  await browserMcp.init();
  browserMcp.follow(false);
  changed();
  await flush();
  expect(native.status).not.toHaveBeenCalled();
  expect(browserMcp.status()).toBeNull();
});

test("the switch asks once, and once more when it is turned off", async () => {
  await browserMcp.init();
  browserMcp.follow(true);
  browserMcp.follow(true);
  await flush();
  expect(native.status).toHaveBeenCalledTimes(1);
  expect(browserMcp.status()?.state).toBe("listening");
  native.status.mockResolvedValue(mcpStatus({ state: "off" }));
  browserMcp.follow(false);
  await flush();
  expect(native.status).toHaveBeenCalledTimes(2);
  expect(browserMcp.status()?.state).toBe("off");
});

test("Settings asks while the server is off, and stops hearing once it is closed", async () => {
  native.status.mockResolvedValue(mcpStatus({ state: "off" }));
  const release = browserMcp.watch();
  await flush();
  expect(browserMcp.status()?.state).toBe("off");
  release();
  release();
  browserMcp.dispose();
  expect(unlisten).toHaveBeenCalled();
});

test("a burst of events becomes one question under way and one after it", async () => {
  await browserMcp.init();
  let deliver!: (status: BrowserMcpStatus) => void;
  native.status.mockReturnValueOnce(new Promise((done) => (deliver = done)));
  browserMcp.follow(true);
  await flush();
  for (let event = 0; event < 20; event += 1) changed();
  native.status.mockResolvedValue(mcpStatus({ port: 20000 }));
  deliver(mcpStatus({ port: 47831 }));
  await flush();
  expect(native.status).toHaveBeenCalledTimes(2);
  expect(browserMcp.status()?.port).toBe(20000);
});

test("a question without an answer says so and does not block the next one", async () => {
  await browserMcp.init();
  native.status.mockReturnValueOnce(new Promise(() => {}));
  browserMcp.follow(true);
  await vi.advanceTimersByTimeAsync(5000);
  expect(browserMcp.failed()).toBe(true);
  changed();
  await flush();
  expect(browserMcp.failed()).toBe(false);
  expect(browserMcp.status()?.state).toBe("listening");
});

test("an answer from before dispose is dropped", async () => {
  await browserMcp.init();
  let deliver!: (status: BrowserMcpStatus) => void;
  native.status.mockReturnValueOnce(new Promise((done) => (deliver = done)));
  browserMcp.follow(true);
  await flush();
  browserMcp.dispose();
  deliver(mcpStatus({ clients: [mcpClient()] }));
  await flush();
  expect(browserMcp.status()).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

test("a connected agent is asked about again as time passes; without one nothing runs", async () => {
  await browserMcp.init();
  native.status.mockResolvedValueOnce(mcpStatus({ clients: [mcpClient()] }));
  browserMcp.follow(true);
  await flush();
  expect(browserMcp.clients()).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.status).toHaveBeenCalledTimes(2);
  expect(browserMcp.clients()).toHaveLength(0);
  expect(vi.getTimerCount()).toBe(0);
});

test("a very short call still shows as work for a moment", async () => {
  await browserMcp.init();
  const at = Math.floor(Date.now() / 1000);
  native.status.mockResolvedValue(
    mcpStatus({ clients: [mcpClient()], actions: [mcpAction({ at })] }),
  );
  browserMcp.follow(true);
  await flush();
  expect(browserMcp.working()).toBe(true);
  await vi.advanceTimersByTimeAsync(2000);
  expect(browserMcp.working()).toBe(false);
});

test("an action refused by native, or not taken at all, is never reported as done", async () => {
  native.answer.mockResolvedValueOnce(false).mockRejectedValueOnce(new Error("gone"));
  await expect(browserMcp.answer("1", true)).resolves.toBe(false);
  await expect(browserMcp.answer("1", true)).resolves.toBe(false);
  native.token.mockRejectedValue(new Error("gone"));
  await expect(browserMcp.token()).resolves.toBeNull();
  native.set.mockResolvedValueOnce(undefined);
  await expect(browserMcp.stopServer()).resolves.toBe(false);
  expect(native.set).toHaveBeenCalledWith("mcp.enabled", "false");
  native.saved = "false";
  await expect(browserMcp.stopServer()).resolves.toBe(true);
});

const done = { done: true, problem: null, backup: null };

test("only an app that was let in turns the server on", async () => {
  native.saved = "false";
  native.connect.mockResolvedValueOnce({ ...done, done: false, problem: "not_written" });
  await expect(browserMcp.connect("cursor")).resolves.toMatchObject({ done: false });
  native.connect.mockRejectedValueOnce(new Error("gone"));
  await expect(browserMcp.connect("cursor")).resolves.toMatchObject({
    done: false,
    problem: "unavailable",
  });
  expect(native.set).not.toHaveBeenCalled();
  native.connect.mockResolvedValue(done);
  await expect(browserMcp.connect("cursor")).resolves.toMatchObject({ done: true, on: true });
  expect(native.set).toHaveBeenCalledExactlyOnceWith("mcp.enabled", "true");

  native.saved = "false";
  native.set.mockResolvedValueOnce(undefined);
  await expect(browserMcp.connect("cursor")).resolves.toMatchObject({ done: true, on: false });
});

test("the switch waits for another setting that is being saved", async () => {
  native.saved = "false";
  native.connect.mockResolvedValue(done);
  native.saving.mockReturnValue(true);
  const connecting = browserMcp.connect("cursor");
  await vi.advanceTimersByTimeAsync(400);
  expect(native.set).not.toHaveBeenCalled();
  native.saving.mockReturnValue(false);
  await vi.advanceTimersByTimeAsync(200);
  await expect(connecting).resolves.toMatchObject({ on: true });
});

test("no list of apps is told apart from an empty one by saying it could not be read", async () => {
  native.apps.mockResolvedValueOnce([]).mockRejectedValueOnce(new Error("gone"));
  await expect(browserMcp.apps()).resolves.toBeNull();
  await expect(browserMcp.apps()).resolves.toBeNull();
  native.apps.mockResolvedValueOnce([mcpApp()]);
  await expect(browserMcp.apps()).resolves.toHaveLength(1);
});

test("a sign-in by address turns the server on and waits until it listens", async () => {
  native.saved = "false";
  native.status.mockResolvedValue(mcpStatus({ state: "starting" }));
  native.pair.mockResolvedValueOnce(false).mockResolvedValueOnce(false).mockResolvedValue(true);
  const opening = browserMcp.openPairing();
  await vi.advanceTimersByTimeAsync(400);
  await expect(opening).resolves.toBe(true);
  expect(native.set).toHaveBeenCalledWith("mcp.enabled", "true");
  expect(native.pair.mock.calls).toEqual([[true], [true], [true]]);
});

test("a server that cannot start ends the wait, and so does time", async () => {
  native.pair.mockResolvedValue(false);
  native.status.mockResolvedValue(mcpStatus({ state: "failed", problem: "port_in_use" }));
  await expect(browserMcp.openPairing()).resolves.toBe(false);
  expect(native.pair).toHaveBeenCalledTimes(1);

  native.status.mockResolvedValue(mcpStatus({ state: "starting" }));
  const opening = browserMcp.openPairing();
  await vi.advanceTimersByTimeAsync(11_000);
  await expect(opening).resolves.toBe(false);
});

test("beside a code no agent's request is told, whatever native sends", async () => {
  const ask = {
    id: "7",
    kind: "user_action" as const,
    client: "codex",
    site: null,
    message: "Type 402917",
    reason: null,
    has_tab: false,
    files: [],
    card_brand: null,
    card_last4: null,
    card_label: null,
    fill_cvv: false,
    sender_filter: null,
  };
  await browserMcp.init();
  native.status.mockResolvedValue(mcpStatus({ asks: [ask], pairing: mcpAsking() }));
  browserMcp.follow(true);
  await flush();
  expect(browserMcp.signingIn()?.code).toBe("402917");
  expect(browserMcp.asks()).toEqual([]);
  native.status.mockResolvedValue(
    mcpStatus({ asks: [ask], pairing: mcpAsking({ step: "timed_out" }) }),
  );
  changed();
  await flush();
  expect(browserMcp.signingIn()).toBeNull();
  expect(browserMcp.asks()).toEqual([ask]);
});
