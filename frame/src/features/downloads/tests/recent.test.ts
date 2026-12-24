import { describe, expect, it } from "vitest";
import type {
  DownloadIndicatorEntry,
  DownloadIndicatorSnapshot,
  DownloadView,
  PrismJobView,
} from "$shared/ipc/bindings";
import { RECENT, recentItems } from "../lib/recent";

const live = (...entries: Partial<DownloadIndicatorEntry>[]) =>
  ({ entries }) as DownloadIndicatorSnapshot;
const view = (id: string, created: number, more: Partial<DownloadView> = {}) =>
  ({
    id,
    filename: id,
    created_at: String(created),
    state: "completed",
    received: "10",
    error: null,
    ...more,
  }) as DownloadView;
const job = (id: string, created: number, more: Partial<PrismJobView> = {}) =>
  ({
    id,
    file_name: id,
    page_title: null,
    status: "completed",
    created_at: created,
    ...more,
  }) as PrismJobView;
const ids = (items: ReturnType<typeof recentItems>) => items.map(({ entry }) => entry.id);

describe("the recent downloads", () => {
  it("puts what is on its way first, then the newest end, whoever downloaded it", () => {
    const items = recentItems(
      live({ id: "ended", settled_ago_ms: 5_000 }, { id: "coming", settled_ago_ms: null }),
      100_000,
      [view("browser", 90), view("older", 20)],
      [job("prism", 97)],
    );
    expect(ids(items)).toEqual(["coming", "prism", "ended", "browser", "older"]);
  });

  it("lists a file once, and tells why the page's own failed", () => {
    const [item, ...rest] = recentItems(
      live({ id: "a", state: "failed", settled_ago_ms: 1 }),
      1_000,
      [view("a", 1, { state: "failed", error: "disk_full" })],
      [],
    );
    expect(rest).toEqual([]);
    expect(item?.reason).toBe("disk_full");
  });

  it("offers of an old file what its end allows, and leaves out what never ended", () => {
    const items = recentItems(
      null,
      0,
      [view("held", 4, { state: "held" }), view("gone", 3, { state: "cancelled" })],
      [
        job("failed", 2, { status: "failed", page_title: "A song", error: "network" }),
        job("whole", 1),
        job("queued", 5, { status: "queued" }),
      ],
    );
    expect(ids(items)).toEqual(["failed", "whole"]);
    expect(items[0]?.entry).toMatchObject({ filename: "A song", can_retry: true, can_open: false });
    expect(items[1]?.entry).toMatchObject({ can_hand_over: true, can_reveal: true });
  });

  it("stops at a handful, and never hides one that is on its way", () => {
    const many = Array.from({ length: 12 }, (_, index) => view(`f${index}`, index));
    expect(recentItems(null, 0, many, [])).toHaveLength(RECENT);
    const coming = Array.from({ length: 11 }, (_, index) => ({
      id: `c${index}`,
      settled_ago_ms: null,
    }));
    expect(recentItems(live(...coming), 0, many, [])).toHaveLength(11);
  });
});
