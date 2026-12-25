/** The agents whose own mark ships with the app. */
export type AgentKey =
  | "claude-code"
  | "claude"
  | "codex"
  | "cursor"
  | "vscode"
  | "antigravity"
  | "opencode"
  | "devin"
  | "kiro"
  | "command-code"
  | "gemini"
  | "qwen"
  | "copilot"
  | "codebuddy"
  | "workbuddy"
  | "zed"
  | "windsurf"
  | "cline"
  | "roo-code"
  | "kilo-code"
  | "hermes";

/** Whole words of a name, lower case and joined by hyphens; the first that is
 *  found names the agent, so the longer of two alike stands first. */
const WORDS: readonly (readonly [words: string, key: AgentKey])[] = [
  ["claude-code", "claude-code"],
  ["claude", "claude"],
  ["codex", "codex"],
  ["cursor", "cursor"],
  ["antigravity", "antigravity"],
  ["agy", "antigravity"],
  ["opencode", "opencode"],
  ["devin", "devin"],
  ["kiro", "kiro"],
  ["command-code", "command-code"],
  ["commandcode", "command-code"],
  ["gemini", "gemini"],
  ["qwen", "qwen"],
  ["copilot", "copilot"],
  ["codebuddy", "codebuddy"],
  ["workbuddy", "workbuddy"],
  ["zed", "zed"],
  ["windsurf", "windsurf"],
  ["roo-code", "roo-code"],
  ["kilo-code", "kilo-code"],
  ["cline", "cline"],
  ["hermes", "hermes"],
  ["vscode", "vscode"],
  ["vs-code", "vscode"],
  ["visual-studio-code", "vscode"],
];

/** The agent a name or id stands for: the one Zephium gave it, or the one an
 *  agent set up by hand gave itself. Null for one that is not known. */
export function agentKey(name: string): AgentKey | null {
  const words = `-${name
    .toLowerCase()
    .replace(/[^a-z0-9]+/gu, "-")
    .replace(/^-|-$/gu, "")}-`;
  return WORDS.find(([known]) => words.includes(`-${known}-`))?.[1] ?? null;
}
