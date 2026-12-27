<script lang="ts">
  import type { HistoryRange } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import * as m from "$shared/i18n/messages";

  /** What is about to go: a stretch of time, still to be chosen, or a site. */
  export type Clearing = { kind: "time"; range: HistoryRange } | { kind: "site"; site: string };

  let {
    clearing,
    ranges,
    onconfirm,
    onclose,
  }: {
    clearing: Clearing | null;
    ranges: ReadonlyArray<{ value: HistoryRange; label: string }>;
    onconfirm: (clearing: Clearing) => void;
    onclose: () => void;
  } = $props();

  let dialog = $state<HTMLDialogElement>();
  let range = $state<HistoryRange>("everything");
  let opener: HTMLElement | null = null;
  const uid = $props.id();

  // The platform's own modal: the page behind goes inert, Tab stays inside and
  // Escape cancels. Focus goes back to what opened it.
  $effect(() => {
    if (!dialog) return;
    if (clearing && !dialog.open) {
      if (clearing.kind === "time") range = clearing.range;
      opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      dialog.showModal();
    } else if (!clearing && dialog.open) {
      dialog.close();
      if (opener?.isConnected) opener.focus();
      opener = null;
    }
  });
</script>

<dialog
  bind:this={dialog}
  class="settings-modal clear-history"
  aria-labelledby={`${uid}-title`}
  aria-describedby={`${uid}-help`}
  oncancel={(event) => {
    event.preventDefault();
    onclose();
  }}
  onclick={(event) => {
    if (event.target === dialog) onclose();
  }}
>
  {#if clearing}
    <form
      onsubmit={(event) => {
        event.preventDefault();
        if (clearing) onconfirm(clearing.kind === "time" ? { kind: "time", range } : clearing);
      }}
    >
      <h2 id={`${uid}-title`}>
        {clearing.kind === "time"
          ? m.history_clear_title()
          : m.history_forget_site({ site: clearing.site })}
      </h2>
      <p id={`${uid}-help`}>
        {clearing.kind === "time" ? m.history_clear_help() : m.history_forget_site_help()}
      </p>
      {#if clearing.kind === "time"}
        <fieldset>
          <legend class="sr-only">{m.history_range()}</legend>
          {#each ranges as option (option.value)}
            <label>
              <input type="radio" name={`${uid}-range`} value={option.value} bind:group={range} />
              {option.label}
            </label>
          {/each}
        </fieldset>
      {/if}
      <footer>
        <Button onclick={onclose}>{m.action_cancel()}</Button>
        <Button type="submit" variant="danger">{m.history_clear()}</Button>
      </footer>
    </form>
  {/if}
</dialog>

<style>
  .clear-history {
    box-sizing: border-box;
    inline-size: min(400px, calc(100vw - 48px));
    max-block-size: calc(100vh - 48px);
    margin: auto;
    padding: 24px;
    overflow-y: auto;
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-card);
    color: var(--color-text);
    background: var(--color-raised);
    box-shadow: var(--shadow-overlay);
  }

  h2 {
    margin: 0;
    overflow-wrap: anywhere;
    font-size: var(--text-title);
    font-weight: 550;
  }

  p {
    margin: 8px 0 16px;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.6;
  }

  fieldset {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    border: 0;
  }

  label {
    display: flex;
    align-items: center;
    gap: 10px;
    min-block-size: 32px;
    padding-inline: 8px;
    border-radius: var(--radius-row);
    font-size: var(--text-body);
    cursor: default;
  }

  label:hover {
    background: var(--color-fill-hover);
  }

  input {
    margin: 0;
    accent-color: var(--color-text);
  }

  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-block-start: 20px;
  }
</style>
