import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page } from "vitest/browser";
import type { AutofillCardSaveInput, SavedCardView } from "$shared/ipc/bindings";
import PaymentCards from "../components/PaymentCards.svelte";

const native = vi.hoisted(() => ({
  save: vi.fn(async (_input: unknown) => ({ ok: true, id: "new", error: null as string | null })),
  reveal: vi.fn(async (_id: string, _space: string | null) => ({
    number: "4242424242424242",
    code: "907" as string | null,
  })),
  delete: vi.fn(async () => true),
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    autofillCardSave: native.save as never,
    autofillCardReveal: native.reveal,
    autofillCardDelete: native.delete as never,
  });
});

const card = (more: Partial<SavedCardView> = {}): SavedCardView => ({
  id: "one",
  nickname: "Jago SaaS",
  cardholder_name: "",
  last4: "4242",
  brand: "visa",
  exp_month: 8,
  exp_year: 2029,
  updated_at: 1,
  kind: "virtual",
  has_code: true,
  billing_postal: "",
  billing_country: "",
  ...more,
});
const changed = vi.fn();
const show = (cards: SavedCardView[] = []) =>
  render(PaymentCards, { cards, space: "space", onchanged: changed });
const saved = () => native.save.mock.calls.at(-1)?.[0] as AutofillCardSaveInput;

beforeEach(() => vi.clearAllMocks());
afterEach(() => vi.useRealTimers());

test("a pasted virtual card fills the form, its code kept only when asked for", async () => {
  await show();
  await page.getByRole("button", { name: "Add card" }).click();
  const line = page.getByRole("textbox", { name: /Paste a virtual card/ });
  await line.fill("4242424242424242|08/29|907");
  await expect
    .element(page.getByRole("textbox", { name: "Card number" }))
    .toHaveValue("4242424242424242");
  await expect.element(line).toHaveValue("");
  await expect.element(page.getByText("Visa", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: "Save card" }).click();
  expect(saved()).toMatchObject({
    pan: "4242424242424242",
    exp_month: 8,
    exp_year: 2029,
    kind: "virtual",
    keep_code: false,
    code: null,
  });
  expect(changed).toHaveBeenCalledOnce();

  await page.getByRole("button", { name: "Add card" }).click();
  await page
    .getByRole("textbox", { name: /Paste a virtual card/ })
    .fill("378282246310005 12/30 9071");
  await page.getByRole("checkbox", { name: /Save security code/ }).click();
  await page.getByRole("button", { name: "Save card" }).click();
  expect(saved()).toMatchObject({ keep_code: true, code: "9071", exp_year: 2030 });
});

test("a wrong number or line says so, and a refusal stays in the form", async () => {
  native.save.mockResolvedValueOnce({ ok: false, id: "", error: "this card has expired" });
  await show();
  await page.getByRole("button", { name: "Add card" }).click();
  await page.getByRole("textbox", { name: /Paste a virtual card/ }).fill("not a card");
  await expect.element(page.getByText(/No card found in this/)).toBeVisible();
  const number = page.getByRole("textbox", { name: "Card number" });
  await number.fill("4242 4242 4242 4241");
  await expect.element(page.getByText(/isn't a valid card number/)).toBeVisible();
  await number.fill("4242 4242 4242 4242");
  await expect.element(page.getByText(/isn't a valid card number/)).not.toBeInTheDocument();
  await page.getByRole("button", { name: "Save card" }).click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("expired");
  await expect.element(number).toHaveValue("4242 4242 4242 4242");
  expect(changed).not.toHaveBeenCalled();
});

test("a number and code are shown only on a click, and hide by themselves", async () => {
  const screen = await show([card()]);
  const text = () => screen.container.textContent ?? "";
  for (const part of ["Visa", "VCC", "Jago SaaS", "•••• 4242", "08/29", "CVV saved"])
    expect(text()).toContain(part);
  expect(text()).not.toContain("907");
  vi.useFakeTimers();
  screen.container
    .querySelector<HTMLButtonElement>("li .actions button")!
    .dispatchEvent(new MouseEvent("click", { bubbles: true }));
  await vi.waitFor(() => expect(text()).toContain("4242 4242 4242 4242"));
  expect(text()).toContain("907");
  await vi.advanceTimersByTimeAsync(20_000);
  expect(text()).not.toContain("4242 4242");
  expect(text()).not.toContain("907");
});

test("editing keeps the number and code unless they are given again", async () => {
  await show([card({ has_code: true })]);
  await page.getByRole("button", { name: "Edit card" }).click();
  await page.getByRole("textbox", { name: /Nickname/ }).fill("Wise");
  await page.getByRole("button", { name: "Save card" }).click();
  expect(saved()).toMatchObject({
    id: "one",
    nickname: "Wise",
    pan: null,
    keep_code: true,
    code: null,
  });
});

test("the heading counts the cards, and showing a number moves none of the controls", async () => {
  const screen = await show([card(), card({ id: "two", nickname: "", kind: "credit" })]);
  await expect.element(page.getByText("2", { exact: true })).toBeVisible();
  const places = () =>
    [...screen.container.querySelectorAll(".vault-row, .vault-row button")].map((element) => {
      const { x, y, width, height } = element.getBoundingClientRect();
      return [x, y, width, height];
    });
  const before = places();
  await page.getByRole("button", { name: "Show card number" }).first().click();
  await expect.element(page.getByText("4242 4242 4242 4242")).toBeVisible();
  expect(places()).toEqual(before);
  await page.getByRole("button", { name: "Delete card" }).last().click();
  expect(native.delete).toHaveBeenCalledExactlyOnceWith("two", "space");
  expect(changed).toHaveBeenCalledOnce();
});
