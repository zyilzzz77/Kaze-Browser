import { commands } from "$shared/ipc/bindings";
import {
  events,
  type LocalSendIncomingPayload,
  type LocalSendPeerPayload,
  type LocalSendProgressPayload,
  type LocalSendReceivedPayload,
  type LocalSendStatusPayload,
} from "$shared/ipc/native-events";

interface QueuedFile {
  path: string;
  name: string;
  size: number;
  mime: string;
}

function createLocalSendChrome() {
  let open = $state(false);
  let anchor = $state<DOMRect | null>(null);
  let receiveMode = $state(false);
  let running = $state(false);
  let scanning = $state(false);
  let pickingFiles = $state(false);
  let sending = $state(false);

  let alias = $state("Zephium");
  let saveDir = $state("");
  let lanIp = $state<string | null>(null);
  let port = $state<number | null>(null);
  let multicastWarning = $state<string | null>(null);
  let pinEnabled = $state(false);
  let quickSave = $state(false);

  let peers = $state.raw<LocalSendPeerPayload[]>([]);
  let queuedFiles = $state.raw<QueuedFile[]>([]);
  let textDraft = $state("");
  let manualIp = $state("");
  let pinInput = $state("");
  let needsPinPeer = $state<string | null>(null);

  let incoming = $state<LocalSendIncomingPayload | null>(null);
  let progress = $state<LocalSendProgressPayload | null>(null);
  let received = $state.raw<LocalSendReceivedPayload[]>([]);
  let notice = $state<string | null>(null);
  let error = $state<string | null>(null);

  let subscribed = false;
  let unsubs: (() => void)[] = [];
  let lifecycleQueue: Promise<void> = Promise.resolve();

  function enqueueLifecycle(task: () => Promise<void>): Promise<void> {
    const next = lifecycleQueue.then(task, task);
    lifecycleQueue = next.catch(() => {});
    return next;
  }

  function applyStatus(status: LocalSendStatusPayload | null) {
    if (!status) return;
    running = status.running;
    alias = status.alias;
    saveDir = status.saveDir;
    pinEnabled = status.pinEnabled;
    quickSave = status.quickSave;
    lanIp = status.lanIp;
    port = status.port;
    multicastWarning = status.multicastWarning ?? null;
    peers = status.peers;
    received = status.received;
  }

  async function ensureSubscribed() {
    if (subscribed) return;
    subscribed = true;
    try {
      const listeners = await Promise.all([
        events.localSendPeers.listen((ev) => {
          peers = ev.payload;
        }),
        events.localSendIncoming.listen((ev) => {
          incoming = ev.payload;
          open = true;
        }),
        events.localSendProgress.listen((ev) => {
          progress = ev.payload;
          if (ev.payload.percent >= 100) {
            setTimeout(() => {
              if (progress?.transferId === ev.payload.transferId && progress.percent >= 100) {
                progress = null;
              }
            }, 1500);
          }
        }),
        events.localSendStatus.listen((ev) => {
          applyStatus(ev.payload);
        }),
        events.localSendReceived.listen((ev) => {
          received = [ev.payload, ...received.filter((item) => item.id !== ev.payload.id)].slice(
            0,
            25,
          );
          notice = `Received ${ev.payload.fileName}`;
        }),
      ]);
      unsubs = listeners;
    } catch {
      subscribed = false;
    }
  }

  async function startAndScan() {
    await enqueueLifecycle(async () => {
      error = null;
      scanning = true;
      await ensureSubscribed();
      try {
        const res = await commands.localsendStart();
        if (res.status === "ok") {
          applyStatus(res.data);
          const scanRes = await commands.localsendScan();
          if (scanRes.status === "error") {
            error = scanRes.error;
          }
        } else {
          error = res.error;
        }
      } catch {
        error = "Could not start LocalSend on this network.";
      } finally {
        setTimeout(() => {
          scanning = false;
        }, 900);
      }

      if (!open && !receiveMode && !sending && !incoming) {
        try {
          const stopRes = await commands.localsendStop();
          if (stopRes.status === "ok") applyStatus(stopRes.data);
        } catch {
          // Ignore stop failures during teardown.
        }
      }
    });
  }

  async function stopIfIdle() {
    await enqueueLifecycle(async () => {
      if (open || receiveMode || sending || incoming) return;
      try {
        const res = await commands.localsendStop();
        if (res.status === "ok") applyStatus(res.data);
      } catch {
        // Ignore stop failures during teardown.
      }
    });
  }

  return {
    get open() {
      return open;
    },
    get anchor() {
      return anchor;
    },
    get receiveMode() {
      return receiveMode;
    },
    get running() {
      return running;
    },
    get scanning() {
      return scanning;
    },
    get pickingFiles() {
      return pickingFiles;
    },
    get sending() {
      return sending;
    },
    get alias() {
      return alias;
    },
    get saveDir() {
      return saveDir;
    },
    get lanIp() {
      return lanIp;
    },
    get port() {
      return port;
    },
    get multicastWarning() {
      return multicastWarning;
    },
    get pinEnabled() {
      return pinEnabled;
    },
    get quickSave() {
      return quickSave;
    },
    get peers() {
      return peers;
    },
    get queuedFiles() {
      return queuedFiles;
    },
    get textDraft() {
      return textDraft;
    },
    set textDraft(value: string) {
      textDraft = value;
    },
    get manualIp() {
      return manualIp;
    },
    set manualIp(value: string) {
      manualIp = value;
    },
    get pinInput() {
      return pinInput;
    },
    set pinInput(value: string) {
      pinInput = value;
    },
    get needsPinPeer() {
      return needsPinPeer;
    },
    get incoming() {
      return incoming;
    },
    get progress() {
      return progress;
    },
    get received() {
      return received;
    },
    get notice() {
      return notice;
    },
    get error() {
      return error;
    },
    get hasAlertDot() {
      return receiveMode || incoming !== null || sending;
    },

    toggle(element?: HTMLElement) {
      if (element) anchor = element.getBoundingClientRect();
      if (open) {
        this.close();
      } else {
        open = true;
        notice = null;
        error = null;
        void startAndScan();
      }
    },

    close() {
      if (pickingFiles) return;
      open = false;
      needsPinPeer = null;
      void stopIfIdle();
    },

    async scanAgain() {
      await startAndScan();
    },

    async setReceiveMode(enabled: boolean) {
      receiveMode = enabled;
      error = null;
      if (enabled) {
        await startAndScan();
      } else if (!open && !sending && !incoming) {
        await stopIfIdle();
      }
    },

    async pickFiles() {
      if (pickingFiles) return;
      pickingFiles = true;
      error = null;
      try {
        const picked = await commands.localsendPickFiles();
        if (picked.length > 0) {
          const merged = [...queuedFiles];
          for (const item of picked) {
            if (!merged.some((f) => f.path === item.path)) {
              merged.push({
                path: item.path,
                name: item.name,
                size: item.size ?? 0,
                mime: item.mime,
              });
            }
          }
          queuedFiles = merged;
        }
      } catch {
        error = "Could not open file picker.";
      } finally {
        pickingFiles = false;
      }
    },

    removeQueuedFile(path: string) {
      queuedFiles = queuedFiles.filter((f) => f.path !== path);
    },

    clearQueue() {
      queuedFiles = [];
    },

    async addManualPeer() {
      const raw = manualIp.trim();
      if (!raw) return;
      error = null;
      notice = null;
      if (!running) await startAndScan();
      let host = raw;
      let targetPort: number | null = null;
      const colonIdx = raw.lastIndexOf(":");
      if (colonIdx > 0 && raw.indexOf(":") === colonIdx) {
        const parsed = Number.parseInt(raw.slice(colonIdx + 1), 10);
        if (Number.isInteger(parsed) && parsed > 0 && parsed <= 65535) {
          host = raw.slice(0, colonIdx).trim();
          targetPort = parsed;
        }
      }
      try {
        const res = await commands.localsendAddPeerIp(host, targetPort);
        if (res.status === "ok") {
          manualIp = "";
          notice = `Connected to ${res.data.alias}`;
        } else {
          error = res.error;
        }
      } catch {
        error = "Could not reach LocalSend device at that IP.";
      }
    },

    async sendToPeer(peer: LocalSendPeerPayload, fallbackText?: string | null) {
      error = null;
      notice = null;
      const pin = pinInput.trim() || null;

      if (queuedFiles.length > 0) {
        sending = true;
        try {
          const res = await commands.localsendSendFiles(
            peer.fingerprint,
            queuedFiles.map((f) => f.path),
            pin,
          );
          if (res.status === "ok") {
            notice = `Sent ${queuedFiles.length} file${queuedFiles.length === 1 ? "" : "s"} to ${peer.alias}`;
            queuedFiles = [];
            needsPinPeer = null;
            pinInput = "";
          } else {
            if (res.error.toLowerCase().includes("pin")) needsPinPeer = peer.fingerprint;
            error = res.error;
          }
        } catch {
          error = "File transfer failed.";
        } finally {
          sending = false;
          progress = null;
        }
        return;
      }

      const payloadText = textDraft.trim() || (fallbackText ?? "").trim();
      if (!payloadText) {
        await this.pickFiles();
        return;
      }

      sending = true;
      try {
        const res = await commands.localsendSendText(peer.fingerprint, payloadText, pin);
        if (res.status === "ok") {
          notice = `Sent to ${peer.alias}`;
          textDraft = "";
          needsPinPeer = null;
          pinInput = "";
        } else {
          if (res.error.toLowerCase().includes("pin")) needsPinPeer = peer.fingerprint;
          error = res.error;
        }
      } catch {
        error = "Message transfer failed.";
      } finally {
        sending = false;
      }
    },

    async sendTextToPeer(peer: LocalSendPeerPayload, text: string) {
      textDraft = text;
      await this.sendToPeer(peer, text);
    },

    async cancelTransfer() {
      await commands.localsendCancelTransfer().catch(() => false);
      sending = false;
      progress = null;
      notice = "Transfer cancelled.";
    },

    async respondIncoming(accept: boolean) {
      if (!incoming) return;
      const offerId = incoming.offerId;
      incoming = null;
      await commands.localsendRespondIncoming(offerId, accept, null).catch(() => false);
    },

    async openReceivedFolder() {
      await commands.localsendOpenReceivedFolder().catch(() => false);
    },

    async openReceivedFile(path: string) {
      await commands.localsendOpenReceivedFile(path).catch(() => false);
    },

    dispose() {
      for (const fn of unsubs) fn();
      unsubs = [];
      subscribed = false;
    },
  };
}

export const localSendChrome = createLocalSendChrome();
