const sources = import.meta.glob<string>(
  "../../../../../crates/zephium-engine/src/host/{autofill_script,payment_frame_script,field_tools}.js",
  { query: "?raw", import: "default", eager: true },
);
const source = (name: string) =>
  Object.entries(sources).find(([path]) => path.endsWith(`/${name}.js`))?.[1] ?? "";
/** A page script as native puts it together, around the tools both share. */
const whole = (name: string) =>
  source(name).replace("/*__ZEPHIUM_FIELD_TOOLS__*/", () => source("field_tools"));

export type Told = Record<string, unknown> & { kind: string };
export type PageScript = {
  drain: () => string;
  fill: (payload: Record<string, unknown>) => string;
  frames: () => string;
};

/** Runs the page script under a key of its own, as every document gets it. */
export function installPageScript(key: string): PageScript {
  new Function(whole("autofill_script").replace("__ZEPHIUM_AF_KEY__", key))();
  return (globalThis as Record<string, unknown>)[key] as PageScript;
}

/** Runs the payment frame script once in `frame`, as native does. */
export function inFrame(
  frame: Window,
  op: "look" | "read" | "fill",
  card?: unknown,
  origin = frame.location.origin,
): string {
  const run = (frame as unknown as { eval: (text: string) => unknown }).eval(
    whole("payment_frame_script"),
  ) as (op: string, card: unknown, origin: string) => string;
  return run(op, card, origin);
}
