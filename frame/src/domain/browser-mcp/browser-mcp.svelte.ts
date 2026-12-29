/**
 * The browser's own MCP server, as native last described it: whether it runs,
 * which agents are connected, what they did and what they ask of the person.
 * It is asked only while the server is on or Settings shows it.
 */
import {
  commands,
  type BrowserMcpAction,
  type BrowserMcpApp,
  type BrowserMcpAppDone,
  type BrowserMcpAsk,
  type BrowserMcpClient,
  type BrowserMcpGrant,
  type BrowserMcpPairing,
  type BrowserMcpSetup,
  type BrowserMcpSkillActionResult,
  type BrowserMcpSkillsStatus,
  type BrowserMcpStatus,
} from "$shared/ipc/bindings";
import { events } from "$shared/ipc/native-events";
import { observe, pause } from "$shared/lib/observe";
import { preferences } from "$domain/preferences";

const ANSWER_MS = 5000;
/** An agent that went quiet leaves the list by time alone, without an event. */
const AGING_MS = 60_000;
/** A call can take a few milliseconds; its mark stays long enough to be seen. */
const WORKING_MS = 2000;
/** For the server to come up, or for another setting to finish saving. */
const START_MS = 10_000;
const LOOK_MS = 150;

let view = $state.raw<BrowserMcpStatus | null>(null);
let unread = $state(false);
let active = $state(false);

let on = false;
let watchers = 0;
let lifecycle = 0;
let reading: Promise<void> | null = null;
let again = false;
let stop: (() => void) | null = null;
let initializing: Promise<void> | null = null;
let aging: ReturnType<typeof setTimeout> | undefined;
let resting: ReturnType<typeof setTimeout> | undefined;

export const status = (): BrowserMcpStatus | null => view;
/** The last question had no answer; what is shown may be old. */
export const failed = () => unread;
export const clients = (): BrowserMcpClient[] => view?.clients ?? [];
export const actions = (): BrowserMcpAction[] => view?.actions ?? [];
/** The apps that signed in by address. */
export const grants = (): BrowserMcpGrant[] => view?.grants ?? [];
/** An app signing in by address, or how the last one ended. */
export const pairing = (): BrowserMcpPairing | null => view?.pairing ?? null;
/** The app the person has a code for, while it asks. */
export const signingIn = (): BrowserMcpPairing | null =>
  view?.pairing?.step === "asking" ? view.pairing : null;
/** None beside a code: it must not be typed for an agent's request. */
export const asks = (): BrowserMcpAsk[] => (signingIn() ? [] : (view?.asks ?? []));
/** An agent is at work, or was a moment ago. */
export const working = () => active;

function apply(next: BrowserMcpStatus) {
  view = next;
  unread = false;
  clearTimeout(aging);
  if (next.clients.length > 0) aging = setTimeout(() => void refresh(), AGING_MS);

  const busy = next.clients.some((client) => client.busy);
  const latest = next.actions[0];
  const since = latest ? Date.now() - (latest.at * 1000 + latest.duration_ms) : Infinity;
  clearTimeout(resting);
  active = next.clients.length > 0 && (busy || since < WORKING_MS);
  if (active && !busy) resting = setTimeout(() => (active = false), WORKING_MS);
}

/** One question at a time; what changes meanwhile is asked once more after it,
 *  and whoever waits is let go only with that answer in. */
function refresh(): Promise<void> {
  if (reading) {
    again = true;
    return reading;
  }
  const mine = lifecycle;
  const task = (async () => {
    do {
      again = false;
      const reply = await observe(
        Promise.resolve().then(() => commands.browserMcpStatus()),
        ANSWER_MS,
      );
      if (mine !== lifecycle) return;
      if (reply.state === "received") apply(reply.value);
      else unread = true;
    } while (again);
    reading = null;
  })();
  reading = task;
  return task;
}

export function init(): Promise<void> {
  if (initializing) return initializing;
  if (stop) return Promise.resolve();
  const mine = lifecycle;
  const task = events.browserMcpChanged
    .listen(() => {
      if (on || watchers > 0 || view) void refresh();
    })
    .then((unlisten) => {
      if (mine === lifecycle) stop = unlisten;
      else unlisten();
    });
  initializing = task;
  const done = () => {
    if (initializing === task) initializing = null;
  };
  void task.then(done, done);
  return task;
}

/** Follows the saved switch. Off from the start, nothing is asked. */
export function follow(enabled: boolean) {
  if (on === enabled) return;
  on = enabled;
  if (enabled || view) void refresh();
}

/** Settings shows the server, on or off, until the returned function runs. */
export function watch(): () => void {
  watchers += 1;
  void init().catch(() => {});
  void refresh();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    watchers -= 1;
  };
}

export function dispose() {
  lifecycle += 1;
  clearTimeout(aging);
  clearTimeout(resting);
  stop?.();
  stop = null;
  initializing = null;
  reading = null;
  again = false;
  on = false;
  watchers = 0;
  view = null;
  unread = false;
  active = false;
}

async function asked(request: () => Promise<boolean>): Promise<boolean> {
  try {
    return await request();
  } catch {
    return false;
  }
}

/** Ends every session. An agent that still has the token can come back. */
export async function disconnect(): Promise<boolean> {
  const done = await asked(() => commands.browserMcpDisconnect());
  void refresh();
  return done;
}

/** Turns the server off for good; whether the saved switch now says so. */
export async function stopServer(): Promise<boolean> {
  await preferences.set("mcp.enabled", "false");
  return preferences.value("mcp.enabled") === "false";
}

/** Turns the server on; whether the saved switch now says so. Settings are
 *  saved one at a time, so another one is let finish first. */
async function turnOn(): Promise<boolean> {
  const deadline = Date.now() + START_MS;
  while (preferences.saving() && Date.now() < deadline) await pause(LOOK_MS);
  await preferences.set("mcp.enabled", "true");
  return preferences.value("mcp.enabled") === "true";
}

const lost: BrowserMcpAppDone = { done: false, problem: "unavailable", backup: null };

/** The apps this computer may have; null when they could not be read. */
export async function apps(): Promise<BrowserMcpApp[] | null> {
  try {
    const found = await commands.browserMcpApps();
    return found.length > 0 ? found : null;
  } catch {
    return null;
  }
}

/** Lets an app in, and only then turns the server on for it. `on` is false
 *  when the app is connected but the server stayed off. */
export async function connect(app: string): Promise<BrowserMcpAppDone & { on: boolean }> {
  let result = lost;
  try {
    result = await commands.browserMcpConnect(app);
  } catch {
    /* Told like any other failure. */
  }
  const on = result.done ? await turnOn() : true;
  await refresh();
  return { ...result, on };
}

/** Shuts out one app: one on this computer, or one that signed in by address. */
export async function revoke(id: string): Promise<BrowserMcpAppDone> {
  let result = lost;
  try {
    result = await commands.browserMcpRevoke(id);
  } catch {
    /* Told like any other failure. */
  }
  await refresh();
  return result;
}

/** Lets one new app sign in by address, with the server turned on for it. */
export async function openPairing(): Promise<boolean> {
  const mine = lifecycle;
  if (!(await turnOn())) return false;
  const deadline = Date.now() + START_MS;
  // Just turned on, the server needs a moment before it takes the request.
  while (mine === lifecycle) {
    const open = await asked(() => commands.browserMcpPair(true));
    await refresh();
    if (open) return true;
    if (view?.state === "failed" || Date.now() >= deadline) return false;
    await pause(LOOK_MS);
  }
  return false;
}

/** Ends the sign-in, or takes away the word about how the last one ended. */
export async function closePairing(): Promise<boolean> {
  const done = await asked(() => commands.browserMcpPair(false));
  await refresh();
  return done;
}

/** The person's answer to an agent: done, or not going to. */
export async function answer(id: string, done: boolean): Promise<boolean> {
  const taken = await asked(() => commands.browserMcpAnswer(id, done));
  void refresh();
  return taken;
}

/** Brings the target tab of an open handoff card to the front. */
export async function focusAskTab(id: string): Promise<boolean> {
  return asked(() => commands.browserMcpFocusAskTab(id));
}

/** The token itself. It is never kept here: whoever shows it lets it go. */
export async function token(): Promise<string | null> {
  try {
    return await commands.browserMcpToken();
  } catch {
    return null;
  }
}

/** A new token signs out the apps that were set up by hand. */
export async function newToken(): Promise<boolean> {
  const made = await asked(() => commands.browserMcpNewToken());
  void refresh();
  return made;
}

export async function setup(): Promise<BrowserMcpSetup | null> {
  try {
    return await commands.browserMcpSetup();
  } catch {
    return null;
  }
}

/** On the clipboard, but in no clipboard history: it may hold the token. */
export const copy = (text: string): Promise<boolean> => asked(() => commands.browserMcpCopy(text));

const skillFailed: BrowserMcpSkillActionResult = {
  done: false,
  changed: false,
  backup: null,
  error: "Skill operation failed.",
};

/** Inspects built-in MCP Prompts and locally detected AI skill harnesses. */
export async function skillsStatus(): Promise<BrowserMcpSkillsStatus | null> {
  try {
    return await commands.browserMcpSkillsStatus();
  } catch {
    return null;
  }
}

/** Atomically installs or updates Zephium's `SKILL.md` for one local harness. */
export async function installSkill(targetId: string): Promise<BrowserMcpSkillActionResult> {
  try {
    return await commands.browserMcpInstallSkill(targetId);
  } catch {
    return skillFailed;
  }
}

/** Safely removes Zephium's `SKILL.md` from one local harness. */
export async function uninstallSkill(targetId: string): Promise<BrowserMcpSkillActionResult> {
  try {
    return await commands.browserMcpUninstallSkill(targetId);
  } catch {
    return skillFailed;
  }
}

/** Reads the embedded master `SKILL.md` text for 1-click Copy. */
export async function skillMarkdown(): Promise<string | null> {
  try {
    return await commands.browserMcpSkillMarkdown();
  } catch {
    return null;
  }
}
