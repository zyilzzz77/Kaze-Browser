import type {
  BrowserMcpApp,
  BrowserMcpAppDone,
  BrowserMcpAppProblem,
  BrowserMcpPairing,
} from "$shared/ipc/bindings";
import * as m from "$shared/i18n/messages";
import { ago } from "$shared/lib/ago";
import { formatLocale } from "$shared/lib/format-locale";

/** What the last click on an app did, in lines to read. */
export type McpNote = { tone: "done" | "problem"; lines: string[] };
export type McpAppAct = { does: "connect" | "revoke"; label: string };

export const lastUsed = (at: number | null, now: number): string =>
  at === null ? m.mcp_app_unused() : m.mcp_app_used({ when: ago(at * 1000, now, formatLocale()) });

/** Zephium still lets the app in, though the app's own settings do not show it. */
export const lingers = (app: BrowserMcpApp): boolean =>
  app.has_access && app.state !== "connected" && app.state !== "old_path";

/** How an app stands, in words. */
export function appState(app: BrowserMcpApp, now: number): string {
  if (!lingers(app)) return ownState(app, now);
  const why = app.state === "ready" ? m.mcp_app_entry_gone() : ownState(app, now);
  return `${m.mcp_app_still()} · ${why}`;
}

function ownState(app: BrowserMcpApp, now: number): string {
  switch (app.state) {
    case "ready":
      return m.mcp_app_ready();
    case "connected":
      return `${m.mcp_app_connected()} · ${lastUsed(app.last_used, now)}`;
    case "old_path":
      return m.mcp_app_old_path();
    case "manual":
      return m.mcp_app_manual();
    case "unreadable":
      return m.mcp_app_unreadable();
    case "not_installed":
      return m.mcp_apps_missing();
  }
}

/** The one thing to do with an app, or nothing where a click cannot help. */
export function appAct(app: BrowserMcpApp): McpAppAct | null {
  if (lingers(app)) return { does: "revoke", label: m.mcp_app_disconnect() };
  switch (app.state) {
    case "ready":
      return { does: "connect", label: m.mcp_app_connect() };
    case "old_path":
      return { does: "connect", label: m.mcp_app_reconnect() };
    case "manual":
      return { does: "connect", label: m.mcp_app_replace() };
    case "connected":
      return { does: "revoke", label: m.mcp_app_disconnect() };
    case "unreadable":
    case "not_installed":
      return null;
  }
}

export function appProblem(problem: BrowserMcpAppProblem | null, app: string): string {
  switch (problem) {
    case "not_installed":
      return m.mcp_app_problem_missing({ app });
    case "unreadable":
      return m.mcp_app_problem_unreadable({ app });
    case "changed_meanwhile":
      return m.mcp_app_problem_changed({ app });
    case "not_written":
      return m.mcp_app_problem_write();
    case "command_failed":
      return m.mcp_app_problem_command({ app });
    case "too_many":
      return m.mcp_app_problem_many();
    case "unavailable":
    case null:
      return m.mcp_app_problem_unavailable();
  }
}

const AFTER = {
  nothing: m.mcp_app_after_nothing,
  new_session: m.mcp_app_after_session,
  restart: m.mcp_app_after_restart,
  trust: m.mcp_app_after_trust,
};

export function connected(
  app: BrowserMcpApp,
  result: BrowserMcpAppDone & { on: boolean },
): McpNote {
  if (!result.done) {
    const lines = [appProblem(result.problem, app.name)];
    // The app's own command may have taken the old entry out before it failed.
    // It had one, so there is a copy, which native does not name here.
    if (result.problem === "command_failed" && app.state !== "ready")
      lines.push(m.mcp_app_backup({ file: `${app.file}.zephium-backup` }));
    return { tone: "problem", lines };
  }
  const lines = [
    result.on ? AFTER[app.after]({ app: app.name }) : m.mcp_app_server_off({ app: app.name }),
  ];
  if (result.backup) lines.push(m.mcp_app_backup({ file: result.backup }));
  return { tone: result.on ? "done" : "problem", lines };
}

export function disconnected(app: BrowserMcpApp, result: BrowserMcpAppDone): McpNote {
  if (!result.done) return { tone: "problem", lines: [appProblem(result.problem, app.name)] };
  return result.problem === null
    ? { tone: "done", lines: [m.mcp_app_out({ app: app.name })] }
    : { tone: "problem", lines: [m.mcp_app_out_left({ app: app.name })] };
}

/** Where a sign-in by address stands. The code is never part of it. */
export function pairingState(pairing: BrowserMcpPairing): string {
  switch (pairing.step) {
    case "waiting":
      return m.mcp_address_waiting({
        time: new Intl.DateTimeFormat(formatLocale(), {
          hour: "numeric",
          minute: "2-digit",
        }).format(pairing.until * 1000),
      });
    case "asking":
      return m.mcp_address_asking();
    case "connected":
      return m.mcp_address_connected();
    case "two_apps":
      return m.mcp_address_two_apps();
    case "too_many_tries":
      return m.mcp_address_too_many();
    case "timed_out":
      return m.mcp_address_timed_out();
    case "not_kept":
      return m.mcp_address_not_kept();
  }
}

export const pairingOpen = (pairing: BrowserMcpPairing | null): boolean =>
  pairing?.step === "waiting" || pairing?.step === "asking";
