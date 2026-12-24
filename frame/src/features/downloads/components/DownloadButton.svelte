<script lang="ts">
  import { Download01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
  import { keymap } from "$domain/keymap";
  import { acceleratorKeys } from "$shared/lib/accelerator";
  import { IS_MAC } from "$shared/platform";
  import * as m from "$shared/i18n/messages";
  import IconButton from "$shared/ui/IconButton";
  import { downloadsMenu } from "../lib/menu.svelte";

  /** The way to the recent downloads, beside the bookmarks in either layout.
   *  Files on their way draw a thin ring around it and nothing else. */
  let { compact = false }: { compact?: boolean } = $props();

  const RADIUS = 12;
  const LENGTH = 2 * Math.PI * RADIUS;

  let activity = $derived(downloadsMenu.activity);
  let busy = $derived(activity.count > 0);
  let keys = $derived.by(() => {
    const bound = keymap.all().find((entry) => entry.id === "tool.downloads")?.accelerator;
    return bound ? acceleratorKeys(bound, IS_MAC).join(IS_MAC ? "" : "+") : null;
  });
  let label = $derived.by(() => {
    if (busy) {
      const active = m.download_button_active({ count: activity.count });
      return activity.percent === null ? active : `${active} · ${activity.percent}%`;
    }
    if (activity.attention) return m.download_button_attention();
    return keys ? m.download_button_keys({ keys }) : m.download_indicator_label();
  });
</script>

<span
  class="download-button"
  data-busy={busy || undefined}
  data-still={activity.still || undefined}
  data-done={activity.done || undefined}
>
  <IconButton
    icon={activity.done ? Tick02Icon : Download01Icon}
    class="downloads-menu-trigger"
    {label}
    buttonSize={compact ? 26 : 28}
    size={busy ? 13 : 16}
    active={downloadsMenu.open}
    haspopup="dialog"
    expanded={downloadsMenu.open}
    onclick={(event) => downloadsMenu.toggle(event.currentTarget as HTMLElement)}
  />
  {#if busy}<svg class="download-ring" viewBox="0 0 28 28" aria-hidden="true">
      <circle class="track" cx="14" cy="14" r={RADIUS} />
      {#if activity.percent === null}{#if !activity.still}<circle
            class="arc"
            cx="14"
            cy="14"
            r={RADIUS}
            stroke-dasharray={`${LENGTH * 0.22} ${LENGTH}`}
          />{/if}{:else}<circle
          class="fill"
          cx="14"
          cy="14"
          r={RADIUS}
          stroke-dasharray={LENGTH}
          style:stroke-dashoffset={LENGTH * (1 - activity.percent / 100)}
        />{/if}
    </svg>{/if}
  {#if activity.attention}<i class="mark" aria-hidden="true"></i>{/if}
</span>

<style>
  .download-button {
    position: relative;
    display: inline-flex;
    flex: none;
  }

  .download-ring {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
    rotate: -90deg;
  }

  .download-ring circle {
    fill: none;
    stroke-width: 1.5;
  }

  .track {
    stroke: var(--color-fill-strong);
  }

  .fill,
  .arc {
    stroke: var(--color-label-secondary);
    stroke-linecap: round;
  }

  .fill {
    transition: stroke-dashoffset var(--motion-base) var(--ease-smooth);
  }

  .download-button[data-still] .fill {
    stroke: var(--color-muted);
  }

  .arc {
    transform-origin: 14px 14px;
    animation: download-arc 1.1s linear infinite;
  }

  /* The one thing said once: the tick comes in, and the arrow is back. */
  .download-button[data-done] :global(svg) {
    animation: download-done var(--motion-base) var(--ease-emphasized);
  }

  .mark {
    position: absolute;
    inset-block-start: 4px;
    inset-inline-end: 4px;
    width: 5px;
    height: 5px;
    border-radius: 50%;
    background: var(--color-label-secondary);
    pointer-events: none;
  }

  @keyframes download-arc {
    to {
      transform: rotate(360deg);
    }
  }

  @keyframes download-done {
    from {
      opacity: 0;
      scale: 0.8;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .arc,
    .download-button[data-done] :global(svg) {
      animation: none;
    }

    .fill {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .arc,
  :global(:root[data-reduce-motion="true"]) .download-button[data-done] :global(svg) {
    animation: none;
  }

  :global(:root[data-reduce-motion="true"]) .fill {
    transition: none;
  }

  @media (forced-colors: active) {
    .fill,
    .arc {
      stroke: ButtonText;
    }

    .mark {
      background: ButtonText;
    }
  }
</style>
