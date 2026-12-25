<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { browserMcp } from "$domain/browser-mcp";
  import { preferences } from "$domain/preferences";
  import type { BrowserMcpAction } from "$shared/ipc/bindings";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as attention from "$session/attention.svelte";
  import * as m from "$shared/i18n/messages";
  import { ago } from "$shared/lib/ago";
  import { formatLocale } from "$shared/lib/format-locale";
  import { smoothScroll } from "$shared/lib/smooth-scroll";
  import AgentMark from "$shared/ui/AgentMark";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import { deed, ending } from "../lib/actions";
  import { mcpMenu } from "../lib/menu.svelte";

  /** Who is connected and what they did last, under the toolbar's button. It is
   *  mounted only while it is open, and lies over the page like the recent
   *  downloads: solid and in place from its first frame. */
  let { onsettings }: { onsettings?: () => void } = $props();

  const WIDTH = 348;
  const TALLEST = 480;
  const CLOCK_MS = 15_000;

  let clients = $derived(browserMcp.clients());
  let actions = $derived(browserMcp.actions());
  let several = $derived(new Set(actions.map((action) => action.client)).size > 1);

  let panel = $state<HTMLElement>();
  let anchorRect = $state.raw<DOMRect | null>(null);
  let viewport = $state.raw({ width: 0, height: 0 });
  let clock = $state(Date.now());
  let busy = $state(false);
  let problem = $state<"disconnect" | "stop" | null>(null);

  function place() {
    const anchor = mcpMenu.anchor;
    if (!anchor?.isConnected) return mcpMenu.close();
    anchorRect = anchor.getBoundingClientRect();
    viewport = { width: window.innerWidth, height: window.innerHeight };
  }

  onMount(() => {
    place();
    void tick().then(() => panel?.focus({ preventScroll: true }));
    const timer = setInterval(() => (clock = Date.now()), CLOCK_MS);
    // A hidden column stays out while its button's list is open.
    const release = attention.hold();
    return () => {
      clearInterval(timer);
      release();
    };
  });
  // News is told by the time it came in, not by the clock's last turn.
  $effect(() => {
    void browserMcp.status();
    clock = Date.now();
  });
  // The last agent gone, its button is too.
  $effect(() => {
    if (clients.length === 0) untrack(() => mcpMenu.close());
  });
  const layout = untrack(() => preferences.value("ui.tab-layout"));
  $effect(() => {
    if (preferences.value("ui.tab-layout") !== layout) untrack(() => mcpMenu.close());
  });

  let position = $derived.by(() => {
    const width = Math.min(WIDTH, Math.max(240, viewport.width - 16));
    const right = anchorRect?.right ?? viewport.width - 12;
    const left = Math.max(8, Math.min(right - width, viewport.width - width - 8));
    const top = Math.max(8, (anchorRect?.bottom ?? 84) + 6);
    const height = Math.max(200, Math.min(TALLEST, viewport.height - top - 12));
    return { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` };
  });

  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    const button = mcpMenu.anchor;
    mcpMenu.close();
    button?.focus();
  }
  function pressed(event: PointerEvent) {
    if (!(event.target instanceof Element)) return;
    if (event.target.closest(".mcp-panel, .mcp-menu-trigger")) return;
    mcpMenu.close();
  }

  async function end(how: "disconnect" | "stop") {
    if (busy) return;
    busy = true;
    problem = null;
    const done = await (how === "stop" ? browserMcp.stopServer() : browserMcp.disconnect());
    busy = false;
    if (done) mcpMenu.close();
    else problem = how;
  }

  const line = (action: BrowserMcpAction) =>
    [
      several ? action.client : null,
      action.site,
      ending(action.outcome),
      ago(action.at * 1000, clock, formatLocale()),
    ]
      .filter(Boolean)
      .join(" · ");
</script>

<svelte:window
  onkeydowncapture={keydown}
  onpointerdowncapture={pressed}
  onblur={() => mcpMenu.close()}
  onresize={place}
/>

{#if anchorRect}
  <div
    bind:this={panel}
    class="ui-menu mcp-panel"
    role="dialog"
    tabindex="-1"
    aria-label={m.mcp_panel_title()}
    data-airspace-key="mcp-panel"
    data-menu-material="opaque"
    style:left={position.left}
    style:top={position.top}
    style:width={position.width}
    style:max-height={position.height}
    use:airspaceCut={{ key: "mcp-panel", active: true, radius: 22 }}
  >
    <div class="content">
      <header>
        <h2>{m.mcp_panel_title()}</h2>
        {#if onsettings}<button
            type="button"
            class="quiet"
            onclick={() => {
              mcpMenu.close();
              onsettings();
            }}
          >
            {m.mcp_panel_settings()}
          </button>{/if}
      </header>
      <div class="lists" use:smoothScroll>
        <ul class="agents" aria-label={m.mcp_panel_title()}>
          {#each clients as client, at (at)}
            <li>
              <span class="name">
                <span class="own"><AgentMark name={client.name} size={18} /></span>
                <bdi>{client.name}</bdi>{#if client.version}<small>{client.version}</small>{/if}
              </span>
              {#if client.busy}<Badge dot tone="accent">{m.mcp_panel_working()}</Badge>{:else}<span
                  class="seen"
                >
                  {m.mcp_panel_seen({
                    when: ago(client.last_seen * 1000, clock, formatLocale()),
                  })}
                </span>{/if}
            </li>
          {/each}
        </ul>
        <h3>{m.mcp_panel_actions()}</h3>
        {#if actions.length === 0}<p class="none">{m.mcp_panel_no_actions()}</p>{:else}
          <ul class="actions" aria-label={m.mcp_panel_actions()}>
            {#each actions as action, at (at)}
              <li data-outcome={action.outcome}>
                <span class="deed">{deed(action.tool)}</span>
                <span class="line">{line(action)}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
      <footer>
        <p>{m.mcp_panel_note()}</p>
        {#if problem}<p class="problem" role="alert">
            {problem === "stop" ? m.mcp_panel_stop_failed() : m.mcp_panel_disconnect_failed()}
          </p>{/if}
        <div class="buttons">
          <Button size="compact" disabled={busy} onclick={() => void end("disconnect")}>
            {m.mcp_panel_disconnect()}
          </Button>
          <Button
            size="compact"
            variant="danger"
            disabled={busy || preferences.saving()}
            onclick={() => void end("stop")}
          >
            {m.mcp_panel_stop()}
          </Button>
        </div>
      </footer>
    </div>
  </div>
{/if}

<style>
  .mcp-panel {
    position: fixed;
    z-index: 60;
    display: flex;
    flex-direction: column;
    min-width: 0;
    max-width: calc(100vw - 16px);
    box-sizing: border-box;
    padding: 10px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-menu);
    background: var(--color-float);
    outline: none;
    animation: none;
  }

  .content {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-height: 0;
    animation: mcp-panel-in var(--motion-base) var(--ease-emphasized);
  }

  @keyframes mcp-panel-in {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }

  header {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    min-height: 26px;
    padding-inline: 6px 0;
  }

  h2,
  h3,
  p,
  ul {
    margin: 0;
  }

  h2,
  h3 {
    color: var(--color-text);
    font-size: 12.5px;
    font-weight: 600;
  }

  h3 {
    padding: 12px 6px 4px;
  }

  .quiet {
    padding: 4px 8px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: 11.5px;
    cursor: default;
  }

  .quiet:hover {
    background: var(--row-hover);
    color: var(--color-text);
  }

  .quiet:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .lists {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
  }

  ul {
    display: grid;
    padding: 0;
    list-style: none;
  }

  li {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 12px;
    min-width: 0;
    padding: 5px 6px;
  }

  .name,
  .deed {
    color: var(--color-text);
    font-size: 12.5px;
    line-height: 16px;
  }

  .name {
    display: flex;
    gap: 6px;
    align-items: baseline;
    min-width: 0;
  }

  .own {
    flex: none;
    align-self: center;
    margin-inline-end: 2px;
  }

  .name bdi {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .deed {
    flex: none;
    max-width: 60%;
  }

  small,
  .seen,
  .line,
  .none,
  footer p {
    color: var(--color-muted);
    font-size: 11px;
    line-height: 16px;
  }

  .seen {
    flex: none;
  }

  .line {
    min-width: 0;
    overflow: hidden;
    font-variant-numeric: tabular-nums;
    text-align: end;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .none {
    padding: 4px 6px;
  }

  footer {
    display: grid;
    flex: none;
    gap: 10px;
    padding: 10px 6px 4px;
    border-top: 1px solid var(--color-border);
  }

  footer .problem {
    color: var(--color-danger);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    justify-content: flex-end;
  }

  @media (prefers-reduced-motion: reduce) {
    .content {
      animation: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .content {
    animation: none;
  }

  @media (forced-colors: active) {
    .mcp-panel {
      border-color: ButtonText;
    }
  }
</style>
