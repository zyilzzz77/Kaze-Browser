import { beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page } from "vitest/browser";
import type {
  PasswordExportOutcome,
  PasswordImportOutcome,
  PasswordImportRead,
} from "$shared/ipc/bindings";
import * as notices from "$session/notice.svelte";
import PasswordTransfer from "../components/PasswordTransfer.svelte";

const native = vi.hoisted(() => ({
  read: vi.fn<(space: string | null) => Promise<PasswordImportRead>>(),
  confirm: vi.fn<(ticket: number) => Promise<PasswordImportOutcome>>(),
  discard: vi.fn(async (_ticket: number) => true),
  export: vi.fn<(space: string | null) => Promise<PasswordExportOutcome>>(),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    chromeModal: async () => {},
    autofillImportRead: native.read,
    autofillImportConfirm: native.confirm,
    autofillImportDiscard: native.discard,
    autofillExport: native.export,
  });
});

const preview = {
  ticket: 7,
  found: 42,
  new: 38,
  updated: 3,
  duplicates: 1,
  insecure: 0,
  invalid: 0,
  other_kinds: 2,
};
const imported = vi.fn();
const problem = vi.fn<(problem: string | null) => void>();
const show = (more = {}) =>
  render(PasswordTransfer, {
    space: "space",
    canExport: true,
    onimported: imported,
    onproblem: problem,
    ...more,
  });
/** Opens the menu and gives one of its entries. */
async function entry(name: string) {
  await page.getByRole("button", { name: "More password actions" }).click();
  return page.getByRole("menuitem", { name });
}

beforeEach(() => vi.clearAllMocks());

test("a file is told in numbers and saved only once confirmed", async () => {
  native.read.mockResolvedValue({ kind: "ready", preview });
  native.confirm.mockResolvedValue({ kind: "saved", saved: 41, left_out: 0 });
  await show();

  await (await entry("Import CSV…")).click();
  expect(native.read).toHaveBeenCalledWith("space");
  await expect
    .element(page.getByText("Found 42 logins: 38 new, 3 updated, 1 skipped."))
    .toBeVisible();
  await expect.element(page.getByText(/not logins: 2/)).toBeVisible();
  expect(native.confirm).not.toHaveBeenCalled();

  await page.getByRole("button", { name: "Import", exact: true }).click();
  expect(native.confirm).toHaveBeenCalledExactlyOnceWith(7);
  await expect.poll(() => notices.notice()?.text).toBe("Passwords imported: 41");
  expect(imported).toHaveBeenCalledOnce();
  expect(native.discard).not.toHaveBeenCalled();
});

test("a file that is not wanted is forgotten, and one with nothing new offers nothing", async () => {
  native.read.mockResolvedValue({ kind: "ready", preview: { ...preview, new: 0, updated: 0 } });
  await show();
  await (await entry("Import CSV…")).click();
  await expect.element(page.getByRole("button", { name: "Cancel" })).toBeVisible();
  await expect
    .element(page.getByRole("button", { name: "Import", exact: true }))
    .not.toBeInTheDocument();
  await page.getByRole("button", { name: "Cancel" }).click();
  expect(native.discard).toHaveBeenCalledExactlyOnceWith(7);
  expect(native.confirm).not.toHaveBeenCalled();
});

test("leaving Settings forgets a file still waiting", async () => {
  native.read.mockResolvedValue({ kind: "ready", preview });
  const screen = await show();
  await (await entry("Import CSV…")).click();
  await expect.element(page.getByText(/Found 42/)).toBeVisible();
  await screen.unmount();
  expect(native.discard).toHaveBeenCalledExactlyOnceWith(7);
});

test("exporting warns of plaintext before native is asked", async () => {
  native.export.mockResolvedValue({ kind: "saved", saved: 5, left_out: 0 });
  await show();
  await (await entry("Export CSV…")).click();
  await expect.element(page.getByText(/unencrypted plaintext/)).toBeVisible();
  expect(native.export).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Export", exact: true }).click();
  expect(native.export).toHaveBeenCalledExactlyOnceWith("space");
  await expect.poll(() => notices.notice()?.text).toBe("Passwords exported: 5");
});

test("each problem explains itself, and a closed dialog says nothing", async () => {
  native.read
    .mockResolvedValueOnce({ kind: "cancelled" })
    .mockResolvedValueOnce({ kind: "problem", problem: "unknown_format" })
    .mockRejectedValueOnce(new Error("gone"));
  await show({ canExport: false });
  await expect.element(await entry("Export CSV…")).toHaveAttribute("aria-disabled", "true");
  const load = page.getByRole("menuitem", { name: "Import CSV…" });
  await load.click();
  await expect.poll(() => native.read.mock.calls.length).toBe(1);
  expect(problem.mock.calls).toEqual([[null]]);
  await (await entry("Import CSV…")).click();
  await expect.poll(() => problem.mock.lastCall?.[0]).toContain("Chrome, Brave, Edge, Firefox");
  await (await entry("Import CSV…")).click();
  await expect.poll(() => problem.mock.lastCall?.[0]).toContain("Couldn't finish");
});
