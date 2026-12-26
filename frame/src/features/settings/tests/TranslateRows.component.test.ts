import { beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";

const stored = {
  provider: "google",
  deepl_key_saved: false,
  libre_url: "",
  libre_key_saved: false,
  ollama_url: "",
  ollama_model: "",
};
const native = vi.hoisted(() => ({ translateServiceGet: vi.fn(), translateServiceSet: vi.fn() }));
vi.mock("$shared/ipc/bindings", () => ({ commands: native }));

const state = vi.hoisted(() => ({ values: {} as Record<string, string> }));
vi.mock("$domain/preferences", () => ({
  preferences: {
    value: (key: string) => state.values[key] ?? "",
    saving: () => false,
    saveFailed: () => false,
    unread: () => false,
    set: vi.fn().mockResolvedValue(undefined),
  },
}));

import { preferences } from "$domain/preferences";
import TranslateRows from "../components/TranslateRows.svelte";

const answer = (change: Partial<typeof stored>, refusal: string | null = null) =>
  native.translateServiceSet.mockResolvedValue({ service: { ...stored, ...change }, refusal });

beforeEach(() => {
  vi.clearAllMocks();
  state.values = { "translate.offer": "true", "translate.target": "system" };
  native.translateServiceGet.mockResolvedValue(stored);
});

test("only the chosen service's fields are shown", async () => {
  const screen = await render(TranslateRows);
  const service = screen.getByRole("combobox", { name: "Translation service" });
  await expect.element(service).toHaveTextContent("Google");
  await expect.element(screen.getByText("is sent to this service")).toBeVisible();
  const fields = () =>
    ["Address", "Model", "API key"].map((label) => {
      return screen.getByLabelText(label, { exact: true }).elements().length > 0;
    });
  expect(fields()).toEqual([false, false, false]);
  for (const [provider, name, expected] of [
    ["deepl", "DeepL", [false, false, true]],
    ["libre", "LibreTranslate", [true, false, true]],
    ["ollama", "Ollama", [true, true, false]],
  ] as const) {
    answer({ provider });
    await service.click();
    await screen.getByRole("option", { name }).click();
    await vi.waitFor(() => expect(fields()).toEqual(expected));
    expect(native.translateServiceSet).toHaveBeenLastCalledWith(
      expect.objectContaining({
        provider,
        deepl_key: null,
        keep_deepl_key: true,
        keep_libre_key: true,
      }),
    );
  }
});

test("a typed key is sent once and never shown again", async () => {
  native.translateServiceGet.mockResolvedValue({ ...stored, provider: "deepl" });
  answer({ provider: "deepl", deepl_key_saved: true });
  const screen = await render(TranslateRows);
  const key = screen.getByLabelText("API key", { exact: true });
  await key.fill(" secret-key:fx ");
  await screen.getByRole("button", { name: "Save" }).click();
  expect(native.translateServiceSet).toHaveBeenLastCalledWith(
    expect.objectContaining({ deepl_key: "secret-key:fx", libre_key: null }),
  );
  await expect.element(key).toHaveValue("");
  expect(screen.container.innerHTML).not.toContain("secret-key");
  answer({ provider: "deepl" });
  await screen.getByRole("button", { name: "Remove", exact: true }).click();
  expect(native.translateServiceSet).toHaveBeenLastCalledWith(
    expect.objectContaining({ deepl_key: null, keep_deepl_key: false, keep_libre_key: true }),
  );
});

test("a refused address is said beside its field and stays there to correct", async () => {
  native.translateServiceGet.mockResolvedValue({ ...stored, provider: "libre" });
  answer({ provider: "libre" }, "address");
  const screen = await render(TranslateRows);
  const address = screen.getByLabelText("Address", { exact: true });
  await address.fill("http://translate.example");
  await screen.getByRole("button", { name: "Save" }).first().click();
  await expect.element(screen.getByText("Use an https address", { exact: false })).toBeVisible();
  await expect.element(address).toHaveValue("http://translate.example");
});

test("the never lists take a site by its name and give entries back", async () => {
  state.values["translate.never-sites"] = "one.com\ntwo.com";
  state.values["translate.never-languages"] = "fr";
  const screen = await render(TranslateRows);
  await screen
    .getByRole("textbox", { name: "Never translate sites" })
    .fill("https://www.three.com/a");
  await screen.getByRole("button", { name: "Add" }).click();
  expect(preferences.set).toHaveBeenLastCalledWith(
    "translate.never-sites",
    "one.com\ntwo.com\nthree.com",
  );
  await screen.getByRole("button", { name: "Remove one.com" }).click();
  expect(preferences.set).toHaveBeenLastCalledWith("translate.never-sites", "two.com");
  await screen.getByRole("button", { name: "Remove French" }).click();
  expect(preferences.set).toHaveBeenLastCalledWith("translate.never-languages", "");
});

test("a service that cannot be read can be asked for again", async () => {
  native.translateServiceGet.mockRejectedValueOnce(new Error("gone"));
  const screen = await render(TranslateRows);
  await screen.getByRole("button", { name: "Try again" }).click();
  await expect.element(screen.getByRole("combobox", { name: "Translation service" })).toBeVisible();
});
