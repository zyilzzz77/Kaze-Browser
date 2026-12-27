import { beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page, userEvent } from "vitest/browser";
import { nativeEventNames } from "$shared/ipc/native-events";

const native = vi.hoisted(() => ({
  airspaceCuts: vi.fn().mockResolvedValue(true),
  autofillPromptAccept: vi.fn().mockResolvedValue(true),
  autofillPromptDismiss: vi.fn().mockResolvedValue(true),
  autofillPromptReopen: vi.fn().mockResolvedValue(true),
  autofillPromptNever: vi.fn().mockResolvedValue(true),
  autofillSuggestionPick: vi.fn().mockResolvedValue("filled"),
  autofillSuggestionsDismiss: vi.fn().mockResolvedValue(true),
  autofillSuggestionsHold: vi.fn().mockResolvedValue(true),
}));

vi.mock("$shared/ipc/bindings", () => ({
  commands: native,
}));

import * as notices from "$session/notice.svelte";
import { autofill } from "../index";
import AutofillSavePopover from "../components/AutofillSavePopover.svelte";
import AutofillSuggestionDropdown from "../components/AutofillSuggestionDropdown.svelte";

const onmanage = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  native.autofillSuggestionPick.mockResolvedValue("filled");
  autofill.init();
});

function showSuggestions(generation: number, items: Array<Record<string, string>>) {
  window.dispatchEvent(
    new CustomEvent(nativeEventNames.autofillSuggestionsChanged, {
      detail: {
        suggestions: {
          generation,
          rect: { x: 120, y: 200, width: 280, height: 32 },
          items,
        },
      },
    }),
  );
}

const EMAIL_ITEM = {
  id: "form-1",
  kind: "form",
  primary: "me@example.test",
  secondary: "email",
};

describe("Autofill non-blocking popups", () => {
  it("renders Save password & Save card popovers without inert and supports Escape + Never", async () => {
    const screen = await render(AutofillSavePopover);

    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillPromptChanged, {
        detail: {
          prompt: {
            kind: "save_card",
            origin: "https://shop.example",
            host: "shop.example",
            visible: true,
            username: "",
            password_length: 0,
            card_brand: "Visa",
            card_last4: "4242",
            cardholder_name: "Alice",
            exp_month: 12,
            exp_year: 2029,
            nickname: "",
            card_kind: "credit",
            has_code: true,
          },
          indicator: "payment",
        },
      }),
    );

    await expect.element(screen.getByText(/Save Visa •••• 4242/i)).toBeVisible();
    // Keeping the code is offered and never assumed.
    await expect
      .element(screen.getByRole("checkbox", { name: "Also save CVV (encrypted)" }))
      .not.toBeChecked();
    // Non-blocking: document body must never be locked with inert.
    expect(document.body.hasAttribute("inert")).toBe(false);

    await screen.getByRole("button", { name: /Never for this site/i }).click();
    expect(native.autofillPromptNever).toHaveBeenCalledTimes(1);

    // Password prompt + Escape dismiss
    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillPromptChanged, {
        detail: {
          prompt: {
            kind: "save_password",
            origin: "https://github.com",
            host: "github.com",
            visible: true,
            username: "alice",
            password_length: 14,
            card_brand: "",
            card_last4: "",
            cardholder_name: "",
            exp_month: 0,
            exp_year: 0,
            nickname: "",
          },
          indicator: "password",
        },
      }),
    );

    await expect.element(screen.getByText(/Save login for github.com/i)).toBeVisible();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(native.autofillPromptDismiss).toHaveBeenCalledTimes(1);
  });

  it("navigates AutofillSuggestionDropdown with ArrowDown/Enter and Escape", async () => {
    const screen = await render(AutofillSuggestionDropdown, { onmanage });

    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillSuggestionsChanged, {
        detail: {
          suggestions: {
            generation: 11,
            rect: { x: 120, y: 200, width: 280, height: 32 },
            items: [
              {
                id: "login-1",
                kind: "password",
                primary: "alice@example.com",
                secondary: "example.com",
              },
              {
                id: "login-2",
                kind: "password",
                primary: "bob@example.com",
                secondary: "example.com",
              },
            ],
          },
        },
      }),
    );

    await expect.element(screen.getByText("alice@example.com")).toBeVisible();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(native.autofillSuggestionPick).toHaveBeenCalledWith("login-2", 11);
  });

  it("fills once for pointerdown plus click and closes only after the native result", async () => {
    let settle: (value: string) => void = () => {};
    native.autofillSuggestionPick.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        settle = resolve;
      }),
    );
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    showSuggestions(21, [EMAIL_ITEM]);

    const row = screen.getByRole("option", { name: /me@example.test/ });
    await expect.element(row).toBeVisible();
    await row.click();
    await row.click();
    expect(native.autofillSuggestionPick).toHaveBeenCalledTimes(1);
    expect(native.autofillSuggestionPick).toHaveBeenCalledWith("form-1", 21);

    // Still on screen while the page has not answered.
    await expect.element(screen.getByText("me@example.test")).toBeVisible();
    settle("filled");
    await vi.waitFor(() => expect(autofill.suggestions()).toBeNull());
  });

  it("keeps the list and shows an alert when the fill fails, then lets the user retry", async () => {
    native.autofillSuggestionPick.mockResolvedValueOnce("failed");
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    showSuggestions(31, [EMAIL_ITEM]);

    await screen.getByRole("option", { name: /me@example.test/ }).click();
    await expect.element(screen.getByRole("alert")).toHaveTextContent(/couldn't fill/i);
    expect(autofill.suggestions()).not.toBeNull();

    await screen.getByRole("option", { name: /me@example.test/ }).click();
    expect(native.autofillSuggestionPick).toHaveBeenCalledTimes(2);
    await vi.waitFor(() => expect(autofill.suggestions()).toBeNull());
  });

  it("closes a stale list with a notice and treats a rejected invoke as a failure", async () => {
    native.autofillSuggestionPick.mockResolvedValueOnce("stale");
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    showSuggestions(41, [EMAIL_ITEM]);
    await screen.getByRole("option", { name: /me@example.test/ }).click();
    await vi.waitFor(() => expect(autofill.suggestions()).toBeNull());
    await expect.element(screen.getByRole("alert")).toHaveTextContent(/page changed/i);

    native.autofillSuggestionPick.mockRejectedValueOnce(new Error("ipc down"));
    showSuggestions(42, [EMAIL_ITEM]);
    await screen.getByRole("option", { name: /me@example.test/ }).click();
    await expect.element(screen.getByRole("alert")).toHaveTextContent(/couldn't fill/i);
    expect(autofill.suggestions()).not.toBeNull();
  });

  it("tells a refused field apart from a technical failure", async () => {
    native.autofillSuggestionPick.mockResolvedValueOnce("rejected");
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    showSuggestions(43, [EMAIL_ITEM]);
    await screen.getByRole("option", { name: /me@example.test/ }).click();
    const alert = screen.getByRole("alert");
    await expect.element(alert).toHaveTextContent(/can't be filled automatically/i);
    await expect.element(alert).not.toHaveTextContent(/couldn't fill|page changed/i);
    expect(autofill.suggestions()).not.toBeNull();
  });

  it("labels email, password and card suggestions without exposing card numbers", async () => {
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    showSuggestions(51, [
      EMAIL_ITEM,
      { id: "login-1", kind: "password", primary: "alice", secondary: "example.com" },
      { id: "card-1", kind: "payment", primary: "Visa •••• 4242", secondary: "Alice · Exp 12/29" },
      { id: "addr-1", kind: "form", primary: "1 Main St", secondary: "address-line1" },
    ]);
    await expect.element(screen.getByText("Email")).toBeVisible();
    await expect.element(screen.getByText("Password")).toBeVisible();
    await expect.element(screen.getByText("Card")).toBeVisible();
    await expect.element(screen.getByText("Visa •••• 4242")).toBeVisible();
  });

  it("picks among a site's accounts, naming the host of one saved elsewhere", async () => {
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillSuggestionsChanged, {
        detail: {
          suggestions: {
            generation: 21,
            rect: { x: 120, y: 200, width: 280, height: 32 },
            items: [
              {
                id: "one",
                kind: "password",
                primary: "ann@example.com",
                secondary: "accounts.example.com",
                elsewhere: false,
              },
              {
                id: "two",
                kind: "password",
                primary: "kim@example.com",
                secondary: "www.example.com",
                elsewhere: true,
              },
            ],
          },
        },
      }),
    );
    await expect.element(screen.getByText("www.example.com")).toBeVisible();
    const rows = [...screen.container.querySelectorAll(".suggestion-row")];
    expect(rows).toHaveLength(2);
    for (const row of rows) expect(row.textContent).toContain("••••••••");
    expect(rows.map((row) => row.querySelector("[data-elsewhere]") !== null)).toEqual([
      false,
      true,
    ]);
    // Nothing is filled until an account is chosen.
    expect(native.autofillSuggestionPick).not.toHaveBeenCalled();
    // The list, its link included, stays inside the shape cut for it.
    const list = screen.container.querySelector(".autofill-suggestions")!;
    expect(list.scrollHeight).toBeLessThanOrEqual(list.clientHeight);

    await screen.getByRole("button", { name: "Manage passwords" }).click();
    expect(onmanage).toHaveBeenCalledOnce();
    expect(native.autofillSuggestionsDismiss).toHaveBeenCalledOnce();
    expect(native.autofillSuggestionPick).not.toHaveBeenCalled();
  });

  it("says which site a login was saved for without asking", () => {
    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillPromptChanged, {
        detail: { prompt: null, indicator: null, saved_for: "github.com" },
      }),
    );
    expect(notices.notice()?.text).toBe("Saved login for github.com");
  });

  it("saves a card's code and that it is virtual only where asked", async () => {
    const offer = (last4: string, more = {}) =>
      window.dispatchEvent(
        new CustomEvent(nativeEventNames.autofillPromptChanged, {
          detail: {
            prompt: {
              kind: "save_card",
              origin: "https://shop.example",
              host: "shop.example",
              visible: true,
              username: "",
              password_length: 0,
              card_brand: "Visa",
              card_last4: last4,
              cardholder_name: "",
              exp_month: 8,
              exp_year: 2029,
              nickname: "",
              card_kind: "debit",
              has_code: true,
              ...more,
            },
            indicator: "payment",
          },
        }),
      );
    const screen = await render(AutofillSavePopover);
    offer("1111");
    await screen.getByRole("button", { name: "Save" }).click();
    expect(native.autofillPromptAccept).toHaveBeenLastCalledWith({
      username: null,
      nickname: "",
      card_kind: null,
      save_code: false,
    });
    offer("2222");
    await screen.getByRole("textbox", { name: /Nickname/ }).fill("Jago SaaS");
    await screen.getByRole("checkbox", { name: "Virtual card (VCC)" }).click();
    await screen.getByRole("checkbox", { name: "Also save CVV (encrypted)" }).click();
    await screen.getByRole("button", { name: "Save" }).click();
    expect(native.autofillPromptAccept).toHaveBeenLastCalledWith({
      username: null,
      nickname: "Jago SaaS",
      card_kind: "virtual",
      save_code: true,
    });
    // The choice was for that card alone.
    offer("3333");
    await expect
      .element(screen.getByRole("checkbox", { name: "Also save CVV (encrypted)" }))
      .not.toBeChecked();
    offer("4444", { has_code: false });
    await expect
      .element(screen.getByRole("checkbox", { name: "Also save CVV (encrypted)" }))
      .not.toBeInTheDocument();
  });

  it("tells a virtual card from others in the picker", async () => {
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillSuggestionsChanged, {
        detail: {
          suggestions: {
            generation: 31,
            rect: { x: 120, y: 200, width: 280, height: 32 },
            items: [
              {
                id: "card",
                kind: "payment",
                primary: "Jago SaaS",
                secondary: "•••• 4242 · 08/29",
                elsewhere: false,
                badges: ["Visa", "VCC"],
              },
            ],
          },
        },
      }),
    );
    await expect.element(screen.getByText("•••• 4242 · 08/29")).toBeVisible();
    const badges = [...screen.container.querySelectorAll(".badge")].map((on) => on.textContent);
    expect(badges).toEqual(["Visa", "VCC"]);
    await expect
      .element(screen.getByRole("button", { name: "Manage payment methods" }))
      .toBeVisible();
  });
});

describe("a long list of suggestions", () => {
  const accounts = (count: number, kind = "password") =>
    Array.from({ length: count }, (_, at) => ({
      id: `login-${at + 1}`,
      kind,
      primary: `account${at + 1}@example.com`,
      secondary: kind === "payment" ? "•••• 4242 · 08/29" : "accounts.example.com",
    }));

  async function open(count: number, field: { y: number }, kind = "password") {
    const screen = await render(AutofillSuggestionDropdown, { onmanage });
    window.dispatchEvent(
      new CustomEvent(nativeEventNames.autofillSuggestionsChanged, {
        detail: {
          suggestions: {
            generation: 41,
            rect: { x: 120, y: field.y, width: 280, height: 32 },
            items: accounts(count, kind),
          },
        },
      }),
    );
    await expect.element(screen.getByRole("listbox")).toBeVisible();
    const box = screen.container.querySelector<HTMLElement>(".autofill-suggestions")!;
    const list = screen.container.querySelector<HTMLElement>('[role="listbox"]')!;
    return { screen, box, list };
  }
  const row = (at: number) => document.getElementById(`autofill-option-login-${at}`)!;
  const inView = (list: HTMLElement, option: HTMLElement) => {
    const outer = list.getBoundingClientRect();
    const inner = option.getBoundingClientRect();
    return inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1;
  };

  beforeEach(async () => {
    await page.viewport(1000, 600);
  });

  // The 7th account of accounts.google.com was cut off by the window.
  it.each([
    ["password", 6, 250],
    ["password", 12, 250],
    ["password", 50, 100],
    ["payment", 12, 250],
  ])("keeps %s lists of %i whole in the window under a field at %i", async (kind, count, y) => {
    const { box, list } = await open(count, { y }, kind);
    const outer = box.getBoundingClientRect();
    expect(outer.top).toBeGreaterThanOrEqual(y + 32);
    expect(outer.bottom).toBeLessThanOrEqual(window.innerHeight - 8);
    expect(list.scrollHeight).toBeGreaterThan(list.clientHeight);
    // What is told to native is what is drawn.
    await vi.waitFor(() =>
      expect(native.airspaceCuts).toHaveBeenLastCalledWith("autofill-suggest", [
        expect.objectContaining({ y: outer.top, height: outer.height }),
      ]),
    );
  });

  it("opens above a field near the bottom, without covering it", async () => {
    const { box } = await open(12, { y: 540 });
    const outer = box.getBoundingClientRect();
    expect(outer.bottom).toBeLessThanOrEqual(540);
    expect(outer.bottom).toBeGreaterThanOrEqual(530);
    expect(outer.top).toBeGreaterThanOrEqual(8);
  });

  it("scrolls with the wheel and stays open, and fills the last account", async () => {
    const { screen, list } = await open(12, { y: 250 });
    expect(inView(list, row(12))).toBe(false);
    await userEvent.hover(row(1));
    await userEvent.wheel(list, { delta: { y: 2000 } });
    await vi.waitFor(() => expect(inView(list, row(12))).toBe(true));
    // The page's field lost the focus: native keeps the list while it is used.
    expect(native.autofillSuggestionsHold).toHaveBeenCalledWith(41, "pointer");
    expect(native.autofillSuggestionsDismiss).not.toHaveBeenCalled();
    await screen.getByRole("option", { name: /account12@/ }).click();
    expect(native.autofillSuggestionPick).toHaveBeenCalledWith("login-12", 41);
  });

  it("does not close when its scrollbar is pressed", async () => {
    const { box, list } = await open(12, { y: 250 });
    const { right, top } = list.getBoundingClientRect();
    list.dispatchEvent(
      new PointerEvent("pointerdown", { bubbles: true, clientX: right - 2, clientY: top + 20 }),
    );
    expect(box.isConnected).toBe(true);
    expect(native.autofillSuggestionsDismiss).not.toHaveBeenCalled();
  });

  it("chooses by Enter only from the list that is walked", async () => {
    const { list } = await open(3, { y: 250 });
    const press = (key: string, repeat = false) =>
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key, repeat, bubbles: true, cancelable: true }),
      );
    press("Enter");
    press("ArrowDown");
    await vi.waitFor(() =>
      expect(native.autofillSuggestionsHold).toHaveBeenCalledWith(41, "keyboard"),
    );
    press("Enter", true);
    expect(native.autofillSuggestionPick).not.toHaveBeenCalled();
    // Another list in its place has not been walked.
    showSuggestions(42, accounts(2, "payment"));
    await vi.waitFor(() => expect(list.querySelectorAll('[role="option"]')).toHaveLength(2));
    press("Enter");
    expect(native.autofillSuggestionPick).not.toHaveBeenCalled();
    press("ArrowDown");
    press("Enter");
    expect(native.autofillSuggestionPick).toHaveBeenCalledWith("login-2", 42);
  });

  it("follows the keyboard to every account", async () => {
    const { list } = await open(12, { y: 250 });
    const press = (key: string) =>
      window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    const chosen = () => list.querySelector('[aria-selected="true"]')!.id;
    for (let at = 1; at < 12; at += 1) {
      press("ArrowDown");
      await vi.waitFor(() => expect(inView(list, row(at + 1))).toBe(true));
    }
    expect(chosen()).toBe("autofill-option-login-12");
    press("Home");
    await vi.waitFor(() => expect(inView(list, row(1))).toBe(true));
    press("PageDown");
    await vi.waitFor(() => expect(chosen()).not.toBe("autofill-option-login-1"));
    press("End");
    await vi.waitFor(() => expect(inView(list, row(12))).toBe(true));
    press("PageUp");
    await vi.waitFor(() => expect(chosen()).not.toBe("autofill-option-login-12"));
    press("End");
    press("Enter");
    expect(native.autofillSuggestionPick).toHaveBeenCalledWith("login-12", 41);
  });
});
