<script lang="ts">
  import {
    AlertCircleIcon,
    ArrowUpRight01Icon,
    Cancel01Icon,
    Copy01Icon,
    Folder01Icon,
    LaptopIcon,
    Link01Icon,
    RefreshIcon,
    SentIcon,
    SmartPhone01Icon,
    Upload04Icon,
  } from "@hugeicons/core-free-icons";
  import { commands } from "$shared/ipc/bindings";
  import { airspaceCut } from "$session/airspace.svelte";
  import { createPresence } from "$shared/lib/presence.svelte";
  import Button from "$shared/ui/Button";
  import Icon from "$shared/ui/Icon";
  import IconButton from "$shared/ui/IconButton";
  import Switch from "$shared/ui/Switch";
  import { localSendChrome } from "../lib/chrome.svelte";

  let { activeTabUrl = null }: { activeTabUrl?: string | null } = $props();

  const WIDTH = 356;
  let showManualIp = $state(false);
  let showTextComposer = $state(false);
  const presence = createPresence(() => localSendChrome.open);
  let viewportWidth = $state(typeof window !== "undefined" ? window.innerWidth : 1280);
  let viewportHeight = $state(typeof window !== "undefined" ? window.innerHeight : 800);

  $effect(() => {
    const onResize = () => {
      viewportWidth = window.innerWidth;
      viewportHeight = window.innerHeight;
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  });

  let position = $derived.by(() => {
    const rect = localSendChrome.anchor;
    const width = Math.min(WIDTH, Math.max(280, viewportWidth - 16));
    const top = rect ? Math.round(rect.bottom + 6) : 44;
    const rawLeft = rect ? Math.round(rect.right - width) : viewportWidth - width - 12;
    const left = Math.max(8, Math.min(rawLeft, viewportWidth - width - 8));
    const maxHeight = Math.max(240, viewportHeight - top - 16);
    return {
      left: `${left}px`,
      top: `${top}px`,
      width: `${width}px`,
      maxHeight: `${maxHeight}px`,
    };
  });

  let shareableUrl = $derived(
    activeTabUrl && /^https?:\/\//i.test(activeTabUrl) ? activeTabUrl : null,
  );
  let totalQueuedBytes = $derived(
    localSendChrome.queuedFiles.reduce((sum, file) => sum + file.size, 0),
  );

  function formatBytes(bytes: number | null | undefined): string {
    const value = bytes ?? 0;
    if (value < 1024) return `${value} B`;
    if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
    if (value < 1024 * 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MB`;
    return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function onKeydown(event: KeyboardEvent) {
    if (!localSendChrome.open || localSendChrome.pickingFiles) return;
    if (event.key === "Escape") {
      event.preventDefault();
      localSendChrome.close();
    }
  }

  function onPointerDown(event: PointerEvent) {
    if (!localSendChrome.open || localSendChrome.pickingFiles) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target.closest(".localsend-popover, .localsend-trigger, .localsend-trigger-wrap")) return;
    localSendChrome.close();
  }

  function useCurrentTabUrl() {
    if (!shareableUrl) return;
    localSendChrome.textDraft = shareableUrl;
    showTextComposer = true;
  }

  async function copyText(text: string) {
    await navigator.clipboard.writeText(text).catch(() => {});
  }

  function openLink(url: string) {
    void commands.browserOpenUrl(url, true).catch(() => {});
  }
</script>

<svelte:window onkeydowncapture={onKeydown} onpointerdowncapture={onPointerDown} />

{#if presence.rendered}
  <div
    class="ui-menu localsend-popover"
    data-closing={presence.closing || undefined}
    role="dialog"
    aria-label="LocalSend"
    data-airspace-key="localsend-popover"
    data-menu-material="opaque"
    style:left={position.left}
    style:top={position.top}
    style:width={position.width}
    style:max-height={position.maxHeight}
    use:airspaceCut={{ key: "localsend-popover", active: presence.rendered, radius: 22 }}
  >
    <div class="ls-scroll">
      <header class="ls-header">
        <div class="ls-title-group">
          <h3 class="ls-title">LocalSend</h3>
          <p class="ls-sub">
            {localSendChrome.alias}
            {#if localSendChrome.lanIp && localSendChrome.port}
              · {localSendChrome.lanIp}:{localSendChrome.port}
            {:else}
              · Idle (0 MB)
            {/if}
          </p>
        </div>
        <div class="ls-header-actions">
          <IconButton
            icon={RefreshIcon}
            label="Scan nearby devices"
            size={14}
            buttonSize={26}
            onclick={() => void localSendChrome.scanAgain()}
          />
          <div class="ls-receive-toggle" title="Keep Receive Mode active when popover closes">
            <Switch
              label="Receive Mode"
              checked={localSendChrome.receiveMode}
              onchange={(checked) => void localSendChrome.setReceiveMode(checked)}
            />
          </div>
        </div>
      </header>

      {#if localSendChrome.incoming}
        {@const offer = localSendChrome.incoming}
        <section class="ls-card ls-incoming" role="alert">
          <div class="ls-incoming-head">
            <strong>{offer.senderAlias}</strong>
            <span>{offer.senderModel ?? offer.senderIp}</span>
          </div>
          {#if offer.isTextOnly && offer.textPreview}
            <p class="ls-preview">{offer.textPreview}</p>
          {:else}
            <p class="ls-meta">
              {offer.files.length} file{offer.files.length === 1 ? "" : "s"} · {formatBytes(
                offer.totalBytes,
              )}
            </p>
          {/if}
          <div class="ls-row-actions">
            <Button
              size="compact"
              variant="primary"
              onclick={() => void localSendChrome.respondIncoming(true)}
            >
              Accept
            </Button>
            <Button size="compact" onclick={() => void localSendChrome.respondIncoming(false)}>
              Decline
            </Button>
          </div>
        </section>
      {/if}

      <section class="ls-section">
        <div class="ls-pick-row">
          <Button size="compact" onclick={() => void localSendChrome.pickFiles()}>
            <Icon icon={Upload04Icon} size={14} />Choose Files
          </Button>
          {#if shareableUrl}
            <Button size="compact" variant="ghost" onclick={useCurrentTabUrl}>
              <Icon icon={Link01Icon} size={14} />Use Current Tab URL
            </Button>
          {:else}
            <Button
              size="compact"
              variant="ghost"
              onclick={() => (showTextComposer = !showTextComposer)}
            >
              <Icon icon={SentIcon} size={14} />Text / Link
            </Button>
          {/if}
        </div>

        {#if showTextComposer || localSendChrome.textDraft.length > 0}
          <textarea
            class="ls-textarea"
            rows="2"
            placeholder="Paste a link or short message to send..."
            bind:value={localSendChrome.textDraft}></textarea>
        {/if}

        {#if localSendChrome.queuedFiles.length > 0}
          <div class="ls-queue">
            <div class="ls-queue-head">
              <span>
                {localSendChrome.queuedFiles.length} file{localSendChrome.queuedFiles.length === 1
                  ? ""
                  : "s"} · {formatBytes(totalQueuedBytes)}
              </span>
              <button
                type="button"
                class="ls-link-btn"
                onclick={() => localSendChrome.clearQueue()}
              >
                Clear
              </button>
            </div>
            <ul class="ls-queue-list">
              {#each localSendChrome.queuedFiles as file (file.path)}
                <li class="ls-queue-item">
                  <span class="ls-queue-name" title={file.path}>{file.name}</span>
                  <span class="ls-queue-size">{formatBytes(file.size)}</span>
                  <IconButton
                    icon={Cancel01Icon}
                    label={`Remove ${file.name}`}
                    size={12}
                    buttonSize={20}
                    onclick={() => localSendChrome.removeQueuedFile(file.path)}
                  />
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      </section>

      {#if localSendChrome.progress}
        {@const p = localSendChrome.progress}
        <section class="ls-card">
          <div class="ls-progress-head">
            <span class="ls-queue-name">{p.fileName}</span>
            <span>{p.percent}% · {formatBytes(p.bytesPerSec)}/s</span>
          </div>
          <div class="ls-bar">
            <div class="ls-bar-fill" style:width={`${p.percent}%`}></div>
          </div>
          {#if p.direction === "send"}
            <div class="ls-row-actions">
              <Button size="compact" onclick={() => void localSendChrome.cancelTransfer()}>
                Cancel
              </Button>
            </div>
          {/if}
        </section>
      {/if}

      {#if localSendChrome.error}
        <div class="ls-feedback ls-error" role="alert">
          <Icon icon={AlertCircleIcon} size={14} />
          <span>{localSendChrome.error}</span>
        </div>
      {:else if localSendChrome.multicastWarning}
        <div class="ls-feedback" role="status">
          <Icon icon={AlertCircleIcon} size={14} />
          <span>{localSendChrome.multicastWarning}</span>
        </div>
      {:else if localSendChrome.notice}
        <div class="ls-feedback" role="status">
          <span>{localSendChrome.notice}</span>
        </div>
      {/if}

      {#if localSendChrome.needsPinPeer}
        <div class="ls-inline-form">
          <input
            type="password"
            class="ls-input"
            placeholder="Enter receiver PIN"
            bind:value={localSendChrome.pinInput}
          />
        </div>
      {/if}

      <section class="ls-section">
        <div class="ls-section-head">
          <h4>Nearby Devices</h4>
          {#if localSendChrome.scanning}
            <span class="ls-scanning">Scanning LAN…</span>
          {/if}
        </div>

        {#if localSendChrome.peers.length === 0}
          <p class="ls-empty">Open LocalSend on your phone on the same Wi-Fi network.</p>
        {:else}
          <ul class="ls-peers">
            {#each localSendChrome.peers as peer (peer.fingerprint)}
              <li class="ls-peer-row">
                <span class="ls-peer-icon">
                  <Icon
                    icon={peer.deviceType === "mobile" ? SmartPhone01Icon : LaptopIcon}
                    size={16}
                  />
                </span>
                <span class="ls-peer-info">
                  <strong>{peer.alias}</strong>
                  <small>{peer.deviceModel ?? peer.deviceType} · {peer.ip}</small>
                </span>
                <Button
                  size="compact"
                  variant="primary"
                  disabled={localSendChrome.sending}
                  onclick={() => void localSendChrome.sendToPeer(peer, shareableUrl)}
                >
                  Send
                </Button>
              </li>
            {/each}
          </ul>
        {/if}

        <div class="ls-manual-wrap">
          <button type="button" class="ls-link-btn" onclick={() => (showManualIp = !showManualIp)}>
            {showManualIp ? "Hide manual IP" : "Connect by IP"}
          </button>
          {#if showManualIp}
            <form
              class="ls-inline-form"
              onsubmit={(event) => {
                event.preventDefault();
                void localSendChrome.addManualPeer();
              }}
            >
              <input
                type="text"
                class="ls-input"
                placeholder="192.168.1.42 or 192.168.1.42:53317"
                bind:value={localSendChrome.manualIp}
              />
              <Button size="compact" type="submit">Add</Button>
            </form>
          {/if}
        </div>
      </section>

      {#if localSendChrome.received.length > 0}
        <section class="ls-section">
          <div class="ls-section-head">
            <h4>Received</h4>
            <button
              type="button"
              class="ls-link-btn"
              onclick={() => void localSendChrome.openReceivedFolder()}
            >
              <Icon icon={Folder01Icon} size={13} />Open Folder
            </button>
          </div>
          <ul class="ls-received">
            {#each localSendChrome.received.slice(0, 5) as item (item.id)}
              <li class="ls-received-row">
                <span class="ls-queue-name" title={item.textContent ?? item.fileName}>
                  {item.textContent ?? item.fileName}
                </span>
                {#if item.textContent}
                  <div class="ls-row-actions">
                    <IconButton
                      icon={Copy01Icon}
                      label="Copy text"
                      size={13}
                      buttonSize={22}
                      onclick={() => void copyText(item.textContent!)}
                    />
                    {#if /^https?:\/\//i.test(item.textContent)}
                      <IconButton
                        icon={ArrowUpRight01Icon}
                        label="Open link in tab"
                        size={13}
                        buttonSize={22}
                        onclick={() => openLink(item.textContent!)}
                      />
                    {/if}
                  </div>
                {:else if item.savedPath}
                  <Button
                    size="compact"
                    variant="ghost"
                    onclick={() => void localSendChrome.openReceivedFile(item.savedPath!)}
                  >
                    Open
                  </Button>
                {/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}
    </div>
  </div>
{/if}

<style>
  .localsend-popover {
    position: fixed;
    z-index: 60;
    display: flex;
    flex-direction: column;
    min-width: 0;
    max-width: calc(100vw - 16px);
    padding: 12px;
    transform-origin: top right;
    animation: ls-pop-in var(--motion-base) var(--ease-emphasized);
  }

  .localsend-popover[data-closing="true"] {
    pointer-events: none;
    animation: ls-pop-out var(--motion-fast) var(--ease-exit) forwards;
  }

  .ls-scroll {
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow-y: auto;
    overscroll-behavior: contain;
    animation: ls-content-in var(--motion-base) var(--ease-emphasized);
  }

  .localsend-popover[data-closing="true"] .ls-scroll {
    opacity: 0;
    transition: opacity var(--motion-fast) var(--ease-exit);
  }

  @keyframes ls-pop-in {
    from {
      scale: 0.97;
      translate: 0 -6px;
    }
  }

  @keyframes ls-pop-out {
    to {
      scale: 0.97;
      translate: 0 -4px;
    }
  }

  @keyframes ls-content-in {
    from {
      opacity: 0;
      translate: 0 5px;
    }
  }

  .ls-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--color-border);
  }

  .ls-title-group {
    min-width: 0;
  }

  .ls-title {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
    color: var(--color-text);
  }

  .ls-sub {
    margin: 2px 0 0;
    font-size: 11px;
    color: var(--color-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .ls-header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .ls-receive-toggle {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--color-label-secondary);
    cursor: pointer;
  }

  .ls-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .ls-section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .ls-section-head h4 {
    margin: 0;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--color-muted);
  }

  .ls-scanning {
    font-size: 11px;
    color: var(--color-faint);
  }

  .ls-pick-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .ls-textarea,
  .ls-input {
    width: 100%;
    padding: 7px 9px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-row);
    background: var(--color-field);
    color: var(--color-text);
    font: inherit;
    font-size: 12px;
    resize: vertical;
  }

  .ls-queue {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
  }

  .ls-queue-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11px;
    color: var(--color-muted);
  }

  .ls-queue-list,
  .ls-peers,
  .ls-received {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .ls-queue-list {
    max-height: 112px;
    overflow-y: auto;
  }

  .ls-queue-item,
  .ls-peer-row,
  .ls-received-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
  }

  .ls-queue-name {
    flex: 1;
    min-width: 0;
    font-size: 12px;
    color: var(--color-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .ls-queue-size {
    font-size: 11px;
    color: var(--color-muted);
    flex-shrink: 0;
  }

  .ls-peer-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius-row);
    background: var(--color-control);
    color: var(--color-text);
    flex-shrink: 0;
  }

  .ls-peer-info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .ls-peer-info strong {
    font-size: 12px;
    font-weight: 500;
    color: var(--color-text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .ls-peer-info small {
    font-size: 11px;
    color: var(--color-muted);
  }

  .ls-empty {
    margin: 0;
    padding: 10px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
    font-size: 12px;
    color: var(--color-muted);
    text-align: center;
  }

  .ls-card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px;
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-row);
    background: var(--color-card);
  }

  .ls-incoming-head,
  .ls-progress-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
    color: var(--color-text);
  }

  .ls-incoming-head span,
  .ls-meta {
    margin: 0;
    font-size: 11px;
    color: var(--color-muted);
  }

  .ls-preview {
    margin: 0;
    padding: 6px 8px;
    border-radius: var(--radius-inset);
    background: var(--color-fill);
    font-size: 12px;
    color: var(--color-text);
    overflow-wrap: anywhere;
  }

  .ls-row-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .ls-bar {
    height: 4px;
    border-radius: var(--radius-capsule);
    background: var(--color-track);
    overflow: hidden;
  }

  .ls-bar-fill {
    height: 100%;
    background: var(--color-accent);
  }

  .ls-feedback {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 9px;
    border-radius: var(--radius-row);
    background: var(--color-fill);
    font-size: 12px;
    color: var(--color-label-secondary);
  }

  .ls-error {
    color: var(--color-danger);
  }

  .ls-manual-wrap {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .ls-inline-form {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .ls-link-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    align-self: flex-start;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--color-muted);
    font: inherit;
    font-size: 11px;
    cursor: pointer;
    transition:
      color var(--motion-instant) var(--ease-smooth),
      scale var(--motion-base) var(--ease-spring);
  }

  .ls-link-btn:hover {
    color: var(--color-text);
  }

  .ls-link-btn:active {
    scale: 0.96;
    transition-duration: var(--motion-instant);
  }
</style>
