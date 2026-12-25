<script lang="ts">
  import type { BrowserMcpPairing } from "$shared/ipc/bindings";
  import { browserMcp } from "$domain/browser-mcp";
  import { preferences } from "$domain/preferences";
  import { tabs } from "$domain/tabs";
  import * as m from "$shared/i18n/messages";
  import Button from "$shared/ui/Button";
  import { isolated } from "../lib/isolated";

  /** The code an app that signs in by address is let in with. The page that
   *  asks for it may be open right behind this notice, so everything the person
   *  decides by is said here and not there. The code is only to be read. */
  let { pairing }: { pairing: BrowserMcpPairing } = $props();

  const TRIES = 5;

  let space = $derived.by(() => {
    const chosen = preferences.value("mcp.space");
    if (chosen === "active") return m.mcp_code_space_active();
    const pinned = tabs.spaces().find((candidate) => candidate.id === chosen);
    return pinned?.name ?? m.mcp_code_space_chosen();
  });
  let digits = $derived([...(pairing.code ?? "")]);
  let left = $derived(pairing.tries_left ?? TRIES);
  let name = $derived(isolated(pairing.name ?? ""));

  let ending = $state(false);
  let failed = $state(false);

  async function cancel() {
    if (ending) return;
    ending = true;
    failed = !(await browserMcp.closePairing());
    ending = false;
  }
</script>

<div
  class="code-notice"
  role="alertdialog"
  aria-labelledby="mcp-code-title"
  aria-describedby="mcp-code-words"
>
  <h2 id="mcp-code-title">{m.mcp_code_title({ app: name, space })}</h2>
  <div id="mcp-code-words" class="words">
    {#if pairing.returns_to}<p>{m.mcp_code_returns({ address: pairing.returns_to })}</p>{/if}
    <p>{m.mcp_code_type()}</p>
    <p class="code">
      <span class="digits" aria-hidden="true">
        {#each digits as digit, at (at)}<span>{digit}</span>{/each}
      </span>
      <span class="sr-only">{digits.join(", ")}</span>
    </p>
  </div>
  {#if left < TRIES}<p class="problem" role="alert">
      {m.mcp_code_wrong({ count: left })}
    </p>{/if}
  {#if failed}<p class="problem" role="alert">{m.mcp_code_failed()}</p>{/if}
  <div class="end">
    <p>{m.mcp_code_stranger()}</p>
    <Button size="compact" disabled={ending} onclick={() => void cancel()}>
      {m.mcp_ask_cancel()}
    </Button>
  </div>
</div>

<style>
  .code-notice,
  .words {
    display: grid;
    gap: 10px;
  }

  .code-notice {
    padding: 14px;
    animation: mcp-code-in var(--motion-base) var(--ease-emphasized);
  }

  .words {
    gap: 4px;
  }

  @keyframes mcp-code-in {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }

  h2,
  p {
    margin: 0;
  }

  h2 {
    font-size: var(--text-body);
    font-weight: 600;
    line-height: 18px;
    overflow-wrap: anywhere;
  }

  p {
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 18px;
    overflow-wrap: anywhere;
  }

  /* Read off here and typed elsewhere: two groups of three, each digit in a
     place of its own. */
  .code {
    padding-block: 10px 6px;
    color: var(--color-text);
  }

  .digits {
    display: flex;
    justify-content: center;
    direction: ltr;
    font-size: 32px;
    font-variant-numeric: tabular-nums;
    font-weight: 600;
    line-height: 40px;
    user-select: none;
  }

  .digits span {
    inline-size: 1.05ch;
    text-align: center;
  }

  .digits span:nth-child(3) {
    margin-inline-end: 0.5ch;
  }

  .problem {
    color: var(--color-danger);
  }

  .end {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  @media (prefers-reduced-motion: reduce) {
    .code-notice {
      animation: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .code-notice {
    animation: none;
  }
</style>
