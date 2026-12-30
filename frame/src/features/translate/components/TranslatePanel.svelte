<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { preferences, type PreferenceKey } from "$domain/preferences";
  import { tabs } from "$domain/tabs";
  import { airspaceCut } from "$session/airspace.svelte";
  import * as attention from "$session/attention.svelte";
  import * as m from "$shared/i18n/messages";
  import Button from "$shared/ui/Button";
  import SegmentedControl from "$shared/ui/SegmentedControl";
  import { translateMenu } from "../lib/menu.svelte";
  import { translate } from "../lib/translate.svelte";
  import { named, reasonText, serviceName } from "../lib/words";
  import TargetSelect from "./TargetSelect.svelte";

  /** A page's translation, under the address bar's button. Mounted only while
   *  it is open; solid and in place from its first frame, over the page. */
  const WIDTH = 300;
  const tab = untrack(() => tabs.activeTab()?.id);
  let page = $derived(translate.page(tab));

  let panel = $state<HTMLElement>();
  let anchorRect = $state.raw<DOMRect | null>(null);
  let viewport = $state.raw({ width: 0, height: 0 });

  function place() {
    const anchor = translateMenu.anchor;
    if (!anchor?.isConnected) return translateMenu.close();
    anchorRect = anchor.getBoundingClientRect();
    viewport = { width: window.innerWidth, height: window.innerHeight };
  }

  onMount(() => {
    place();
    void tick().then(() => panel?.focus({ preventScroll: true }));
    // A hidden column stays out while its button's panel is open.
    return attention.hold();
  });
  const layout = untrack(() => preferences.value("ui.tab-layout"));
  $effect(() => {
    const over =
      page === undefined ||
      tabs.activeTab()?.id !== tab ||
      preferences.value("ui.tab-layout") !== layout;
    if (over) untrack(() => translateMenu.close());
  });

  let position = $derived.by(() => {
    const width = Math.min(WIDTH, Math.max(240, viewport.width - 16));
    const right = anchorRect?.right ?? viewport.width - 12;
    const left = Math.max(8, Math.min(right - width, viewport.width - width - 8));
    const top = Math.max(8, (anchorRect?.bottom ?? 84) + 6);
    return {
      left: `${left}px`,
      top: `${top}px`,
      width: `${width}px`,
      height: `${Math.max(160, viewport.height - top - 12)}px`,
    };
  });

  // The language list is a window of the system's; opening it is not leaving.
  let picking = false;

  function keydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    const button = translateMenu.anchor;
    translateMenu.close();
    button?.focus();
  }
  function pressed(event: PointerEvent) {
    if (!(event.target instanceof Element)) return;
    picking = event.target.closest(".translate-panel select") !== null;
    if (event.target.closest(".translate-panel, .translate-trigger")) return;
    translateMenu.close();
  }
  function left() {
    if (!picking) translateMenu.close();
    picking = false;
  }

  const listed = (key: PreferenceKey) => preferences.value(key).split("\n").filter(Boolean);
  async function never(key: PreferenceKey, entry: string) {
    const list = listed(key);
    if (!list.includes(entry)) await preferences.set(key, [...list, entry].join("\n"));
    if (!preferences.saveFailed()) translateMenu.close();
  }
</script>

<svelte:window
  onkeydowncapture={keydown}
  onpointerdowncapture={pressed}
  onblur={left}
  onresize={place}
/>

{#if anchorRect && page && tab !== undefined}
  {@const { source, site } = page}
  <div
    bind:this={panel}
    class="ui-menu translate-panel"
    role="dialog"
    tabindex="-1"
    aria-label={m.translate_button()}
    data-airspace-key="translate-panel"
    data-menu-material="opaque"
    style:left={position.left}
    style:top={position.top}
    style:width={position.width}
    style:max-height={position.height}
    use:airspaceCut={{ key: "translate-panel", active: true, radius: 22 }}
  >
    <SegmentedControl
      label={m.translate_button()}
      full
      value={["working", "translated", "partial"].includes(page.state) ? "translated" : "original"}
      options={[
        { value: "original", label: source ? named(source) : m.translate_original() },
        { value: "translated", label: m.translate_translated() },
      ]}
      onchange={(value) => void translate.show(tab, value === "translated")}
    />
    <TargetSelect
      value={page.target}
      onchange={(target) => {
        picking = false;
        void translate.start(tab, target);
      }}
    />
    {#if page.reason}
      <div class="problem" role="alert">
        <p>{reasonText(page.reason, page.service, page.target)}</p>
        {#if page.reason !== "same" && page.reason !== "long"}
          <Button size="compact" onclick={() => void translate.start(tab)}>
            {m.surface_retry()}
          </Button>
        {/if}
      </div>
    {/if}
    <div class="choices">
      {#if source}<button
          type="button"
          disabled={preferences.saving()}
          onclick={() => void never("translate.never-languages", source)}
        >
          {m.translate_never_language({ language: named(source) })}
        </button>{/if}
      {#if site}<button
          type="button"
          disabled={preferences.saving()}
          onclick={() => void never("translate.never-sites", site)}
        >
          {m.translate_never_site({ site })}
        </button>{/if}
    </div>
    <p class="note" role="status">
      {page.state === "working"
        ? m.translate_working()
        : m.translate_by({ service: serviceName(page.service) })}
    </p>
  </div>
{/if}

<style>
  .translate-panel {
    position: fixed;
    z-index: 60;
    display: grid;
    gap: 10px;
    min-width: 0;
    max-width: calc(100vw - 16px);
    box-sizing: border-box;
    padding: 12px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-menu);
    background: var(--color-float);
    overflow-y: auto;
    outline: none;
    transform-origin: top right;
    animation: translate-pop-in var(--motion-base) var(--ease-emphasized);
  }

  @keyframes translate-pop-in {
    from {
      scale: 0.97;
      translate: 0 -6px;
    }
  }

  p {
    margin: 0;
  }

  .problem {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    color: var(--color-danger);
    font-size: var(--text-caption);
  }

  .choices {
    display: grid;
  }

  .choices button {
    padding: 6px 8px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-label);
    text-align: start;
    overflow-wrap: anywhere;
    cursor: default;
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .choices button:hover {
    background: var(--row-hover);
  }

  .choices button:active {
    scale: 0.98;
    transition-duration: var(--motion-instant);
  }

  .choices button:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .note {
    padding-inline: 8px;
    color: var(--color-muted);
    font-size: var(--text-caption);
  }

  @media (forced-colors: active) {
    .translate-panel {
      border-color: ButtonText;
    }
  }
</style>
