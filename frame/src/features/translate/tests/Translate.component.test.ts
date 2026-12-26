import { beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { userEvent } from "vitest/browser";
import type { TranslateChanged, TranslateSelectionView } from "$shared/ipc/bindings";
import { nativeEventNames } from "$shared/ipc/native-events";

const native = vi.hoisted(() => ({
  airspaceCuts: vi.fn().mockResolvedValue(true),
  translatePage: vi.fn().mockResolvedValue(true),
  translateShow: vi.fn().mockResolvedValue(true),
  translateSelection: vi.fn().mockResolvedValue(true),
}));
vi.mock("$shared/ipc/bindings", () => ({ commands: native }));

const state = vi.hoisted(() => ({
  tab: "a" as string | undefined,
  page: null as string | null,
  kind: "regular",
  values: {} as Record<string, string>,
}));
vi.mock("$domain/tabs", () => ({
  tabs: {
    activeTab: () => (state.tab ? { id: state.tab } : undefined),
    profile: () => ({ id: "p", kind: state.kind }),
  },
}));
vi.mock("$domain/surface", () => ({ surface: { currentPage: () => state.page } }));
vi.mock("$domain/preferences", () => ({
  preferences: {
    value: (key: string) => state.values[key] ?? "",
    saving: () => false,
    saveFailed: () => false,
    set: vi.fn().mockResolvedValue(undefined),
  },
}));

import { preferences } from "$domain/preferences";
import { translate, translateMenu } from "../index";
import SelectionPanel from "../components/SelectionPanel.svelte";
import TranslateButton from "../components/TranslateButton.svelte";
import TranslatePanel from "../components/TranslatePanel.svelte";

const offered: TranslateChanged = {
  tab: "a",
  state: "offered",
  site: "example.com",
  source: "fr",
  target: "en",
  service: "google",
  reason: null,
};
const asked: TranslateSelectionView = {
  request: 7,
  tab: "a",
  rect: { x: 40, y: 60, width: 100, height: 20 },
  text: "Bonjour",
  translated: null,
  source: "fr",
  target: "en",
  service: "google",
  reason: null,
};

const tell = (change: Partial<TranslateChanged> = {}) =>
  window.dispatchEvent(
    new CustomEvent(nativeEventNames.translateChanged, { detail: { ...offered, ...change } }),
  );
const press = (key: string) =>
  window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

beforeEach(() => {
  vi.clearAllMocks();
  Object.assign(state, { tab: "a", page: null, kind: "regular", values: {} });
  translateMenu.close();
  return translate.init();
});

async function panel(change: Partial<TranslateChanged> = {}) {
  tell(change);
  const button = await render(TranslateButton);
  await button.getByRole("button").click();
  expect(translateMenu.open).toBe(true);
  return render(TranslatePanel);
}

test("the button is there only for a page that has something to translate", async () => {
  const screen = await render(TranslateButton);
  const buttons = () => screen.getByRole("button").elements().length;
  expect(buttons()).toBe(0);
  tell({ tab: "b" });
  await vi.waitFor(() => expect(buttons()).toBe(0));
  tell();
  await vi.waitFor(() => expect(buttons()).toBe(1));
  await expect.element(screen.getByRole("button")).not.toHaveAttribute("aria-pressed");
  tell({ state: "translated" });
  await expect.element(screen.getByRole("button")).toHaveAttribute("aria-pressed", "true");
  // Work under way can be ended, so its button still opens.
  tell({ state: "working" });
  await expect.element(screen.getByRole("button", { name: "Translating" })).toBeEnabled();
  tell({ state: "gone" });
  await vi.waitFor(() => expect(buttons()).toBe(0));
});

test("private windows and the browser's own pages have none", async () => {
  tell();
  state.kind = "incognito";
  const hidden = await render(TranslateButton);
  expect(hidden.getByRole("button").elements()).toHaveLength(0);
  Object.assign(state, { kind: "regular", page: "settings" });
  const covered = await render(TranslateButton);
  expect(covered.getByRole("button").elements()).toHaveLength(0);
});

test("the panel sends what was chosen and names who translates", async () => {
  const screen = await panel();
  await expect.element(screen.getByRole("radio", { name: "French" })).toBeChecked();
  await expect.element(screen.getByText("Translated by Google")).toBeVisible();
  await screen.getByRole("radio", { name: "Translated" }).click();
  expect(native.translateShow).toHaveBeenLastCalledWith("a", true);
  tell({ state: "translated" });
  await screen.getByRole("radio", { name: "French" }).click();
  expect(native.translateShow).toHaveBeenLastCalledWith("a", false);
  await screen.getByRole("combobox").selectOptions("id");
  expect(native.translatePage).toHaveBeenLastCalledWith("a", "id");
});

test("never lists grow by what the page is, and the panel closes", async () => {
  state.values = { "translate.never-languages": "de" };
  const screen = await panel();
  await screen.getByRole("button", { name: "Never translate French" }).click();
  expect(preferences.set).toHaveBeenLastCalledWith("translate.never-languages", "de\nfr");
  await vi.waitFor(() => expect(translateMenu.open).toBe(false));
  await screen.getByRole("button", { name: "Never translate example.com" }).click();
  expect(preferences.set).toHaveBeenLastCalledWith("translate.never-sites", "example.com");
});

test("a failure says why and can be tried again", async () => {
  const screen = await panel({ state: "failed", reason: "bad_key", service: "deepl" });
  await expect.element(screen.getByRole("alert")).toHaveTextContent("DeepL didn’t accept the key");
  await screen.getByRole("button", { name: "Try again" }).click();
  expect(native.translatePage).toHaveBeenLastCalledWith("a", null);
});

test("Escape, a press elsewhere and leaving the window close the panel", async () => {
  await panel();
  press("Escape");
  expect(translateMenu.open).toBe(false);
  for (const leave of [
    () => document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })),
    () => window.dispatchEvent(new Event("blur")),
  ]) {
    translateMenu.toggle(document.body);
    leave();
    expect(translateMenu.open).toBe(false);
  }
});

test("opening the list of languages is not leaving", async () => {
  const screen = await panel();
  const select = screen.getByRole("combobox").element();
  select.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  window.dispatchEvent(new Event("blur"));
  expect(translateMenu.open).toBe(true);
  window.dispatchEvent(new Event("blur"));
  expect(translateMenu.open).toBe(false);
});

test("a selection shows its translation as plain text and copies it exactly", async () => {
  const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  const screen = await render(SelectionPanel, { selection: asked });
  await expect.element(screen.getByText("Translating…")).toBeVisible();
  await expect.element(screen.getByRole("button", { name: "Copy" })).toBeDisabled();
  const translated = " <b>مرحبا</b>\nHello ";
  await screen.rerender({ selection: { ...asked, translated } });
  const text = screen.container.querySelector("bdi")!;
  expect(text.textContent).toBe(translated);
  expect(text.getAttribute("dir")).toBe("auto");
  expect(screen.container.querySelector("b")).toBeNull();
  await screen.getByRole("button", { name: "Copy" }).click();
  expect(write).toHaveBeenCalledWith(translated);
  await screen.getByRole("combobox").selectOptions("de");
  expect(native.translateSelection).toHaveBeenLastCalledWith(7, "de");
});

test("a selection's panel stays in the window and goes when it is left", async () => {
  const low = { ...asked, rect: { x: 5000, y: 5000, width: 10, height: 10 } };
  window.dispatchEvent(new CustomEvent(nativeEventNames.translateSelection, { detail: low }));
  expect(translate.selection()?.request).toBe(7);
  const screen = await render(SelectionPanel, { selection: low });
  await vi.waitFor(() => {
    const box = screen.getByRole("dialog").element().getBoundingClientRect();
    expect(box.right).toBeLessThanOrEqual(window.innerWidth);
    expect(box.bottom).toBeLessThanOrEqual(window.innerHeight);
  });
  await userEvent.keyboard("{Escape}");
  expect(translate.selection()).toBeNull();
  expect(native.translateSelection).toHaveBeenLastCalledWith(7, null);
});
