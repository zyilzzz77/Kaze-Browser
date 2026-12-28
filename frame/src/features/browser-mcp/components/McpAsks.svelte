<script lang="ts">
  import { browserMcp } from "$domain/browser-mcp";
  import { preferences } from "$domain/preferences";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as m from "$shared/i18n/messages";
  import type { BrowserMcpAsk } from "$shared/ipc/bindings";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import McpCode from "./McpCode.svelte";

  /** Native consent and human-handoff cards for Browser MCP.
   *  Renders distinct monochrome surfaces for:
   *  - Payment Card Blind-Fill (origin + brand/last4 + CVV indicator + zero-exposure note)
   *  - File Upload (origin + filename, size, folder)
   *  - Email OTP Read (webmail host + optional sender filter)
   *  - Public Action Confirmation (origin + action summary)
   *  - Human Handoff (`pause_for_human`: reason badge + Focus Tab / Resume AI / Cancel)
   *  - Legacy `user_action` requests
   */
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

  function uploadTitle({ client: agent, site, files }: BrowserMcpAsk) {
    const told = { agent, site: site ?? "" };
    return files.length === 1
      ? m.mcp_ask_upload_one(told)
      : m.mcp_ask_upload_many({ ...told, count: files.length });
  }

  function formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  function reasonLabel(reason: string | null): string {
    switch (reason) {
      case "captcha":
        return m.mcp_ask_reason_captcha();
      case "two_factor":
        return m.mcp_ask_reason_two_factor();
      case "sms_verification":
        return m.mcp_ask_reason_sms();
      case "account_review":
        return m.mcp_ask_reason_account();
      default:
        return m.mcp_ask_reason_manual();
    }
  }

  async function answer(id: string, done: boolean) {
    if (answering !== null) return;
    answering = id;
    failed = null;
    const taken = await browserMcp.answer(id, done);
    answering = null;
    if (!taken) failed = id;
  }

  function focusTab(id: string) {
    void browserMcp.focusAskTab(id);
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
        data-kind={ask.kind}
        role="alertdialog"
        aria-labelledby={`mcp-ask-${ask.id}`}
        aria-describedby={`mcp-ask-body-${ask.id}`}
      >
        {#if ask.kind === "payment_fill"}
          <div class="head">
            <h2 id={`mcp-ask-${ask.id}`}>{m.mcp_ask_payment_title({ agent: ask.client })}</h2>
            <Badge tone="warning">HTTPS</Badge>
          </div>
          <div id={`mcp-ask-body-${ask.id}`} class="details">
            <div class="card-row">
              <strong>{ask.card_brand ?? "Card"} •••• {ask.card_last4 ?? "••••"}</strong>
              {#if ask.card_label}<small>{ask.card_label}</small>{/if}
            </div>
            {#if ask.site}<small class="origin">
                {m.mcp_ask_payment_site({ site: ask.site })}
              </small>{/if}
            <small>
              {ask.fill_cvv ? m.mcp_ask_payment_cvv_yes() : m.mcp_ask_payment_cvv_no()}
            </small>
          </div>
          <p>{m.mcp_ask_payment_help()}</p>
          {#if failed === ask.id}<p class="problem" role="alert">{m.mcp_ask_failed()}</p>{/if}
          <div class="buttons">
            <Button
              size="compact"
              variant="ghost"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, false)}
            >
              {m.mcp_ask_deny()}
            </Button>
            <Button
              size="compact"
              variant="primary"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, true)}
            >
              {m.mcp_ask_allow_once()}
            </Button>
          </div>
        {:else if ask.kind === "email_otp"}
          <div class="head">
            <h2 id={`mcp-ask-${ask.id}`}>
              {m.mcp_ask_otp_title({ agent: ask.client, site: ask.site ?? "" })}
            </h2>
            <Badge tone="neutral">OTP</Badge>
          </div>
          <div id={`mcp-ask-body-${ask.id}`} class="details">
            {#if ask.sender_filter}
              <small>{m.mcp_ask_otp_filter({ filter: ask.sender_filter })}</small>
            {/if}
            <p>{m.mcp_ask_otp_help()}</p>
          </div>
          {#if failed === ask.id}<p class="problem" role="alert">{m.mcp_ask_failed()}</p>{/if}
          <div class="buttons">
            <Button
              size="compact"
              variant="ghost"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, false)}
            >
              {m.mcp_ask_deny()}
            </Button>
            <Button
              size="compact"
              variant="primary"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, true)}
            >
              {m.mcp_ask_allow_once()}
            </Button>
          </div>
        {:else if ask.kind === "pause_for_human"}
          <div class="head">
            <h2 id={`mcp-ask-${ask.id}`}>{m.mcp_ask_pause_title({ agent: ask.client })}</h2>
            <Badge tone="accent">{reasonLabel(ask.reason)}</Badge>
          </div>
          <figure>
            <figcaption>{ask.site ?? m.mcp_ask_words({ agent: ask.client })}</figcaption>
            <blockquote id={`mcp-ask-body-${ask.id}`} dir="auto">{ask.message}</blockquote>
          </figure>
          <p>{m.mcp_ask_pause_help()}</p>
          {#if failed === ask.id}<p class="problem" role="alert">{m.mcp_ask_failed()}</p>{/if}
          <div class="buttons">
            {#if ask.has_tab}
              <Button
                size="compact"
                variant="ghost"
                disabled={answering !== null}
                onclick={() => focusTab(ask.id)}
              >
                {m.mcp_ask_focus_tab()}
              </Button>
            {/if}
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
              {m.mcp_ask_resume()}
            </Button>
          </div>
        {:else if ask.kind === "action_confirm"}
          <h2 id={`mcp-ask-${ask.id}`}>
            {m.mcp_ask_confirm_title({ agent: ask.client, site: ask.site ?? "" })}
          </h2>
          <figure>
            <figcaption>{m.mcp_ask_words({ agent: ask.client })}</figcaption>
            <blockquote id={`mcp-ask-body-${ask.id}`} dir="auto">{ask.message}</blockquote>
          </figure>
          <p>{m.mcp_ask_confirm_help()}</p>
          {#if failed === ask.id}<p class="problem" role="alert">{m.mcp_ask_failed()}</p>{/if}
          <div class="buttons">
            <Button
              size="compact"
              variant="ghost"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, false)}
            >
              {m.mcp_ask_deny()}
            </Button>
            <Button
              size="compact"
              variant="primary"
              disabled={answering !== null}
              onclick={() => void answer(ask.id, true)}
            >
              {m.mcp_ask_allow()}
            </Button>
          </div>
        {:else if ask.kind === "upload" || ask.files.length > 0}
          <h2 id={`mcp-ask-${ask.id}`}>{uploadTitle(ask)}</h2>
          <ul id={`mcp-ask-body-${ask.id}`} aria-label={m.mcp_ask_upload_files()}>
            {#each ask.files as file, index (index)}
              <li>
                <div class="file-head">
                  <bdi>{file.name}</bdi>
                  <small class="size">{formatSize(file.size_bytes)}</small>
                </div>
                <small>{m.mcp_ask_upload_place({ folder: file.folder })}</small>
              </li>
            {/each}
          </ul>
          <p>{m.mcp_ask_upload_help({ site: ask.site ?? "" })}</p>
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
              {m.mcp_ask_upload_allow()}
            </Button>
          </div>
        {:else}
          <h2 id={`mcp-ask-${ask.id}`}>
            {ask.site
              ? m.mcp_ask_title_site({ agent: ask.client, site: ask.site })
              : m.mcp_ask_title({ agent: ask.client })}
          </h2>
          <figure>
            <figcaption>{m.mcp_ask_words({ agent: ask.client })}</figcaption>
            <blockquote id={`mcp-ask-body-${ask.id}`} dir="auto">{ask.message}</blockquote>
          </figure>
          <p>{m.mcp_ask_help()}</p>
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
              {m.mcp_ask_continue()}
            </Button>
          </div>
        {/if}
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

    /* Over a link preview's card. */
    z-index: 61;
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

  .head {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    justify-content: space-between;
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

  .details,
  figure {
    display: grid;
    gap: 4px;
    padding: 8px 10px;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
  }

  .card-row {
    display: flex;
    gap: 8px;
    align-items: baseline;
    justify-content: space-between;
    font-size: var(--text-label);
    line-height: 18px;
  }

  .origin {
    color: var(--color-text);
    font-weight: 500;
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

  .file-head {
    display: flex;
    gap: 8px;
    align-items: baseline;
    justify-content: space-between;
  }

  .size {
    flex: none;
    font-variant-numeric: tabular-nums;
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
    flex-wrap: wrap;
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
