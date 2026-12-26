<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { tabs } from "$domain/tabs";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as m from "$shared/i18n/messages";
  import type { TranslateRectView, TranslateSelectionView } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import { translate } from "../lib/translate.svelte";
  import { named, reasonText, serviceName } from "../lib/words";
  import TargetSelect from "./TargetSelect.svelte";

  /** What was selected in a page, in another language, beside it. */
  let { selection }: { selection: TranslateSelectionView } = $props();

  const GAP = 6;
  const EDGE = 8;
  const WIDTH = 360;
  const TALLEST = 320;

  let viewport = $state.raw({ width: window.innerWidth, height: window.innerHeight });
  let height = $state(0);
  let copied = $state(false);
  let picking = false;

  /** Under the selection, above it where that is tight, always in the window. */
  function place(rect: TranslateRectView, tall: number) {
    const x = rect.x ?? 0;
    const y = rect.y ?? 0;
    const width = Math.min(WIDTH, viewport.width - EDGE * 2);
    const left = Math.max(EDGE, Math.min(x, viewport.width - width - EDGE));
    const below = y + (rect.height ?? 0) + GAP;
    const top =
      below + tall <= viewport.height - EDGE
        ? below
        : Math.max(EDGE, Math.min(y - tall - GAP, viewport.height - tall - EDGE));
    return { left: `${Math.round(left)}px`, top: `${Math.round(top)}px`, width: `${width}px` };
  }
  let position = $derived(place(selection.rect, height || TALLEST));

  const tab = untrack(() => selection.tab);
  $effect(() => {
    if (tabs.activeTab()?.id !== selection.tab) untrack(() => translate.dismissSelection());
  });
  $effect(() => {
    void selection.translated;
    copied = false;
  });
  onMount(() => {
    // The page was in front when it was asked; another tab since ends it.
    if (tabs.activeTab()?.id !== tab) translate.dismissSelection();
  });

  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    translate.dismissSelection();
  }
  function pressed(event: PointerEvent) {
    if (!(event.target instanceof Element)) return;
    picking = event.target.closest(".translate-selection select") !== null;
    if (!event.target.closest(".translate-selection")) translate.dismissSelection();
  }
  function left() {
    if (!picking) translate.dismissSelection();
    picking = false;
  }

  async function copy() {
    const text = selection.translated;
    if (text === null) return;
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
    } catch {
      copied = false;
    }
  }
</script>

<svelte:window
  onkeydowncapture={keydown}
  onpointerdowncapture={pressed}
  onblur={left}
  onresize={() => (viewport = { width: window.innerWidth, height: window.innerHeight })}
/>

<div
  class="ui-menu translate-selection"
  role="dialog"
  aria-label={m.translate_selection_title()}
  data-airspace-key="translate-selection"
  data-menu-material="opaque"
  bind:offsetHeight={height}
  style:left={position.left}
  style:top={position.top}
  style:width={position.width}
  use:airspaceCut={{ key: "translate-selection", active: true, radius: 22 }}
>
  <header>
    <span class="source">
      {selection.source ? named(selection.source) : m.translate_detected()}
    </span>
    <span aria-hidden="true">→</span>
    <TargetSelect
      value={selection.target}
      onchange={(target) => {
        picking = false;
        void translate.retarget(selection.request, target);
      }}
    />
  </header>
  <div class="text" aria-live="polite">
    {#if selection.translated !== null}
      <bdi dir="auto">{selection.translated}</bdi>
    {:else if selection.reason}
      <p class="problem" role="alert">
        {reasonText(selection.reason, selection.service, selection.target)}
      </p>
    {:else}
      <p class="note">{m.translate_working()}</p>
    {/if}
  </div>
  <footer>
    <span class="note">{m.translate_by({ service: serviceName(selection.service) })}</span>
    <Button size="compact" variant="ghost" onclick={() => translate.dismissSelection()}>
      {m.panel_close()}
    </Button>
    <Button size="compact" disabled={selection.translated === null} onclick={() => void copy()}>
      {copied ? m.translate_copied() : m.clipboard_copy()}
    </Button>
  </footer>
</div>

<style>
  .translate-selection {
    position: fixed;
    z-index: 60;
    display: flex;
    flex-direction: column;
    gap: 10px;
    box-sizing: border-box;
    max-height: min(320px, 100vh - 16px);
    padding: 12px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-menu);
    background: var(--color-float);
    animation: none;
  }

  header,
  footer {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
  }

  .source {
    flex: none;
    max-width: 45%;
    overflow: hidden;
    color: var(--color-muted);
    font-size: var(--text-label);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .text {
    flex: 1;
    min-height: 0;
    padding-inline: 4px;
    overflow-y: auto;
    overscroll-behavior: contain;
    color: var(--color-text);
    font-size: var(--text-body);
    line-height: 1.5;
    user-select: text;
  }

  bdi {
    display: block;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  p {
    margin: 0;
  }

  .problem {
    color: var(--color-danger);
  }

  .note {
    color: var(--color-muted);
    font-size: var(--text-caption);
  }

  footer .note {
    flex: 1;
    min-width: 0;
    padding-inline: 4px;
  }

  @media (forced-colors: active) {
    .translate-selection {
      border-color: ButtonText;
    }
  }
</style>
