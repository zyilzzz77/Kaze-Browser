import { expect, test } from "vitest";
import { agentKey } from "../agents";

test.each([
  ["Claude Code", "claude-code"],
  ["claude-code", "claude-code"],
  ["Claude Desktop", "claude"],
  ["claude-ai", "claude"],
  ["codex-mcp-client", "codex"],
  ["Antigravity", "antigravity"],
  ["agy", "antigravity"],
  ["VS Code", "vscode"],
  ["Visual Studio Code", "vscode"],
  ["Command Code", "command-code"],
  ["gemini-cli-mcp-client", "gemini"],
  ["GitHub Copilot CLI", "copilot"],
  ["  Zed ", "zed"],
])("%s has the mark of %s", (name, key) => {
  expect(agentKey(name)).toBe(key);
});

test.each(["", "Some App", "amazed", "precursor", "___", "constructor"])(
  "%j is no agent with a mark",
  (name) => {
    expect(agentKey(name)).toBeNull();
  },
);
