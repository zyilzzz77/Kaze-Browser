import { afterEach, expect, test, vi } from "vitest";
import { cleanup, render } from "vitest-browser-svelte";
import * as sidebar from "$session/sidebar-mode.svelte";
import * as attention from "$session/attention.svelte";
import SidebarHost from "./SidebarHost.svelte";

vi.mock("$shared/platform", () => ({ IS_WINDOWS: true, IS_MAC: false }));
vi.mock("$shared/lib/motion", async (original) => ({
  ...(await original<typeof import("$shared/lib/motion")>()),
  duration: () => 300,
  reducedMotion: () => false,
}));
vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    settingGet: async () => null,
    sidebarPeek: async () => {},
    sidebarSetWidth: async () => {},
    sidebarSetHidden: async () => {},
    sidebarResize: async () => false,
  });
});

afterEach(async () => {
  await cleanup();
  vi.useRealTimers();
});

const native = (near: boolean, over: boolean) =>
  window.dispatchEvent(new CustomEvent("zephium:sidebar-edge", { detail: { near, over } }));

async function cardOut() {
  await sidebar.init("hidden");
  await render(SidebarHost);
  const aside = document.querySelector<HTMLElement>(".browser-sidebar")!;
  native(true, true);
  await expect.poll(() => aside.dataset.peek).toBe("true");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  aside.dispatchEvent(new PointerEvent("pointerenter"));
  return aside;
}

test("the card goes once native has the pointer elsewhere, though the page never said it left", async () => {
  const aside = await cardOut();
  native(false, true);
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBe("true");
  native(false, false);
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
});

test("what holds the card still holds it, and it goes when that lets go", async () => {
  const aside = await cardOut();
  const release = attention.hold();
  native(false, false);
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBe("true");
  release();
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
});
