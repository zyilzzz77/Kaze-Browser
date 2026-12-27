<script lang="ts">
  import { untrack } from "svelte";
  import { ArrowLeft02Icon, Clock01Icon } from "@hugeicons/core-free-icons";
  import type { HistoryRange } from "$shared/ipc/bindings";
  import { commands } from "$shared/ipc/bindings";
  import Button from "$shared/ui/Button";
  import EmptyState from "$shared/ui/EmptyState";
  import Icon from "$shared/ui/Icon";
  import IconButton from "$shared/ui/IconButton";
  import SearchField from "$shared/ui/SearchField";
  import Select from "$shared/ui/Select";
  import { surface as browser } from "$domain/surface";
  import { tabs } from "$domain/tabs";
  import * as m from "$shared/i18n/messages";
  import { historySession } from "../lib/history-session.svelte";
  import ClearHistory, { type Clearing } from "./ClearHistory.svelte";
  import HistoryList, { type OpenWhere } from "./HistoryList.svelte";

  let profile = $derived(tabs.profile()?.id ?? "unbound");
  let session = $state.raw(untrack(() => historySession(profile, "page")));
  let query = $state("");
  let clearing = $state<Clearing | null>(null);

  // Only the owning profile decides which session this is. Starting one reads
  // its own state, so a tracked body would restart the session on every change
  // it made — including the query the reader just typed.
  $effect(() => {
    const owner = profile;
    return untrack(() => {
      const current = historySession(owner, "page");
      clearing = null;
      session = current;
      void current.start(query);
      return () => current.stop();
    });
  });

  const ranges: { value: HistoryRange; label: string }[] = [
    { value: "everything", label: m.history_range_all() },
    { value: "hour", label: m.history_range_hour() },
    { value: "day", label: m.history_range_day() },
    { value: "week", label: m.history_range_week() },
  ];

  // Navigating in place returns from this page natively, so the row lands in
  // the tab the reader was already looking at. One opened behind leaves it.
  const open = (url: string, where: OpenWhere) =>
    where === "behind"
      ? commands.browserOpenUrlBehind(url)
      : commands.browserOpenUrl(url, where === "tab");

  // Clearing cannot be undone, so it is asked for in a dialog that says what
  // goes. It starts from the stretch of time the list shows.
  function confirm(asked: Clearing) {
    clearing = null;
    void (asked.kind === "time" ? session.clear(asked.range) : session.forgetSite(asked.site));
  }
</script>

<section class="library-shell">
  <header class="internal-toolbar">
    <IconButton
      icon={ArrowLeft02Icon}
      label={m.settings_back()}
      onclick={() => void browser.close()}
    /><span class="toolbar-current">{m.browser_history_title()}</span>
  </header>

  <div class="content">
    <div class="controls">
      <div class="bar">
        <SearchField
          label={m.history_search()}
          placeholder={m.history_search_long()}
          size="chrome"
          value={query}
          oninput={(value) => {
            query = value;
            session.search(value);
          }}
        />
        <Select
          label={m.history_range()}
          labelHidden
          options={ranges}
          value={session.range}
          onchange={(value) => session.scope(value as HistoryRange)}
        />
        <Button
          disabled={session.busy}
          onclick={() => (clearing = { kind: "time", range: session.range })}
        >
          {m.history_clear_open()}
        </Button>
      </div>
    </div>

    {#if session.error}
      <div class="empty">
        <EmptyState title={m.history_unavailable()} description={m.history_unavailable_help()}>
          {#snippet icon()}<Icon icon={Clock01Icon} size={28} />{/snippet}
          {#snippet action()}
            <Button onclick={() => session.retry()}>{m.surface_retry()}</Button>
          {/snippet}
        </EmptyState>
      </div>
    {:else if session.empty}
      <div class="empty">
        <EmptyState
          title={query.trim() ? m.history_no_matches() : m.browser_history_empty()}
          description={query.trim() ? m.history_no_matches_help() : m.history_empty_help()}
        >
          {#snippet icon()}<Icon icon={Clock01Icon} size={28} />{/snippet}
        </EmptyState>
      </div>
    {:else}
      <HistoryList
        {session}
        onopen={(url, where) => void open(url, where)}
        onforgetsite={(site) => (clearing = { kind: "site", site })}
      />
    {/if}
  </div>
</section>

<ClearHistory {clearing} {ranges} onconfirm={confirm} onclose={() => (clearing = null)} />

<style>
  /* The reading column, published for the list as well: the controls and the
     rows they act on have to sit on the same two edges, and the list makes its
     column out of the scroller's padding rather than a wrapper. */
  .content {
    --library-gutter: clamp(16px, 4vw, 48px);
    --library-column: 820px;

    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }

  .controls {
    flex: none;
    padding-inline: max(var(--library-gutter), calc((100% - var(--library-column)) / 2));

    /* The scroller below reserves a 12px gutter for its bar, so the bar over
       it has to give up the same 12px or the two columns sit 6px apart. */
    padding-inline-end: max(var(--library-gutter), calc((100% - var(--library-column)) / 2 + 12px));
  }

  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding-block: 4px 14px;
  }

  .bar :global(.ui-search) {
    flex: 1;
    min-width: 0;
  }

  .empty {
    padding-inline: var(--library-gutter);
  }
</style>
