<script lang="ts">
  import type { IconSvgElement } from "@hugeicons/svelte";
  import IconButton from "$shared/ui/IconButton";
  import { localSendChrome } from "../lib/chrome.svelte";

  // Telegram-style monochrome paper plane outline on 24x24 matching Icon.svelte stroke weight.
  const PAPER_PLANE_ICON: IconSvgElement = [
    [
      "path",
      {
        d: "M21.5 3.5L10.5 13.5",
        stroke: "currentColor",
        strokeLinecap: "round",
        strokeLinejoin: "round",
      },
    ],
    [
      "path",
      {
        d: "M21.5 3.5L14.8 20.5L10.5 13.5L2.5 9.8L21.5 3.5Z",
        stroke: "currentColor",
        strokeLinecap: "round",
        strokeLinejoin: "round",
      },
    ],
  ];

  let { compact = false }: { compact?: boolean } = $props();
</script>

<span class="localsend-trigger-wrap">
  <IconButton
    icon={PAPER_PLANE_ICON}
    class="localsend-trigger"
    label="LocalSend — Send & Receive on LAN"
    buttonSize={compact ? 26 : 28}
    size={16}
    active={localSendChrome.open}
    onclick={(event) => localSendChrome.toggle(event.currentTarget as HTMLElement)}
  />
  {#if localSendChrome.hasAlertDot}
    <span class="localsend-dot" aria-hidden="true"></span>
  {/if}
</span>

<style>
  .localsend-trigger-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .localsend-dot {
    position: absolute;
    right: 3px;
    bottom: 3px;
    width: 6px;
    height: 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-success);
    box-shadow: 0 0 0 1.5px var(--color-chrome);
    pointer-events: none;
  }
</style>
