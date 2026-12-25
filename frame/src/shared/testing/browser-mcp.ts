import type {
  BrowserMcpAction,
  BrowserMcpApp,
  BrowserMcpClient,
  BrowserMcpPairing,
  BrowserMcpStatus,
} from "../ipc/bindings";

export const mcpStatus = (more: Partial<BrowserMcpStatus> = {}): BrowserMcpStatus => ({
  available: true,
  state: "listening",
  problem: null,
  port: 47831,
  clients: [],
  actions: [],
  asks: [],
  grants: [],
  pairing: null,
  ...more,
});

export const mcpApp = (more: Partial<BrowserMcpApp> = {}): BrowserMcpApp => ({
  id: "cursor",
  name: "Cursor",
  state: "ready",
  has_access: more.state === "connected",
  file: String.raw`~\.cursor\mcp.json`,
  after: "restart",
  last_used: null,
  ...more,
});

/** An app that waits for the person to type its code. */
export const mcpAsking = (more: Partial<BrowserMcpPairing> = {}): BrowserMcpPairing => ({
  step: "asking",
  until: Math.floor(Date.now() / 1000) + 120,
  name: "Some App",
  returns_to: "127.0.0.1:51004",
  code: "402917",
  tries_left: 5,
  ...more,
});

export const mcpClient = (more: Partial<BrowserMcpClient> = {}): BrowserMcpClient => ({
  name: "claude-code",
  version: "2.1.0",
  busy: false,
  last_seen: Math.floor(Date.now() / 1000) - 120,
  ...more,
});

export const mcpAction = (more: Partial<BrowserMcpAction> = {}): BrowserMcpAction => ({
  tool: "browser_click",
  client: "claude-code",
  site: "github.com",
  at: Math.floor(Date.now() / 1000) - 300,
  duration_ms: 40,
  outcome: "done",
  ...more,
});
