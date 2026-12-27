<script lang="ts">
  import { onMount, tick } from "svelte";
  import * as m from "$shared/i18n/messages";
  import type { AutofillRectView, AutofillSuggestionItemView } from "$shared/ipc/bindings";
  import { events } from "$shared/ipc/native-events";
  import { airspaceCut } from "$session/airspace.svelte";
  import { autofill } from "../lib/autofill.svelte";

  let { onmanage }: { /** Opens where saved logins and cards are kept. */ onmanage: () => void } =
    $props();

  const GAP = 6;
  const EDGE = 8;
  const MAX_HEIGHT = 340;
  /** With less room than this below the field, the list goes where more is. */
  const TIGHT = 180;
  /** The least a list is worth showing in; else it lies over the field. */
  const LEAST = 96;

  let suggestions = $derived(autofill.suggestions());
  let notice = $derived(autofill.notice());
  let open = $derived(suggestions !== null && suggestions.items.length > 0);
  let selectedIndex = $state(0);
  // What is kept in the vault is managed there; form answers are not.
  let vaulted = $derived(suggestions?.items.some((item) => item.kind !== "form") ?? false);
  let viewport = $state({ width: window.innerWidth, height: window.innerHeight });
  let list = $state<HTMLElement>();

  $effect(() => {
    void suggestions?.generation;
    selectedIndex = 0;
  });

  /**
   * Hangs the list from the field, or stands it on the field where there is
   * more room, and gives it no more height than is left there. It is anchored
   * by the edge that touches the field, so nothing has to guess how tall the
   * rows are: what does not fit is scrolled to.
   */
  function place(rect: AutofillRectView) {
    const x = rect.x ?? 0;
    const y = rect.y ?? 0;
    const { width: vw, height: vh } = viewport;
    const width = Math.min(Math.max(240, Math.min(360, rect.width ?? 260)), vw - EDGE * 2);
    const left = Math.max(EDGE, Math.min(x, vw - width - EDGE));
    // A field may be scrolled partly out of sight.
    const top = Math.max(EDGE, y + (rect.height ?? 32) + GAP);
    const bottom = Math.max(EDGE, vh - y + GAP);
    const below = vh - EDGE - top;
    const above = vh - EDGE - bottom;
    const up = below < TIGHT && above > below;
    const room = up ? above : below;
    const height = Math.round(Math.min(MAX_HEIGHT, room < LEAST ? vh - EDGE * 2 : room));
    return {
      left: `${Math.round(left)}px`,
      width: `${Math.round(width)}px`,
      top: room < LEAST ? `${EDGE}px` : up ? "auto" : `${Math.round(top)}px`,
      bottom: room >= LEAST && up ? `${Math.round(bottom)}px` : "auto",
      maxHeight: `${height}px`,
    };
  }

  let stylePos = $derived(suggestions ? place(suggestions.rect) : null);
  let noticePos = $derived(notice ? place(notice.rect) : null);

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

  const optionId = (item: AutofillSuggestionItemView) => `autofill-option-${item.id}`;

  /** Chooses a row for the keyboard, which has to see it. */
  function choose(index: number) {
    const last = (suggestions?.items.length ?? 0) - 1;
    selectedIndex = Math.max(0, Math.min(index, last));
    void autofill.holdSuggestions("keyboard");
    void tick().then(() => {
      list?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
    });
  }

  /** The rows one page key covers, less one to keep one's place by. */
  function pageStep() {
    const row = list?.querySelector<HTMLElement>('[role="option"]')?.offsetHeight;
    return Math.max(1, Math.floor((list?.clientHeight ?? 0) / (row || 1)) - 1);
  }

  function onKeydown(event: KeyboardEvent) {
    if (!open || !suggestions || event.isComposing) return;
    const count = suggestions.items.length;
    const moves: Record<string, () => void> = {
      ArrowDown: () => choose((selectedIndex + 1) % count),
      ArrowUp: () => choose((selectedIndex - 1 + count) % count),
      Home: () => choose(0),
      End: () => choose(count - 1),
      PageDown: () => choose(selectedIndex + pageStep()),
      PageUp: () => choose(selectedIndex - pageStep()),
      Enter: () => {
        // Only from the list the person walks. A list that came since, or a key
        // still held down, chooses nothing.
        const chosen = suggestions?.items[selectedIndex];
        if (chosen && autofill.walked() && !event.repeat) void autofill.pickSuggestion(chosen.id);
      },
      Escape: () => void autofill.dismissSuggestions(true),
    };
    // Walked by key the list has the keyboard: typing on, or leaving the field,
    // is the page's again.
    const away = autofill.walked() && (event.key === "Tab" || event.key.length === 1);
    const act = moves[event.key] ?? (away ? moves["Escape"] : undefined);
    if (!act) return;
    event.preventDefault();
    event.stopPropagation();
    act();
  }

  // The caret is in the page, which never hears these: native takes them there
  // and the list asks for the keyboard, to have the rest by itself.
  onMount(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    void events.uiCommand
      .listen(({ payload }) => {
        if (!open || !suggestions) return;
        if (payload === "autofill.list.close") void autofill.dismissSuggestions(true);
        const next = payload === "autofill.list.next";
        if (!next && payload !== "autofill.list.previous") return;
        const walking = autofill.walked();
        const count = suggestions.items.length;
        const step = next ? 1 : count - 1;
        choose(walking ? (selectedIndex + step) % count : next ? selectedIndex : count - 1);
      })
      .then((unlisten) => {
        if (gone) unlisten();
        else stop = unlisten;
      });
    return () => {
      gone = true;
      stop?.();
    };
  });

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

<svelte:window
  onkeydowncapture={onKeydown}
  onpointerdowncapture={onPointerDown}
  onresize={() => (viewport = { width: window.innerWidth, height: window.innerHeight })}
/>

{#if open && suggestions && stylePos}
  <div
    class="autofill-suggestions"
    role="presentation"
    data-airspace-key="autofill-suggest"
    style:left={stylePos.left}
    style:top={stylePos.top}
    style:bottom={stylePos.bottom}
    style:width={stylePos.width}
    style:max-height={stylePos.maxHeight}
    onpointerenter={() => void autofill.holdSuggestions("pointer")}
    onpointerleave={() => void autofill.holdSuggestions("released")}
    use:airspaceCut={{ key: "autofill-suggest", active: open, radius: 14 }}
  >
    <div
      class="list scrolls"
      role="listbox"
      tabindex="-1"
      aria-label={m.autofill_suggestions_label()}
      aria-activedescendant={suggestions.items[selectedIndex]
        ? optionId(suggestions.items[selectedIndex])
        : undefined}
      bind:this={list}
    >
      {#each suggestions.items as item, index (item.id)}
        {@const category = categoryOf(item)}
        {@const detail = detailOf(item, category)}
        <button
          type="button"
          role="option"
          id={optionId(item)}
          tabindex="-1"
          class="suggestion-row"
          data-kind={category}
          aria-selected={index === selectedIndex}
          onpointerdown={keepFocus}
          onpointermove={() => {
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
    </div>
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
    style:bottom={noticePos.bottom}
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
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    padding: 6px;
    border-radius: var(--radius-control);
    background: var(--color-surface);
    color: var(--color-text);
    box-shadow: var(--shadow-menu);
  }

  /* Only the rows scroll: what stands under them is always in reach. */
  .list {
    display: flex;
    flex: 0 1 auto;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    outline: none;
  }

  /* The bar is drawn at rest as well, or nothing would tell of more rows. */
  .list::-webkit-scrollbar-thumb {
    background-color: var(--scroll-thumb);
  }

  .suggestion-row {
    display: grid;
    flex: none;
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

  .suggestion-row[aria-selected="true"] {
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
    flex: none;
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
    flex: none;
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
