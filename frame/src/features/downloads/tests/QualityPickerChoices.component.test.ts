import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { MediaProbeView, PrismJobView, PrismSettings } from "$shared/ipc/bindings";
import "$styles/global.css";
import PrismChrome from "../components/PrismChrome.svelte";
import { tabs } from "$domain/tabs";
import { prism } from "../lib/prism.svelte";

type Listener = (event: { payload: unknown }) => void;
const native = vi.hoisted(() => ({
  listeners: new Map<string, Listener>(),
  tools: vi.fn(),
  install: vi.fn(),
  probe: vi.fn(),
  download: vi.fn(),
  lookup: vi.fn(),
  list: vi.fn(),
  action: vi.fn(),
  bulk: vi.fn(),
  start: vi.fn(),
  quick: vi.fn(),
  save: vi.fn(),
  thumbnail: vi.fn(),
  cuts: vi.fn(async (_key: string, _cuts: unknown[]) => true),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    tabsBootstrap: () => Promise.resolve(),
    prismPickerTab: () => Promise.resolve(true),
    airspaceCuts: native.cuts,
    prismToolsStatus: native.tools,
    prismToolsInstallOrUpdate: native.install,
    prismMediaProbe: native.probe,
    prismMediaDownload: native.download,
    prismAudioLookup: native.lookup,
    prismDownloadsList: native.list,
    prismDownloadAction: native.action,
    prismDownloadsBulk: native.bulk,
    prismDownloadStart: native.start,
    prismMediaQuickDownload: native.quick,
    prismSettingsSave: native.save,
    prismThumbnail: native.thumbnail,
  });
});
vi.mock("$shared/ipc/native-events", () => {
  const event = (name: string) => ({
    listen: (listener: Listener) => {
      native.listeners.set(name, listener);
      return Promise.resolve(() => native.listeners.delete(name));
    },
  });
  return {
    events: {
      itemsChanged: event("items"),
      tabChanged: event("tab"),
      browserReturn: event("return"),
      presentationTab: event("presentation"),
      prismJobChanged: event("job"),
      prismToolsChanged: event("tools"),
      prismMediaDetected: event("media"),
      prismPickerRequested: event("picker"),
      prismNotice: event("notice"),
    },
  };
});

const ready = {
  ready: true,
  yt_dlp: { available: true, managed: true, version: "2026.11.01" },
  ffmpeg: { available: true, managed: true, version: "7.1" },
  ffprobe: { available: true, managed: true, version: "7.1" },
};
const settings: PrismSettings = {
  max_connections: 8,
  max_concurrent: 3,
  speed_limit_kib: 0,
  accelerate_browser_downloads: true,
  accelerate_min_mib: 8,
  default_video_quality: "best_mp4_1080p",
  auto_download_on_button_click: true,
  use_space_cookies_for_media: true,
  youtube_space_cookies: false,
  floating_button: true,
  image_button_search: true,
  image_button_web: false,
  subtitles: false,
};
const probe: MediaProbeView = {
  url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
  title: "A very good video",
  site: "youtube",
  uploader: "Channel",
  duration_secs: 212,
  thumbnail_url: null,
  has_subtitles: true,
  choices: [
    {
      id: "137",
      audio: false,
      label: "1080p",
      detail: "",
      height: 1080,
      lines: 1080,
      est_bytes: 52_428_800,
      container: "mp4",
    },
  ],
};
const job = (patch: Partial<PrismJobView>): PrismJobView => ({
  id: "01J0000000000000000000000A",
  kind: "file",
  url: "https://example.com/setup.exe",
  file_name: "setup.exe",
  dir: "C:\\Downloads",
  status: "downloading",
  bytes_done: 50,
  total_bytes: 200,
  speed_bps: 1024,
  eta_secs: 12,
  active_connections: 4,
  segments: [
    { start: 0, end: 100, pos: 40, status: "active" },
    { start: 100, end: 200, pos: 110, status: "active" },
  ],
  storage_profile: "01J000000000000000000000SP",
  media_site: null,
  thumbnail_url: null,
  page_title: null,
  format_preset: null,
  error: null,
  error_detail: null,
  error_help: null,
  sign_in: null,
  created_at: 2,
  ...patch,
});

const media = {
  url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
  site: "youtube" as const,
  title: "A very good video",
  thumbnail_url: null,
};

beforeEach(() => {
  native.list.mockResolvedValue({
    space_id: "01J000000000000000000000S1",
    space_name: "Work",
    storage_profile: "01J000000000000000000000SP",
    settings,
    jobs: [],
    folder: "C:\\Users\\me\\Downloads",
  });
  native.tools.mockResolvedValue(ready);
  native.probe.mockResolvedValue({ kind: "found", probe });
  native.install.mockResolvedValue(true);
  native.action.mockResolvedValue(true);
  native.bulk.mockResolvedValue(true);
  native.thumbnail.mockResolvedValue(null);
  prism.init();
});

afterEach(() => {
  vi.restoreAllMocks();
  tabs.dispose();
  prism.closePicker();
  prism.dismissNotice();
  prism.dispose();
  native.listeners.clear();
  vi.clearAllMocks();
});

// Every title, sound or loading change of any tab is a new tab state.
let revision = 1;
const stamp = () => (revision++).toString(16).padStart(32, "0");
const row = () => ({ id: "tab-1", projection_revision: stamp(), title: `Title ${revision}` });
const snapshot = (space = "01J000000000000000000000S1") =>
  native.listeners.get("items")?.({
    payload: {
      projection_revision: stamp(),
      profile: { id: "p", name: "Work", kind: "default" },
      spaces: [{ id: space }],
      active_space_id: space,
      nodes: [],
      tabs: [row()],
      active: "tab-1",
      split_group: null,
    },
  });
const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
/** The tab changes, and anything that follows from it has happened. */
async function tabChanges() {
  native.listeners.get("tab")?.({ payload: row() });
  snapshot();
  await pause(60);
}
/** A quality's name may be followed by its size. */
const radio = (name: string) =>
  page.getByRole("radio", { name: new RegExp(`^${name}(\\s*~.*)?$`) });
const pick = (name: string) => userEvent.click(radio(name));
const chosen = (name: string) => expect.element(radio(name)).toBeChecked();
const press = () => userEvent.click(page.getByRole("button", { name: "Download", exact: true }));

async function chrome() {
  void tabs.init();
  snapshot();
  render(PrismChrome, { onopen: () => {} });
  await expect.poll(() => prism.settings()).not.toBeNull();
}
async function open(site = "youtube", url = media.url) {
  await chrome();
  prism.openPicker({ ...media, site: site as typeof media.site, url }, "tab-1");
  await expect.element(page.getByRole("dialog", { name: "Download video" })).toBeVisible();
  await expect.element(page.getByText(/^Reading/)).not.toBeInTheDocument();
}

// A post of these sites has one file with picture and sound together.
const together = {
  ...probe,
  choices: [{ ...probe.choices[0]!, id: "0", height: null, lines: null, est_bytes: 1_048_576 }],
};
test.each([
  ["youtube", media.url, probe],
  ["tiktok", "https://www.tiktok.com/@a/video/1", together],
  ["instagram", "https://www.instagram.com/reel/a/", together],
  ["threads", "https://www.threads.net/@a/post/1", together],
  ["x", "https://x.com/a/status/1", together],
  ["facebook", "https://www.facebook.com/watch/?v=1", together],
  ["reddit", "https://www.reddit.com/r/a/comments/1/b/", together],
  ["video", "https://example.com/v.mp4", together],
])("what is chosen for %s stays chosen while the tab changes", async (site, url, found) => {
  native.probe.mockResolvedValue({ kind: "found", probe: { ...found, url } });
  native.download.mockResolvedValue({ kind: "started", job: job({ kind: "media" }) });
  await open(site, url);
  await pick("Audio");
  await tabChanges();
  await chosen("Audio");
  await pick("MP3, 192 kbps");
  await tabChanges();
  await chosen("MP3, 192 kbps");

  await pick("Video");
  await pick("MP4, 720p");
  await tabChanges();
  await chosen("Video");
  await chosen("MP4, 720p");
  await pick("MP4, 480p");
  await tabChanges();
  await chosen("MP4, 480p");

  // Each side still has its own.
  await pick("Audio");
  await chosen("MP3, 192 kbps");
  await press();
  expect(native.download).toHaveBeenLastCalledWith(
    expect.objectContaining({ url, preset: "mp3_192k" }),
  );
});

test("Video and Audio can be switched any number of times", async () => {
  native.download.mockResolvedValue({ kind: "started", job: job({ kind: "media" }) });
  await open();
  await pick("MP4, 720p");
  for (let i = 0; i < 4; i += 1) {
    await pick("Audio");
    await chosen("MP3, 320 kbps");
    await tabChanges();
    await pick("Video");
    await chosen("MP4, 720p");
  }
  await press();
  expect(native.download).toHaveBeenLastCalledWith(expect.objectContaining({ preset: "mp4_720p" }));
});

test("Audio chosen while the qualities are being read stays, and Video is free after", async () => {
  let answer = (_: unknown) => {};
  native.probe.mockReturnValue(new Promise((resolve) => (answer = resolve)));
  await chrome();
  prism.openPicker(media, "tab-1");
  await pick("Audio");
  await tabChanges();
  answer({ kind: "found", probe });
  await expect.element(page.getByText(/^Reading/)).not.toBeInTheDocument();
  await tabChanges();
  await chosen("Audio");
  await pick("Video");
  for (const quality of ["MP4, 720p", "MP4, 480p"]) {
    await pick(quality);
    await tabChanges();
    await chosen(quality);
  }
});

test("a Space that saves audio opens on Audio, and leaves Video alone once chosen", async () => {
  const view = await native.list();
  native.list.mockResolvedValue({
    ...view,
    settings: { ...settings, default_video_quality: "mp3_192k" },
  });
  await open();
  await chosen("MP3, 192 kbps");
  await pick("Video");
  await tabChanges();
  await chosen("Video");
});

test("the sign-in choice stays, and the video is not read once more", async () => {
  await open();
  await userEvent.click(page.getByRole("checkbox", { name: /sign-in/i }));
  await expect.poll(() => native.probe.mock.calls.length).toBe(2);
  await tabChanges();
  await expect.element(page.getByRole("checkbox", { name: /sign-in/i })).toBeChecked();
  expect(native.probe).toHaveBeenCalledTimes(2);
});

test("preferences that arrive after the picker still count, until something is chosen", async () => {
  let arrive = (_: unknown) => {};
  const view = await native.list();
  native.list.mockReturnValue(new Promise((resolve) => (arrive = resolve)));
  // A fresh store has none.
  vi.spyOn(prism, "settings").mockReturnValue(null);
  void tabs.init();
  snapshot();
  render(PrismChrome, { onopen: () => {} });
  prism.openPicker(media, "tab-1");
  await chosen("Best MP4, up to 1080p");
  await pick("MP4, 480p");
  vi.mocked(prism.settings).mockRestore();
  arrive({ ...view, settings: { ...settings, default_video_quality: "mp4_720p" } });
  await tabChanges();
  await chosen("MP4, 480p");
});

test("the list is read again for another Space, not for every tab change", async () => {
  await chrome();
  const before = native.list.mock.calls.length;
  for (let i = 0; i < 3; i += 1) await tabChanges();
  expect(native.list).toHaveBeenCalledTimes(before);
  snapshot("01J000000000000000000000S2");
  await expect.poll(() => native.list.mock.calls.length).toBe(before + 1);
});

test("another Space closes the picker and never lends its sign-in", async () => {
  const x = { ...media, site: "x" as const, url: "https://x.com/a/status/1" };
  const view = await native.list();
  await chrome();
  prism.openPicker(x, "tab-1");
  await expect.element(page.getByRole("checkbox", { name: /sign-in/i })).toBeChecked();

  let arrive = (_: unknown) => {};
  native.list.mockReturnValue(new Promise((resolve) => (arrive = resolve)));
  snapshot("01J000000000000000000000S2");
  await expect.element(page.getByRole("dialog")).not.toBeInTheDocument();

  // Opened before the new Space has said what it allows.
  prism.openPicker(x, "tab-2");
  await expect.element(page.getByRole("checkbox", { name: /sign-in/i })).not.toBeChecked();
  await pick("Audio");
  arrive({
    ...view,
    space_id: "01J000000000000000000000S2",
    settings: { ...settings, use_space_cookies_for_media: false },
  });
  await pause(60);
  await expect.element(page.getByRole("checkbox", { name: /sign-in/i })).not.toBeChecked();
  await chosen("Audio");
  expect(native.probe.mock.lastCall?.[0]).toMatchObject({ use_space_cookies: false });
});

test("a Space that allows its sign-in still has it after Audio was chosen early", async () => {
  const view = await native.list();
  await chrome();
  let arrive = (_: unknown) => {};
  native.list.mockReturnValue(new Promise((resolve) => (arrive = resolve)));
  snapshot("01J000000000000000000000S2");
  await expect.poll(() => prism.settings()).toBeNull();
  prism.openPicker({ ...media, site: "x", url: "https://x.com/a/status/1" }, "tab-2");
  await pick("Audio");
  arrive({ ...view, space_id: "01J000000000000000000000S2" });
  await expect.element(page.getByRole("checkbox", { name: /sign-in/i })).toBeChecked();
  await chosen("Audio");
});

test("a late list of the Space shown before does not replace the newer one", async () => {
  const view = await native.list();
  let late = (_: unknown) => {};
  native.list.mockReturnValueOnce(new Promise((resolve) => (late = resolve)));
  const first = prism.load();
  native.list.mockResolvedValue({ ...view, space_id: "second", space_name: "Second" });
  await prism.load();
  late(view);
  await first;
  expect(prism.spaceId()).toBe("second");
  expect(prism.loading()).toBe(false);
});

const other = { ...media, url: "https://www.youtube.com/watch?v=BBBBBBBBBBB", title: "Video B" };
test("a second video opened over the first is the one that is downloaded", async () => {
  native.download.mockResolvedValue({ kind: "started", job: job({ kind: "media" }) });
  await open();
  let answer = (_: unknown) => {};
  native.probe.mockReturnValue(new Promise((resolve) => (answer = resolve)));
  native.listeners.get("picker")?.({ payload: { tab_id: "tab-1", media: other, lookup: null } });
  await expect.element(page.getByText("Video B")).toBeVisible();
  await press();
  expect(native.download).toHaveBeenLastCalledWith(
    expect.objectContaining({ url: other.url, title: "Video B" }),
  );
  answer({ kind: "found", probe });
});

test("a second video that cannot be read is still not the first", async () => {
  native.download.mockResolvedValue({ kind: "started", job: job({ kind: "media" }) });
  await open();
  native.probe.mockResolvedValue({ kind: "refused", reason: "failed" });
  prism.openPicker(other, "tab-1");
  await expect.element(page.getByRole("alert")).toBeVisible();
  await press();
  expect(native.download).toHaveBeenLastCalledWith(expect.objectContaining({ url: other.url }));
});

test("starting the first video does not close the picker of the second", async () => {
  await open();
  let started = (_: unknown) => {};
  native.download.mockReturnValue(new Promise((resolve) => (started = resolve)));
  await press();
  prism.openPicker(other, "tab-1");
  started({ kind: "started", job: job({ kind: "media" }) });
  await pause(60);
  expect(prism.picker()?.media.url).toBe(other.url);
});

test("a new default is what the next picker opens with", async () => {
  const view = await native.list();
  native.download.mockImplementation(async () => {
    native.list.mockResolvedValue({
      ...view,
      settings: { ...settings, default_video_quality: "mp4_480p" },
    });
    return { kind: "started", job: job({ kind: "media" }) };
  });
  await open();
  await pick("MP4, 480p");
  await userEvent.click(page.getByRole("checkbox", { name: "Use for one-click Download" }));
  await press();
  await expect.poll(() => prism.settings()?.default_video_quality).toBe("mp4_480p");
  prism.openPicker(media, "tab-1");
  await chosen("MP4, 480p");
});

test("an upright video is offered by its short side", async () => {
  const upright = (id: string, height: number, lines: number, est_bytes: number) => ({
    ...probe.choices[0]!,
    id,
    height,
    lines,
    est_bytes,
  });
  native.probe.mockResolvedValue({
    kind: "found",
    probe: {
      ...probe,
      choices: [upright("a", 1920, 1080, 3_145_728), upright("b", 1280, 720, 2_097_152)],
    },
  });
  await open();
  const size = (name: string) => radio(name).element().closest("label")!.textContent;
  expect(size("Best MP4, up to 1080p")).toMatch(/3(\.0)? MB/);
  expect(size("MP4, 720p")).toMatch(/2(\.0)? MB/);
});
