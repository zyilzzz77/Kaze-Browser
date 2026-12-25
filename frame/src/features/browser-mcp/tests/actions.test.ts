import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { mcpClient } from "$shared/testing/browser-mcp";
import { agentNames, deed, ending } from "../lib/actions";

test("every tool the server has is told in plain words", () => {
  const source = ["mod.rs", "schema.rs"]
    .map((file) =>
      readFileSync(
        new URL(`../../../../../crates/zephium-browser-mcp/src/tools/${file}`, import.meta.url),
        "utf8",
      ),
    )
    .join("\n");
  const tools = new Set(source.match(/"browser_\w+"/gu)?.map((name) => name.slice(1, -1)));
  expect(tools.size).toBeGreaterThanOrEqual(20);
  for (const tool of tools) expect(deed(tool), tool).not.toBe(tool);
  expect(deed("browser_new_thing")).toBe("browser_new_thing");
  expect(deed("constructor")).toBe("constructor");
});

test("only an end that is not simply done is said", () => {
  expect(ending("done")).toBeNull();
  expect(ending("refused")).toBe("Refused");
});

test("one agent with two sessions is named once, and a crowd is counted", () => {
  const named = (...names: string[]) => agentNames(names.map((name) => mcpClient({ name })));
  expect(named("claude-code", "claude-code")).toBe("claude-code");
  expect(named("claude-code", "codex")).toBe("claude-code, codex");
  expect(named("a", "b", "c")).toBe("3 agents");
});
