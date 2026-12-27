import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import { page, userEvent } from "vitest/browser";
import { preferences } from "$domain/preferences";
import FilterLists from "../components/FilterLists.svelte";

const native = vi.hoisted(() => ({
  stored: new Map<string, string>(),
  set: vi.fn(),
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    settingGet: async (key: string) => native.stored.get(key) ?? null,
    settingSet: native.set as never,
    searchShortcutDefaults: async () => [],
  });
});

const NAMES = ["Indonesia & Malaysia", "Cookie notices", "More ad servers & annoyances"];
const lists = (name: string) => page.getByRole("switch", { name, exact: true });

beforeEach(async () => {
  native.stored.clear();
  native.set.mockImplementation(async (key: string, value: string) => {
    native.stored.set(key, value);
    return { accepted: true, operation_id: null };
  });
  await preferences.init();
});
afterEach(() => {
  preferences.dispose();
  vi.clearAllMocks();
});

test("every group is on at first, and names the lists it holds", async () => {
  const screen = await render(FilterLists);
  for (const name of NAMES) await expect.element(lists(name)).toBeChecked();
  for (const list of [
    "ABPindo",
    "AdBlockID",
    "EasyList Cookie List",
    "uBlock Cookie Notices",
    "Peter Lowe",
    "uBlock Other Annoyances",
  ])
    expect(screen.container.textContent, list).toContain(list);
  expect(native.set).not.toHaveBeenCalled();
});

test("a group is turned off and on from the keyboard, alone", async () => {
  await render(FilterLists);
  const cookies = lists("Cookie notices");
  (cookies.element() as HTMLElement).focus();
  await userEvent.keyboard(" ");
  await expect.element(cookies).not.toBeChecked();
  expect(native.set).toHaveBeenCalledExactlyOnceWith("blocker.lists.cookies", "false");
  await expect.element(lists("Indonesia & Malaysia")).toBeChecked();
  await expect.element(cookies).toBeEnabled();
  await cookies.click();
  await expect.element(cookies).toBeChecked();
  expect(native.set).toHaveBeenLastCalledWith("blocker.lists.cookies", "true");
});

test("a choice made before is shown", async () => {
  preferences.dispose();
  native.stored.set("blocker.lists.regional", "false");
  await preferences.init();
  await render(FilterLists);
  await expect.element(lists("Indonesia & Malaysia")).not.toBeChecked();
  await expect.element(lists("Cookie notices")).toBeChecked();
});

test("a refused change says so and leaves the switch where it was", async () => {
  native.set.mockResolvedValue({ accepted: false, operation_id: null });
  await render(FilterLists);
  await lists("Cookie notices").click();
  await expect.element(page.getByRole("status")).toHaveTextContent("Could not confirm this change");
  await expect.element(lists("Cookie notices")).toBeChecked();
});
