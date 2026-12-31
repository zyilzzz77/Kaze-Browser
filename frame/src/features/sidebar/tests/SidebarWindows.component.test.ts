import "$styles/global.css";
import "$styles/browser.css";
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

test("the card begins at the page's own edge, with its other insets kept", async () => {
  const aside = await cardOut();
  const style = getComputedStyle(aside);
  expect(style.left).toBe("2px");
  expect([style.top, style.bottom]).toEqual(["8px", "8px"]);
  expect([style.paddingLeft, style.paddingRight]).toEqual(["8px", "8px"]);
});

test("leaving past the card right edge closes even if native overCard is stale", async () => {
  const aside = await cardOut();
  const rect = aside.getBoundingClientRect();
  aside.dispatchEvent(
    new PointerEvent("pointerleave", {
      clientX: rect.right + 40,
      clientY: rect.top + 40,
    }),
  );
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
});

test("moving pointer over the document outside the peeking card closes it", async () => {
  const aside = await cardOut();
  const rect = aside.getBoundingClientRect();
  document.dispatchEvent(
    new PointerEvent("pointermove", {
      clientX: rect.right + 120,
      clientY: rect.top + 80,
      bubbles: true,
    }),
  );
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
});

test("closing a disclosure panel after the pointer already left closes the peeking card", async () => {
  const aside = await cardOut();
  const panel = document.createElement("div");
  panel.className = "ui-disclosure-panel";
  panel.dataset.open = "true";
  aside.appendChild(panel);
  native(false, false);
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBe("true");
  panel.dataset.open = "false";
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
  panel.remove();
});

test("resting or leaving into the 0..6px left-edge trigger band or moving inside target card mid-slide never oscillates the peeking card closed", async () => {
  await sidebar.init("hidden");
  await render(SidebarHost);
  const aside = document.querySelector<HTMLElement>(".browser-sidebar")!;
  native(true, true);
  await expect.poll(() => aside.dataset.peek).toBe("true");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });

  // Mid-slide pointermove inside the target card width must not falsely trigger release().
  document.dispatchEvent(
    new PointerEvent("pointermove", {
      clientX: 100,
      clientY: 60,
      bubbles: true,
    }),
  );
  await vi.advanceTimersByTimeAsync(1500);
  expect(aside.dataset.peek).toBe("true");

  const rect = aside.getBoundingClientRect();
  // Crossing left of rect.left (2px) into x = 1px triggers pointerleave + document pointermove.
  aside.dispatchEvent(
    new PointerEvent("pointerleave", {
      clientX: 1,
      clientY: rect.top + 40,
    }),
  );
  document.dispatchEvent(
    new PointerEvent("pointermove", {
      clientX: 1,
      clientY: rect.top + 42,
      bubbles: true,
    }),
  );
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBe("true");

  // Moving past the right edge of the card still closes cleanly.
  document.dispatchEvent(
    new PointerEvent("pointermove", {
      clientX: Math.max(rect.right, 260) + 120,
      clientY: rect.top + 42,
      bubbles: true,
    }),
  );
  await vi.advanceTimersByTimeAsync(2000);
  expect(aside.dataset.peek).toBeUndefined();
});
