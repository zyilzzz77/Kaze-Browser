import * as m from "$shared/i18n/messages";
import type { CloudCategory, CloudProblem, CloudSyncStatus } from "$shared/ipc/bindings";
import { formatLocale } from "$shared/lib/format-locale";

/** Every category in the order its folder is listed. */
export const categories: Record<CloudCategory, { title: () => string; note?: () => string }> = {
  bookmarks: { title: m.cloud_bookmarks },
  passwords: { title: m.cloud_passwords },
  settings: { title: m.cloud_settings },
  spaces: { title: m.cloud_spaces, note: m.cloud_spaces_note },
  adblock: { title: m.cloud_adblock },
  extensions: { title: m.cloud_extensions, note: m.cloud_extensions_note },
};

const problems: Record<CloudProblem, () => string> = {
  busy: m.cloud_problem_busy,
  held: m.cloud_problem_held,
  needs_passphrase: m.cloud_problem_needs_passphrase,
  wrong_passphrase: m.cloud_problem_wrong_passphrase,
  weak_passphrase: m.cloud_passphrase_short,
  cancelled: m.cloud_problem_cancelled,
  timed_out: m.cloud_problem_timed_out,
  denied: m.cloud_problem_denied,
  missing_permission: m.cloud_problem_missing_permission,
  signed_out: m.cloud_problem_signed_out,
  offline: m.cloud_problem_offline,
  google_busy: m.cloud_problem_google_busy,
  drive_full: m.cloud_problem_drive_full,
  gone: m.cloud_problem_gone,
  unreadable: m.cloud_problem_unreadable,
  too_large: m.cloud_problem_too_large,
  unavailable: m.cloud_unavailable,
  failed: m.cloud_problem_failed,
};
export const problemText = (problem: CloudProblem) => problems[problem]();

/** What the hero says while a Google sign-in is still under way. */
export function signInText(status: CloudSyncStatus | null): string {
  switch (status?.phase) {
    case "connecting":
      return m.cloud_phase_connecting();
    case "looking":
      return m.cloud_phase_preparing();
    default:
      return m.cloud_waiting();
  }
}

/** What is happening now, or null while nothing is. */
export function progressText(status: CloudSyncStatus): string | null {
  switch (status.phase) {
    case "idle":
    case "signing_in":
      return null;
    case "connecting":
      return m.cloud_phase_connecting();
    case "looking":
      return status.signing_in ? m.cloud_phase_preparing() : m.cloud_phase_looking();
    case "sealing":
      return m.cloud_phase_sealing();
    case "uploading":
      return status.at
        ? m.cloud_phase_uploading_one({ folder: status.at })
        : m.cloud_phase_uploading();
    case "finishing":
      return m.cloud_phase_finishing();
    case "downloading":
      return m.cloud_phase_downloading();
    case "restoring":
      return m.cloud_phase_restoring();
  }
}

/** What a backup takes now: logins only once there is something to seal them
 *  with. */
export const backedUp = (status: CloudSyncStatus): CloudCategory[] =>
  status.categories
    .filter((one) => one.enabled && (one.category !== "passwords" || status.has_passphrase))
    .map((one) => one.category);

/** Unix seconds, as Rust says them, in words. */
export function savedAt(seconds: string): string {
  const at = new Date(Number(seconds) * 1000);
  if (Number.isNaN(at.getTime())) return "";
  return new Intl.DateTimeFormat(formatLocale(), {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(at);
}

/** As long as Rust asks for. */
const MIN_PASSPHRASE = 10;
export const longEnough = (passphrase: string) => [...passphrase].length >= MIN_PASSPHRASE;
