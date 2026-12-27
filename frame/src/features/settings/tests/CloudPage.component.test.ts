import "$styles/global.css";
import { beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type {
  CloudBackup,
  CloudCategory,
  CloudImportInput,
  CloudImportReport,
  CloudProblem,
  CloudSyncStatus,
} from "$shared/ipc/bindings";
import { nativeEventNames } from "$shared/ipc/native-events";
import * as notices from "$session/notice.svelte";
import CloudPage from "../components/sections/CloudPage.svelte";
import * as cloudState from "../lib/cloud-sync-state.svelte";

type Answer<T = null> = { status: "ok"; data: T } | { status: "error"; error: CloudProblem };
const ok: Answer = { status: "ok", data: null };

const native = vi.hoisted(() => ({
  status: vi.fn<() => Promise<unknown>>(),
  connect: vi.fn<() => Promise<unknown>>(),
  cancel: vi.fn(async () => true),
  disconnect: vi.fn<() => Promise<unknown>>(),
  preferences: vi.fn<(auto: boolean, categories: string[]) => Promise<unknown>>(),
  passphrase: vi.fn<(passphrase: string | null, remember: boolean) => Promise<unknown>>(),
  export: vi.fn<(categories: string[], overwrite: boolean) => Promise<unknown>>(),
  list: vi.fn<() => Promise<unknown>>(),
  import: vi.fn<(input: unknown) => Promise<unknown>>(),
  open: vi.fn(async () => true),
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    chromeModal: async () => {},
    cloudSyncStatus: native.status as never,
    cloudSyncConnect: native.connect as never,
    cloudSyncCancel: native.cancel,
    cloudSyncDisconnect: native.disconnect as never,
    cloudSyncSetPreferences: native.preferences as never,
    cloudSyncSetPassphrase: native.passphrase as never,
    cloudSyncExport: native.export as never,
    cloudSyncListBackups: native.list as never,
    cloudSyncImport: native.import as never,
    cloudSyncOpenDriveFolder: native.open,
  });
});

const FOLDER = "Backup Settingan Zephium Version (1.0.8)";
const all: CloudCategory[] = [
  "bookmarks",
  "passwords",
  "settings",
  "spaces",
  "adblock",
  "extensions",
];
const away: CloudSyncStatus = {
  available: true,
  connected: false,
  signing_in: false,
  expired: false,
  name: "",
  email: "",
  folder: FOLDER,
  has_folder: false,
  saved_at: null,
  auto_backup: true,
  categories: all.map((category, at) => ({
    category,
    enabled: true,
    items: at * 3,
    changed: false,
  })),
  changes: false,
  phase: "idle",
  at: null,
  hold: null,
  has_passphrase: false,
  remembers_passphrase: false,
  problem: null,
};
const here: CloudSyncStatus = {
  ...away,
  connected: true,
  name: "Lily",
  email: "lily@example.com",
  has_folder: true,
  saved_at: "1798300000",
  has_passphrase: true,
  remembers_passphrase: true,
};
const pending: CloudSyncStatus = {
  ...here,
  changes: true,
  categories: here.categories.map((one) => ({ ...one, changed: one.category === "bookmarks" })),
};
const backup = (version: string, id: string): CloudBackup => ({
  folder_id: id,
  folder: `Backup Settingan Zephium Version (${version})`,
  version,
  device: "MEJA",
  saved_at: "1798300000",
  categories: [
    { category: "bookmarks", items: 12 },
    { category: "passwords", items: 4 },
  ],
});

let status: CloudSyncStatus;
const button = (name: string) => page.getByRole("button", { name, exact: true });
const show = async (first: CloudSyncStatus) => {
  status = first;
  const shown = await render(CloudPage);
  await expect.element(page.getByRole("heading", { level: 2 }).first()).toBeVisible();
  await expect.poll(() => native.status.mock.calls.length).toBeGreaterThan(0);
  return shown;
};
const tell = (next: CloudSyncStatus) => {
  status = next;
  window.dispatchEvent(
    new CustomEvent(nativeEventNames.cloudSyncChanged, { detail: { status: next } }),
  );
};
const fills = () =>
  [...document.querySelectorAll(".hero > .drive-logo path")].map((path) =>
    path.getAttribute("fill"),
  );

beforeEach(async () => {
  cloudState.reset();
  vi.clearAllMocks();
  native.status.mockImplementation(async () => status);
  for (const command of [
    native.connect,
    native.disconnect,
    native.preferences,
    native.passphrase,
    native.export,
  ])
    command.mockResolvedValue(ok);
  native.list.mockResolvedValue({
    status: "ok",
    data: [backup("1.0.8", "a"), backup("1.0.7", "b")],
  });
  await page.viewport(900, 900);
});

test("Drive's own mark stands in its colours before and after connecting", async () => {
  const drive = ["#0066da", "#00ac47", "#ea4335", "#00832d", "#2684fc", "#ffba00"];
  await show(away);
  expect(fills()).toEqual(drive);
  const mark = document.querySelector(".hero > .drive-logo")!.getBoundingClientRect();
  expect([mark.width, mark.height]).toEqual([36, 36]);
  await expect.element(page.getByText(FOLDER)).toBeVisible();
  tell(here);
  await expect.element(page.getByText("lily@example.com")).toBeVisible();
  expect(fills()).toEqual(drive);
});

test("connecting waits on Google's tab, and can be stopped", async () => {
  let settle = (_: Answer) => {};
  native.connect.mockImplementation(() => new Promise((resolve) => (settle = resolve)));
  await show(away);
  await button("Connect Google Drive").click();
  await expect.element(page.getByText("Menunggu izin di tab Google…")).toBeVisible();
  await button("Batal").click();
  expect(native.cancel).toHaveBeenCalledOnce();
  settle({ status: "error", error: "cancelled" });
  await expect.element(button("Connect Google Drive")).toBeVisible();
  // It was the person's own doing, not a problem.
  expect(document.querySelector('[role="alert"]')).toBeNull();

  native.connect.mockResolvedValue({ status: "error", error: "missing_permission" });
  await button("Connect Google Drive").click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("belum dicentang");
});

test("a connected account opens its folder and disconnects", async () => {
  await show(here);
  await button("Buka di Drive").click();
  expect(native.open).toHaveBeenCalledOnce();
  status = away;
  await button("Disconnect").click();
  expect(native.disconnect).toHaveBeenCalledOnce();
  await expect.element(button("Connect Google Drive")).toBeVisible();
});

test("the badge and one dot say what is new", async () => {
  await show(here);
  await expect.element(page.getByText("Sudah sinkron · Tidak ada perubahan baru")).toBeVisible();
  expect(document.querySelectorAll(".changed[data-on]")).toHaveLength(0);
  tell(pending);
  await expect.element(page.getByText("Ada penambahan baru siap di-backup")).toBeVisible();
  const row = document.querySelector(".changed[data-on]")!.closest(".vault-row");
  expect(row?.textContent).toContain("Bookmarks & Favorites");
  expect(document.querySelectorAll(".changed[data-on]")).toHaveLength(1);
  await expect.element(page.getByText("Private Space dikecualikan")).toBeVisible();
  await expect.element(page.getByText("E2EE", { exact: true })).toBeVisible();
});

test("the switch and the list keep each other's choices", async () => {
  await show(here);
  await page.getByRole("switch", { name: "Backup otomatis saat membuka web" }).click();
  expect(native.preferences).toHaveBeenLastCalledWith(false, all);
  await page.getByRole("checkbox", { name: "Extensions" }).click();
  expect(native.preferences).toHaveBeenLastCalledWith(true, all.slice(0, 5));
});

test("one click backs up and says each step", async () => {
  let settle = (_: Answer) => {};
  native.export.mockImplementation(() => new Promise((resolve) => (settle = resolve)));
  await show(pending);
  await button("Export / Backup Sekarang").click();
  expect(native.export).toHaveBeenCalledExactlyOnceWith(all, false);
  const step = page.elementLocator(document.querySelector(".step")!);
  for (const [phase, at, text] of [
    ["looking", null, "Memeriksa folder…"],
    ["sealing", null, "Mengenkripsi vault…"],
    ["uploading", "bookmarks", "Mengunggah bookmarks…"],
  ] as const) {
    tell({ ...pending, phase, at });
    await expect.element(step).toHaveTextContent(text);
  }
  status = here;
  settle(ok);
  await expect.element(step).toHaveTextContent("Selesai");
});

test("the first backup with logins asks for a passphrase, or goes without them", async () => {
  await show({ ...pending, has_passphrase: false, remembers_passphrase: false });
  await expect.element(page.getByText(/menunggu passphrase/)).toBeVisible();
  await button("Export / Backup Sekarang").click();
  const first = page.getByRole("textbox", { name: "Sync Passphrase" });
  await first.fill("pendek");
  await button("Simpan").click();
  await expect.element(page.getByText("Passphrase minimal 10 karakter.")).toBeVisible();
  await first.fill("kuda baterai staples");
  await page.getByLabelText("Ulangi passphrase").fill("kuda baterai");
  await button("Simpan").click();
  await expect.element(page.getByText("Kedua passphrase tidak sama.")).toBeVisible();
  expect(native.passphrase).not.toHaveBeenCalled();

  await userEvent.keyboard("{Escape}");
  await expect.poll(() => document.querySelector("dialog")).toBeNull();
  expect(native.export).not.toHaveBeenCalled();

  await button("Export / Backup Sekarang").click();
  await button("Backup tanpa password").click();
  await expect
    .poll(() => native.export.mock.calls)
    .toEqual([[all.filter((one) => one !== "passwords"), false]]);

  native.export.mockClear();
  await expect.element(button("Export / Backup Sekarang")).toBeEnabled();
  await button("Export / Backup Sekarang").click();
  await first.fill("kuda baterai staples");
  await page.getByLabelText("Ulangi passphrase").fill("kuda baterai staples");
  status = pending;
  await button("Simpan").click();
  expect(native.passphrase).toHaveBeenCalledExactlyOnceWith("kuda baterai staples", true);
  await expect.poll(() => native.export.mock.calls).toEqual([[all, false]]);
});

test("a new computer has to choose, and nothing is written over by itself", async () => {
  await show({
    ...pending,
    saved_at: null,
    hold: { kind: "found", version: "1.0.7", device: "LAMA", saved_at: "1798300000" },
  });
  await expect.element(page.getByText("Ada backup di Google Drive")).toBeVisible();
  await expect.element(page.getByText(/versi 1\.0\.7 dari LAMA/)).toBeVisible();
  await expect.element(button("Export / Backup Sekarang")).toBeDisabled();
  expect(native.export).not.toHaveBeenCalled();
  await button("Gunakan & timpa dengan data PC ini").click();
  expect(native.export).toHaveBeenCalledExactlyOnceWith(all, true);
});

test("what is empty here and not in Drive is named before it is lost", async () => {
  await show({ ...pending, hold: { kind: "emptied", categories: ["bookmarks"] } });
  await expect.element(page.getByText(/Bookmarks & Favorites kosong di PC ini/)).toBeVisible();
  await button("Import dari Drive dulu").click();
  await expect.element(page.getByRole("dialog")).toBeVisible();
});

test("an import takes the chosen version, folders and way", async () => {
  native.import.mockResolvedValueOnce({ status: "error", error: "wrong_passphrase" });
  const report: CloudImportReport = {
    changed: [{ category: "bookmarks", items: 7 }],
    extensions: ["Pembaca"],
  };
  await show({ ...here, has_passphrase: false, remembers_passphrase: false });
  await button("Import / Restore dari Drive").click();
  await page.getByRole("radio", { name: /Versi 1\.0\.7/ }).click();
  await page.getByRole("radio", { name: "Replace" }).click();
  await expect.element(page.getByText(/Space tidak pernah dihapus/)).toBeVisible();
  // Logins are in it, so it needs something to open them with.
  await button("Import").click();
  await expect.element(page.getByText(/Masukkan Sync Passphrase/)).toBeVisible();
  expect(native.import).not.toHaveBeenCalled();

  await page.getByRole("textbox", { name: "Sync Passphrase" }).fill("bukan yang itu");
  await button("Import").click();
  await expect.element(page.getByText(/Passphrase salah/)).toBeVisible();
  const input: CloudImportInput = {
    folder_id: "b",
    categories: ["bookmarks", "passwords"],
    replace: true,
    passphrase: "bukan yang itu",
    remember: true,
  };
  expect(native.import).toHaveBeenLastCalledWith(input);

  native.import.mockResolvedValue({ status: "ok", data: report });
  await page
    .getByRole("dialog")
    .getByRole("checkbox", { name: /Passwords/ })
    .click();
  expect(document.querySelector('dialog input[type="password"]')).toBeNull();
  await button("Import").click();
  expect(native.import).toHaveBeenLastCalledWith({
    ...input,
    categories: ["bookmarks"],
    passphrase: null,
  });
  await expect.poll(() => document.querySelector("dialog")).toBeNull();
  await expect.poll(() => notices.notice()?.text).toContain("7 item");
  await expect.element(page.getByText(/dipasang ulang: Pembaca/)).toBeVisible();
});

test("a list that cannot be read can be asked for again, and may be empty", async () => {
  native.list.mockResolvedValueOnce({ status: "error", error: "offline" });
  await show(here);
  await button("Import / Restore dari Drive").click();
  await expect.element(page.getByRole("dialog").getByRole("alert")).toHaveTextContent("koneksi");
  native.list.mockResolvedValue({ status: "ok", data: [] });
  await button("Coba lagi").click();
  await expect.element(page.getByText(/Belum ada backup Zephium/)).toBeVisible();
  await expect.element(button("Import")).toBeDisabled();
});

test("a build without its client says so and offers nothing", async () => {
  await show({ ...away, available: false });
  await expect.element(page.getByText(/tidak tersedia/)).toBeVisible();
  await expect.element(button("Connect Google Drive")).toBeDisabled();
});

test.each([900, 420])("nothing is wider than the page at %ipx", async (width) => {
  await page.viewport(width, 900);
  await show({
    ...pending,
    has_passphrase: false,
    hold: { kind: "found", version: "1.0.7", device: "LAMA", saved_at: "1798300000" },
  });
  await expect.element(page.getByText("Ada backup di Google Drive")).toBeVisible();
  const root = document.querySelector<HTMLElement>(".cloud-page")!;
  expect(root.scrollWidth).toBeLessThanOrEqual(root.clientWidth);
});

test("unmounting during Google OAuth preserves live sign-in progress and auto-connects on return", async () => {
  let settleConnect = (_: Answer) => {};
  native.connect.mockImplementation(() => new Promise((resolve) => (settleConnect = resolve)));

  const firstView = await show(away);
  await button("Connect Google Drive").click();
  await expect.element(page.getByText("Menunggu izin di tab Google…")).toBeVisible();

  // Opening the Google OAuth tab closes Settings and unmounts CloudPage.
  firstView.unmount();

  // While unmounted, Google redirects to 127.0.0.1 and Rust enters `connecting`.
  tell({ ...away, signing_in: true, phase: "connecting" });

  // Settings remounts immediately after loopback callback: must show progress
  // and Cancel (never an idle Connect button).
  await render(CloudPage);
  await expect.element(page.getByText("Menghubungkan akun Google…")).toBeVisible();
  await expect.element(button("Batal")).toBeVisible();
  expect(document.querySelector(".connect button.primary")).toBeNull();

  // Token + profile succeed; Rust saves account early and prepares Drive folders.
  tell({
    ...here,
    has_folder: false,
    saved_at: null,
    signing_in: true,
    phase: "looking",
  });
  await expect.element(page.getByText("lily@example.com")).toBeVisible();
  await expect
    .element(page.elementLocator(document.querySelector(".acts")!))
    .toHaveTextContent("Menyiapkan folder Drive…");
  await expect.element(button("Batal")).toBeVisible();

  // Drive folder preparation completes -> automatically settles to Connected!
  tell(here);
  settleConnect(ok);
  await expect.element(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect.element(button("Disconnect")).toBeVisible();
});

test("a slow cloudSyncStatus IPC response never overwrites a newer cloudSyncChanged push event", async () => {
  await show(away);

  let resolveSlowStatus = (_: CloudSyncStatus) => {};
  native.status.mockImplementationOnce(
    () => new Promise((resolve) => (resolveSlowStatus = resolve)),
  );

  // Trigger a refresh (e.g. window focus) whose IPC reply lags behind.
  window.dispatchEvent(new Event("focus"));
  await expect.poll(() => native.status.mock.calls.length).toBe(2);

  // While that status fetch is still in flight, Rust pushes the Connected event.
  tell(here);
  await expect.element(page.getByText("lily@example.com")).toBeVisible();
  await expect.element(page.getByText("Connected", { exact: true })).toBeVisible();

  // Late stale IPC response arrives with old disconnected status -> must be ignored.
  resolveSlowStatus(away);
  await Promise.resolve();
  await expect.element(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect.element(page.getByText("lily@example.com")).toBeVisible();
});
