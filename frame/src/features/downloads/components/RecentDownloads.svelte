<script lang="ts">
  import { onDestroy, tick, untrack, type Snippet } from "svelte";
  import {
    Cancel01Icon,
    Copy01Icon,
    FolderOpenIcon,
    PauseIcon,
    PlayIcon,
    Refresh01Icon,
    Tick02Icon,
  } from "@hugeicons/core-free-icons";
  import {
    commands,
    type DownloadCall,
    type DownloadIndicatorEntry,
    type DownloadIndicatorSnapshot,
    type DownloadView,
    type HandoffFile,
    type HandoffOutcome,
    type PrismJobAction,
  } from "$shared/ipc/bindings";
  import { events } from "$shared/ipc/native-events";
  import { preferences } from "$domain/preferences";
  import { filenameParts, formatDownloadBytes } from "$domain/downloads";
  import { tabs } from "$domain/tabs";
  import * as attention from "$session/attention.svelte";
  import { airspaceCut } from "$session/airspace.svelte";
  import { createPresence } from "$shared/lib/presence.svelte";
  import { copyFile, fileDrag } from "$session/file-handoff";
  import { formatLocale } from "$shared/lib/format-locale";
  import { smoothScroll } from "$shared/lib/smooth-scroll";
  import { ago } from "$shared/lib/ago";
  import IconButton from "$shared/ui/IconButton";
  import * as m from "$shared/i18n/messages";
  import DownloadTrouble from "./DownloadTrouble.svelte";
  import FileGlyph from "./FileGlyph.svelte";
  import Thumbnail from "./Thumbnail.svelte";
  import { downloadErrors, downloadReason } from "../lib/errors";
  import { prism, siteName } from "../lib/prism.svelte";
  import { errorText } from "../lib/prism-errors";
  import { downloadsMenu } from "../lib/menu.svelte";
  import { RECENT, recentItems, type RecentItem } from "../lib/recent";
  import {
    formatIndicatorMeta,
    indicatorPercent,
    NO_CANCELLING_IDS,
    pruneCancellingIds,
    withCancellingId,
    withoutCancellingId,
  } from "../lib/indicator-format";

  /** The Space's latest files under the toolbar's download button. It lies over
   *  the page, which native cuts free for it. It also tells the button what is
   *  on its way, and so is there from the window's start, closed. */
  let {
    profile,
    prompt,
    onviewall,
    onsettings,
  }: {
    profile: string;
    prompt?: Snippet;
    onviewall?: () => void;
    onsettings?: () => void;
  } = $props();

  const WIDTH = 348;
  const TALLEST = 440;
  /** How often what is on its way is read: while watched, and otherwise. */
  const WATCHED_MS = 220;
  const GLANCED_MS = 600;
  /** How long the button says that everything has arrived. */
  const DONE_MS = 1500;
  const PROMPT_RADIUS = 18;

  const showPercentage = $derived(
    preferences.value("download-indicator.show-percentage") !== "false",
  );
  const showSpeed = $derived(preferences.value("download-indicator.show-speed") !== "false");

  let snapshot = $state.raw<DownloadIndicatorSnapshot | null>(null);
  let readAt = $state(0);
  let history = $state.raw<DownloadView[]>([]);
  let cancellingIds = $state.raw<ReadonlySet<string>>(NO_CANCELLING_IDS);
  let busy = $state(false);

  // --- What is on its way: told by events, and read again while it moves.
  let disposed = false;
  let generation = 0;
  let refreshing = false;
  let refreshAgain = false;

  async function refresh() {
    if (disposed) return;
    if (refreshing) {
      refreshAgain = true;
      return;
    }
    refreshing = true;
    const started = generation;
    try {
      const response = await commands.downloadCall(profile, { kind: "indicator" });
      if (disposed || started !== generation || response.kind !== "indicator") return;
      notice(snapshot, response.snapshot);
      snapshot = response.snapshot;
      readAt = Date.now();
      cancellingIds = pruneCancellingIds(cancellingIds, response.snapshot.entries);
    } catch {
      // Keep the last reading; the next event or turn tries again.
    } finally {
      refreshing = false;
      // Also when the profile changed meanwhile: that is what asked again.
      if (refreshAgain && !disposed) {
        refreshAgain = false;
        void refresh();
      }
    }
  }

  /** What earlier runs of the browser downloaded, which only an open list needs. */
  async function readHistory() {
    const started = generation;
    try {
      const response = await commands.downloadCall(profile, {
        kind: "list",
        before: null,
        limit: RECENT,
      });
      if (!disposed && started === generation && response.kind === "page")
        history = response.entries;
    } catch {
      // What this run saw is still listed.
    }
  }

  let active = $derived(snapshot?.active_count ?? 0);
  $effect(() => {
    if (snapshot?.phase !== "downloading") return;
    const timer = setInterval(() => void refresh(), downloadsMenu.open ? WATCHED_MS : GLANCED_MS);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const current = profile;
    generation++;
    let stops: (() => void)[] = [];
    let over = false;
    const listen = (subscribed: Promise<() => void>) =>
      void subscribed.then(
        (stop) => (over ? stop() : void stops.push(stop)),
        () => {},
      );
    // The download manager's files are in the same list.
    listen(events.prismJobChanged.listen(() => void refresh()));
    listen(
      events.downloadsChanged.listen(({ payload }) => {
        if (payload.profile !== current) return;
        void refresh();
        if (downloadsMenu.open) void readHistory();
      }),
    );
    void refresh();
    return () => {
      over = true;
      for (const stop of stops) stop();
      stops = [];
      generation++;
      snapshot = null;
      history = [];
      cancellingIds = NO_CANCELLING_IDS;
      untrack(forget);
    };
  });

  // --- What the button says of it.
  let done = $state(false);
  let failed = $state(false);
  let doneTimer: ReturnType<typeof setTimeout> | undefined;

  function forget() {
    clearTimeout(doneTimer);
    done = false;
    failed = false;
    downloadsMenu.close();
  }

  /** Only an end seen from its start is news, not one read as the window opens. */
  function notice(before: DownloadIndicatorSnapshot | null, now: DownloadIndicatorSnapshot) {
    if (!before) return;
    const known = new Map(before.entries.map((entry) => [entry.id, entry.state]));
    const news = now.entries.filter(
      (entry) => entry.settled_ago_ms !== null && known.get(entry.id) !== entry.state,
    );
    if (news.some((entry) => entry.state === "failed") && !downloadsMenu.open) failed = true;
    clearTimeout(doneTimer);
    done = now.active_count === 0 && (done || news.some((entry) => entry.state === "completed"));
    if (done) doneTimer = setTimeout(() => (done = false), DONE_MS);
  }

  $effect(() => {
    const running = snapshot?.entries.filter((entry) => entry.settled_ago_ms === null) ?? [];
    downloadsMenu.report({
      count: active,
      percent: indicatorPercent(snapshot?.percent),
      still:
        running.length > 0 &&
        running.every((entry) => entry.state !== "starting" && entry.state !== "downloading"),
      done,
      attention: failed || running.some((entry) => entry.state === "held"),
    });
  });

  // --- The panel.
  let panel = $state<HTMLElement>();
  let anchorRect = $state.raw<DOMRect | null>(null);
  let viewport = $state.raw({ width: 0, height: 0 });
  let now = $state(0);
  /** The list stays while a file of it is on its way out. */
  let handing = $state(false);
  let copiedId = $state<string | null>(null);
  /** What a file would not do, said in its own row. */
  let trouble = $state.raw<{ id: string; text: string } | null>(null);

  function place() {
    const anchor = downloadsMenu.anchor;
    if (!anchor?.isConnected) return downloadsMenu.close();
    anchorRect = anchor.getBoundingClientRect();
    viewport = { width: window.innerWidth, height: window.innerHeight };
  }

  $effect(() => {
    if (!downloadsMenu.open) return;
    untrack(() => {
      place();
      now = Date.now();
      failed = false;
      trouble = null;
      void refresh();
      void prism.load();
      void readHistory();
    });
    void tick().then(() => panel?.focus({ preventScroll: true }));
    // A hidden column stays out while its button's list is open.
    return attention.hold();
  });
  // The button of the other layout is another button.
  $effect(() => {
    void preferences.value("ui.tab-layout");
    untrack(() => downloadsMenu.close());
  });

  let position = $derived.by(() => {
    const width = Math.min(WIDTH, Math.max(240, viewport.width - 16));
    const right = anchorRect?.right ?? viewport.width - 12;
    const left = Math.max(8, Math.min(right - width, viewport.width - width - 8));
    const top = Math.max(8, (anchorRect?.bottom ?? 84) + 6);
    const height = Math.max(180, Math.min(TALLEST, viewport.height - top - 12));
    return { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` };
  });
  // Until the download manager's list is the shown Space's own, it is another's.
  let jobs = $derived(
    !prism.failed() && prism.spaceId() === tabs.activeSpaceId() ? prism.jobs() : [],
  );
  let items = $derived(downloadsMenu.open ? recentItems(snapshot, readAt, history, jobs) : []);

  function keydown(event: KeyboardEvent) {
    if (!downloadsMenu.open || event.key !== "Escape" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    const button = downloadsMenu.anchor;
    downloadsMenu.close();
    button?.focus();
  }
  function pressed(event: PointerEvent) {
    if (!downloadsMenu.open || !(event.target instanceof Element)) return;
    if (event.target.closest(".recent-downloads, .downloads-menu-trigger")) return;
    downloadsMenu.close();
  }
  /** A press on the page takes the keyboard from the chrome; a drag out of the
   *  list does too, and is not a leaving. */
  function blurred() {
    if (!handing) downloadsMenu.close();
  }
  function leaveFor(where: (() => void) | undefined) {
    downloadsMenu.close();
    where?.();
  }

  // --- What a row does.
  type RowAction = "pause" | "resume" | "cancel" | "open" | "reveal";
  const PRISM_ACTIONS: Record<RowAction, PrismJobAction> = {
    pause: "pause",
    resume: "resume",
    cancel: "cancel",
    open: "open_file",
    reveal: "show_in_folder",
  };

  async function ask(id: string, call: DownloadCall) {
    if (busy) return;
    busy = true;
    trouble = null;
    if (call.kind === "cancel") cancellingIds = withCancellingId(cancellingIds, id);
    const release = () => (cancellingIds = withoutCancellingId(cancellingIds, id));
    try {
      const response = await commands.downloadCall(profile, call);
      if (response.kind === "error") {
        release();
        trouble = { id, text: downloadErrors[response.error]() };
      }
      await refresh();
    } catch {
      release();
    } finally {
      busy = false;
    }
  }

  /** Asked of whoever downloads the file. */
  async function act(entry: DownloadIndicatorEntry, action: RowAction) {
    if (entry.source === "browser") return ask(entry.id, { kind: action, id: entry.id });
    if (busy) return;
    busy = true;
    trouble = null;
    try {
      const taken = await commands.prismDownloadAction({
        space_id: null,
        id: entry.id,
        action: PRISM_ACTIONS[action],
      });
      if (!taken && (action === "open" || action === "reveal"))
        trouble = { id: entry.id, text: m.file_missing() };
      await refresh();
    } catch {
      // The next event or reading shows what became of it.
    } finally {
      busy = false;
    }
  }

  const fileOf = (entry: DownloadIndicatorEntry): HandoffFile | null =>
    !entry.can_hand_over
      ? null
      : entry.source === "prism"
        ? { kind: "prism", space_id: null, id: entry.id }
        : { kind: "download", profile, id: entry.id };

  function handedOver(id: string, outcome: HandoffOutcome) {
    handing = false;
    if (outcome === "missing") trouble = { id, text: m.file_missing() };
    else if (outcome === "failed") trouble = { id, text: m.file_handoff_failed() };
  }
  async function copy(entry: DownloadIndicatorEntry) {
    const file = fileOf(entry);
    if (!file) return;
    trouble = null;
    const outcome = await copyFile(file);
    if (outcome !== "copied") return handedOver(entry.id, outcome);
    copiedId = entry.id;
    setTimeout(() => {
      if (copiedId === entry.id) copiedId = null;
    }, DONE_MS);
  }

  const size = (entry: DownloadIndicatorEntry) => formatDownloadBytes(String(entry.received ?? 0));
  function line({ entry, at, reason }: RecentItem): string {
    if (trouble?.id === entry.id) return trouble.text;
    if (cancellingIds.has(entry.id)) return m.download_cancelling();
    switch (entry.state) {
      case "completed":
        return [
          entry.site ? siteName(entry.site) : m.download_indicator_saved(),
          size(entry),
          at === null ? null : ago(at, now, formatLocale()),
        ]
          .filter(Boolean)
          .join(" · ");
      case "failed":
        return errorText(entry.error) ?? (reason ? downloadReason(reason) : m.download_failed());
      case "cancelled":
        return m.download_cancelled();
      default:
        return formatIndicatorMeta({
          state: entry.state,
          percent: entry.percent,
          receivedBytes: Number(entry.received ?? 0),
          receivedText: size(entry),
          speedBps: Number(entry.speed_bps ?? 0),
          speedText: entry.speed_text,
          showPercentage,
          showSpeed,
          labels: {
            starting: m.download_indicator_starting(),
            waiting: m.download_indicator_waiting(),
            held: m.download_held(),
            paused: m.download_indicator_paused(),
          },
        });
    }
  }
  const moving = (entry: DownloadIndicatorEntry) =>
    entry.state === "starting" || entry.state === "downloading" || entry.state === "paused";

  // --- The card that asks about a site's download is over the page too.
  let promptHost = $state<HTMLElement>();
  $effect(() => {
    const host = promptHost;
    if (!host) return;
    let frame = 0;
    let last = "[]";
    const send = (rects: { x: number; y: number; width: number; height: number }[]) => {
      const next = rects.map((rect) => ({ ...rect, radius: PROMPT_RADIUS }));
      const key = JSON.stringify(next);
      if (key === last) return;
      last = key;
      void commands.downloadIndicatorRects(next).catch(() => {});
    };
    const measure = () => {
      frame = 0;
      const box = host.querySelector(".download-request")?.getBoundingClientRect();
      send(
        box && box.width > 0 && box.height > 0
          ? [{ x: box.left, y: box.top, width: box.width, height: box.height }]
          : [],
      );
    };
    const schedule = () => (frame ||= requestAnimationFrame(measure));
    const children = new MutationObserver(schedule);
    children.observe(host, { childList: true, subtree: true });
    window.addEventListener("resize", schedule);
    schedule();
    return () => {
      children.disconnect();
      window.removeEventListener("resize", schedule);
      cancelAnimationFrame(frame);
      send([]);
    };
  });

  onDestroy(() => {
    disposed = true;
    forget();
    downloadsMenu.report(null);
  });
  const downloadsPresence = createPresence(() => downloadsMenu.open && !!anchorRect);
</script>

<svelte:window
  onkeydowncapture={keydown}
  onpointerdowncapture={pressed}
  onblur={blurred}
  onresize={() => downloadsMenu.open && place()}
/>

{#if downloadsPresence.rendered}
  <div
    bind:this={panel}
    class="ui-menu recent-downloads"
    data-closing={downloadsPresence.closing || undefined}
    role="dialog"
    tabindex="-1"
    aria-label={m.download_recent_title()}
    data-airspace-key="recent-downloads"
    data-menu-material="opaque"
    style:left={position.left}
    style:top={position.top}
    style:width={position.width}
    style:max-height={position.height}
    use:airspaceCut={{ key: "recent-downloads", active: downloadsPresence.rendered, radius: 22 }}
  >
    <div class="content">
      <header>
        <h2>{m.download_recent_title()}</h2>
        {#if items.length > 0}<button
            type="button"
            class="quiet"
            onclick={() => leaveFor(onviewall)}
          >
            {m.download_show_all()}
          </button>{/if}
      </header>
      {#if items.length === 0}
        <div class="empty">
          <p>{m.download_recent_empty()}</p>
          <button type="button" class="quiet" onclick={() => leaveFor(onviewall)}>
            {m.prism_open_downloads()}
          </button>
        </div>
      {:else}
        <ul use:smoothScroll>
          {#each items as item (item.entry.id)}
            {@const { entry } = item}
            {@const { stem, extension } = filenameParts(entry.filename)}
            {@const cancelling = cancellingIds.has(entry.id)}
            {@const percent = indicatorPercent(entry.percent)}
            <li class="row" data-state={entry.state}>
              {#snippet face()}
                <span class="tile" aria-hidden="true">
                  {#snippet glyph()}<FileGlyph
                      filename={entry.filename}
                      alert={entry.state === "failed"}
                    />{/snippet}
                  {#if entry.thumbnail_url}<Thumbnail
                      url={entry.thumbnail_url}
                      fallback={glyph}
                    />{:else}{@render glyph()}{/if}
                </span>
                <span class="copy">
                  <!-- What kind of file a click opens is never cut off with a long name. -->
                  <span class="name"><span class="stem">{stem}</span>{extension}</span>
                  {#if entry.state === "held" && trouble?.id !== entry.id}<span class="ask">
                      {m.download_held_ask({ name: entry.filename })}
                    </span>{:else}<span
                      class="line"
                      data-trouble={trouble?.id === entry.id || undefined}
                    >
                      {line(item)}
                    </span>{/if}
                  {#if moving(entry) && !cancelling}<span
                      class="track"
                      role="progressbar"
                      aria-label={m.download_progress({ name: entry.filename })}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={percent ?? undefined}
                      data-unknown={(percent === null && entry.state !== "paused") || undefined}
                    >
                      <i style:transform={`scaleX(${(percent ?? 0) / 100})`}></i>
                    </span>{/if}
                </span>
              {/snippet}
              {#if entry.can_open}<button
                  type="button"
                  class="body"
                  aria-label={m.download_open_named({ name: entry.filename })}
                  title={entry.filename}
                  use:fileDrag={{
                    file: fileOf(entry),
                    onstart: () => (handing = true),
                    onend: (outcome) => handedOver(entry.id, outcome),
                  }}
                  onclick={() => void act(entry, "open")}
                >
                  {@render face()}
                </button>{:else}<div class="body" title={entry.filename}>{@render face()}</div>{/if}
              {#if entry.state === "held"}<span class="decision">
                  <button
                    type="button"
                    class="answer"
                    aria-label={m.download_discard_named({ name: entry.filename })}
                    disabled={busy}
                    onclick={() => void ask(entry.id, { kind: "discard", id: entry.id })}
                  >
                    {m.download_discard_file()}
                  </button>
                  <button
                    type="button"
                    class="answer keep"
                    aria-label={m.download_keep_named({ name: entry.filename })}
                    disabled={busy}
                    onclick={() => void ask(entry.id, { kind: "keep", id: entry.id })}
                  >
                    {m.download_keep()}
                  </button>
                </span>{:else}<span class="actions" data-resting={entry.can_open || undefined}>
                  {#if entry.can_pause}<IconButton
                      icon={PauseIcon}
                      label={m.download_pause()}
                      size={14}
                      buttonSize={26}
                      disabled={busy || cancelling}
                      onclick={() => void act(entry, "pause")}
                    />{/if}
                  {#if entry.can_resume}<IconButton
                      icon={PlayIcon}
                      label={m.download_resume_paused()}
                      size={14}
                      buttonSize={26}
                      disabled={busy || cancelling}
                      onclick={() => void act(entry, "resume")}
                    />{/if}
                  {#if entry.can_retry}<IconButton
                      icon={Refresh01Icon}
                      label={m.prism_action_retry({ name: entry.filename })}
                      size={14}
                      buttonSize={26}
                      disabled={busy}
                      onclick={() => void act(entry, "resume")}
                    />{/if}
                  {#if entry.can_cancel}<IconButton
                      icon={Cancel01Icon}
                      label={m.download_cancel()}
                      size={14}
                      buttonSize={26}
                      disabled={busy || cancelling}
                      onclick={() => void act(entry, "cancel")}
                    />{/if}
                  {#if entry.can_hand_over}<IconButton
                      icon={copiedId === entry.id ? Tick02Icon : Copy01Icon}
                      label={m.file_copy_named({ name: entry.filename })}
                      size={14}
                      buttonSize={26}
                      onclick={() => void copy(entry)}
                    />{/if}
                  {#if entry.can_reveal}<IconButton
                      icon={FolderOpenIcon}
                      label={m.download_reveal()}
                      size={14}
                      buttonSize={26}
                      disabled={busy}
                      onclick={() => void act(entry, "reveal")}
                    />{/if}
                </span>{/if}
              {#if entry.state === "failed" && (entry.error || entry.error_detail)}<div class="why">
                  <DownloadTrouble
                    error={entry.error}
                    detail={entry.error_detail}
                    help={entry.error_help}
                    site={entry.site}
                    onsettings={onsettings && (() => leaveFor(onsettings))}
                  />
                </div>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </div>
{/if}
{#if prompt}
  <div class="prompt-host" bind:this={promptHost}>{@render prompt()}</div>
{/if}

<style>
  /* It floats over the page, and the window is cut to it: solid and still at
     its own size from the first frame, while what it holds comes in. */
  .recent-downloads {
    position: fixed;
    z-index: 60;
    display: flex;
    flex-direction: column;
    min-width: 0;
    max-width: calc(100vw - 16px);
    box-sizing: border-box;
    padding: 10px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-menu);
    background: var(--color-float);
    outline: none;
    transform-origin: top right;
    animation: recent-pop-in var(--motion-base) var(--ease-emphasized);
  }

  .recent-downloads[data-closing="true"] {
    pointer-events: none;
    animation: recent-pop-out var(--motion-fast) var(--ease-exit) forwards;
  }

  .content {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
    animation: recent-in var(--motion-base) var(--ease-emphasized);
  }

  .recent-downloads[data-closing="true"] .content {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  @keyframes recent-pop-in {
    from {
      scale: 0.97;
      translate: 0 -6px;
    }
  }

  @keyframes recent-pop-out {
    to {
      scale: 0.97;
      translate: 0 -4px;
    }
  }

  @keyframes recent-in {
    from {
      opacity: 0;
      translate: 0 6px;
    }
  }

  header {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    min-height: 26px;
    padding-inline: 6px 0;
  }

  h2 {
    margin: 0;
    color: var(--color-text);
    font-size: 12.5px;
    font-weight: 600;
  }

  .quiet {
    padding: 4px 8px;
    border: 0;
    border-radius: var(--radius-row);
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: 11.5px;
    cursor: default;
  }

  .quiet:hover {
    background: var(--row-hover);
    color: var(--color-text);
  }

  .empty {
    display: grid;
    gap: 6px;
    justify-items: center;
    padding: 18px 8px 14px;
  }

  .empty p {
    margin: 0;
    color: var(--color-muted);
    font-size: 12px;
  }

  ul {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 1px;
    min-height: 0;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    list-style: none;
  }

  .row {
    position: relative;
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    border-radius: var(--radius-row);
  }

  .row:hover,
  .row:focus-within {
    background: var(--row-hover);
  }

  .body {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 10px;
    min-width: 0;
    padding: 6px 8px 6px 6px;
    border: 0;
    border-radius: inherit;
    background: none;
    color: inherit;
    font: inherit;
    text-align: start;
    cursor: default;
  }

  .body:global([data-dragging]) {
    opacity: 0.6;
  }

  .tile {
    display: grid;
    flex: none;
    place-items: center;
    width: 32px;
    height: 32px;
    overflow: hidden;
    border-radius: var(--radius-control-compact);
  }

  .copy {
    display: grid;
    flex: 1;
    gap: 2px;
    min-width: 0;
  }

  .stem,
  .line {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .name {
    display: flex;
    min-width: 0;
    white-space: nowrap;
    color: var(--color-text);
    font-size: 12.5px;
    line-height: 16px;
  }

  .line,
  .ask {
    color: var(--color-muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
    line-height: 14px;
  }

  .ask,
  .line[data-trouble] {
    white-space: normal;
    overflow-wrap: anywhere;
  }

  .track {
    display: block;
    height: 2px;
    margin-block-start: 3px;
    overflow: hidden;
    border-radius: 1px;
    background: var(--color-fill-strong);
  }

  .track i {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--color-label-secondary);
    transform-origin: left center;
    transition: transform var(--motion-base) var(--ease-smooth);
  }

  .track:dir(rtl) i {
    transform-origin: right center;
  }

  .track[data-unknown] i {
    display: none;
  }

  .actions {
    display: flex;
    flex: none;
    align-items: center;
    padding-inline-end: 4px;
  }

  /* A finished file's extras lie over the end of its row and take no room from
     its name until they are wanted. */
  .actions[data-resting] {
    position: absolute;
    inset-block: 0;
    inset-inline-end: 0;
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-out);
  }

  .row:is(:hover, :focus-within) .actions[data-resting] {
    opacity: 1;
  }

  .row:is(:hover, :focus-within):has(.actions[data-resting]) .copy {
    margin-inline-end: 54px;
  }

  .decision {
    display: flex;
    flex-basis: 100%;
    gap: 6px;
    justify-content: flex-end;
    padding: 0 8px 8px;
  }

  .answer {
    min-height: 26px;
    padding: 0 12px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-capsule);
    background: transparent;
    color: var(--color-text);
    font: inherit;
    font-size: 12px;
    font-weight: 550;
    cursor: default;
  }

  .answer.keep {
    border-color: transparent;
    background: var(--color-control);
    color: var(--color-on-control);
  }

  .answer:disabled {
    opacity: 0.5;
  }

  .why {
    flex-basis: 100%;
    min-width: 0;
    padding: 0 6px 6px;
  }

  .quiet:focus-visible,
  .body:focus-visible,
  .answer:focus-visible {
    outline: 2px solid var(--color-ring);
    outline-offset: -2px;
  }

  .answer:hover:not(:disabled) {
    background: var(--row-hover);
  }

  .answer.keep:hover:not(:disabled) {
    background: var(--color-control-hover);
  }

  .prompt-host {
    display: contents;
  }

  @media (prefers-reduced-motion: reduce) {
    .content {
      animation: none;
    }

    .track i,
    .actions[data-resting] {
      transition: none;
    }
  }

  :global(:root[data-reduce-motion="true"]) .content {
    animation: none;
  }

  :global(:root[data-reduce-motion="true"]) :is(.track i, .actions[data-resting]) {
    transition: none;
  }
</style>
