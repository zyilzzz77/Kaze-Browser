import { listenAll } from "$shared/lib/lifecycle";
import { flushSync } from "svelte";
import { commands } from "$shared/ipc/bindings";
import { settle, type Settlement } from "$domain/operations";
import { events } from "$shared/ipc/native-events";

export type BrowserPage =
  "settings" | "extensions" | "history" | "downloads" | "tasks" | "notes" | "time" | "source";
let page = $state<BrowserPage | null>(null);
// Extensions is a browser-owned tab; when it was opened from Settings, its Back
// returns to Settings rather than to the webpage underneath.
let extensionsFromSettings = false;
let error = $state(false);
let generation = 0;
let navigationEpoch = 0;
let stop: (() => void) | null = null;
let observationLifetime = new AbortController();
let initialized = false;
let initializing: Promise<void> | null = null;
export const currentPage = () => page;
/** A tool open in full: the page a panel's full mode opens. */
export const toolPage = () =>
  page === "tasks" ||
  page === "notes" ||
  page === "time" ||
  page === "history" ||
  page === "downloads";
export const navigationFailed = () => error;
async function initialize(epoch: number) {
  const listeners = await listenAll([
    events.browserReturn.listen(() => {
      if (epoch !== generation) return;
      extensionsFromSettings = false;
      flushSync(() => {
        page = null;
      });
    }),
    events.uiCommand.listen(({ payload }) => {
      if (epoch !== generation) return;
      if (payload === "browser.return-failed") {
        navigationEpoch++;
        error = true;
        return;
      }
      const destination = payload.startsWith("browser.") ? payload.slice(8) : "";
      const confirmed: BrowserPage | null | undefined =
        destination === "return"
          ? null
          : destination === "settings" ||
              destination === "extensions" ||
              destination === "history" ||
              destination === "downloads" ||
              destination === "tasks" ||
              destination === "notes" ||
              destination === "time" ||
              destination === "source"
            ? destination
            : undefined;
      if (confirmed !== undefined) {
        navigationEpoch++;
        if (confirmed === null) {
          extensionsFromSettings = false;
        } else if (confirmed === "extensions" && page === "settings") {
          // Extensions opened from Settings: Back returns to Settings.
          extensionsFromSettings = true;
        } else {
          extensionsFromSettings = false;
        }
        flushSync(() => {
          error = false;
          page = confirmed;
        });
      }
    }),
  ]);
  if (epoch !== generation) {
    for (const unsubscribe of listeners) unsubscribe();
  } else {
    initialized = true;
    stop = () => {
      for (const unsubscribe of listeners) unsubscribe();
    };
  }
}
export function init(): Promise<void> {
  if (initializing) return initializing;
  if (initialized) return Promise.resolve();
  if (observationLifetime.signal.aborted) observationLifetime = new AbortController();
  const task = initialize(++generation);
  initializing = task;
  void task.then(
    () => {
      if (initializing === task) initializing = null;
    },
    () => {
      if (initializing === task) initializing = null;
    },
  );
  return task;
}
export function dispose() {
  generation++;
  observationLifetime.abort();
  initialized = false;
  initializing = null;
  navigationEpoch++;
  stop?.();
  stop = null;
  page = null;
  extensionsFromSettings = false;
  error = false;
}
export async function open(next: BrowserPage | null): Promise<Settlement["outcome"]> {
  const request = ++navigationEpoch;
  const fail = () => {
    if (request === navigationEpoch) error = true;
  };
  error = false;
  try {
    const result = await settle(
      commands.runCommand(`browser.${next ?? "return"}`),
      5000,
      observationLifetime.signal,
    );
    if (result.outcome === "failed" || result.outcome === "rejected") fail();
    return result.outcome;
  } catch {
    fail();
    return "failed";
  }
}

/** Closes the current page, returning to the active webpage. */
export function close() {
  if (page === "extensions" && extensionsFromSettings) return open(null);
  return open(null);
}
