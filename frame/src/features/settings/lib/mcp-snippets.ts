import type { BrowserMcpSetup } from "$shared/ipc/bindings";

/** What an agent needs to reach the browser's MCP server, as text to paste.
 *  Only an HTTP snippet holds the token; the program finds it by itself. */
export type McpAgent = "claude" | "codex" | "other";
export type McpSnippet = {
  kind: "stdio" | "http";
  /** Where the text goes: a PowerShell window, or one of the agent's files. */
  place: "powershell" | "codex-config" | "json-config";
  holdsToken: boolean;
  text: (token: string) => string;
};

export const TOKEN_MASK = "zph_mcp_••••••••";

/** PowerShell expands $ and ` in double quotes, and curly ones close them too. */
function powershell(text: string): string {
  return `"${text.replace(/[`$"\u201c\u201d\u201e]/gu, "`$&")}"`;
}

/** A literal string keeps a Windows path readable; it cannot hold a quote. */
function toml(text: string): string {
  if (!/['\p{Cc}]/u.test(text)) return `'${text}'`;
  const escaped = text
    .replace(/["\\]/gu, "\\$&")
    .replace(
      /\p{Cc}/gu,
      (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, "0")}`,
    );
  return `"${escaped}"`;
}

/** The recommended way first: through the program, which can start Zephium and
 *  leaves no token in the other app. */
export function mcpSnippets(agent: McpAgent, { url, program }: BrowserMcpSetup): McpSnippet[] {
  switch (agent) {
    case "claude":
      return [
        {
          kind: "stdio",
          place: "powershell",
          holdsToken: false,
          // Bare, PowerShell takes the separator for itself.
          text: () =>
            `claude mcp add --transport stdio --scope user zephium '--' ${powershell(program)} --mcp-stdio`,
        },
        {
          kind: "http",
          place: "powershell",
          holdsToken: true,
          text: (token) =>
            `claude mcp add --transport http --scope user zephium ${url} --header "Authorization: Bearer ${token}"`,
        },
      ];
    case "codex":
      return [
        {
          kind: "stdio",
          place: "codex-config",
          holdsToken: false,
          text: () =>
            [
              "[mcp_servers.zephium]",
              `command = ${toml(program)}`,
              'args = ["--mcp-stdio"]',
              "startup_timeout_sec = 30",
              "tool_timeout_sec = 120",
            ].join("\n"),
        },
        {
          kind: "http",
          place: "codex-config",
          holdsToken: true,
          text: (token) =>
            [
              "[mcp_servers.zephium]",
              `url = "${url}"`,
              `http_headers = { Authorization = "Bearer ${token}" }`,
              "startup_timeout_sec = 30",
              "tool_timeout_sec = 120",
            ].join("\n"),
        },
      ];
    case "other":
      return [
        {
          kind: "stdio",
          place: "json-config",
          holdsToken: false,
          text: () =>
            JSON.stringify(
              { mcpServers: { zephium: { command: program, args: ["--mcp-stdio"] } } },
              null,
              2,
            ),
        },
      ];
  }
}

export const PORT_MIN = 1024;
export const PORT_MAX = 65_535;

/** The port as it is saved, plain digits, or null when it is not one. */
export function portOf(text: string): string | null {
  const digits = text.trim();
  if (!/^[1-9]\d{3,4}$/u.test(digits)) return null;
  const port = Number(digits);
  return port >= PORT_MIN && port <= PORT_MAX ? digits : null;
}
