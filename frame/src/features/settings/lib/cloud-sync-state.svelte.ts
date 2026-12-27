import {
  commands,
  type CloudCategory,
  type CloudProblem,
  type CloudSyncStatus,
} from "$shared/ipc/bindings";
import { events } from "$shared/ipc/native-events";
import { backedUp } from "./cloud-sync";

/** How long a finished backup says so. */
const DONE_MS = 4000;

let current = $state.raw<CloudSyncStatus | null>(null);
let isLoaded = $state(false);
let lastProblem = $state<CloudProblem | null>(null);
let isConnecting = $state(false);
let isExporting = $state(false);
let isDone = $state(false);
let doneTimer: ReturnType<typeof setTimeout> | undefined;

let stopListener: (() => void) | null = null;
let listening: Promise<void> | null = null;
/** Incremented on every push event so an older `cloudSyncStatus()` IPC reply never overwrites newer live state. */
let eventEpoch = 0;
let refreshSeq = 0;

function ensureListener() {
  if (stopListener || listening) return;
  const task = events.cloudSyncChanged.listen((event) => {
    eventEpoch++;
    current = event.payload.status;
    isLoaded = true;
    if (
      event.payload.status.connected &&
      !event.payload.status.signing_in &&
      !event.payload.status.problem
    ) {
      lastProblem = null;
    }
  });
  listening = task.then((unlisten) => {
    stopListener = unlisten;
    listening = null;
  });
}

export const status = () => current;
export const loaded = () => isLoaded;
export const problem = () => lastProblem;
export const done = () => isDone;

export function signingIn(): boolean {
  return (
    isConnecting ||
    Boolean(current?.signing_in) ||
    (current !== null &&
      !current.connected &&
      (current.phase === "signing_in" ||
        current.phase === "connecting" ||
        current.phase === "looking"))
  );
}

function working(): boolean {
  return current !== null && current.phase !== "idle" && current.phase !== "signing_in";
}

export function busy(): boolean {
  return working() || isExporting || signingIn();
}

export async function refresh(): Promise<void> {
  ensureListener();
  const seq = ++refreshSeq;
  const epochAtStart = eventEpoch;
  try {
    const next = await commands.cloudSyncStatus();
    if (seq === refreshSeq && epochAtStart === eventEpoch) {
      current = next;
    }
  } catch {
    if (seq === refreshSeq && epochAtStart === eventEpoch) {
      lastProblem = "failed";
    }
  } finally {
    if (seq === refreshSeq || current !== null) {
      isLoaded = true;
    }
  }
}

export function mount(): () => void {
  ensureListener();
  if (!isConnecting && !isExporting) {
    lastProblem = null;
  }
  void refresh();
  return () => {
    // Keep the global `cloudSyncChanged` subscription and any in-flight OAuth
    // `connect()` promise alive across Settings unmount when the Google tab opens.
  };
}

/** Runs one command and keeps what it says went wrong. */
async function run(
  work: () => Promise<{ status: "ok" } | { status: "error"; error: CloudProblem }>,
): Promise<boolean> {
  lastProblem = null;
  try {
    const answer = await work();
    if (answer.status === "ok") return true;
    if (
      answer.error !== "cancelled" &&
      answer.error !== "held" &&
      !(answer.error === "busy" && current?.signing_in)
    ) {
      lastProblem = answer.error;
    }
  } catch {
    lastProblem = "failed";
  }
  return false;
}

export async function connect(): Promise<void> {
  ensureListener();
  if (signingIn()) return;
  isConnecting = true;
  await run(() => commands.cloudSyncConnect());
  isConnecting = false;
  await refresh();
}

export async function cancel(): Promise<void> {
  await commands.cloudSyncCancel();
}

export async function disconnect(): Promise<void> {
  await run(() => commands.cloudSyncDisconnect());
  await refresh();
}

export async function backUp(overwrite = false): Promise<void> {
  if (!current || busy()) return;
  clearTimeout(doneTimer);
  isDone = false;
  isExporting = true;
  const chosen = backedUp(current);
  const finished = await run(() => commands.cloudSyncExport(chosen, overwrite));
  await refresh();
  isExporting = false;
  if (!finished) return;
  isDone = true;
  doneTimer = setTimeout(() => (isDone = false), DONE_MS);
}

export async function choose(auto: boolean, category?: CloudCategory, on = true): Promise<void> {
  if (!current) return;
  const chosen = current.categories
    .filter((one) => (one.category === category ? on : one.enabled))
    .map((one) => one.category);
  await run(() => commands.cloudSyncSetPreferences(auto, chosen));
  await refresh();
}

export async function openFolder(): Promise<void> {
  if (!(await commands.cloudSyncOpenDriveFolder().catch(() => false))) {
    lastProblem = "failed";
  }
}

/** Resets transient store state between isolated component test cases. */
export function reset() {
  clearTimeout(doneTimer);
  doneTimer = undefined;
  stopListener?.();
  stopListener = null;
  listening = null;
  eventEpoch++;
  refreshSeq++;
  current = null;
  isLoaded = false;
  lastProblem = null;
  isConnecting = false;
  isExporting = false;
  isDone = false;
}
