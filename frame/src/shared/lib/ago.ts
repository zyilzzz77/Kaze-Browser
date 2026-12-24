import * as m from "$shared/i18n/messages";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** When something last happened: "now", "5 min ago", "yesterday", a date. */
export function ago(then: number, now = Date.now(), locale?: string): string {
  const since = Math.max(0, now - then);
  if (since < MINUTE) return m.assist_history_now();
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "short" });
  if (since < HOUR) return relative.format(-Math.floor(since / MINUTE), "minute");
  if (since < DAY) return relative.format(-Math.floor(since / HOUR), "hour");
  if (since < 7 * DAY) return relative.format(-Math.floor(since / DAY), "day");
  // A date from another year says which: the same day a year apart would
  // otherwise read the same.
  const at = new Date(then);
  const sameYear = at.getFullYear() === new Date(now).getFullYear();
  return new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    ...(sameYear ? {} : { year: "numeric" }),
  }).format(at);
}
