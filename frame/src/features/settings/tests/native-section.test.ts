import { expect, test } from "vitest";
import { handleNativeSection, highlighted, section } from "../lib/settings-state.svelte";

test("every settings page a menu or command names is the one that opens", () => {
  for (const id of [
    "general",
    "about",
    "shortcuts",
    "account",
    "profiles",
    "newtab",
    "focus",
    "appearance",
    "tabs",
    "performance",
    "mcp",
    "features",
    "search",
    "cloud",
    "privacy",
  ]) {
    handleNativeSection(`settings.section.${id}`);
    expect(section()).toBe(id);
  }
  handleNativeSection("settings.section.unknown");
  expect(section()).toBe("privacy");
});

test("Search opens at Search whichever page Settings was last left on", () => {
  handleNativeSection("settings.section.appearance");
  handleNativeSection("settings.section.search");
  expect(section()).toBe("search");
});

test("Browser MCP section link opens MCP settings at its enable switch", () => {
  handleNativeSection("settings.section.mcp.server");
  expect(section()).toBe("mcp");
  expect(highlighted()).toBe("mcp.enabled");
  handleNativeSection("settings.section.connections");
  expect(section()).toBe("mcp");
  expect(highlighted()).toBeNull();
});

test("the Downloads page's limit opens Downloads at its speed limit", () => {
  handleNativeSection("settings.section.downloads.speed");
  expect(section()).toBe("downloads");
  expect(highlighted()).toBe("downloads.prism.speed");
  handleNativeSection("settings.section.downloads");
  expect(section()).toBe("downloads");
  expect(highlighted()).toBeNull();
});
