<script lang="ts">
  import * as m from "$shared/i18n/messages";
  import type { AutofillRectView, AutofillSuggestionItemView } from "$shared/ipc/bindings";
  import { airspaceCut } from "$session/airspace.svelte";
  import { autofill } from "../lib/autofill.svelte";

  let { onmanage }: { /** Opens where saved logins and cards are kept. */ onmanage: () => void } =
    $props();

  const GAP = 6;
  const EDGE = 8;
  const ROW_HEIGHT = 48;
  const LIST_PADDING = 12;
  const MAX_HEIGHT = 288;
  const NOTICE_HEIGHT = 36;
  const MANAGE_HEIGHT = 38;

  let suggestions = $derived(autofill.suggestions());
  let notice = $derived(autofill.notice());
  let open = $derived(suggestions !== null && suggestions.items.length > 0);
  let selectedIndex = $state(0);
  // What is kept in the vault is managed there; form answers are not.
  let vaulted = $derived(suggestions?.items.some((item) => item.kind !== "form") ?? false);

  $effect(() => {
    void suggestions?.generation;
    selectedIndex = 0;
  });

  /** Sits under the field, flips above when the viewport is tight, and never leaves the viewport. */
  function place(rect: AutofillRectView, rows: number, extra: number) {
    const x = rect.x ?? 0;
    const y = rect.y ?? 0;
    const rw = rect.width ?? 260;
    const rh = rect.height ?? 32;
    const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
    const vh = typeof window !== "undefined" ? window.innerHeight : 800;
    const width = Math.min(Math.max(240, Math.min(360, rw)), vw - EDGE * 2);
    const height = Math.min(MAX_HEIGHT, rows * ROW_HEIGHT + LIST_PADDING) + extra;
    const left = Math.max(EDGE, Math.min(x, vw - width - EDGE));
    const below = y + rh + GAP;
    const fitsBelow = below + height <= vh - EDGE;
    const above = y - height - GAP;
    const top = fitsBelow ? below : Math.max(EDGE, above);
    return {
      left: `${Math.round(left)}px`,
      top: `${Math.round(top)}px`,
      width: `${Math.round(width)}px`,
      maxHeight: `${Math.max(120, Math.round(vh - EDGE * 2))}px`,
    };
  }

  let stylePos = $derived(
    suggestions
      ? place(
          suggestions.rect,
          suggestions.items.length,
          (notice ? NOTICE_HEIGHT : 0) + (vaulted ? MANAGE_HEIGHT : 0),
        )
      : { left: "0px", top: "0px", width: "260px", maxHeight: "288px" },
  );
  let noticePos = $derived(notice ? place(notice.rect, 0, NOTICE_HEIGHT - LIST_PADDING) : null);

  type Category = "email" | "password" | "card" | "form";

  function categoryOf(item: AutofillSuggestionItemView): Category {
    if (item.kind === "password") return "password";
    if (item.kind === "payment") return "card";
    const key = item.secondary.toLowerCase();
    return key.includes("mail") ? "email" : "form";
  }

  function labelOf(category: Category): string {
    if (category === "email") return m.autofill_kind_email();
    if (category === "password") return m.autofill_kind_password();
    return category === "card" ? m.autofill_kind_card() : "";
  }

  /** Cards and logins already name their own source; form answers show only the field's meaning. */
  function detailOf(item: AutofillSuggestionItemView, category: Category): string {
    return category === "email" || category === "form" ? "" : item.secondary;
  }

  function manage() {
    void autofill.dismissSuggestions();
    onmanage();
  }

  function onKeydown(event: KeyboardEvent) {
    if (!open || !suggestions || event.isComposing) return;
    const len = suggestions.items.length;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      event.stopPropagation();
      selectedIndex = (selectedIndex + 1) % len;
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      event.stopPropagation();
      selectedIndex = (selectedIndex - 1 + len) % len;
    } else if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      const chosen = suggestions.items[selectedIndex];
      if (chosen) void autofill.pickSuggestion(chosen.id);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      void autofill.dismissSuggestions();
    }
  }

  function onPointerDown(event: PointerEvent) {
    if (!open) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target.closest(".autofill-suggestions")) return;
    void autofill.dismissSuggestions();
  }

  /** Keeps keyboard focus where it was; the pick itself runs from the click. */
  function keepFocus(event: PointerEvent) {
    event.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={onKeydown} onpointerdowncapture={onPointerDown} />

{#if open && suggestions}
  <div
    class="autofill-suggestions"
    role="listbox"
    aria-label={m.autofill_suggestions_label()}
    data-airspace-key="autofill-suggest"
    style:left={stylePos.left}
    style:top={stylePos.top}
    style:width={stylePos.width}
    style:max-height={stylePos.maxHeight}
    use:airspaceCut={{ key: "autofill-suggest", active: open, radius: 14 }}
  >
    {#each suggestions.items as item, index (item.id)}
      {@const category = categoryOf(item)}
      {@const detail = detailOf(item, category)}
      <button
        type="button"
        role="option"
        class="suggestion-row"
        data-kind={category}
        aria-selected={index === selectedIndex}
        onpointerdown={keepFocus}
        onmouseenter={() => {
          selectedIndex = index;
        }}
        onclick={() => void autofill.pickSuggestion(item.id)}
      >
        <span class="text">
          <span class="primary">
            {#each item.badges ?? [] as badge (badge)}<span class="badge">{badge}</span>
            {/each}{item.primary}
          </span>
          {#if category === "password"}<span class="dots" aria-hidden="true">••••••••</span>{/if}
          <span class="secondary">
            {#if labelOf(category)}<span class="kind">
                {labelOf(category)}
              </span>{/if}{#if detail}<span class="dot" aria-hidden="true">·</span><span
                class="detail"
                data-elsewhere={item.elsewhere || undefined}
              >
                {detail}
              </span>{/if}
          </span>
        </span>
      </button>
    {/each}
    {#if notice}
      <p class="notice" role="alert">{notice.message}</p>
    {/if}
    {#if vaulted}
      <button type="button" class="manage" onpointerdown={keepFocus} onclick={manage}>
        {suggestions.items.some((item) => item.kind === "payment")
          ? m.autofill_manage_cards()
          : m.autofill_manage_passwords()}
      </button>
    {/if}
  </div>
{:else if notice && noticePos}
  <div
    class="autofill-suggestions autofill-notice"
    data-airspace-key="autofill-suggest"
    style:left={noticePos.left}
    style:top={noticePos.top}
    style:width={noticePos.width}
    use:airspaceCut={{ key: "autofill-suggest", active: true, radius: 14 }}
  >
    <p class="notice" role="alert">{notice.message}</p>
  </div>
{/if}

<style>
  .autofill-suggestions {
    position: fixed;

    /* Over the card of a link preview, whose page may be the one asking. */
    z-index: 60;
    display: grid;
    gap: 2px;
    box-sizing: border-box;
    padding: 6px;
    overflow-y: auto;
    border-radius: var(--radius-control);
    background: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-menu);
    scrollbar-width: thin;
  }

  .suggestion-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-items: center;
    gap: 10px;
    padding: 7px 10px;
    border: 0;
    border-radius: var(--radius-inset);
    background: transparent;
    color: var(--color-text);
    text-align: start;
    cursor: default;
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .suggestion-row:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .suggestion-row[aria-selected="true"],
  .suggestion-row:hover {
    background: var(--row-active);
  }

  .text {
    display: grid;
    min-width: 0;
  }

  .primary {
    font-size: var(--text-body);
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .badge {
    margin-inline-end: 6px;
    padding: 1px 5px;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    color: var(--color-muted);
    font-size: var(--text-caption);
  }

  .dots {
    font-size: var(--text-caption);
    color: var(--color-faint);
  }

  /* Saved for another address of the same site: which one must be plain. */
  .detail[data-elsewhere] {
    color: var(--color-text);
    font-weight: 600;
  }

  .manage {
    height: 32px;
    margin-top: 4px;
    padding: 0 10px;
    border: 0;
    border-top: 0.5px solid var(--color-border);
    background: transparent;
    color: var(--color-muted);
    font-size: var(--text-caption);
    text-align: start;
    cursor: default;
  }

  .manage:hover {
    color: var(--color-text);
  }

  .manage:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .secondary {
    display: flex;
    gap: 4px;
    min-width: 0;
    font-size: var(--text-caption);
    color: var(--color-muted);
    overflow: hidden;
    white-space: nowrap;
  }

  .kind {
    flex-shrink: 0;
    font-weight: 600;
  }

  .detail {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .notice {
    margin: 0;
    padding: 6px 10px;
    font-size: var(--text-caption);
    color: var(--color-danger);
  }

  @media (prefers-reduced-motion: reduce) {
    .suggestion-row {
      transition: none;
    }
  }
</style>
