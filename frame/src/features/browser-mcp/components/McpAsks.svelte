<script lang="ts">
  import { browserMcp } from "$domain/browser-mcp";
  import { preferences } from "$domain/preferences";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as m from "$shared/i18n/messages";
  import type { BrowserMcpAsk } from "$shared/ipc/bindings";
  import AgentMark from "$shared/ui/AgentMark";
  import Button from "$shared/ui/Button";
  import McpCode from "./McpCode.svelte";

  /** What an agent cannot do for the person: sign in, prove they are human. It
   *  says who asks and where, quotes the request, and takes only an answer.
   *  Whatever is asked is done in the page; there is nothing here to type in,
   *  and the keyboard is never taken from where the person is typing. Files to
   *  upload are told in Zephium's own words, with none of the agent's. While an
   *  app signs in, its code stands here alone. */
  let asks = $derived(browserMcp.asks());
  let signingIn = $derived(browserMcp.signingIn());
  let below = $derived(
    preferences.value("ui.tab-layout") !== "horizontal"
      ? 52
      : preferences.value("ui.bookmarks-bar") === "true"
        ? 118
        : 90,
  );

  let answering = $state<string | null>(null);
  let failed = $state<string | null>(null);

  /** The list may be longer than its frame, so the title tells how many. */
  function uploadTitle({ client: agent, site, files }: BrowserMcpAsk) {
    const told = { agent, site: site ?? "" };
    return files.length === 1
      ? m.mcp_ask_upload_one(told)
      : m.mcp_ask_upload_many({ ...told, count: files.length });
  }

  async function answer(id: string, done: boolean) {
    if (answering !== null) return;
    answering = id;
    failed = null;
    const taken = await browserMcp.answer(id, done);
    answering = null;
    if (!taken) failed = id;
  }
</script>

{#if signingIn || asks.length > 0}
  <div
    class="mcp-asks"
    data-airspace-key="mcp-asks"
    style:inset-block-start={`${below}px`}
    use:airspaceCut={{ key: "mcp-asks", active: true, radius: 14 }}
  >
    {#if signingIn}<McpCode pairing={signingIn} />{/if}
    {#each asks as ask (ask.id)}
      <div
        class="ask"
        role="alertdialog"
        aria-labelledby={`mcp-ask-${ask.id}`}
        aria-describedby={`mcp-ask-${ask.files.length ? "files" : "words"}-${ask.id}`}
      >
        <h2 id={`mcp-ask-${ask.id}`}>
          <span class="own"><AgentMark name={ask.client} size={18} /></span>
          {#if ask.files.length}
            {uploadTitle(ask)}
          {:else}
            {ask.site
              ? m.mcp_ask_title_site({ agent: ask.client, site: ask.site })
              : m.mcp_ask_title({ agent: ask.client })}
          {/if}
        </h2>
        {#if ask.files.length}
          <ul id={`mcp-ask-files-${ask.id}`} aria-label={m.mcp_ask_upload_files()}>
            {#each ask.files as file, index (index)}
              <li>
                <bdi>{file.name}</bdi>
                <small>{m.mcp_ask_upload_place({ folder: file.folder })}</small>
              </li>
            {/each}
          </ul>
          <p>{m.mcp_ask_upload_help({ site: ask.site ?? "" })}</p>
        {:else}
          <figure>
            <figcaption>{m.mcp_ask_words({ agent: ask.client })}</figcaption>
            <blockquote id={`mcp-ask-words-${ask.id}`} dir="auto">{ask.message}</blockquote>
          </figure>
          <p>{m.mcp_ask_help()}</p>
        {/if}
        {#if failed === ask.id}<p class="problem" role="alert">{m.mcp_ask_failed()}</p>{/if}
        <div class="buttons">
          <Button
            size="compact"
            variant="ghost"
            disabled={answering !== null}
            onclick={() => void answer(ask.id, false)}
          >
            {m.mcp_ask_cancel()}
          </Button>
          <Button
            size="compact"
            variant="primary"
            disabled={answering !== null}
            onclick={() => void answer(ask.id, true)}
          >
            {ask.files.length ? m.mcp_ask_upload_allow() : m.mcp_ask_continue()}
          </Button>
        </div>
      </div>
    {/each}
  </div>
{/if}

<style>
  /* The window is cut to the box and cannot blend it with the page: the box is
     there at once, and only what it says arrives. Panels the person opens
     come to lie over it. */
  .mcp-asks {
    position: fixed;
    inset-inline-end: 20px;
    z-index: 40;
    box-sizing: border-box;
    width: min(360px, calc(100vw - 40px));
    border-radius: var(--radius-control);
    background: var(--color-raised);
    color: var(--color-text);
  }

  .ask {
    display: grid;
    gap: 10px;
    padding: 14px;
    animation: mcp-ask-in var(--motion-base) var(--ease-emphasized);
  }

  .ask + .ask {
    border-top: 1px solid var(--color-border);
  }

  @keyframes mcp-ask-in {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }

  h2,
  p,
  ul,
  figure,
  blockquote {
    margin: 0;
  }

  h2 {
    font-size: var(--text-body);
    font-weight: 600;
    line-height: 18px;
    overflow-wrap: anywhere;
  }

  .own {
    display: inline-block;
    margin-inline-end: 6px;
    vertical-align: -4px;
  }

  figure {
    display: grid;
    gap: 4px;
    padding: 8px 10px;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
  }

  /* Every file is in reach, however many and however long their names. */
  ul {
    display: grid;
    gap: 8px;
    max-height: 180px;
    padding: 8px 10px;
    overflow: hidden auto;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    list-style: none;
  }

  li {
    display: grid;
    overflow-wrap: anywhere;
  }

  bdi {
    font-size: var(--text-label);
    font-weight: 600;
    line-height: 18px;
  }

  small,
  figcaption,
  p {
    color: var(--color-muted);
    font-size: 11px;
    line-height: 16px;
  }

  /* The agent's words, whatever they are, stay within their own frame. */
  blockquote {
    max-height: 108px;
    overflow: hidden auto;
    font-size: var(--text-label);
    line-height: 18px;
    overflow-wrap: anywhere;
    unicode-bidi: isolate;
  }

  .problem {
    color: var(--color-danger);
  }

  .buttons {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }

  @media (prefers-reduced-motion: reduce) {
    .ask {
      animation: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .ask {
    animation: none;
  }

  @media (forced-colors: active) {
    .mcp-asks {
      border: 1px solid ButtonText;
    }
  }
</style>
