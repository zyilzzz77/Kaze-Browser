import "$styles/global.css";
import { afterEach, beforeEach, expect, onTestFinished, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { AutofillLoginSaveInput, SavedLoginView } from "$shared/ipc/bindings";
import * as notices from "$session/notice.svelte";
import SavedPasswords from "../components/SavedPasswords.svelte";

const native = vi.hoisted(() => ({
  save: vi.fn(async (_input: unknown) => ({ ok: true, id: "new", error: null as string | null })),
  reveal: vi.fn(async (id: string): Promise<string | null> => `secret-of-${id}`),
  delete: vi.fn(async (_id: string, _space: string | null) => true),
  read: vi.fn(async () => ({ kind: "cancelled" })),
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    chromeModal: async () => {},
    autofillLoginSave: native.save as never,
    autofillLoginReveal: native.reveal as never,
    autofillLoginDelete: native.delete as never,
    autofillImportRead: native.read as never,
  });
});

const login = (id: string, origin: string, username: string): SavedLoginView => ({
  id,
  origin,
  host: new URL(origin).hostname,
  username,
  updated_at: 1,
  last_used_at: null,
  use_count: 0,
});
const vault = [
  login("gh", "https://github.com", "octocat"),
  login("l1", "http://localhost:3000", "dev@example.test"),
  login("l2", "http://localhost:3000", ""),
  login("l3", "http://localhost:8080", "root"),
  login("no", "https://nameless.example", ""),
];
const changed = vi.fn();
let copied: string[] = [];

const show = (logins = vault, more = {}) =>
  render(SavedPasswords, { logins, space: "space", onchanged: changed, ...more });
const rows = () => [...document.querySelectorAll<HTMLElement>(".vault-row")];
const rowOf = (text: string) => rows().find((row) => row.textContent?.includes(text))!;
const press = (row: HTMLElement, name: string) =>
  page.elementLocator(row).getByRole("button", { name, exact: true }).click();
const search = () => page.getByRole("searchbox", { name: "Search passwords" });
/** Where every row and each of its controls stands. */
const places = () =>
  rows().map((row) =>
    [row, ...row.querySelectorAll("button, code")].map((element) => {
      const { x, y, width, height } = element.getBoundingClientRect();
      return [x, y, width, height];
    }),
  );

beforeEach(async () => {
  copied = [];
  vi.spyOn(navigator.clipboard, "writeText").mockImplementation(async (text) => {
    copied.push(text);
  });
  await page.viewport(900, 800);
});
afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
});

test("a site with several logins has one heading over them, and one with a single login none", async () => {
  await show();
  await expect.element(page.getByRole("heading", { name: /^Saved Passwords/ })).toBeVisible();
  const headings = [...document.querySelectorAll("h3")].map((heading) =>
    heading.textContent?.replaceAll(/\s+/g, " ").trim(),
  );
  expect(headings).toEqual(["localhost 3"]);
  expect(rows()).toHaveLength(5);
  const group = page.getByRole("list", { name: "localhost" });
  expect(group.element().querySelectorAll(".vault-row")).toHaveLength(3);
  // Saved at two addresses of the site, each says its own.
  await expect.element(group.getByText("http://localhost:8080")).toBeVisible();
  // One of its own names its site, and then who it is for.
  expect(rowOf("github.com").querySelector("strong")?.textContent).toBe("github.com");
  await expect.element(page.getByText("octocat")).toBeVisible();
});

test("the search narrows the groups and the count, and clears from its button or Escape", async () => {
  await show();
  const count = () => document.querySelector(".count")?.textContent;
  expect(count()).toBe("5");
  await search().fill("LOCAL");
  await expect.poll(count).toBe("3 of 5");
  await search().fill(":3000");
  await expect.poll(() => rows().length).toBe(2);
  // Two of one site still stand under it; a single one does not.
  expect(document.querySelectorAll("h3")).toHaveLength(1);
  await search().fill("root");
  await expect.poll(() => document.querySelectorAll("h3").length).toBe(0);
  expect(rowOf("root").querySelector("strong")?.textContent).toBe("localhost");

  await search().fill("nothing like it");
  await expect.element(page.getByText("No passwords match your search")).toBeVisible();
  await page.getByRole("button", { name: "Clear search" }).click();
  await expect.poll(count).toBe("5");
  expect(document.activeElement).toBe(search().element());
  await search().fill("root");
  await userEvent.keyboard("{Escape}");
  await expect.element(search()).toHaveValue("");
});

test("an empty vault says so, and its placeholder is whole", async () => {
  await show([]);
  await expect.element(page.getByText("No saved passwords yet")).toBeVisible();
  const field = search().element() as HTMLInputElement;
  expect(field.placeholder).toBe("Search by site or username");
  const canvas = document.createElement("canvas").getContext("2d")!;
  canvas.font = getComputedStyle(field).font;
  expect(canvas.measureText(field.placeholder).width).toBeLessThan(field.clientWidth);
});

test("the controls stand in columns, and nothing moves by hovering, showing or copying", async () => {
  await show();
  const columns = rows().map((row) =>
    ["Reveal password", "Copy password", "Edit password", "Delete password"].map(
      (name) => row.querySelector(`[aria-label="${name}"]`)!.getBoundingClientRect().x,
    ),
  );
  for (const column of columns) expect(column).toEqual(columns[0]);
  // One without a name has nothing to copy, and stands the same.
  expect(rowOf("nameless.example").querySelector('[aria-label="Copy username"]')).toBeNull();
  await expect.element(page.getByText("(no username)").first()).toBeVisible();

  const before = places();
  const row = rowOf("github.com");
  await userEvent.hover(row);
  expect(places()).toEqual(before);
  await press(row, "Copy password");
  await expect.poll(() => row.querySelectorAll("[data-done]").length).toBe(1);
  expect(places()).toEqual(before);
  await press(row, "Reveal password");
  await expect.element(page.getByText("secret-of-gh")).toBeVisible();
  expect(places()).toEqual(before);
});

test("a password is shown in fixed width on a click, one at a time, and hides by itself", async () => {
  await show();
  const row = rowOf("github.com");
  const code = () => row.querySelector("code")!;
  expect(code().textContent?.trim()).toBe("••••••••••••");
  await press(row, "Reveal password");
  await expect.poll(() => code().textContent?.trim()).toBe("secret-of-gh");
  expect(native.reveal).toHaveBeenCalledExactlyOnceWith("gh", "space");
  expect(getComputedStyle(code()).fontFamily).toContain("monospace");
  expect(getComputedStyle(code()).userSelect).toBe("text");
  const hide = page.elementLocator(row).getByRole("button", { name: "Hide password" });
  await expect.element(hide).toHaveAttribute("aria-pressed", "true");
  await press(rowOf("root"), "Reveal password");
  await expect.poll(() => rowOf("root").textContent).toContain("secret-of-l3");
  expect(code().textContent).not.toContain("secret");

  window.dispatchEvent(new Event("blur"));
  await expect.poll(() => document.body.textContent).not.toContain("secret-of");
  vi.useFakeTimers();
  row
    .querySelector<HTMLButtonElement>('[aria-label="Reveal password"]')!
    .dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await vi.waitFor(() => expect(code().textContent).toContain("secret-of-gh"));
  await vi.advanceTimersByTimeAsync(20_000);
  expect(code().textContent).not.toContain("secret");
});

test("an answer that comes after the window was left shows nothing", async () => {
  let answer = (_: string) => {};
  native.reveal.mockImplementationOnce(() => new Promise((done) => (answer = done)));
  await show();
  await press(rowOf("github.com"), "Reveal password");
  window.dispatchEvent(new Event("blur"));
  answer("late-secret");
  await new Promise((done) => setTimeout(done, 50));
  expect(document.body.textContent).not.toContain("late-secret");
});

test("copying writes the exact text and ticks for a moment, and a failure says why", async () => {
  await show();
  const row = rowOf("github.com");
  await press(row, "Copy username");
  await expect.element(page.getByRole("status")).toHaveTextContent("Username copied");
  await press(row, "Copy password");
  await expect.element(page.getByRole("status")).toHaveTextContent("Password copied");
  expect(copied).toEqual(["octocat", "secret-of-gh"]);
  const ticks = () => row.querySelectorAll("[data-done]").length;
  expect(ticks()).toBe(1);
  await expect.poll(ticks, { timeout: 4000 }).toBe(0);
  // It was never shown for that.
  expect(document.body.textContent).not.toContain("secret-of-gh");

  native.reveal.mockResolvedValueOnce(null);
  await press(row, "Copy password");
  await expect.element(page.getByRole("alert")).toHaveTextContent("Could not decrypt");
  expect(copied).toHaveLength(2);
});

test("a login is added, changed in its own place, and deleted", async () => {
  await show();
  const saved = () => native.save.mock.lastCall?.[0] as AutofillLoginSaveInput;
  await page.getByRole("button", { name: "Add password" }).click();
  const site = page.getByRole("textbox", { name: /^Website/ });
  await expect.element(site).toHaveFocus();
  await site.fill(" https://new.example ");
  await page.getByRole("textbox", { name: "Username", exact: true }).fill("ann");
  await page.getByLabelText("Password", { exact: true }).fill("p w");
  native.save.mockResolvedValueOnce({ ok: false, id: "", error: "not a site" });
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("not a site");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  expect(saved()).toEqual({
    id: null,
    space_id: "space",
    origin: "https://new.example",
    username: "ann",
    password: "p w",
  });
  await expect.poll(() => notices.notice()?.text).toBe("Password saved");
  expect(changed).toHaveBeenCalledOnce();

  await press(rowOf("root"), "Edit password");
  await expect.element(site).toHaveValue("http://localhost:8080");
  expect(rows()).toHaveLength(4);
  expect(document.querySelector(".group form")).not.toBeNull();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect.poll(() => rows().length).toBe(5);

  await press(rowOf("root"), "Delete password");
  expect(native.delete).toHaveBeenCalledExactlyOnceWith("l3", "space");
  await expect.poll(() => changed.mock.calls.length).toBe(2);
});

test("importing and exporting are in the menu, which Escape and a press elsewhere close", async () => {
  await show();
  const more = page.getByRole("button", { name: "More password actions" });
  await expect.element(more).toHaveAttribute("aria-haspopup", "menu");
  const items = () => page.getByRole("menuitem").elements();
  await more.click();
  await expect.element(more).toHaveAttribute("aria-expanded", "true");
  expect(items().map((item) => item.textContent?.trim())).toEqual(["Import CSV…", "Export CSV…"]);
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => items().length).toBe(0);
  await expect.element(more).toHaveFocus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => items().length).toBe(2);
  document.body.dispatchEvent(
    new PointerEvent("pointerdown", { bubbles: true, clientX: 2, clientY: 790 }),
  );
  await expect.poll(() => items().length).toBe(0);
  await more.click();
  await page.getByRole("menuitem", { name: "Import CSV…" }).click();
  expect(native.read).toHaveBeenCalledOnce();
});

test("a narrow window puts the password under its name and clips nothing", async () => {
  await page.viewport(420, 800);
  onTestFinished(() => page.viewport(900, 800));
  await show();
  const row = rowOf("dev@example.test");
  const card = document.querySelector(".saved-passwords")!.getBoundingClientRect();
  expect(row.scrollWidth).toBeLessThanOrEqual(row.clientWidth);
  for (const button of row.querySelectorAll("button")) {
    const { left, right } = button.getBoundingClientRect();
    expect(left).toBeGreaterThanOrEqual(card.left);
    expect(right).toBeLessThanOrEqual(card.right);
  }
  expect(row.querySelector("code")!.getBoundingClientRect().top).toBeGreaterThan(
    row.querySelector(".name")!.getBoundingClientRect().top,
  );
});
