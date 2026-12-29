import "$styles/global.css";
import { beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import type { BrowserMcpSkillsStatus } from "$shared/ipc/bindings";

const native = vi.hoisted(() => ({
  status: vi.fn<() => Promise<BrowserMcpSkillsStatus>>(),
  install: vi.fn(),
  uninstall: vi.fn(),
  markdown: vi.fn<() => Promise<string | null>>(),
}));

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    browserMcpSkillsStatus: native.status,
    browserMcpInstallSkill: native.install,
    browserMcpUninstallSkill: native.uninstall,
    browserMcpSkillMarkdown: native.markdown,
  });
});

import BrowserMcpSkills from "../components/connections/BrowserMcpSkills.svelte";

function makeStatus(overrides?: Partial<BrowserMcpSkillsStatus>): BrowserMcpSkillsStatus {
  return {
    prompt_count: 8,
    tool_count: 34,
    targets: [
      {
        id: "claude",
        name: "Claude Code",
        detected: true,
        state: "not_installed",
        file: "~\\.claude\\skills\\zephium-browser\\SKILL.md",
      },
      {
        id: "gemini",
        name: "Gemini CLI & Antigravity",
        detected: true,
        state: "up_to_date",
        file: "~\\.gemini\\skills\\zephium-browser\\SKILL.md",
      },
      {
        id: "cursor",
        name: "Cursor",
        detected: false,
        state: "not_installed",
        file: "~\\.cursor\\skills\\zephium-browser\\SKILL.md",
      },
    ],
    ...overrides,
  };
}

beforeEach(() => {
  native.status.mockReset();
  native.install.mockReset();
  native.uninstall.mockReset();
  native.markdown.mockReset();
});

test("renders built-in prompt & tool counts and installs/removes skill targets", async () => {
  let current = makeStatus();
  native.status.mockImplementation(async () => current);
  native.install.mockImplementation(async (id: string) => {
    current = makeStatus({
      targets: current.targets.map((t) => (t.id === id ? { ...t, state: "up_to_date" } : t)),
    });
    return { done: true, changed: true, backup: null, error: null };
  });
  native.uninstall.mockImplementation(async (id: string) => {
    current = makeStatus({
      targets: current.targets.map((t) => (t.id === id ? { ...t, state: "not_installed" } : t)),
    });
    return { done: true, changed: true, backup: null, error: null };
  });

  await render(BrowserMcpSkills);

  await expect.element(page.getByText("8 workflows")).toBeVisible();
  await expect.element(page.getByText("34 tools")).toBeVisible();
  await expect.element(page.getByText("Claude Code")).toBeVisible();
  await expect.element(page.getByText("Gemini CLI & Antigravity")).toBeVisible();

  await userEvent.click(page.getByRole("button", { name: "Install · Claude Code" }));
  expect(native.install).toHaveBeenCalledWith("claude");
  await expect.element(page.getByText("SKILL.md installed.")).toBeVisible();

  await userEvent.click(page.getByRole("button", { name: "Remove · Gemini CLI & Antigravity" }));
  expect(native.uninstall).toHaveBeenCalledWith("gemini");
  await expect.element(page.getByText("SKILL.md removed.")).toBeVisible();
});

test("copies embedded SKILL.md markdown via button", async () => {
  native.status.mockResolvedValue(makeStatus());
  native.markdown.mockResolvedValue("# Zephium Browser MCP");
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });

  await render(BrowserMcpSkills);
  await expect.element(page.getByText("Claude Code")).toBeVisible();

  await userEvent.click(page.getByRole("button", { name: "Copy SKILL.md" }));
  expect(native.markdown).toHaveBeenCalledTimes(1);
  expect(writeText).toHaveBeenCalledWith("# Zephium Browser MCP");
});
