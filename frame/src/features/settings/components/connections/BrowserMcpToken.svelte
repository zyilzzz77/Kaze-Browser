<script lang="ts">
  import { onDestroy } from "svelte";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import Button from "$shared/ui/Button";
  import SettingsRow from "$shared/ui/SettingsRow";
  import { TOKEN_MASK } from "../../lib/mcp-snippets";

  let { enabled }: { enabled: boolean } = $props();

  const SAID_MS = 1800;

  /** Only while it is revealed; hidden, the page does not hold it either. */
  let shown = $state.raw<string | null>(null);
  let asking = $state(false);
  let busy = $state(false);
  let copied = $state(false);
  let made = $state(false);
  let problem = $state<"copy" | "read" | "make" | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  function say(what: "copied" | "made") {
    copied = what === "copied";
    made = what === "made";
    clearTimeout(timer);
    timer = setTimeout(() => {
      copied = false;
      made = false;
    }, SAID_MS);
  }

  async function run(work: () => Promise<"copy" | "read" | "make" | null>) {
    if (busy) return;
    busy = true;
    problem = null;
    problem = await work();
    busy = false;
  }

  const reveal = () =>
    run(async () => {
      if (shown !== null) {
        shown = null;
        return null;
      }
      shown = await browserMcp.token();
      return shown === null ? "read" : null;
    });
  const copy = () =>
    run(async () => {
      const token = await browserMcp.token();
      if (token === null) return "read";
      if (!(await browserMcp.copy(token))) return "copy";
      say("copied");
      return null;
    });
  const replace = () =>
    run(async () => {
      const done = await browserMcp.newToken();
      shown = null;
      asking = false;
      if (!done) return "make";
      say("made");
      return null;
    });
  // Turned off, the token is of no use to anyone and goes out of sight.
  $effect(() => {
    if (enabled) return;
    shown = null;
    asking = false;
  });
</script>

<div class="token">
  <SettingsRow
    settingId="mcp.token"
    title={m.mcp_token()}
    description={!enabled
      ? m.mcp_token_none()
      : asking
        ? m.mcp_token_new_confirm()
        : m.mcp_token_help()}
  >
    <div class="actions">
      {#if asking}
        <Button size="compact" variant="ghost" onclick={() => (asking = false)}>
          {m.action_cancel()}
        </Button>
        <Button size="compact" variant="danger" pending={busy} onclick={() => void replace()}>
          {m.mcp_token_replace()}
        </Button>
      {:else}
        <Button size="compact" disabled={!enabled || busy} onclick={() => void reveal()}>
          {shown === null ? m.mcp_token_reveal() : m.mcp_token_hide()}
        </Button>
        <Button size="compact" disabled={!enabled || busy} onclick={() => void copy()}>
          {copied ? m.mcp_copied() : m.mcp_copy()}
        </Button>
        <Button size="compact" disabled={!enabled || busy} onclick={() => (asking = true)}>
          {m.mcp_token_new()}
        </Button>
      {/if}
    </div>
  </SettingsRow>
  {#if enabled}<div class="value">
      <input
        type="text"
        readonly
        aria-label={m.mcp_token_value()}
        spellcheck={false}
        value={shown ?? TOKEN_MASK}
      />
      {#if problem}<p role="alert">
          {problem === "copy"
            ? m.mcp_copy_failed()
            : problem === "read"
              ? m.mcp_token_unread()
              : m.mcp_token_failed()}
        </p>{/if}
    </div>{/if}
  <span class="sr-only" role="status">
    {copied ? m.mcp_copied() : made ? m.mcp_token_made() : ""}
  </span>
</div>

<style>
  .token {
    position: relative;
  }

  /* Rows divide themselves from the row beside them, which this box is not:
     it draws the hairline on both of its sides. */
  .token::before,
  .token::after {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .token::after {
    inset-block: auto 0;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }

  .value {
    padding: 0 18px 14px;
  }

  input {
    box-sizing: border-box;
    inline-size: 100%;
    min-block-size: var(--field-height);
    padding: 0 12px;
    border: 0;
    border-radius: var(--radius-field);
    background: var(--color-fill);
    color: var(--color-label-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-label);
    line-height: 16px;
    text-overflow: ellipsis;
  }

  input:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: 1px;
  }

  p {
    margin: 8px 0 0;
    color: var(--color-danger);
    font-size: var(--text-label);
    line-height: 1.5;
  }
</style>
