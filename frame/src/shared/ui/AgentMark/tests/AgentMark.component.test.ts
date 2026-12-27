import "$styles/global.css";
import { expect, test } from "vitest";
import { render } from "vitest-browser-svelte";
import AgentMark from "../AgentMark.svelte";

const APPS =
  "claude-code codex claude-desktop cursor vscode antigravity opencode devin kiro command-code gemini qwen copilot codebuddy zed workbuddy windsurf cline roo-code kilo-code hermes";

test("every app Settings can set up has its own mark, and it loads", async () => {
  for (const name of APPS.split(" ")) {
    const screen = await render(AgentMark, { name, size: 32 });
    const mark = screen.container.querySelector<HTMLElement>("[data-agent-mark]");
    expect(mark, name).not.toBeNull();
    expect(mark!.getBoundingClientRect().width, name).toBe(32);
    const image = new Image();
    image.src =
      mark instanceof HTMLImageElement
        ? mark.src
        : /url\("(.+)"\)/u.exec(getComputedStyle(mark!).maskImage)![1]!;
    await image.decode();
  }
});

test("an app that is not known has a plain glyph and no one's mark", async () => {
  const screen = await render(AgentMark, { name: "Some App" });
  expect(screen.container.querySelector("[data-agent-mark]")).toBeNull();
  expect(screen.container.querySelector("svg")).not.toBeNull();
});
