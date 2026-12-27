<script lang="ts">
  import { onMount } from "svelte";
  import type { BrowserMcpApp } from "$shared/ipc/bindings";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import AgentMark from "$shared/ui/AgentMark";
  import Button from "$shared/ui/Button";
  import Fold from "$shared/ui/Fold";
  import Icon from "$shared/ui/Icon";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import ArrowDown01Icon from "@hugeicons/core-free-icons/ArrowDown01Icon";
  import { keepingFocus } from "../../lib/keep-focus";
  import {
    appAct,
    appState,
    connected,
    disconnected,
    lingers,
    type McpAppAct,
    type McpNote,
  } from "../../lib/mcp-apps";

  /** The apps on this computer, each with the file a click changes and the one
   *  thing to do. The list is read on opening and after a click, never on an
   *  event, so no row moves under the pointer. */
  let { enabled, now }: { enabled: boolean; now: number } = $props();

  let apps = $state.raw<BrowserMcpApp[] | null>(null);
  let unread = $state(false);
  let reading = $state(false);
  let acting = $state<string | null>(null);
  let notes = $state<Record<string, McpNote>>({});
  let heard = $state("");
  let missingOpen = $state(false);

  /** One that is gone but can still come in is not folded away, and neither is
   *  one that was just shut out, so that its row can say how that went. */
  const inView = (app: BrowserMcpApp) =>
    app.state !== "not_installed" || app.has_access || app.id in notes;
  let here = $derived(apps?.filter(inView) ?? []);
  let missing = $derived(apps?.filter((app) => !inView(app)) ?? []);

  async function read() {
    if (reading) return;
    reading = true;
    const found = await browserMcp.apps();
    reading = false;
    unread = found === null;
    if (found) apps = found;
  }
  onMount(() => void read());

  async function run(app: BrowserMcpApp, act: McpAppAct) {
    if (acting !== null) return;
    acting = app.id;
    delete notes[app.id];
    heard = "";
    const note =
      act.does === "connect"
        ? connected(app, await browserMcp.connect(app.id))
        : disconnected(app, await browserMcp.revoke(app.id));
    await read();
    notes[app.id] = note;
    if (note.tone === "done") heard = note.lines.join(" ");
    acting = null;
  }
</script>

<SettingsGroup title={m.mcp_apps()}>
  <div class="lead" data-setting="mcp.apps">
    <p>{m.mcp_apps_help()}</p>
    <p>{enabled ? m.mcp_apps_changes() : m.mcp_apps_changes_off()}</p>
  </div>
  {#if unread}
    <div class="line">
      <p class="problem" role="alert">{m.mcp_apps_unread()}</p>
      <Button size="compact" pending={reading} onclick={() => void read()}>
        {m.mcp_apps_retry()}
      </Button>
    </div>
  {:else if !apps}
    <div class="line"><p role="status">{m.mcp_apps_reading()}</p></div>
  {:else if here.length === 0}
    <div class="line"><p>{m.mcp_apps_none()}</p></div>
  {/if}
  {#if here.length > 0}
    <ul aria-label={m.mcp_apps()}>
      {#each here as app (app.id)}
        {@const act = appAct(app)}
        {@const note = notes[app.id]}
        <li data-app={app.id}>
          <span class="tile" aria-hidden="true">
            <AgentMark name={app.id} size={20} />
          </span>
          <div class="copy">
            <h3>{app.name}</h3>
            <p>
              <span class="status" data-state={lingers(app) ? "lingers" : app.state}>
                <span class="dot" aria-hidden="true"></span>{appState(app, now)}
              </span>
            </p>
            <p class="file">{app.file}</p>
            {#if app.state === "unreadable"}<p>
                {m.mcp_app_unreadable_help({ app: app.name })}
              </p>{/if}
            {#if note}
              <div class="note" role={note.tone === "problem" ? "alert" : undefined}>
                {#each note.lines as line, at (at)}<p class:problem={note.tone === "problem"}>
                    {line}
                  </p>{/each}
              </div>
            {/if}
          </div>
          {#if act}<Button
              size="compact"
              variant={act.does === "revoke" ? "ghost" : "secondary"}
              aria-label={`${act.label} · ${app.name}`}
              pending={acting === app.id}
              disabled={acting !== null}
              onclick={(event) => void keepingFocus(event.currentTarget, () => run(app, act))}
            >
              {act.label}
            </Button>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if missing.length > 0}
    <div class="missing">
      <button
        type="button"
        aria-expanded={missingOpen}
        onclick={() => (missingOpen = !missingOpen)}
      >
        {m.mcp_apps_missing()}
        <span class="chevron" data-open={missingOpen} aria-hidden="true">
          <Icon icon={ArrowDown01Icon} size={14} />
        </span>
      </button>
      {#if missingOpen}<Fold>
          <ul class="names" aria-label={m.mcp_apps_missing()}>
            {#each missing as app (app.id)}<li>
                <AgentMark name={app.id} size={14} />{app.name}
              </li>{/each}
          </ul>
        </Fold>{/if}
    </div>
  {/if}
  <span class="sr-only" role="status">{heard}</span>
</SettingsGroup>

<style>
  .lead {
    display: grid;
    gap: 8px;
    padding: 14px 18px;
  }

  p {
    margin: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  .problem {
    color: var(--color-danger);
  }

  .line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 0 18px 14px;
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li[data-app] {
    position: relative;
    display: flex;
    align-items: center;
    gap: 12px;
    box-sizing: border-box;
    min-height: var(--row-page);
    padding: 12px 18px 12px 14px;
  }

  li[data-app]::before {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 58px 0;
    height: 1px;
    background: var(--color-border);
  }

  .tile {
    display: grid;
    flex: none;
    align-self: start;
    inline-size: 32px;
    block-size: 32px;
    margin-block-start: 2px;
    border-radius: var(--radius-control);
    background: var(--color-fill);
    color: var(--color-text);
    place-items: center;
  }

  .copy {
    flex: 1;
    min-width: 0;
  }

  h3 {
    margin: 0 0 2px;
    color: var(--color-text);
    font-size: var(--text-page-title);
    font-weight: 500;
    line-height: 19px;
    letter-spacing: -0.008em;
  }

  .status {
    display: inline-flex;
    align-items: baseline;
    gap: 6px;
  }

  .dot {
    flex: none;
    inline-size: 6px;
    block-size: 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-faint);
    translate: 0 -1px;
  }

  .status[data-state="connected"] .dot {
    background: var(--color-success);
  }

  .status:is([data-state="lingers"], [data-state="old_path"], [data-state="manual"]) .dot {
    background: var(--color-warning);
  }

  .status[data-state="unreadable"] .dot {
    background: var(--color-danger);
  }

  /* The whole path, however long: it says what a click changes. */
  .file {
    font-family: var(--font-mono);
    font-size: var(--text-caption);
    overflow-wrap: anywhere;
    user-select: text;
  }

  .note {
    margin-block-start: 6px;
    overflow-wrap: anywhere;
  }

  .note p:not(.problem) {
    color: var(--color-text);
  }

  .missing {
    position: relative;
  }

  .missing::before {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .missing button {
    display: flex;
    align-items: center;
    justify-content: space-between;
    inline-size: 100%;
    min-block-size: 44px;
    padding: 0 18px;
    border: 0;
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: var(--text-label);
    text-align: start;
    cursor: default;
  }

  .missing button:hover {
    color: var(--color-text);
  }

  .missing button:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -3px;
    border-radius: var(--radius-card);
  }

  .chevron {
    display: grid;
    transition: rotate var(--motion-fast) var(--ease-smooth);
  }

  .chevron[data-open="true"] {
    rotate: 180deg;
  }

  .names {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 16px;
    padding: 0 18px 14px;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  .names li {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  @media (prefers-reduced-motion: reduce) {
    .chevron {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .chevron {
    transition: none;
  }
</style>
