<script lang="ts">
  import { onMount } from "svelte";
  import {
    AlertCircleIcon,
    ArrowUpRight01Icon,
    Folder01Icon,
    SquareLock02Icon,
  } from "@hugeicons/core-free-icons";
  import * as notices from "$session/notice.svelte";
  import * as m from "$shared/i18n/messages";
  import {
    commands,
    type CloudCategory,
    type CloudImportReport,
    type CloudProblem,
    type CloudSyncStatus,
  } from "$shared/ipc/bindings";
  import { events } from "$shared/ipc/native-events";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import Checkbox from "$shared/ui/Checkbox";
  import Icon from "$shared/ui/Icon";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";
  import Switch from "$shared/ui/Switch";
  import { backedUp, categories, problemText, progressText, savedAt } from "../../lib/cloud-sync";
  import DriveLogo from "../cloud/DriveLogo.svelte";

  // Neither dialog is part of looking at the page.
  const loadImport = () => import("../cloud/CloudImport.svelte");
  const loadPassphrase = () => import("../cloud/CloudPassphrase.svelte");

  /** How long a finished backup says so. */
  const DONE_MS = 4000;

  let status = $state.raw<CloudSyncStatus | null>(null);
  let loaded = $state(false);
  let problem = $state<CloudProblem | null>(null);
  let connecting = $state(false);
  let exporting = $state(false);
  let done = $state(false);
  let doneTimer: ReturnType<typeof setTimeout> | undefined;
  let importing = $state(false);
  /** Whether a backup waits for the passphrase being asked. */
  let asking = $state<"backup" | "set" | null>(null);
  let missing = $state.raw<string[]>([]);

  let signingIn = $derived(connecting || status?.phase === "signing_in");
  let working = $derived(status !== null && !["idle", "signing_in"].includes(status.phase));
  let busy = $derived(working || exporting);
  let progress = $derived(status ? progressText(status) : null);
  // What was just asked says more than what went wrong before.
  let shownProblem = $derived(problem ?? (busy ? null : (status?.problem ?? null)));
  let waiting = $derived(
    status !== null &&
      !status.has_passphrase &&
      status.categories.some((one) => one.category === "passwords" && one.enabled && one.items > 0),
  );

  async function refresh() {
    try {
      status = await commands.cloudSyncStatus();
    } catch {
      problem = "failed";
    } finally {
      loaded = true;
    }
  }

  onMount(() => {
    let gone = false;
    let stop: (() => void) | undefined;
    void events.cloudSyncChanged
      .listen((event) => (status = event.payload.status))
      .then((unlisten) => {
        if (gone) unlisten();
        else stop = unlisten;
      });
    void refresh();
    return () => {
      gone = true;
      stop?.();
      clearTimeout(doneTimer);
    };
  });

  /** Runs one command and keeps what it says went wrong. */
  async function run(
    work: () => Promise<{ status: "ok" } | { status: "error"; error: CloudProblem }>,
  ): Promise<boolean> {
    problem = null;
    try {
      const answer = await work();
      if (answer.status === "ok") return true;
      // Stopping is no failure, and a choice has its own banner.
      if (answer.error !== "cancelled" && answer.error !== "held") problem = answer.error;
    } catch {
      problem = "failed";
    }
    return false;
  }

  async function connect() {
    if (signingIn) return;
    connecting = true;
    await run(() => commands.cloudSyncConnect());
    connecting = false;
    await refresh();
  }

  async function disconnect() {
    await run(() => commands.cloudSyncDisconnect());
    missing = [];
    await refresh();
  }

  async function backUp(overwrite = false) {
    if (!status || busy) return;
    clearTimeout(doneTimer);
    done = false;
    exporting = true;
    const chosen = backedUp(status);
    const finished = await run(() => commands.cloudSyncExport(chosen, overwrite));
    await refresh();
    exporting = false;
    if (!finished) return;
    done = true;
    doneTimer = setTimeout(() => (done = false), DONE_MS);
  }

  /** The first backup with logins needs something to seal them with. */
  function exportNow() {
    if (waiting) asking = "backup";
    else void backUp();
  }

  async function passphraseSet() {
    const backup = asking === "backup";
    asking = null;
    await refresh();
    if (backup) void backUp();
  }

  function skipPassphrase() {
    asking = null;
    void backUp();
  }

  function restored(report: CloudImportReport) {
    importing = false;
    missing = report.extensions;
    const items = report.changed.reduce((sum, one) => sum + one.items, 0);
    notices.show(m.cloud_import_done({ count: items }), "data");
    void refresh();
  }

  async function choose(auto: boolean, category?: CloudCategory, on = true) {
    if (!status) return;
    const chosen = status.categories
      .filter((one) => (one.category === category ? on : one.enabled))
      .map((one) => one.category);
    await run(() => commands.cloudSyncSetPreferences(auto, chosen));
    await refresh();
  }

  async function openFolder() {
    if (!(await commands.cloudSyncOpenDriveFolder().catch(() => false))) problem = "failed";
  }
</script>

<svelte:window onfocus={() => void refresh()} />

<div class="cloud-page" data-setting="cloud.root">
  <section class="hero" aria-labelledby="cloud-title">
    <DriveLogo />
    {#if status?.connected}
      <div class="who">
        <h2 id="cloud-title">{status.name || status.email}</h2>
        {#if status.name}<p>{status.email}</p>{/if}
      </div>
      <div class="acts">
        <Badge tone={status.expired ? "warning" : "success"} dot>
          {status.expired ? m.cloud_expired() : m.cloud_connected()}
        </Badge>
        {#if status.expired}
          <Button variant="primary" pending={signingIn} onclick={() => void connect()}>
            {m.cloud_sign_in_again()}
          </Button>
        {/if}
        <Button variant="ghost" disabled={busy} onclick={() => void disconnect()}>
          {m.cloud_disconnect()}
        </Button>
      </div>
      <dl class="facts">
        <div>
          <dt>{m.cloud_last_synced()}</dt>
          <dd>{status.saved_at ? savedAt(status.saved_at) : m.cloud_never()}</dd>
        </div>
        <div>
          <dt class="sr-only">{m.cloud_state()}</dt>
          <dd>
            <Badge tone={status.changes ? "accent" : "neutral"} dot={status.changes}>
              {status.changes ? m.cloud_has_changes() : m.cloud_no_changes()}
            </Badge>
          </dd>
        </div>
      </dl>
      <div class="folder">
        <Icon icon={Folder01Icon} size={15} />
        <span title={status.folder}>{status.folder}</span>
        <Button
          variant="ghost"
          size="compact"
          disabled={!status.has_folder}
          onclick={() => void openFolder()}
        >
          {m.cloud_open_drive()}<Icon icon={ArrowUpRight01Icon} size={14} />
        </Button>
      </div>
    {:else}
      <div class="who">
        <h2 id="cloud-title">{m.cloud_heading()}</h2>
        {#if loaded && !status?.available}
          <p>{m.cloud_unavailable()}</p>
        {:else}
          <p>{m.cloud_privacy({ folder: status?.folder ?? "" })}</p>
        {/if}
      </div>
      <div class="connect">
        {#if signingIn}
          <span class="waiting" role="status">{m.cloud_waiting()}</span>
          <Button onclick={() => void commands.cloudSyncCancel()}>{m.cloud_cancel()}</Button>
        {:else}
          <Button variant="primary" disabled={!status?.available} onclick={() => void connect()}>
            <DriveLogo size={16} />{m.cloud_connect()}
          </Button>
        {/if}
      </div>
    {/if}
    {#if shownProblem}
      <p class="problem" role="alert">{problemText(shownProblem)}</p>
    {/if}
  </section>

  {#if status?.connected}
    {#if status.hold}
      {@const hold = status.hold}
      <section class="hold" role="alert">
        <Icon icon={AlertCircleIcon} size={18} />
        <div>
          {#if hold.kind === "found"}
            <h3>{m.cloud_hold_found()}</h3>
            <p>
              {m.cloud_hold_found_help({
                version: hold.version,
                device: hold.device || "–",
                when: savedAt(hold.saved_at),
              })}
            </p>
          {:else}
            <h3>{m.cloud_hold_emptied()}</h3>
            <p>
              {m.cloud_hold_emptied_help({
                what: hold.categories.map((one) => categories[one].title()).join(", "),
              })}
            </p>
          {/if}
          <div class="choices">
            <Button variant="primary" disabled={busy} onclick={() => (importing = true)}>
              {m.cloud_hold_import()}
            </Button>
            <Button disabled={busy} onclick={() => void backUp(true)}>
              {m.cloud_hold_overwrite()}
            </Button>
          </div>
        </div>
      </section>
    {/if}

    <SettingsGroup title={m.cloud_auto_group()}>
      <SettingsRow
        settingId="cloud.auto-backup"
        title={m.cloud_auto()}
        description={m.cloud_auto_help()}
      >
        <Switch
          label={m.cloud_auto()}
          labelHidden
          checked={status.auto_backup}
          onchange={(checked) => void choose(checked)}
        />
      </SettingsRow>
    </SettingsGroup>

    <SettingsGroup title={m.cloud_folders()} description={m.cloud_folders_help()}>
      <ul class="folders">
        {#each status.categories as one (one.category)}
          {@const about = categories[one.category]}
          <li class="vault-row">
            <Checkbox
              label={about.title()}
              labelHidden
              checked={one.enabled}
              disabled={busy}
              onchange={(checked) => void choose(status!.auto_backup, one.category, checked)}
            />
            <div class="what">
              <strong>{about.title()}</strong>
              <span>
                <code>{one.category}/</code>
                {#if about.note}<span>{about.note()}</span>{/if}
              </span>
            </div>
            {#if one.category === "passwords"}
              <Badge><Icon icon={SquareLock02Icon} size={12} />{m.cloud_sealed()}</Badge>
            {/if}
            <span class="changed" data-on={(one.enabled && one.changed) || undefined}>
              {#if one.enabled && one.changed}{m.cloud_changed()}{/if}
            </span>
            <span class="items">{one.items}</span>
          </li>
        {/each}
      </ul>
      {#if waiting}
        <div class="passphrase">
          <p>{m.cloud_passphrase_waiting()}</p>
          <Button size="compact" disabled={busy} onclick={() => (asking = "set")}>
            {m.cloud_passphrase_make()}
          </Button>
        </div>
      {:else if status.has_passphrase && !status.remembers_passphrase}
        <div class="passphrase"><p>{m.cloud_passphrase_until_close()}</p></div>
      {/if}
      <div class="bar">
        <span class="step" role="status">
          {#if progress}{progress}{:else if done}{m.cloud_done()}{/if}
        </span>
        <Button disabled={busy || status.expired} onclick={() => (importing = true)}>
          {m.cloud_import()}
        </Button>
        <Button
          variant="primary"
          pending={busy}
          disabled={status.expired || status.hold !== null}
          onclick={exportNow}
        >
          {m.cloud_export()}
        </Button>
      </div>
    </SettingsGroup>

    {#if missing.length > 0}
      <p class="missing" role="status">
        {m.cloud_extensions_missing({ names: missing.join(", ") })}
      </p>
    {/if}
  {/if}
</div>

{#if importing && status}
  {#await loadImport() then { default: CloudImport }}
    <CloudImport
      hasPassphrase={status.has_passphrase}
      {progress}
      onrestored={restored}
      onclose={() => (importing = false)}
    />
  {/await}
{/if}
{#if asking}
  {#await loadPassphrase() then { default: CloudPassphrase }}
    <CloudPassphrase
      onset={() => void passphraseSet()}
      onskip={asking === "backup" ? skipPassphrase : undefined}
      onclose={() => (asking = null)}
    />
  {/await}
{/if}

<style>
  .cloud-page {
    container-type: inline-size;
  }

  .hero {
    display: grid;
    grid-template-columns: 36px minmax(0, 1fr) auto;
    align-items: center;
    gap: 14px;
    margin-block-end: 34px;
    padding: 18px;
    border-radius: var(--radius-card);
    background: var(--color-surface);
    box-shadow: var(--shadow-card);
  }

  h2,
  h3,
  p {
    margin: 0;
  }

  h2 {
    color: var(--color-text);
    font-size: 15px;
    font-weight: 600;
    line-height: 20px;
    letter-spacing: -0.012em;
  }

  .who {
    min-width: 0;
  }

  .who p,
  .hold p,
  .passphrase p,
  .missing,
  .waiting,
  .step {
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 1.5;
  }

  .acts,
  .connect,
  .choices {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .facts,
  .folder,
  .hero > [role="alert"] {
    grid-column: 1 / -1;
  }

  .facts {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px 16px;
    margin: 0;
    padding-block-start: 14px;
    border-top: 1px solid var(--color-border);
    font-size: var(--text-label);
  }

  .facts > div {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  dt {
    color: var(--color-muted);
  }

  dd {
    margin: 0;
    color: var(--color-text);
    font-variant-numeric: tabular-nums;
  }

  .folder {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 4px 4px 4px 12px;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    color: var(--color-muted);
    font-size: var(--text-label);
  }

  .folder > span {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--color-text);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .problem {
    color: var(--color-danger);
    font-size: var(--text-label);
  }

  .hold {
    display: grid;
    grid-template-columns: 18px minmax(0, 1fr);
    gap: 12px;
    margin-block-end: 34px;
    padding: 16px 18px;
    border-radius: var(--radius-card);
    background: color-mix(in srgb, var(--color-warning) 12%, var(--color-surface));
    color: var(--color-warning);
    box-shadow: var(--shadow-card);
  }

  .hold > div {
    display: grid;
    gap: 4px;
  }

  h3 {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 600;
    line-height: 18px;
  }

  .choices {
    margin-block-start: 10px;
  }

  .folders {
    margin: 0;
    padding: 4px 0;
    list-style: none;
  }

  /* One set of tracks for every row, so their ends stand in columns. */
  .vault-row {
    position: relative;
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr) auto 72px 48px;
    align-items: center;
    column-gap: 12px;
    min-height: 52px;
    padding: 6px 18px 6px 16px;
    transition: background-color var(--motion-instant) var(--ease-smooth);
  }

  .vault-row:is(:hover, :focus-within) {
    background: var(--row-hover);
  }

  .vault-row + .vault-row::before {
    content: "";
    position: absolute;
    inset-inline: 44px 0;
    top: 0;
    height: 1px;
    background: var(--color-border);
  }

  .what {
    display: grid;
    min-width: 0;
  }

  .what strong {
    color: var(--color-text);
    font-size: var(--text-body);
    font-weight: 500;
    line-height: 18px;
  }

  .what > span {
    overflow: hidden;
    color: var(--color-muted);
    font-size: var(--text-label);
    line-height: 16px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  code {
    margin-inline-end: 6px;
    font-family: var(--font-mono);
  }

  .changed {
    display: flex;
    grid-column: 4;
    align-items: center;
    gap: 6px;
    color: var(--color-muted);
    font-size: var(--text-label);
  }

  .changed[data-on]::before {
    content: "";
    width: 6px;
    height: 6px;
    border-radius: var(--radius-capsule);
    background: var(--color-accent);
  }

  .items {
    grid-column: 5;
    color: var(--color-muted);
    font-size: var(--text-label);
    font-variant-numeric: tabular-nums;
    text-align: end;
  }

  .passphrase,
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 16px;
    border-top: 1px solid var(--color-border);
  }

  .passphrase p,
  .step {
    flex: 1;
    min-width: 0;
  }

  @container (width < 520px) {
    .hero {
      grid-template-columns: 36px minmax(0, 1fr);
    }

    .acts,
    .connect {
      grid-column: 1 / -1;
    }

    .bar {
      flex-wrap: wrap;
    }

    .step {
      flex-basis: 100%;
    }
  }
</style>
