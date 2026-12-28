<script lang="ts">
  import { Share08Icon } from "@hugeicons/core-free-icons";
  import IconButton from "$shared/ui/IconButton";
  import { localSendChrome } from "../lib/chrome.svelte";

  let { compact = false }: { compact?: boolean } = $props();
</script>

<span class="localsend-trigger-wrap">
  <IconButton
    icon={Share08Icon}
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
    top: 3px;
    right: 3px;
    width: 6px;
    height: 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-success);
    pointer-events: none;
  }
</style>
