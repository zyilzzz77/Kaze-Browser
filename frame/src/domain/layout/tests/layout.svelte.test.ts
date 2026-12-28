import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DividerView, LayoutState } from "$shared/ipc/bindings";

const native = vi.hoisted(() => ({
  grab: vi.fn(async (_x: number | null, _y: number | null) => {}),
  drag: vi.fn(async (_x: number | null, _y: number | null) => {}),
  release: vi.fn(async (_x: number | null, _y: number | null) => ({
    accepted: true,
    operation_id: null,
  })),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    dividerGrab: native.grab,
    dividerDrag: native.drag,
    dividerRelease: native.release,
  });
});

// A controllable stand-in for the DOM event transport: unit tests run without a
// window, and the disposal races need a subscription that settles on demand.
const bus = vi.hoisted(() => {
  type Listener = (event: { payload: LayoutState }) => void;
  const listeners = new Set<Listener>();
  const pending: Array<() => void> = [];
  let hold = false;
  let failure: Error | null = null;
  return {
    listeners,
    hold(value: boolean) {
      hold = value;
    },
    failNext(error: Error) {
      failure = error;
    },
    listen(listener: Listener): Promise<() => void> {
      if (failure) {
        const reason = failure;
        failure = null;
        return Promise.reject(reason);
      }
      listeners.add(listener);
      const stop = () => {
        listeners.delete(listener);
      };
      if (!hold) return Promise.resolve(stop);
      return new Promise<() => void>((resolve) => pending.push(() => resolve(stop)));
    },
    settle() {
      hold = false;
      for (const release of pending.splice(0)) release();
    },
    emit(payload: LayoutState) {
      for (const listener of [...listeners]) listener({ payload });
    },
    reset() {
      listeners.clear();
      pending.length = 0;
      hold = false;
      failure = null;
    },
  };
});

vi.mock("$shared/ipc/native-events", () => ({
  events: { layoutChanged: { listen: bus.listen } },
}));

const divider = (x: number): DividerView => ({ x, y: 8, width: 8, height: 600, vertical: true });

const projection = (dividers: DividerView[]): LayoutState => ({
  dividers,
});

const load = () => import("../layout.svelte");

beforeEach(() => {
  vi.resetModules();
  vi.resetAllMocks();
  bus.reset();
});

describe("layout projection", () => {
  it("starts empty and follows the native event", async () => {
    const layout = await load();
    expect(layout.dividers()).toEqual([]);

    await layout.init();
    bus.emit(projection([divider(500)]));

    expect(layout.dividers()).toEqual([divider(500)]);
  });

  it("replaces the projection when dividers clear", async () => {
    const layout = await load();
    await layout.init();
    bus.emit(projection([divider(1)]));
    bus.emit(projection([]));
    expect(layout.dividers()).toEqual([]);
  });
});

describe("subscription lifetime", () => {
  it("installs one listener while initialized", async () => {
    const layout = await load();
    await layout.init();
    await layout.init();
    expect(bus.listeners.size).toBe(1);
  });

  it("shares one subscription between concurrent initializations", async () => {
    const layout = await load();
    bus.hold(true);
    const first = layout.init();
    const second = layout.init();
    expect(first).toBe(second);
    expect(bus.listeners.size).toBe(1);
    bus.settle();
    await first;
    expect(bus.listeners.size).toBe(1);
  });

  it("ignores events after dispose", async () => {
    const layout = await load();
    await layout.init();
    bus.emit(projection([divider(1)]));
    layout.dispose();
    bus.emit(projection([divider(2)]));
    expect(layout.dividers()).toEqual([]);
  });

  it("clears the projection on dispose", async () => {
    const layout = await load();
    await layout.init();
    bus.emit(projection([divider(500)]));
    layout.dispose();
    expect(layout.dividers()).toEqual([]);
  });

  it("listens again after a fresh init", async () => {
    const layout = await load();
    await layout.init();
    layout.dispose();
    await layout.init();
    bus.emit(projection([divider(3)]));
    expect(layout.dividers()).toEqual([divider(3)]);
  });

  it("installs nothing for a subscription that settles after dispose", async () => {
    const layout = await load();
    bus.hold(true);
    const ready = layout.init();
    layout.dispose();
    bus.settle();
    await ready;
    expect(bus.listeners.size).toBe(0);
    bus.emit(projection([divider(9)]));
    expect(layout.dividers()).toEqual([]);

    await layout.init();
    bus.emit(projection([divider(10)]));
    expect(layout.dividers()).toEqual([divider(10)]);
  });

  it("never lets a stale subscription displace the current one", async () => {
    const layout = await load();
    bus.hold(true);
    const stale = layout.init();
    layout.dispose();
    bus.hold(false);
    await layout.init();
    bus.settle();
    await stale;
    expect(bus.listeners.size).toBe(1);
    bus.emit(projection([divider(8)]));
    expect(layout.dividers()).toEqual([divider(8)]);
  });

  it("retries after the subscription fails", async () => {
    const layout = await load();
    bus.failNext(new Error("channel unavailable"));
    await expect(layout.init()).rejects.toThrow("channel unavailable");
    await layout.init();
    bus.emit(projection([divider(4)]));
    expect(layout.dividers()).toEqual([divider(4)]);
  });
});

describe("divider gestures", () => {
  it("forwards gestures to native unchanged", async () => {
    const layout = await load();
    layout.grab(120, 240);
    layout.drag(180, 260);
    layout.release(null, null);
    expect(native.grab).toHaveBeenCalledExactlyOnceWith(120, 240);
    expect(native.drag).toHaveBeenCalledExactlyOnceWith(180, 260);
    expect(native.release).toHaveBeenCalledExactlyOnceWith(null, null);
  });
});
