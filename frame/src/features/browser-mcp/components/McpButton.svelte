<script lang="ts">
  import { CursorInWindowIcon } from "@hugeicons/core-free-icons";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import AgentMark from "$shared/ui/AgentMark";
  import IconButton from "$shared/ui/IconButton";
  import { agentNames } from "../lib/actions";
  import { mcpMenu } from "../lib/menu.svelte";

  /** Beside the downloads for as long as an agent is connected: who it is, by
   *  its own mark where it is alone, and a still dot while it works. */
  let { compact = false }: { compact?: boolean } = $props();
  let clients = $derived(browserMcp.clients());
  let alone = $derived(new Set(clients.map((client) => client.name)).size === 1);
</script>

{#snippet own()}<AgentMark name={clients[0]?.name ?? ""} size={16} />{/snippet}
{#if clients.length > 0}
  <span class="mcp-button" data-working={browserMcp.working() || undefined}>
    <IconButton
      icon={CursorInWindowIcon}
      mark={alone ? own : undefined}
      class="mcp-menu-trigger"
      label={m.mcp_button({ agents: agentNames(clients) })}
      buttonSize={compact ? 26 : 28}
      size={16}
      active={mcpMenu.open}
      haspopup="dialog"
      expanded={mcpMenu.open}
      onclick={(event) => mcpMenu.toggle(event.currentTarget as HTMLElement)}
    />
    {#if browserMcp.working()}<i class="mark" aria-hidden="true"></i>{/if}
  </span>
{/if}

<style>
  /* As wide as its button also where the rail would stretch it, so the dot
     stays on the glyph. */
  .mcp-button {
    position: relative;
    width: max-content;
    display: inline-flex;
    flex: none;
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

  @media (forced-colors: active) {
    .mark {
      background: ButtonText;
    }
  }
</style>
