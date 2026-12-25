import { expect, test } from "vitest";
import { mcpSnippets, portOf, TOKEN_MASK, type McpAgent } from "../lib/mcp-snippets";

const url = "http://127.0.0.1:47831/mcp";
const program = String.raw`C:\Users\Ada\AppData\Local\Zephium\zephium.exe`;
const token = "zph_mcp_secret";
const text = (agent: McpAgent, kind: "stdio" | "http", path = program) =>
  mcpSnippets(agent, { url, program: path })
    .find((snippet) => snippet.kind === kind)!
    .text(token);

test("Claude Code connects over HTTP with the token, or through the program without it", () => {
  expect(text("claude", "http")).toBe(
    `claude mcp add --transport http --scope user zephium ${url} --header "Authorization: Bearer ${token}"`,
  );
  expect(text("claude", "stdio")).toBe(
    `claude mcp add --transport stdio --scope user zephium '--' "${program}" --mcp-stdio`,
  );
});

test("a path cannot end its PowerShell string or expand in it", () => {
  expect(text("claude", "stdio", "C:\\a$b`c\u201cd\\z.exe")).toContain(
    '"C:\\a`$b``c`\u201cd\\z.exe"',
  );
});

test("Codex gets its table with a literal path", () => {
  expect(text("codex", "stdio")).toBe(
    [
      "[mcp_servers.zephium]",
      `command = '${program}'`,
      'args = ["--mcp-stdio"]',
      "startup_timeout_sec = 30",
      "tool_timeout_sec = 120",
    ].join("\n"),
  );
  expect(text("codex", "http")).toContain(
    `url = "${url}"\nhttp_headers = { Authorization = "Bearer ${token}" }`,
  );
});

test("a path with a quote becomes an escaped basic TOML string", () => {
  expect(text("codex", "stdio", "C:\\Ada's\\z.exe")).toContain(`command = "C:\\\\Ada's\\\\z.exe"`);
  expect(text("codex", "stdio", 'C:\\a\u0007"b')).toContain('"C:\\\\a\\u0007\\"b"');
});

test("other apps get JSON that reads back to the same program", () => {
  expect(JSON.parse(text("other", "stdio"))).toEqual({
    mcpServers: { zephium: { command: program, args: ["--mcp-stdio"] } },
  });
});

test("only the HTTP snippets hold the token, and each says whether it does", () => {
  for (const agent of ["claude", "codex", "other"] as const)
    for (const snippet of mcpSnippets(agent, { url, program })) {
      expect(snippet.text(token).includes(token)).toBe(snippet.holdsToken);
      expect(snippet.holdsToken).toBe(snippet.kind === "http");
      expect(snippet.text(TOKEN_MASK)).not.toContain(token);
    }
  for (const agent of ["claude", "codex", "other"] as const)
    expect(mcpSnippets(agent, { url, program })[0]!.kind).toBe("stdio");
});

test("a port is plain digits from 1024 to 65535", () => {
  for (const port of ["1024", "47831", "65535"]) expect(portOf(port)).toBe(port);
  expect(portOf(" 47831 ")).toBe("47831");
  for (const port of ["", "80", "1023", "65536", "99999", "047831", "1e4", "+2000", "47831.0"])
    expect(portOf(port)).toBeNull();
});
