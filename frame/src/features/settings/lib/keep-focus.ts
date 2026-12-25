import { tick } from "svelte";

/** A button that is disabled while it works loses the keyboard's place. It gets
 *  it back afterwards, unless the person moved on; when the button is gone, so
 *  does what stands in for it. */
export async function keepingFocus<T>(
  button: HTMLElement,
  work: () => Promise<T>,
  instead?: () => HTMLElement | undefined,
): Promise<T> {
  const held = button.matches(":focus-visible");
  const result = await work();
  await tick();
  if (held && document.activeElement === document.body)
    (button.isConnected ? button : instead?.())?.focus();
  return result;
}
