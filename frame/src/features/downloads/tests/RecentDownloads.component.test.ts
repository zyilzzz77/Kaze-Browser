import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type {
  DownloadIndicatorEntry,
  DownloadIndicatorSnapshot,
  DownloadView,
  PrismJobView,
} from "$shared/ipc/bindings";
import { revision, spaceFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";

const native = vi.hoisted(() => ({
  call: vi.fn(),
  prism: vi.fn(),
  jobs: vi.fn(),
  drag: vi.fn(),
  copy: vi.fn(),
  cuts: vi.fn(),
  rects: vi.fn(),
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    downloadCall: native.call,
    downloadIndicatorRects: native.rects,
    airspaceCuts: native.cuts,
    prismDownloadAction: native.prism,
    prismDownloadsList: native.jobs,
    tabsBootstrap: async () => {},
    prismToolsStatus: (async () => null) as never,
    prismThumbnail: async () => null,
    fileDrag: native.drag,
    fileCopy: native.copy,
  });
});

import RecentDownloads from "../components/RecentDownloads.svelte";
import DownloadButton from "../components/DownloadButton.svelte";
import { downloadsMenu } from "../lib/menu.svelte";
import { prism } from "../lib/prism.svelte";
import { tabs } from "$domain/tabs";

const entry = (more: Partial<DownloadIndicatorEntry>): DownloadIndicatorEntry => ({
  id: "1",
  source: "browser",
  site: null,
  thumbnail_url: null,
  filename: "report.pdf",
  state: "completed",
  received: 2048,
  total: 2048,
  percent: 100,
  speed_bps: 0,
  speed_text: "0 B/s",
  can_pause: false,
  can_resume: false,
  can_cancel: false,
  can_open: true,
  can_reveal: true,
  can_hand_over: true,
  can_retry: false,
  error: null,
  error_detail: null,
  error_help: null,
  settled_ago_ms: 10,
  ...more,
});
const snapshot = (entries: DownloadIndicatorEntry[]): DownloadIndicatorSnapshot => ({
  phase: "downloading",
  active_count: 1,
  total_speed_bps: 1024,
  total_speed_text: "1.0 KB/s",
  received_total: 500,
  received_text: "500 B",
  total: 1000,
  percent: 50,
  entries,
  settled_ago_ms: 10,
  settled_ok: true,
});
const running = entry({
  id: "job",
  source: "prism",
  site: "youtube",
  filename: "clip.mp4",
  state: "downloading",
  received: 500,
  percent: 50,
  speed_bps: 1024,
  speed_text: "1.0 KB/s",
  can_pause: true,
  can_cancel: true,
  can_open: false,
  can_reveal: false,
  can_hand_over: false,
  settled_ago_ms: null,
});
const old = (id: string, filename: string, created: number): DownloadView => ({
  id,
  revision: "1",
  created_at: String(created),
  filename,
  source: "https://files.example",
  state: "completed",
  received: "1048576",
  total: "1048576",
  error: null,
  insecure: false,
});

/** What native answers with; a test puts its own in. */
let live: DownloadIndicatorSnapshot;
let past: DownloadView[];
const still = (entries: DownloadIndicatorEntry[], ok = true): DownloadIndicatorSnapshot => ({
  ...snapshot(entries),
  phase: entries.length === 0 ? "idle" : ok ? "completed" : "failed",
  active_count: 0,
  percent: null,
  settled_ok: ok,
});

beforeEach(async () => {
  live = snapshot([running, entry({}), entry({ id: "song", source: "prism", filename: "a.mp3" })]);
  past = [];
  native.call.mockImplementation(async (_profile: string, call: { kind: string }) =>
    call.kind === "indicator"
      ? { kind: "indicator", snapshot: live }
      : call.kind === "list"
        ? {
            kind: "page",
            entries: past,
            next: null,
            supported: true,
            cleanup: { running: false, error: null },
          }
        : { kind: "accepted" },
  );
  native.prism.mockResolvedValue(true);
  native.rects.mockResolvedValue(true);
  native.cuts.mockResolvedValue(true);
  native.drag.mockResolvedValue("dropped");
  native.copy.mockResolvedValue("copied");
  await page.viewport(1000, 720);
});
afterEach(() => {
  downloadsMenu.close();
  delete document.documentElement.dataset.reduceMotion;
  document.querySelector("[data-toolbar]")?.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

const button = () => document.querySelector<HTMLButtonElement>(".downloads-menu-trigger")!;
const panel = () => document.querySelector<HTMLElement>(".recent-downloads");
const row = (name: string) => page.getByRole("listitem").filter({ hasText: name });
const names = () => [...document.querySelectorAll(".row .name")].map((name) => name.textContent);
const changed = () => emitNativeEvent("downloadsChanged", { profile: "profile" });

/** The button at the end of a toolbar, as either layout has it, and its list. */
async function mount(props: { onviewall?: () => void; onsettings?: () => void } = {}) {
  const toolbar = document.createElement("div");
  toolbar.dataset.toolbar = "";
  toolbar.style.cssText = "position:fixed;top:8px;right:60px";
  document.body.append(toolbar);
  await render(DownloadButton, { target: toolbar });
  await render(RecentDownloads, { profile: "profile", ...props });
  await vi.waitFor(() => expect(native.call).toHaveBeenCalled());
}
async function open(props: Parameters<typeof mount>[0] = {}) {
  await mount(props);
  button().click();
  await vi.waitFor(() => expect(panel()).not.toBeNull());
}

test("the button opens and closes the list by a click, and never by passing over it", async () => {
  await mount();
  await userEvent.hover(button());
  await new Promise((done) => setTimeout(done, 300));
  expect(panel()).toBeNull();
  expect(button().getAttribute("aria-haspopup")).toBe("dialog");
  expect(button().getAttribute("aria-expanded")).toBe("false");
  button().click();
  await vi.waitFor(() => expect(panel()).not.toBeNull());
  expect(button().getAttribute("aria-expanded")).toBe("true");
  // Beneath the button, its right edge on the button's, whole in the window.
  const [list, from] = [panel()!, button()].map((on) => on.getBoundingClientRect());
  expect(list!.top).toBeGreaterThanOrEqual(from!.bottom);
  expect(list!.right).toBeCloseTo(from!.right, 0);
  await vi.waitFor(() =>
    expect(native.cuts).toHaveBeenLastCalledWith("recent-downloads", [
      expect.objectContaining({ x: list!.x, y: list!.y, width: list!.width }),
    ]),
  );
  await userEvent.click(button());
  await vi.waitFor(() => expect(panel()).toBeNull());
  expect(native.cuts).toHaveBeenLastCalledWith("recent-downloads", []);

  button().click();
  await vi.waitFor(() => expect(panel()).not.toBeNull());
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(panel()).toBeNull());
  expect(document.activeElement).toBe(button());

  button().click();
  await vi.waitFor(() => expect(panel()).not.toBeNull());
  document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  await vi.waitFor(() => expect(panel()).toBeNull());
});

test("the last file is on top, of either downloader and of earlier runs too", async () => {
  const now = Math.floor(Date.now() / 1000);
  live = still([entry({ filename: "just now.pdf", settled_ago_ms: 1000 })]);
  past = [old("1", "just now.pdf", now - 1), old("2", "yesterday.zip", now - 86_400)];
  vi.spyOn(prism, "jobs").mockReturnValue([
    {
      id: "reel",
      status: "completed",
      file_name: "reel.mp4",
      page_title: "Reel",
      media_site: "instagram",
      thumbnail_url: null,
      bytes_done: 1_363_149,
      error: null,
      created_at: now - 3600,
    } as PrismJobView,
  ]);
  await open();
  await expect.poll(names).toEqual(["just now.pdf", "reel.mp4", "yesterday.zip"]);
  await expect
    .element(row("reel.mp4").getByText(/^Instagram · 1\.3 MB · 1 hr\. ago$/))
    .toBeVisible();
  await row("yesterday.zip").getByRole("button", { name: "Open yesterday.zip" }).click();
  await vi.waitFor(() =>
    expect(native.call).toHaveBeenCalledWith("profile", { kind: "open", id: "2" }),
  );
});

test("both downloaders share one list and each answers its own buttons", async () => {
  const onviewall = vi.fn();
  await open({ onviewall });
  await expect.element(row("clip.mp4").getByText("50% • 1.0 KB/s")).toBeVisible();
  await expect
    .element(row("clip.mp4").getByRole("progressbar"))
    .toHaveAttribute("aria-valuenow", "50");
  await row("clip.mp4").getByRole("button", { name: "Pause" }).click();
  expect(native.prism).toHaveBeenCalledWith({ space_id: null, id: "job", action: "pause" });
  await vi.waitFor(async () => {
    await row("clip.mp4").getByRole("button", { name: "Cancel" }).click();
    expect(native.prism).toHaveBeenCalledWith({ space_id: null, id: "job", action: "cancel" });
  });
  await vi.waitFor(async () => {
    await row("report.pdf").getByRole("button", { name: "Show in folder" }).click();
    expect(native.call).toHaveBeenCalledWith("profile", { kind: "reveal", id: "1" });
  });
  await page.getByRole("button", { name: "Show all" }).click();
  expect(onviewall).toHaveBeenCalledOnce();
  expect(panel()).toBeNull();
});

test("a file that is gone says so in its own row", async () => {
  native.prism.mockResolvedValue(false);
  await open();
  await row("a.mp3").getByRole("button", { name: "Open a.mp3" }).click();
  await expect
    .element(
      row("a.mp3").getByText("That file isn't where it was saved any more.", { exact: false }),
    )
    .toBeVisible();
});

test("only a finished file is copied or dragged, past the threshold", async () => {
  await open();
  await row("a.mp3").getByRole("button", { name: "Copy file a.mp3" }).click();
  expect(native.copy).toHaveBeenCalledWith({ kind: "prism", space_id: null, id: "song" });

  const drag = (name: string, by: number) => {
    const element = row(name).element().querySelector(".body")!;
    const { left, top } = element.getBoundingClientRect();
    for (const [kind, x] of [
      ["pointerdown", 0],
      ["pointermove", by],
    ] as const)
      element.dispatchEvent(
        new PointerEvent(kind, {
          bubbles: true,
          clientX: left + 60 + x,
          clientY: top + 10,
          button: 0,
          buttons: 1,
          pointerId: 1,
          isPrimary: true,
        }),
      );
  };
  drag("report.pdf", 4);
  window.dispatchEvent(new PointerEvent("pointerup"));
  drag("clip.mp4", 40);
  expect(native.drag).not.toHaveBeenCalled();
  let drop = (_: string) => {};
  native.drag.mockReturnValue(new Promise((done) => (drop = done)));
  drag("report.pdf", 5);
  expect(native.drag).toHaveBeenCalledExactlyOnceWith({
    kind: "download",
    profile: "profile",
    id: "1",
  });
  // The other program has the keyboard now; the list waits for the drop.
  window.dispatchEvent(new Event("blur"));
  expect(panel()).not.toBeNull();
  drop("dropped");
  await new Promise((done) => setTimeout(done));
  window.dispatchEvent(new Event("blur"));
  await vi.waitFor(() => expect(panel()).toBeNull());
});

test("a refused video explains itself and can be tried again", async () => {
  live = still(
    [
      entry({
        id: "yt",
        source: "prism",
        site: "youtube",
        filename: "clip.mp4",
        state: "failed",
        can_open: false,
        can_reveal: false,
        can_hand_over: false,
        can_retry: true,
        error: "sign_in_check",
        error_detail: "[youtube] x: Sign in to confirm you’re not a bot",
        error_help: { vpn: "Cloudflare WARP", proxy: false, sign_in: "off" },
      }),
    ],
    false,
  );
  const onsettings = vi.fn();
  await open({ onsettings });
  await expect.element(page.getByText(/^Cloudflare WARP is on\. Turn it off/)).toBeVisible();
  await row("clip.mp4")
    .getByRole("button", { name: /^Retry/ })
    .click();
  expect(native.prism).toHaveBeenCalledWith({ space_id: null, id: "yt", action: "resume" });
  await page.getByRole("button", { name: "Open download settings" }).click();
  expect(onsettings).toHaveBeenCalledOnce();
});

test("nothing downloaded yet is a calm line and the way to the page", async () => {
  live = still([]);
  const onviewall = vi.fn();
  await open({ onviewall });
  await expect.element(page.getByText("No recent downloads")).toBeVisible();
  await page.getByRole("button", { name: "Open Downloads" }).click();
  expect(onviewall).toHaveBeenCalledOnce();
});

test("the button draws a thin ring while files come, ticks once and is itself again", async () => {
  await mount();
  const host = () => button().parentElement!;
  await expect.poll(() => button().title).toBe("Downloads — 1 active · 50%");
  const ring = host().querySelector(".download-ring")!;
  expect(ring.querySelector(".fill")).not.toBeNull();
  expect(getComputedStyle(ring.querySelector(".fill")!).strokeWidth).toBe("1.5px");
  // Nothing about it shines, and it takes no room.
  for (const part of [host(), ring]) {
    expect(getComputedStyle(part).boxShadow).toBe("none");
    expect(getComputedStyle(part).filter).toBe("none");
  }
  expect(host().getBoundingClientRect().width).toBe(28);

  live = still([entry({ id: "job", source: "prism", filename: "clip.mp4" })]);
  changed();
  await expect.poll(() => host().dataset.done).toBe("true");
  expect(host().querySelector(".download-ring")).toBeNull();
  expect(panel()).toBeNull();
  await expect.poll(() => host().dataset.done, { timeout: 3000 }).toBeUndefined();
  expect(button().title).toMatch(/^Downloads( \(|$)/);
  expect(host().querySelector(".mark")).toBeNull();
});

test("a failure leaves a small mark until the list is opened; an old one leaves none", async () => {
  live = still([entry({ state: "failed" })], false);
  await mount();
  const mark = () => button().parentElement!.querySelector(".mark");
  await new Promise((done) => setTimeout(done, 100));
  expect(mark()).toBeNull();
  live = snapshot([running]);
  changed();
  await expect.poll(() => button().title).toContain("1 active");
  live = still([entry({ id: "job", state: "failed" })], false);
  changed();
  await expect.poll(mark).not.toBeNull();
  button().click();
  await expect.poll(mark).toBeNull();
});

test("a file held for its kind asks in the list and marks the button", async () => {
  live = snapshot([
    { ...running, id: "exe", source: "browser", filename: "tool.exe", state: "held", percent: 100 },
  ]);
  await open();
  expect(button().parentElement!.querySelector(".mark")).not.toBeNull();
  await page.getByRole("button", { name: "Keep tool.exe" }).click();
  expect(native.call).toHaveBeenCalledWith("profile", { kind: "keep", id: "exe" });
});

test("with less motion nothing in the button or the list moves", async () => {
  document.documentElement.dataset.reduceMotion = "true";
  live = { ...snapshot([{ ...running, percent: null, total: null }]), percent: null };
  await open();
  await expect.poll(() => document.querySelector(".arc")).not.toBeNull();
  for (const part of [".arc", ".content"])
    expect(getComputedStyle(document.querySelector(part)!).animationName).toBe("none");
});

test("a private Space never shows what the one before it downloaded", async () => {
  live = still([]);
  await tabs.init();
  const show = (space: string, turn: number) =>
    emitNativeEvent("itemsChanged", {
      projection_revision: revision(turn),
      profile: null,
      spaces: [spaceFixture("home", "Home"), spaceFixture("private", "Private")],
      active_space_id: space,
      nodes: [],
      tabs: [],
      active: null,
      split_group: null,
    });
  show("home", 1);
  native.jobs.mockResolvedValue({
    space_id: "home",
    storage_profile: "home",
    space_name: "Home",
    settings: {},
    folder: "C:/Downloads",
    jobs: [{ id: "secret", status: "completed", file_name: "secret.mp4", created_at: 1 }],
  });
  await prism.load();
  await open();
  await expect.poll(names).toEqual(["secret.mp4"]);
  downloadsMenu.close();
  // The window has moved on, and the manager has not answered for it yet.
  show("private", 2);
  await mount();
  document.querySelectorAll<HTMLElement>(".downloads-menu-trigger")[1]!.click();
  await expect.element(page.getByText("No recent downloads").first()).toBeVisible();
  // A Space without a list leaves nothing of the last one behind.
  native.jobs.mockResolvedValue(null);
  await prism.load();
  expect(prism.jobs()).toEqual([]);
  expect(prism.spaceId()).toBeNull();
  tabs.dispose();
});

test("a long name keeps the kind of file a click opens in sight", async () => {
  live = still([entry({ filename: `${"annual report final version ".repeat(6)}.pdf.exe` })]);
  await open();
  const name = document.querySelector<HTMLElement>(".name")!;
  const [stem, box] = [name.querySelector(".stem")!, name.getBoundingClientRect()];
  expect(stem.scrollWidth).toBeGreaterThan(stem.clientWidth);
  const kind = document.createRange();
  kind.selectNodeContents(name.lastChild!);
  expect(kind.toString()).toBe(".exe");
  expect(kind.getBoundingClientRect().right).toBeLessThanOrEqual(box.right + 1);
});
