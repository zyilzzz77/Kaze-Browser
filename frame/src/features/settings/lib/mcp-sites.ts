/** Native keeps the list as hosts, one a line, and refuses more than these. */
export const MAX_MCP_SITES = 50;

/** The host of what the person typed, which may be a whole address, or null. */
export function siteOf(typed: string): string | null {
  const text = typed.trim();
  if (!text || /[\s*@]/u.test(text)) return null;
  try {
    const url = new URL(/^https?:\/\//iu.test(text) ? text : `https://${text}`);
    return url.hostname && url.hostname.length <= 253 ? url.hostname : null;
  } catch {
    return null;
  }
}

/** This computer's own pages need no entry. */
export const isLocal = (site: string): boolean => site === "localhost" || site === "127.0.0.1";
