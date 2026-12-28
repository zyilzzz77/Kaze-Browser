import { beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import LocalSendPopover from "../components/LocalSendPopover.svelte";
import { localSendChrome } from "../lib/chrome.svelte";

const mocks = vi.hoisted(() => ({
  localsendStart: vi.fn(),
  localsendStop: vi.fn(),
  localsendScan: vi.fn(),
  localsendPickFiles: vi.fn(),
  localsendSendFiles: vi.fn(),
  localsendSendText: vi.fn(),
  localsendAddPeerIp: vi.fn(),
  localsendCancelTransfer: vi.fn(),
  localsendRespondIncoming: vi.fn(),
  localsendOpenReceivedFolder: vi.fn(),
  localsendOpenReceivedFile: vi.fn(),
  browserOpenUrl: vi.fn(),
  airspaceCuts: vi.fn(async () => true),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    localsendStart: mocks.localsendStart,
    localsendStop: mocks.localsendStop,
    localsendScan: mocks.localsendScan,
    localsendPickFiles: mocks.localsendPickFiles,
    localsendSendFiles: mocks.localsendSendFiles,
    localsendSendText: mocks.localsendSendText,
    localsendAddPeerIp: mocks.localsendAddPeerIp,
    localsendCancelTransfer: mocks.localsendCancelTransfer,
    localsendRespondIncoming: mocks.localsendRespondIncoming,
    localsendOpenReceivedFolder: mocks.localsendOpenReceivedFolder,
    localsendOpenReceivedFile: mocks.localsendOpenReceivedFile,
    browserOpenUrl: mocks.browserOpenUrl,
    airspaceCuts: mocks.airspaceCuts,
  });
});

const PEER = {
  fingerprint: "abc123",
  alias: "Pixel 9",
  version: "2.1",
  deviceModel: "Android",
  deviceType: "mobile",
  ip: "192.168.1.42",
  port: 53317,
  protocol: "https",
};

describe("LocalSendPopover", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    mocks.localsendStart.mockResolvedValue({
      status: "ok",
      data: {
        running: true,
        alias: "Zephium (PC)",
        saveDir: "C:\\Users\\USER\\Downloads\\LocalSend",
        pinEnabled: false,
        quickSave: false,
        lanIp: "192.168.1.10",
        port: 53317,
        fingerprint: "hostfp",
        multicastWarning: null,
        diagnostics: {
          multicastInterfaces: ["Wi-Fi (192.168.1.10)"],
          multicastError: null,
          packetsSent: 3,
          packetsReceived: 1,
          parseErrors: 0,
          registerOk: 1,
          registerFailed: 0,
          subnetScanHits: 0,
          lastDiscoveryError: null,
        },
        peers: [PEER],
        received: [],
      },
    });
    mocks.localsendStop.mockResolvedValue({
      status: "ok",
      data: {
        running: false,
        alias: "Zephium (PC)",
        saveDir: "C:\\Users\\USER\\Downloads\\LocalSend",
        pinEnabled: false,
        quickSave: false,
        lanIp: null,
        port: null,
        fingerprint: null,
        multicastWarning: null,
        diagnostics: {
          multicastInterfaces: [],
          multicastError: null,
          packetsSent: 0,
          packetsReceived: 0,
          parseErrors: 0,
          registerOk: 0,
          registerFailed: 0,
          subnetScanHits: 0,
          lastDiscoveryError: null,
        },
        peers: [],
        received: [],
      },
    });
    mocks.localsendScan.mockResolvedValue({ status: "ok", data: null });
    mocks.localsendSendFiles.mockResolvedValue({ status: "ok", data: null });
    mocks.localsendSendText.mockResolvedValue({ status: "ok", data: null });
    await localSendChrome.setReceiveMode(false);
    localSendChrome.clearQueue();
    localSendChrome.textDraft = "";
    localSendChrome.close();
  });

  it("starts discovery on open, picks files without dismissing, sends to peer, and stops on close when Receive Mode is OFF", async () => {
    let resolvePick!: (
      files: { path: string; name: string; size: number | null; mime: string }[],
    ) => void;
    mocks.localsendPickFiles.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePick = resolve;
        }),
    );

    localSendChrome.toggle();
    const screen = await render(LocalSendPopover, {
      props: { activeTabUrl: "https://example.com/article" },
    });

    await vi.waitFor(() => {
      expect(mocks.localsendStart).toHaveBeenCalled();
      expect(mocks.localsendScan).toHaveBeenCalled();
    });
    await expect.element(screen.getByText("Pixel 9")).toBeVisible();

    await screen.getByRole("button", { name: "Choose Files" }).click();
    expect(localSendChrome.pickingFiles).toBe(true);
    // Outside click while Windows file picker is open must NOT dismiss popover.
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    expect(localSendChrome.open).toBe(true);

    resolvePick([
      { path: "C:\\tmp\\demo.pdf", name: "demo.pdf", size: 2048, mime: "application/pdf" },
    ]);

    await expect.element(screen.getByText("demo.pdf")).toBeVisible();

    await screen.getByRole("button", { name: "Send" }).click();
    await vi.waitFor(() => {
      expect(mocks.localsendSendFiles).toHaveBeenCalledWith("abc123", ["C:\\tmp\\demo.pdf"], null);
    });

    // Escape closes popover and stops LocalSend because Receive Mode is OFF.
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await vi.waitFor(() => {
      expect(localSendChrome.open).toBe(false);
      expect(mocks.localsendStop).toHaveBeenCalled();
    });
  });

  it("sends active tab URL via localsendSendText", async () => {
    localSendChrome.toggle();
    const screen = await render(LocalSendPopover, {
      props: { activeTabUrl: "https://github.com/zyilzzz77/Zephium" },
    });

    await expect.element(screen.getByText("Pixel 9")).toBeVisible();
    await screen.getByRole("button", { name: "Use Current Tab URL" }).click();
    await screen.getByRole("button", { name: "Send" }).click();

    await vi.waitFor(() => {
      expect(mocks.localsendSendText).toHaveBeenCalledWith(
        "abc123",
        "https://github.com/zyilzzz77/Zephium",
        null,
      );
    });
  });
});
