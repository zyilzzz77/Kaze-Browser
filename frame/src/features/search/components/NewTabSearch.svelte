<script lang="ts">
  import "$styles/tokens/hero-glass.css";
  import { onMount, untrack } from "svelte";
  import { Cancel01Icon } from "@hugeicons/core-free-icons";
  import * as m from "$shared/i18n/messages";
  import { preferences } from "$domain/preferences";
  import { createPresence } from "$shared/lib/presence.svelte";
  import { liquidGlassLens, type LensIntensity } from "$shared/lib/liquid-glass-lens";
  import SearchField from "$shared/ui/SearchField";
  import IconButton from "$shared/ui/IconButton";
  import ResultList from "./ResultList.svelte";
  import EngineMenu from "./EngineMenu.svelte";
  import { createSearchSurface } from "../lib/search-surface.svelte";
  import { parkCaret } from "$shared/lib/parked-caret";

  let {
    tabId,
    loadMenu,
    onsettings,
    onactive,
  }: {
    onsettings?: () => void;
    tabId: string | null;
    loadMenu?: () => Promise<typeof import("$shared/ui/Menu")>;
    /** Whether a query is in the field, so the page can make room for it. */
    onactive?: (active: boolean) => void;
  } = $props();

  // The search session is bound to one blank tab for the life of this
  // component; Shell keys the surface on the active tab, so a change is a
  // remount, never a reassignment underneath a live session.
  const surface = createSearchSurface({
    tabId: untrack(() => tabId),
    destinations: [],
    onTool: () => {},
  });

  let input = $state<HTMLInputElement>();
  let root: HTMLDivElement;
  let list = $state<HTMLElement>();
  let content = $state<HTMLElement>();
  let contentHeight = $state(0);
  /** Height is only animated once a first measurement exists, so the sheet
   *  does not grow out of nothing when it opens. */
  let measured = $state(false);
  // The sheet drops into whatever is below the field and never past it.
  let available = $state(420);

  let active = $derived(surface.query.trim().length > 0);
  let localFile = $derived(/^\s*file:\/\//iu.test(surface.query));
  let focused = $state(false);
  // A parked caret stands in for the focus, so the field keeps its awake look.
  let parked = $state(false);

  function picked(next: string | null) {
    if (next !== null) surface.changed(next);
    const field = input;
    if (!field) return;
    field.focus();
    if (next !== null) {
      field.value = next;
      field.setSelectionRange(next.length, next.length);
    }
  }
  let visible = $derived(
    surface.open &&
      active &&
      (surface.rows.length > 0 || surface.empty || surface.failed || surface.error !== "none"),
  );
  const sheetPresence = createPresence(() => visible);

  let docVisible = $state(
    typeof document === "undefined" ? true : document.visibilityState === "visible",
  );
  let reduceTransparency = $state(
    typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-transparency: reduce)").matches,
  );
  let reduceMotionSys = $state(
    typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  let glassIntensity = $derived.by((): LensIntensity => {
    const raw = preferences.value("ui.glass-intensity");
    return raw === "subtle" || raw === "deep" ? raw : "balanced";
  });
  let sheetSnellActive = $derived(
    visible &&
      !sheetPresence.closing &&
      docVisible &&
      !reduceTransparency &&
      !reduceMotionSys &&
      preferences.value("ui.reduce-motion") !== "true" &&
      preferences.value("ui.glass-refraction") !== "false",
  );

  $effect(() => {
    surface.setList(list);
  });
  $effect(() => {
    const report = onactive;
    const value = active;
    untrack(() => report?.(value));
  });
  $effect(() => () => untrack(() => onactive)?.(false));
  $effect(() => {
    // Reading the completion is what makes this run on each settled answer.
    void surface.query;
    surface.applyCompletion(input);
  });
  $effect(() => {
    const element = content;
    if (!element) {
      measured = false;
      return;
    }
    // Sizing the sheet to its content turns a result arriving into a single
    // settling movement rather than a jump.
    const observer = new ResizeObserver(([entry]) => {
      // Border box, because the padding is part of what the sheet must be
      // tall enough to show; a content-box measurement leaves a scrollbar.
      contentHeight = entry!.borderBoxSize[0]!.blockSize;
      requestAnimationFrame(() => (measured = true));
    });
    observer.observe(element);
    return () => observer.disconnect();
  });

  function retry() {
    // Removing a focused retry button blurs the sheet and cancels its request.
    input?.focus();
    surface.retry();
  }

  function measure() {
    available = Math.max(
      160,
      Math.min(520, window.innerHeight - root.getBoundingClientRect().bottom - 32),
    );
  }

  function keydown(event: KeyboardEvent) {
    // See LauncherPanel: WebKit's committing keydown arrives after compositionend.
    if (surface.composing || event.isComposing || event.keyCode === 229) return;
    if (event.key === "Backspace" && surface.backspace()) {
      event.preventDefault();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      void surface.move(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Escape") {
      if (surface.dismiss()) event.preventDefault();
    } else if (event.key === "Enter") {
      event.preventDefault();
      surface.submit();
    }
  }

  onMount(() => {
    input?.focus();
    measure();
    window.addEventListener("resize", measure);
    const onVis = () => {
      docVisible = document.visibilityState === "visible";
    };
    const mTrans = window.matchMedia("(prefers-reduced-transparency: reduce)");
    const mMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    const onTrans = () => {
      reduceTransparency = mTrans.matches;
    };
    const onMotion = () => {
      reduceMotionSys = mMotion.matches;
    };
    document.addEventListener("visibilitychange", onVis);
    mTrans.addEventListener("change", onTrans);
    mMotion.addEventListener("change", onMotion);
    const stop = surface.mount();
    const unpark = input ? parkCaret(input, (value) => (parked = value)) : () => {};
    return () => {
      window.removeEventListener("resize", measure);
      document.removeEventListener("visibilitychange", onVis);
      mTrans.removeEventListener("change", onTrans);
      mMotion.removeEventListener("change", onMotion);
      unpark();
      stop();
    };
  });
</script>

<div
  bind:this={root}
  class="dock"
  data-shortcut={surface.activeShortcut?.id}
  data-active={active}
  data-open={visible}
  style:--available={`${available}px`}
  onfocusout={(event) => {
    if (event.relatedTarget instanceof Node && root.contains(event.relatedTarget)) return;
    surface.blurred();
  }}
>
  <div class="bar" data-glass-text>
    <SearchField
      size="page"
      label={surface.activeShortcut
        ? m.search_shortcut_label({ name: surface.activeShortcut.name })
        : m.search_web()}
      placeholder={m.search_web_short()}
      value={surface.query}
      bind:ref={input}
      oninput={surface.changed}
      onsubmit={() => surface.submit()}
      inputProps={{
        role: "combobox",
        "aria-controls": "newtab-search-results",
        "aria-describedby": visible && surface.empty ? "newtab-search-empty" : undefined,
        "aria-expanded": visible,
        "aria-autocomplete": "both",
        "aria-activedescendant":
          visible && surface.selectedIndex >= 0
            ? `newtab-search-results-option-${surface.selectedIndex}`
            : undefined,
        maxlength: 2048,
        spellcheck: false,
        autocapitalize: "off",
        autocorrect: "off",
        // Room for the clear control, which is placed over the field rather
        // than threaded through the shared primitive for one caller's sake.
        style: surface.query ? "padding-inline-end: 40px" : undefined,
        onkeydown: keydown,
        onfocus: () => {
          focused = true;
          measure();
          surface.focused();
        },
        onblur: () => (focused = false),
        oncompositionstart: surface.compositionStart,
        oncompositionend: (event) => surface.compositionEnd(event.currentTarget.value),
      }}
    >
      {#snippet lead()}<EngineMenu
          query={surface.query}
          awake={focused || parked || active}
          {loadMenu}
          {onsettings}
          onpick={picked}
        />{/snippet}
    </SearchField>
    {#if surface.query}
      <span class="clear">
        <IconButton
          icon={Cancel01Icon}
          label={m.panel_clear_search()}
          onclick={() => {
            surface.changed("");
            input?.focus();
          }}
        />
      </span>
    {/if}
  </div>

  {#if sheetPresence.rendered}
    <div
      class="sheet"
      data-hero-glass="true"
      data-measured={measured}
      data-closing={sheetPresence.closing || undefined}
      use:liquidGlassLens={{
        enabled: sheetSnellActive,
        intensity: glassIntensity,
        profile: "sheet",
        maxBezel: 18,
        debounceMs: 120,
      }}
      style:block-size={contentHeight ? `min(${contentHeight}px, var(--available))` : undefined}
    >
      <div class="scroll">
        <div class="content" bind:this={content}>
          {#if surface.failed || surface.error !== "none"}
            <div class="failure" role="alert">
              {surface.error === "too_long" ? m.panel_query_too_long() : m.panel_action_failed()}
              <button
                type="button"
                onpointerdown={(event) => event.preventDefault()}
                onclick={retry}
              >
                {m.panel_retry()}
              </button>
            </div>
          {/if}
          {#if surface.empty}
            <p class="empty" id="newtab-search-empty" role="status">
              {localFile ? m.newtab_local_file() : m.panel_no_results()}
            </p>
          {/if}
          <ResultList
            rows={surface.rows}
            selected={surface.selectedId}
            query={surface.answered}
            listId="newtab-search-results"
            busy={surface.pending}
            variant="launcher"
            bind:ref={list}
            onhover={surface.hover}
            onrun={surface.activate}
          />
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  /* The field fills the notch, centred in it with a little glass all round. */
  .dock {
    position: relative;
    display: flex;
    align-items: center;
    block-size: 100%;
    padding-block: 3px;
    text-align: start;
  }

  .bar {
    position: relative;
    inline-size: 100%;
  }

  /* The notch is the field's shape and material, so the field inside it is
     only its words. Set here rather than as a size of the shared field, which
     every page would pay for on behalf of this one. */
  .dock .bar :global(.ui-search[data-size]),
  .dock .bar :global(.ui-search[data-size]:hover),
  .dock .bar :global(.ui-search[data-size]:focus-within) {
    min-height: 44px;
    padding-inline: clamp(8px, 6%, 18px);
    gap: clamp(6px, 4%, 11px);
    border-radius: 0;
    background: transparent;
    box-shadow: none;
  }

  .dock .bar :global(.ui-search[data-size] > svg) {
    inline-size: 16px;
    block-size: 16px;
    color: var(--hero-glass-ink-muted);
    filter: var(--hero-glass-icon-shadow);
  }

  .dock .bar :global(.ui-search[data-size] input) {
    height: 44px;
    font-size: 15px;
    letter-spacing: -0.008em;
    color: var(--hero-glass-ink);
    text-shadow: var(--hero-glass-text-shadow);
  }

  .dock .bar :global(.ui-search[data-size] input::placeholder) {
    color: var(--hero-glass-ink-faint);
    text-shadow: var(--hero-glass-text-shadow);
  }

  .clear {
    position: absolute;
    inset-block: 0;
    inset-inline-end: 10px;
    display: flex;
    align-items: center;
    animation: clear-in var(--motion-fast) var(--ease-spring) backwards;
  }

  .clear :global(.icon-button) {
    color: var(--hero-glass-ink-muted);
    filter: var(--hero-glass-icon-shadow);
    transition:
      background-color var(--motion-instant) var(--ease-smooth),
      color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .clear :global(.icon-button:hover) {
    background: var(--hero-glass-row-active);
    color: var(--hero-glass-ink);
  }

  .clear :global(.icon-button:active) {
    scale: 0.92;
    transition-duration: var(--motion-instant);
  }

  @keyframes clear-in {
    from {
      opacity: 0;
      scale: 0.84;
    }
  }

  /* The results drop out of the floating glass search pill as a unified Clear
     Liquid Glass sheet: 60fps CSS glass while typing/resizing, upgraded with
     a debounced concave Snell edge lens once height settles. */
  .sheet {
    --row-radius: calc(var(--radius-panel) - 8px);
    --gap: 8px;

    position: absolute;
    isolation: isolate;
    inset-block-start: calc(100% + var(--gap));
    inset-inline: 0;
    z-index: 1;
    max-block-size: var(--available);
    overflow: hidden;
    border-radius: var(--radius-panel);
    background: var(--hero-glass-sheet-bg);
    backdrop-filter: var(--hero-glass-sheet-backdrop);
    box-shadow: var(--hero-glass-rim-shadow), var(--shadow-float);
    color: var(--hero-glass-ink);
    transform-origin: 50% 0;
    animation: sheet-in var(--motion-base) var(--ease-emphasized) backwards;
    will-change: transform;
  }

  .sheet[data-closing="true"] {
    pointer-events: none;
    animation: sheet-out var(--motion-fast) var(--ease-exit) forwards;
  }

  /* The height goes straight for each answer as it lands, longer or
     shorter, in one long settle that picks up from wherever it is when the
     next answer comes mid-way. */
  .sheet[data-measured="true"] {
    transition: block-size var(--motion-slow) var(--ease-emphasized);
  }

  /* Animate scale + translate on the glass shell and opacity only on the inner
     scroll wrapper so Chromium never disables backdrop-filter mid-animation. */
  @keyframes sheet-in {
    from {
      scale: 0.97;
      translate: 0 -6px;
    }
  }

  @keyframes sheet-out {
    to {
      scale: 0.97;
      translate: 0 -4px;
    }
  }

  @keyframes sheet-content-in {
    from {
      opacity: 0;
    }
  }

  .scroll {
    max-block-size: var(--available);
    overflow-y: auto;
    overscroll-behavior: contain;
    animation: sheet-content-in var(--motion-fast) var(--ease-out) backwards;
  }

  .sheet[data-closing="true"] .scroll {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  /* Padding lives on the measured element so the animated height accounts for
     it and keeps first/last row text comfortably inside the neutral Snell
     interior (beyond maxBezel 18px). */
  .content {
    padding: 10px 8px;
  }

  /* Scoped strictly inside .dock .sheet so shared ResultList/ResultRow in
     LauncherPanel remain untouched. */
  .dock .sheet :global(.launcher .glide) {
    background: var(--hero-glass-row-active);
    box-shadow: var(--hero-glass-row-active-rim);
  }

  .dock .sheet :global(.row) {
    color: var(--hero-glass-ink);
    text-shadow: var(--hero-glass-text-shadow);
  }

  .dock .sheet :global(.row .glyph) {
    color: var(--hero-glass-ink-muted);
    filter: var(--hero-glass-icon-shadow);
  }

  .dock .sheet :global(.row.selected .glyph) {
    color: var(--hero-glass-ink);
  }

  .dock .sheet :global(.row .title),
  .dock .sheet :global(.row mark),
  .dock .sheet :global(.row .answer) {
    color: var(--hero-glass-ink);
  }

  .dock .sheet :global(.row .detail),
  .dock .sheet :global(.row .expression) {
    color: var(--hero-glass-ink-muted);
  }

  .dock .sheet :global(.row .kind),
  .dock .sheet :global(.row .equals),
  .dock .sheet :global(.heading) {
    color: var(--hero-glass-ink-faint);
  }

  .dock .sheet :global(kbd) {
    background: var(--hero-glass-subcard-bg);
    color: var(--hero-glass-ink-muted);
    box-shadow: var(--hero-glass-row-active-rim);
  }

  .empty {
    margin: 0;
    padding: 22px 12px;
    color: var(--hero-glass-ink-muted);
    text-shadow: var(--hero-glass-text-shadow);
    font-size: 13px;
    text-align: center;
  }

  .failure {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 8px 10px;
    color: var(--color-danger);
    text-shadow: var(--hero-glass-text-shadow);
    font-size: 12px;
  }

  .failure button {
    padding: 5px 10px;
    border: 0;
    border-radius: var(--radius-inset);
    background: var(--hero-glass-subcard-bg);
    color: var(--hero-glass-ink);
    cursor: default;
  }

  @media (prefers-reduced-motion: reduce) {
    .clear,
    .sheet,
    .scroll {
      animation: none;
    }

    .sheet[data-measured="true"],
    .sheet[data-closing="true"] .scroll {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) :is(.clear, .sheet, .scroll) {
    animation: none;
  }

  :global(:root[data-reduce-motion="true"])
    :is(.sheet[data-measured="true"], .sheet[data-closing="true"] .scroll) {
    transition: none;
  }

  @media (forced-colors: active) {
    .sheet {
      border: 1px solid CanvasText;
      background: Canvas;
      color: CanvasText;
    }
  }
</style>
