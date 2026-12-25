import { expect, test } from "vitest";
import type { BrowserMcpAppProblem, BrowserMcpAppState } from "$shared/ipc/bindings";
import { mcpApp, mcpAsking } from "$shared/testing/browser-mcp";
import {
  appAct,
  appProblem,
  appState,
  connected,
  disconnected,
  pairingOpen,
  pairingState,
} from "../lib/mcp-apps";

const now = Date.now();
const done = { done: true, problem: null, backup: null, on: true };

test("every state has its words and at most one thing to do", () => {
  const acts: Record<BrowserMcpAppState, string | undefined> = {
    ready: "Connect",
    old_path: "Reconnect",
    manual: "Replace",
    connected: "Disconnect",
    unreadable: undefined,
    not_installed: undefined,
  };
  const words = new Set<string>();
  for (const [state, label] of Object.entries(acts)) {
    const app = mcpApp({ state: state as BrowserMcpAppState });
    expect(appAct(app)?.label, state).toBe(label);
    words.add(appState(app, now));
  }
  expect(words.size).toBe(6);
  const used = mcpApp({ state: "connected", last_used: Math.floor(now / 1000) - 600 });
  expect(appState(used, now)).toMatch(/^Connected · Last used 10 min\.? ago$/u);
  expect(appState({ ...used, last_used: null }, now)).toBe("Connected · Not used yet");
});

test("an app that still has access says so and can be shut out, whatever its settings say", () => {
  const why: Partial<Record<BrowserMcpAppState, string>> = {
    ready: "Its settings no longer name Zephium",
    manual: "Has an entry named zephium that was not made here",
    unreadable: "Its settings cannot be read",
    not_installed: "Not found on this computer",
  };
  for (const [state, reason] of Object.entries(why)) {
    const app = mcpApp({ state: state as BrowserMcpAppState, has_access: true });
    expect(appState(app, now)).toBe(`Still has access · ${reason}`);
    expect(appAct(app)).toEqual({ does: "revoke", label: "Disconnect" });
  }
  // It works, only from another folder; one click sets that right.
  const moved = mcpApp({ state: "old_path", has_access: true });
  expect(appAct(moved)?.label).toBe("Reconnect");
});

test("a connected app is told what it still needs and where the old settings are", () => {
  const backup = String.raw`~\.cursor\mcp.json.zephium-backup`;
  expect(connected(mcpApp(), { ...done, backup })).toEqual({
    tone: "done",
    lines: ["Restart Cursor to finish.", `The old settings are in ${backup}.`],
  });
  const said = (after: "nothing" | "new_session" | "trust") =>
    connected(mcpApp({ after }), done).lines[0];
  expect(said("nothing")).toBe("Cursor can use Zephium now.");
  expect(said("new_session")).toContain("Start a new session in Cursor");
  expect(said("trust")).toContain("choose Trust");
  expect(connected(mcpApp(), { ...done, on: false })).toMatchObject({ tone: "problem" });
});

test("each refusal is told in its own words", () => {
  const problems: BrowserMcpAppProblem[] = [
    "not_installed",
    "unreadable",
    "changed_meanwhile",
    "not_written",
    "command_failed",
    "too_many",
    "unavailable",
  ];
  expect(new Set(problems.map((problem) => appProblem(problem, "Cursor"))).size).toBe(7);
});

test("a command that failed over an old entry names the copy; over none it does not", () => {
  const failed = { ...done, done: false, problem: "command_failed" as const };
  const claude = mcpApp({ name: "Claude Code", file: String.raw`~\.claude.json` });
  expect(connected({ ...claude, state: "manual" }, failed).lines).toContain(
    String.raw`The old settings are in ~\.claude.json.zephium-backup.`,
  );
  expect(connected(claude, failed).lines).toHaveLength(1);
});

test("an app that is out while its settings still name Zephium says both", () => {
  expect(disconnected(mcpApp(), done)).toEqual({
    tone: "done",
    lines: ["Cursor can no longer use Zephium."],
  });
  const left = disconnected(mcpApp(), { ...done, problem: "not_written" });
  expect(left.tone).toBe("problem");
  expect(left.lines[0]).toContain("can no longer use Zephium, but its settings still");
  expect(disconnected(mcpApp(), { ...done, done: false, problem: "unavailable" }).lines[0]).toBe(
    "Zephium could not save this. Try again.",
  );
});

test("how a sign-in stands never holds the code or the app's own name", () => {
  for (const step of [
    "waiting",
    "asking",
    "connected",
    "two_apps",
    "too_many_tries",
    "timed_out",
    "not_kept",
  ] as const) {
    const pairing = mcpAsking({ step });
    expect(pairingState(pairing)).not.toMatch(/402917|Some App/u);
    expect(pairingOpen(pairing)).toBe(step === "waiting" || step === "asking");
  }
  expect(pairingOpen(null)).toBe(false);
});
