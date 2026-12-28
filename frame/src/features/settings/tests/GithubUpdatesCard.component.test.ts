import { beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "vitest-browser-svelte";
import GithubUpdatesCard from "../components/about/GithubUpdatesCard.svelte";

const mocks = vi.hoisted(() => ({
  updaterGetInfo: vi.fn(),
  updaterCheck: vi.fn(),
  updaterDownload: vi.fn(),
  updaterCancelDownload: vi.fn(),
  updaterInstallAndRestart: vi.fn(),
  browserOpenUrl: vi.fn(),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    updaterGetInfo: mocks.updaterGetInfo,
    updaterCheck: mocks.updaterCheck,
    updaterDownload: mocks.updaterDownload,
    updaterCancelDownload: mocks.updaterCancelDownload,
    updaterInstallAndRestart: mocks.updaterInstallAndRestart,
    browserOpenUrl: mocks.browserOpenUrl,
  });
});

describe("GithubUpdatesCard", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.updaterGetInfo.mockResolvedValue({
      currentVersion: "1.0.8",
      repository: "zyilzzz77/Zephium",
      supported: true,
      phase: "idle",
      lastCheckedMs: null,
      release: null,
      staged: null,
      error: null,
    });
  });

  it("checks for updates, shows changelog, downloads & verifies SHA-256, and triggers install", async () => {
    mocks.updaterCheck.mockResolvedValue({
      currentVersion: "1.0.8",
      repository: "zyilzzz77/Zephium",
      supported: true,
      phase: "available",
      lastCheckedMs: Date.now(),
      release: {
        tag: "v1.0.9",
        version: "1.0.9",
        releaseUrl: "https://github.com/zyilzzz77/Zephium/releases/tag/v1.0.9",
        publishedAt: "2026-12-28T00:00:00Z",
        notes: "- Added LocalSend\n- Added GitHub Auto-Updater",
        installerName: "Zephium_1.0.9_x64-setup.exe",
        installerSize: 20 * 1024 * 1024,
      },
      staged: null,
      error: null,
    });

    mocks.updaterDownload.mockResolvedValue({
      currentVersion: "1.0.8",
      repository: "zyilzzz77/Zephium",
      supported: true,
      phase: "verified",
      lastCheckedMs: Date.now(),
      release: {
        tag: "v1.0.9",
        version: "1.0.9",
        releaseUrl: "https://github.com/zyilzzz77/Zephium/releases/tag/v1.0.9",
        publishedAt: "2026-12-28T00:00:00Z",
        notes: "- Added LocalSend\n- Added GitHub Auto-Updater",
        installerName: "Zephium_1.0.9_x64-setup.exe",
        installerSize: 20 * 1024 * 1024,
      },
      staged: {
        version: "1.0.9",
        tag: "v1.0.9",
        sha256: "bb948235c0bc1738910bb162442a7039d79ae7f833eb76cb4e2fda8028ccfd4d",
        bytes: 20 * 1024 * 1024,
      },
      error: null,
    });

    mocks.updaterInstallAndRestart.mockResolvedValue({ status: "ok", data: null });

    const screen = await render(GithubUpdatesCard);
    await expect.element(screen.getByText("zyilzzz77/Zephium")).toBeVisible();

    await screen.getByRole("button", { name: "Check for Updates" }).click();
    await expect.element(screen.getByText("v1.0.9", { exact: true })).toBeVisible();

    await screen.getByRole("button", { name: /Download & Verify/ }).click();
    await expect.element(screen.getByText("SHA-256 Verified", { exact: true })).toBeVisible();

    await screen.getByRole("button", { name: "Install & Restart Zephium" }).click();
    await vi.waitFor(() => {
      expect(mocks.updaterInstallAndRestart).toHaveBeenCalledTimes(1);
    });
  });

  it("displays SHA-256 mismatch error clearly", async () => {
    mocks.updaterCheck.mockResolvedValue({
      currentVersion: "1.0.8",
      repository: "zyilzzz77/Zephium",
      supported: true,
      phase: "error",
      lastCheckedMs: Date.now(),
      release: null,
      staged: null,
      error: "SHA-256 verification failed",
    });

    const screen = await render(GithubUpdatesCard);
    await screen.getByRole("button", { name: "Check for Updates" }).click();
    await expect
      .element(screen.getByRole("alert"))
      .toHaveTextContent(/SHA-256 verification failed/);
  });
});
