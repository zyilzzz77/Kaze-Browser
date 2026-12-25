<script lang="ts">
  import { onDestroy } from "svelte";
  import type { BrowserMcpSetup } from "$shared/ipc/bindings";
  import { browserMcp } from "$domain/browser-mcp";
  import * as m from "$shared/i18n/messages";
  import AgentMark from "$shared/ui/AgentMark";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import SegmentedControl from "$shared/ui/SegmentedControl";
  import SettingsRow from "$shared/ui/SettingsRow";
  import { mcpSnippets, TOKEN_MASK, type McpAgent, type McpSnippet } from "../../lib/mcp-snippets";

  /** What to paste into an app by hand. The token shows as dots here; only the
   *  copied text has it. */
  let {
    enabled,
    setup,
    unread,
  }: { enabled: boolean; setup: BrowserMcpSetup | null; unread: boolean } = $props();

  const SAID_MS = 1800;
  const PLACES = {
    powershell: m.mcp_setup_powershell,
    "codex-config": m.mcp_setup_codex_config,
    "json-config": m.mcp_setup_json_config,
  };

  let agent = $state<McpAgent>("claude");
  let copied = $state<McpSnippet["kind"] | null>(null);
  let problem = $state<{ kind: McpSnippet["kind"]; read: boolean } | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  let snippets = $derived(setup ? mcpSnippets(agent, setup) : []);

  async function copy(snippet: McpSnippet) {
    problem = null;
    let token = "";
    if (snippet.holdsToken) {
      const read = await browserMcp.token();
      if (read === null) {
        problem = { kind: snippet.kind, read: true };
        return;
      }
      token = read;
    }
    if (!(await browserMcp.copy(snippet.text(token)))) {
      problem = { kind: snippet.kind, read: false };
      return;
    }
    copied = snippet.kind;
    clearTimeout(timer);
    timer = setTimeout(() => (copied = null), SAID_MS);
  }
</script>

{#snippet mark(option: { value: string })}{#if option.value !== "other"}<AgentMark
      name={option.value === "claude" ? "claude-code" : option.value}
      size={14}
    />{/if}{/snippet}

<div class="setup">
  <SettingsRow
    settingId="mcp.setup"
    title={m.mcp_setup()}
    description={enabled ? m.mcp_setup_help() : m.mcp_setup_off()}
  />
  {#if enabled}
    <div class="choice">
      <SegmentedControl
        label={m.mcp_setup_agent()}
        size="compact"
        full
        value={agent}
        {mark}
        options={[
          { value: "claude", label: m.mcp_setup_claude() },
          { value: "codex", label: m.mcp_setup_codex() },
          { value: "other", label: m.mcp_setup_other() },
        ]}
        onchange={(value) => {
          agent = value as McpAgent;
          copied = null;
          problem = null;
        }}
      />
    </div>
    {#if unread && !setup}<p class="problem" role="alert">{m.mcp_setup_unavailable()}</p>{/if}
    {#each snippets as snippet, at (`${agent}-${snippet.kind}`)}
      {@const title = snippet.kind === "stdio" ? m.mcp_setup_stdio() : m.mcp_setup_http()}
      <section class="way" aria-label={title}>
        <div class="head">
          <div class="copy">
            <h4>
              {title}{#if at === 0}<Badge>{m.mcp_setup_recommended()}</Badge>{/if}
            </h4>
            <p>
              {PLACES[snippet.place]()}.
              {snippet.holdsToken ? m.mcp_setup_http_help() : m.mcp_setup_stdio_help()}
            </p>
          </div>
          <Button
            size="compact"
            aria-label={`${copied === snippet.kind ? m.mcp_copied() : m.mcp_copy()} · ${title}`}
            onclick={() => void copy(snippet)}
          >
            {copied === snippet.kind ? m.mcp_copied() : m.mcp_copy()}
          </Button>
        </div>
        <pre><code>{snippet.text(TOKEN_MASK)}</code></pre>
        {#if problem?.kind === snippet.kind}<p class="problem" role="alert">
            {problem.read ? m.mcp_token_unread() : m.mcp_copy_failed()}
          </p>{/if}
      </section>
    {/each}
  {/if}
  <span class="sr-only" role="status">{copied ? m.mcp_copied() : ""}</span>
</div>

<style>
  .setup {
    position: relative;
  }

  /* It stands after a row without being one: the hairline between them. */
  .setup::before {
    content: "";
    position: absolute;
    inset-block-start: 0;
    inset-inline: 16px 0;
    height: 1px;
    background: var(--color-border);
  }

  .choice {
    padding: 0 18px 14px;
  }

  .way {
    display: grid;
    gap: 8px;
    padding: 0 18px 16px;
  }

  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
  }

  .copy {
    min-width: 0;
  }

  h4 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0;
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 20px;
  }

  p {
    margin: 0;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  pre {
    margin: 0;
    padding: 10px 12px;
    border-radius: var(--radius-field);
    background: var(--color-fill);
    color: var(--color-label-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-label);
    line-height: 18px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
  }

  code {
    font: inherit;
  }

  .problem {
    color: var(--color-danger);
  }

  .setup > .problem {
    padding: 0 18px 14px;
  }
</style>
