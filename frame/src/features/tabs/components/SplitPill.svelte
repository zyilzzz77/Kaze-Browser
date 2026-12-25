<script lang="ts" module>
  /** Native holds a split to three panes; more than this would only be counted. */
  const MOST_MARKS = 4;
</script>

<script lang="ts">
  import { Cancel01Icon, LayoutTwoColumnIcon } from "@hugeicons/core-free-icons";
  import type { TabView } from "$shared/ipc/bindings";
  import { favicons } from "$domain/favicons";
  import { tabs as store } from "$domain/tabs";
  import * as m from "$shared/i18n/messages";
  import AudioControl from "$shared/ui/AudioControl";
  import CaptureControl from "$shared/ui/CaptureControl";
  import FavIcon from "$shared/ui/FavIcon";
  import Icon from "$shared/ui/Icon";
  import { closeOnMiddleClick } from "../lib/middle-click";
  import { tabFallbackIcon } from "../lib/tab-icon";

  /** A split in the top bar: one small tab that wears its sites' marks, in the
   *  order the panes stand, and no title. */
  let {
    tabs,
    activeId,
    motionKey,
    class: className = "",
    onSelect,
    onClose,
    onUnsplit,
    onContextMenu,
    onPointerDown,
    onPointerMove,
    onPointerUp,
    onPointerCancel,
  }: {
    tabs: TabView[];
    activeId: string | null;
    motionKey?: string;
    class?: string;
    onSelect: (id: string, event: MouseEvent) => void;
    onClose: (id: string) => void;
    onUnsplit: () => void;
    onContextMenu: (event: MouseEvent, tab: TabView) => void;
    onPointerDown: (event: PointerEvent, tab: TabView) => void;
    onPointerMove: (event: PointerEvent) => void;
    onPointerUp: (event: PointerEvent) => void;
    onPointerCancel: (event: PointerEvent) => void;
  } = $props();

  let at = $derived(tabs.findIndex((tab) => tab.id === activeId));
  let marks = $derived(Math.min(tabs.length, MOST_MARKS));
  let more = $derived(tabs.length - marks);
  let label = $derived(
    `${m.command_split_choose()} (${tabs.length}): ${tabs
      .map((tab) => tab.title || m.untitled_tab())
      .join(" · ")}`,
  );

  // The pane last worked in, which the pill goes back to from another tab.
  let last = $state<string | null>(null);
  $effect(() => {
    if (at !== -1) last = activeId;
  });
  let resting = $derived(
    tabs.find((tab) => tab.id === last) ?? tabs.find((tab) => tab.is_split_focused) ?? tabs[0]!,
  );

  /** The pane whose mark is under the pointer. */
  function paneAt(event: Event): TabView | undefined {
    if (!(event.target instanceof Element)) return undefined;
    const id = event.target.closest<HTMLElement>("[data-zephium-tab-id]")?.dataset.zephiumTabId;
    return tabs.find((tab) => tab.id === id);
  }

  /** A mark goes to its own pane. Anywhere else, and from the keyboard, the
   *  pill opens its split, and once that is in front steps to the next pane. */
  function choose(event: MouseEvent) {
    const next = at === -1 ? resting : tabs[(at + 1) % tabs.length]!;
    onSelect((paneAt(event) ?? next).id, event);
  }

  const middle = closeOnMiddleClick(() => {});
</script>

<li
  data-motion-key={motionKey}
  data-plate
  data-split-pill
  data-split-count={tabs.length}
  data-selected={at !== -1}
  class={["split-group split-pill", className]}
  style:--marks={marks}
  style:--more={more > 0 ? "20px" : "0px"}
>
  <button
    type="button"
    class="pill-open"
    title={label}
    aria-label={label}
    aria-current={at !== -1 ? "page" : undefined}
    onclick={choose}
    oncontextmenu={(event) => onContextMenu(event, paneAt(event) ?? resting)}
    onpointerdown={(event) => onPointerDown(event, paneAt(event) ?? resting)}
    onpointermove={onPointerMove}
    onpointerup={onPointerUp}
    onpointercancel={onPointerCancel}
    onmousedown={middle.onmousedown}
    onauxclick={(event) => {
      if (event.button !== 1) return;
      event.preventDefault();
      const pane = paneAt(event);
      if (pane) onClose(pane.id);
    }}
  >
    <span class="stack">
      {#each tabs as tab, index (tab.id)}
        <span
          data-zephium-tab-id={tab.id}
          data-zephium-tab-url={tab.url ?? ""}
          data-zephium-projection-revision={tab.projection_revision}
          data-audio-host
          data-covered={index < marks - 1 || undefined}
          class={index < marks ? "pane" : "sr-only"}
        >
          <span class="mark">
            <FavIcon
              image={favicons.image(tab.icon)}
              tone={favicons.tone(tab.icon)}
              loading={tab.loading}
              size={16}
              lit={tab.id === activeId}
              fallback={tabFallbackIcon(tab.content)}
              notched={!!tab.audio}
            />
          </span>
          <!-- Told here and muted from the menu: a control on a mark this small
               would take the click that goes to its pane. -->
          {#if tab.audio}<AudioControl
              audio={{ muted: tab.audio.muted, can_mute: false }}
              size={16}
              onToggle={() => {}}
            />{/if}
          <span data-zephium-tab-label class="sr-only">{tab.title}</span>
        </span>
      {/each}
    </span>
    {#if more > 0}<span class="more" aria-hidden="true">+{more}</span>{/if}
    <span class="glyph" aria-hidden="true"><Icon icon={LayoutTwoColumnIcon} size={14} /></span>
  </button>
  <button
    type="button"
    class="pill-close"
    title={m.native_unsplit_all()}
    aria-label={m.native_unsplit_all()}
    onclick={(event) => {
      event.stopPropagation();
      onUnsplit();
    }}
  >
    <Icon icon={Cancel01Icon} size={12} />
  </button>
  {#each tabs as tab (tab.id)}
    {#if tab.capture}<CaptureControl
        site={tab.url ?? tab.title}
        capture={tab.capture}
        onOpen={(x, y) => store.openMediaMenu(tab.id, x, y)}
      />{/if}
  {/each}
</li>

<style>
  .split-pill {
    --lead: 8px;
    --step: 12px;
    --slot: 18px;

    /* Where the split glyph stands, and on hover the way out of the split. */
    --glyph-at: calc(var(--lead) + 16px + (var(--marks) - 1) * var(--step) + var(--more) + 5px);

    position: relative;
    display: flex;
    align-items: center;
    height: 28px;
    border-radius: var(--radius-row);
    color: var(--color-label-secondary);
    transition:
      background-color var(--motion-fast) var(--ease-out),
      box-shadow var(--motion-fast) var(--ease-out);
  }

  .split-pill:not([data-selected="true"]):is(:hover, :focus-within) {
    background: var(--row-hover);
  }

  .split-pill[data-selected="true"] {
    background: var(--row-active);
    box-shadow: var(--row-rim);
  }

  .pill-open {
    display: flex;
    flex: none;
    align-items: center;
    align-self: stretch;
    box-sizing: border-box;
    width: calc(var(--glyph-at) + var(--slot) + 5px);
    padding: 0;
    padding-inline-start: var(--lead);
    border: 0;
    border-radius: inherit;
    background: transparent;
    color: inherit;
    cursor: default;
  }

  .pill-open:focus-visible {
    outline-offset: -2px;
  }

  .stack {
    display: flex;
    flex: none;
  }

  .pane {
    position: relative;
    display: block;
    flex: none;
    width: 16px;
    height: 16px;
  }

  .pane + .pane {
    margin-inline-start: -4px;
  }

  .mark {
    display: block;
  }

  /* Each mark is cut away 1.5px round the one that lies over it. The pill's
     own ground is a tint of whatever is behind it, which no ring could match;
     through a cut it shows as it is, at rest, under the pointer, in front, and
     while the plate glides past. */
  .pane[data-covered] .mark {
    clip-path: path(
      evenodd,
      "M-4 -4H30V20H-4Z M16 -1.5H30V17.5H16A5.5 5.5 0 0 1 10.5 12V4A5.5 5.5 0 0 1 16 -1.5Z"
    );
  }

  .pane[data-covered]:dir(rtl) .mark {
    clip-path: path(
      evenodd,
      "M20 -4H-14V20H20Z M0 -1.5H-14V17.5H0A5.5 5.5 0 0 0 5.5 12V4A5.5 5.5 0 0 0 0 -1.5Z"
    );
  }

  .more {
    flex: none;
    width: 20px;
    color: var(--color-muted);
    font-size: var(--text-caption);
    font-variant-numeric: tabular-nums;
    text-align: center;
  }

  .glyph,
  .pill-close {
    position: absolute;
    inset-block-start: 50%;
    inset-inline-start: var(--glyph-at);
    display: grid;
    width: var(--slot);
    height: var(--slot);
    color: var(--color-muted);
    place-items: center;
    translate: 0 -50%;
    transition: opacity var(--motion-fast) var(--ease-out);
  }

  .glyph {
    pointer-events: none;
  }

  .pill-close {
    padding: 0;
    border: 0;
    border-radius: var(--radius-inset);
    background: transparent;
    opacity: 0;
    cursor: default;
  }

  .pill-close:hover {
    background: var(--row-pressed);
    color: var(--color-text);
  }

  .pill-close:focus-visible,
  .split-pill:hover .pill-close {
    opacity: 1;
  }

  .split-pill:hover .glyph,
  .split-pill:has(.pill-close:focus-visible) .glyph {
    opacity: 0;
  }

  @media (prefers-reduced-motion: reduce) {
    .split-pill,
    .glyph,
    .pill-close {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"])
    :is(.split-pill, .split-pill .glyph, .split-pill .pill-close) {
    transition: none;
  }

  @media (forced-colors: active) {
    .split-pill[data-selected="true"] {
      outline: 1px solid Highlight;
      outline-offset: -1px;
    }
  }
</style>
