import { beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "vitest-browser-svelte";

const native = vi.hoisted(() => ({
  autofillVaultList: vi.fn(),
  autofillLoginReveal: vi.fn(),
  autofillLoginSave: vi.fn(),
  autofillLoginDelete: vi.fn(),
  autofillCardSave: vi.fn(),
  autofillCardDelete: vi.fn(),
  autofillFormEntryDelete: vi.fn(),
  autofillFormEntriesClear: vi.fn(),
  autofillNeverSaveAdd: vi.fn(),
  autofillNeverSaveRemove: vi.fn(),
}));

const prefs = vi.hoisted(() => ({
  values: {
    "autofill.save-passwords": "true",
    "autofill.auto-save-passwords": "false",
    "autofill.save-cards": "true",
    "autofill.save-forms": "true",
  } as Record<string, string>,
  set: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("$shared/ipc/bindings", () => ({
  commands: native,
}));

vi.mock("$domain/preferences", () => ({
  preferences: {
    value: (k: string) => prefs.values[k] ?? "true",
    set: prefs.set,
  },
}));

vi.mock("$domain/tabs", () => ({
  tabs: {
    activeSpace: () => ({ id: "space-work", name: "Work" }),
  },
}));

import AutofillPage from "../components/sections/AutofillPage.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  native.autofillVaultList.mockResolvedValue({
    space_id: "space-work",
    space_name: "Work",
    is_private: false,
    logins: [
      {
        id: "L1",
        origin: "https://github.com",
        host: "github.com",
        username: "octocat",
        updated_at: 100,
        last_used_at: null,
        use_count: 1,
      },
    ],
    cards: [
      {
        id: "C1",
        nickname: "Corp",
        cardholder_name: "Alice",
        last4: "4242",
        brand: "visa",
        exp_month: 12,
        exp_year: 2029,
        updated_at: 100,
        kind: "credit",
        has_code: false,
        billing_postal: "",
        billing_country: "",
      },
    ],
    form_entries: [
      {
        id: "F1",
        field_key: "email",
        value: "alice@work.example",
        origin_scope: "https://forms.example",
        last_used_at: 100,
        use_count: 2,
      },
    ],
    never_save: [{ origin: "https://bank.example", category: "password" }],
  });
  native.autofillLoginReveal.mockResolvedValue("RevealedPass!99");
  native.autofillFormEntriesClear.mockResolvedValue(1);
  native.autofillNeverSaveRemove.mockResolvedValue(true);
});

describe("AutofillPage", () => {
  it("displays Space-isolated vault, reveals password on demand, keeps no CVV unasked, and clears form entries", async () => {
    const screen = await render(AutofillPage);
    await expect.element(screen.getByText(/Vault: Work/i)).toBeVisible();
    await expect.element(screen.getByText("github.com", { exact: true })).toBeVisible();
    await expect.element(screen.getByText("•••• 4242")).toBeVisible();
    await expect.element(screen.getByText("alice@work.example")).toBeVisible();

    // Explicit click reveals password on demand.
    await screen.getByRole("button", { name: "Reveal password" }).click();
    await expect.element(screen.getByText("RevealedPass!99")).toBeVisible();

    // Adding a card, its security code is kept only when that is ticked.
    await screen.getByRole("button", { name: "Add card" }).click();
    await expect
      .element(screen.getByRole("checkbox", { name: /Save security code/ }))
      .not.toBeChecked();
    await screen.getByRole("button", { name: "Cancel" }).click();

    // Clear saved form answers & remove never-save site.
    await screen.getByRole("button", { name: /Clear saved form answers/i }).click();
    expect(native.autofillFormEntriesClear).toHaveBeenCalledWith("space-work");

    await screen.getByRole("button", { name: "Remove site" }).click();
    expect(native.autofillNeverSaveRemove).toHaveBeenCalledWith(
      "https://bank.example",
      "password",
      "space-work",
    );
  });

  it("keeps auto-save off until it is asked for, and takes sites never to save for", async () => {
    native.autofillNeverSaveAdd.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const screen = await render(AutofillPage);
    const auto = screen.getByRole("switch", { name: "Auto-save logins without asking" });
    await expect.element(auto).not.toBeChecked();
    await auto.click();
    expect(prefs.set).toHaveBeenCalledWith("autofill.auto-save-passwords", "true");

    const site = screen.getByRole("textbox", { name: "Site never to save logins for" });
    await site.fill("http://plain.example");
    await screen.getByRole("button", { name: "Add site" }).click();
    await expect.element(screen.getByRole("alert")).toHaveTextContent("https://");
    await site.fill("shop.example");
    await screen.getByRole("button", { name: "Add site" }).click();
    expect(native.autofillNeverSaveAdd).toHaveBeenLastCalledWith("shop.example", "space-work");
    await expect.element(site).toHaveValue("");
  });
});
