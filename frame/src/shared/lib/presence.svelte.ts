import { untrack } from "svelte";
import { reducedMotion } from "$shared/lib/motion";

/**
 * Keeps a floating surface mounted long enough for its exit transition to
 * finish (default 120ms, matching `--motion-fast`), with a 160ms safety
 * ceiling so `airspaceCut` is always released cleanly.
 */
export function createPresence(isOpen: () => boolean, exitMs = 120) {
  let rendered = $state(untrack(isOpen));
  let closing = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    const open = isOpen();
    clearTimeout(timer);
    timer = undefined;
    if (open) {
      rendered = true;
      closing = false;
      return;
    }
    if (!rendered) return;
    if (reducedMotion() || exitMs <= 0) {
      rendered = false;
      closing = false;
      return;
    }
    closing = true;
    const wait = Math.min(160, exitMs + 20);
    timer = setTimeout(() => {
      timer = undefined;
      rendered = false;
      closing = false;
    }, wait);
    return () => {
      clearTimeout(timer);
      timer = undefined;
    };
  });

  return {
    get rendered() {
      return rendered;
    },
    get closing() {
      return closing;
    },
  };
}
