<script lang="ts">
  import { onMount } from "svelte";
  import {
    AlertCircleIcon,
    ArrowUpRight01Icon,
    CheckmarkCircle02Icon,
    Download04Icon,
  } from "@hugeicons/core-free-icons";
  import { commands, type GithubUpdaterInfo } from "$shared/ipc/bindings";
  import { events, type UpdaterProgressPayload } from "$shared/ipc/native-events";
  import Badge from "$shared/ui/Badge";
  import Button from "$shared/ui/Button";
  import Icon from "$shared/ui/Icon";
  import SettingsGroup from "$shared/ui/SettingsGroup";
  import SettingsRow from "$shared/ui/SettingsRow";

  let info = $state<GithubUpdaterInfo | null>(null);
  let progress = $state<UpdaterProgressPayload | null>(null);
  let installing = $state(false);
  let installError = $state<string | null>(null);

  onMount(() => {
    let live = true;
    let unlisten: (() => void) | null = null;

    void commands
      .updaterGetInfo()
      .then((res) => {
        if (live && res) info = res;
      })
      .catch(() => {});

    void events.updaterProgress
      .listen((ev) => {
        if (live) progress = ev.payload;
      })
      .then((fn) => {
        if (live) unlisten = fn;
        else fn();
      })
      .catch(() => {});

    return () => {
      live = false;
      unlisten?.();
    };
  });

  function formatBytes(bytes: number): string {
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  function formatCheckedAt(ms: number | null | undefined): string {
    if (!ms) return "Never checked";
    try {
      return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    } catch {
      return "Just now";
    }
  }

  async function checkNow() {
    installError = null;
    progress = null;
    const res = await commands.updaterCheck().catch(() => null);
    if (res) info = res;
  }

  async function downloadNow() {
    installError = null;
    progress = { downloaded: 0, total: info?.release?.installerSize ?? 0, percent: 0 };
    const res = await commands.updaterDownload().catch(() => null);
    if (res) info = res;
    if (res?.phase !== "downloading") progress = null;
  }

  async function cancelDownload() {
    await commands.updaterCancelDownload().catch(() => false);
  }

  async function installAndRestart() {
    installing = true;
    installError = null;
    const res = await commands.updaterInstallAndRestart().catch((err) => ({
      status: "error" as const,
      error: String(err),
    }));
    if (res.status === "error") {
      installing = false;
      installError = res.error;
    }
  }

  let statusDescription = $derived.by(() => {
    if (!info) return "Check GitHub Releases for a newer personal build.";
    switch (info.phase) {
      case "checking":
        return `Checking ${info.repository}…`;
      case "upToDate":
        return `Up to date (v${info.currentVersion}) · Last checked ${formatCheckedAt(info.lastCheckedMs)}`;
      case "available":
        return `New release ${info.release?.tag ?? ""} is available (${formatBytes(info.release?.installerSize ?? 0)}).`;
      case "downloading":
        return progress
          ? `Downloading & verifying SHA-256… ${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)} (${progress.percent}%)`
          : "Downloading & verifying SHA-256…";
      case "verified":
        return `v${info.staged?.version ?? ""} is SHA-256 verified and ready to install. All tabs, settings, and passwords in AppData are preserved.`;
      case "installing":
        return "Launching silent installer and restarting Zephium…";
      case "error":
        return info.error ?? "Update check failed.";
      default:
        return `Current version v${info.currentVersion} · Last checked ${formatCheckedAt(info.lastCheckedMs)}`;
    }
  });
</script>

<SettingsGroup title="GitHub Releases Updater">
  <SettingsRow
    settingId="about.github-updates"
    title="Check for Updates"
    description={statusDescription}
  >
    <div class="gh-upd-actions">
      {#if info?.repository}
        <Badge tone="neutral">{info.repository}</Badge>
      {/if}
      {#if info?.phase === "downloading"}
        <Button size="compact" onclick={() => void cancelDownload()}>Cancel</Button>
      {:else if info?.phase === "verified"}
        <Button
          size="compact"
          variant="primary"
          pending={installing}
          onclick={() => void installAndRestart()}
        >
          Install & Restart Zephium
        </Button>
      {:else if info?.phase === "available"}
        <Button size="compact" variant="primary" onclick={() => void downloadNow()}>
          <Icon icon={Download04Icon} size={14} />Download & Verify (SHA-256)
        </Button>
      {:else}
        <Button size="compact" pending={info?.phase === "checking"} onclick={() => void checkNow()}>
          Check for Updates
        </Button>
      {/if}
    </div>
  </SettingsRow>

  {#if info?.phase === "downloading" && progress}
    <div class="gh-upd-panel">
      <div class="gh-upd-bar">
        <div class="gh-upd-bar-fill" style:width={`${progress.percent}%`}></div>
      </div>
    </div>
  {/if}

  {#if info?.phase === "verified" && info.staged}
    <div class="gh-upd-panel gh-upd-verified" role="status">
      <Icon icon={CheckmarkCircle02Icon} size={15} />
      <span>SHA-256 Verified</span>
      <code class="gh-upd-hash">{info.staged.sha256.slice(0, 16)}…</code>
    </div>
  {/if}

  {#if info?.release && (info.phase === "available" || info.phase === "downloading" || info.phase === "verified")}
    <div class="gh-upd-panel gh-upd-notes-wrap">
      <div class="gh-upd-notes-head">
        <strong>{info.release.tag}</strong>
        <button
          type="button"
          class="gh-upd-link"
          onclick={() =>
            void commands.browserOpenUrl(info!.release!.releaseUrl, true).catch(() => {})}
        >
          View on GitHub <Icon icon={ArrowUpRight01Icon} size={13} />
        </button>
      </div>
      {#if info.release.notes}
        <pre class="gh-upd-notes">{info.release.notes}</pre>
      {/if}
    </div>
  {/if}

  {#if info?.phase === "error" || installError}
    <div class="gh-upd-panel gh-upd-error" role="alert">
      <Icon icon={AlertCircleIcon} size={15} />
      <span>{installError ?? info?.error}</span>
    </div>
  {/if}
</SettingsGroup>

<style>
  .gh-upd-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gh-upd-panel {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 14px;
    border-top: 1px solid var(--color-border);
    font-size: 12px;
    color: var(--color-label-secondary);
  }

  .gh-upd-verified {
    flex-direction: row;
    align-items: center;
    gap: 8px;
    color: var(--color-success);
  }

  .gh-upd-hash {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--color-muted);
  }

  .gh-upd-error {
    flex-direction: row;
    align-items: center;
    gap: 8px;
    color: var(--color-danger);
  }

  .gh-upd-bar {
    height: 4px;
    border-radius: var(--radius-capsule);
    background: var(--color-track);
    overflow: hidden;
  }

  .gh-upd-bar-fill {
    height: 100%;
    background: var(--color-accent);
  }

  .gh-upd-notes-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    color: var(--color-text);
  }

  .gh-upd-link {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: 11px;
    cursor: pointer;
  }

  .gh-upd-link:hover {
    color: var(--color-text);
  }

  .gh-upd-notes {
    margin: 0;
    max-height: 140px;
    overflow-y: auto;
    white-space: pre-wrap;
    font-family: inherit;
    font-size: 12px;
    color: var(--color-muted);
  }
</style>
