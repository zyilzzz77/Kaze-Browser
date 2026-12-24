import type {
  DownloadIndicatorEntry,
  DownloadIndicatorSnapshot,
  DownloadView,
  PrismJobView,
} from "$shared/ipc/bindings";

/** As many files as the recent list holds. */
export const RECENT = 8;

export type RecentItem = {
  entry: DownloadIndicatorEntry;
  /** When it ended, in milliseconds; none while it is on its way. */
  at: number | null;
  /** Why the page's own download failed, which the live list does not say. */
  reason: DownloadView["error"];
};

const DOWN = new Set<DownloadView["state"]>(["failed", "interrupted"]);

const ended = (more: {
  id: string;
  source: DownloadIndicatorEntry["source"];
  filename: string;
  done: boolean;
  received: number | null;
}): DownloadIndicatorEntry => ({
  id: more.id,
  source: more.source,
  site: null,
  thumbnail_url: null,
  filename: more.filename,
  state: more.done ? "completed" : "failed",
  received: more.received,
  total: more.received,
  percent: null,
  speed_bps: 0,
  speed_text: "",
  can_pause: false,
  can_resume: false,
  can_cancel: false,
  can_open: more.done,
  can_reveal: more.done,
  can_hand_over: more.done,
  can_retry: false,
  error: null,
  error_detail: null,
  error_help: null,
  settled_ago_ms: null,
});

const fromHistory = (view: DownloadView): RecentItem | null =>
  view.state === "completed" || DOWN.has(view.state)
    ? {
        entry: ended({
          id: view.id,
          source: "browser",
          filename: view.filename,
          done: view.state === "completed",
          received: Number(view.received),
        }),
        at: Number(view.created_at) * 1000,
        reason: view.error,
      }
    : null;

const fromJob = (job: PrismJobView): RecentItem | null =>
  job.status === "completed" || job.status === "failed"
    ? {
        entry: {
          ...ended({
            id: job.id,
            source: "prism",
            filename:
              job.status === "completed" ? job.file_name : (job.page_title ?? job.file_name),
            done: job.status === "completed",
            received: job.bytes_done,
          }),
          site: job.media_site,
          thumbnail_url: job.thumbnail_url,
          can_retry: job.status === "failed",
          error: job.error,
          error_detail: job.error_detail ?? null,
          error_help: job.error_help ?? null,
        },
        at: (job.created_at ?? 0) * 1000,
        reason: null,
      }
    : null;

/**
 * The Space's latest files, whoever downloaded them: what is on its way, then
 * what ended, the newest first. The live list knows only what this run of the
 * browser saw, so what came before is taken from the two histories. `readAt`
 * is when the live list was read.
 */
export function recentItems(
  live: DownloadIndicatorSnapshot | null,
  readAt: number,
  history: readonly DownloadView[],
  jobs: readonly PrismJobView[],
): RecentItem[] {
  const reasons = new Map(history.map((view) => [view.id, view.error]));
  const seen = new Set<string>();
  const running: RecentItem[] = [];
  const over: RecentItem[] = [];
  for (const entry of live?.entries ?? []) {
    seen.add(entry.id);
    const ago = entry.settled_ago_ms;
    if (ago === null) running.push({ entry, at: null, reason: null });
    else over.push({ entry, at: readAt - ago, reason: reasons.get(entry.id) ?? null });
  }
  for (const item of [...history.map(fromHistory), ...jobs.map(fromJob)])
    if (item && !seen.has(item.entry.id)) over.push(item);
  over.sort((a, b) => (b.at ?? 0) - (a.at ?? 0));
  return [...running, ...over].slice(0, Math.max(RECENT, running.length));
}
