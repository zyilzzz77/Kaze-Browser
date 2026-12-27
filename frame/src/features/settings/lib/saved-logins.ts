import type { SavedLoginView } from "$shared/ipc/bindings";

/** The logins of one site, in the order the vault gave them. */
export type LoginGroup = {
  /** The site's host, without the `www.` that names the same one. */
  site: string;
  logins: SavedLoginView[];
  /** Whether they were saved at more than one address of the site. */
  mixed: boolean;
};

const siteOf = (host: string) =>
  host
    .trim()
    .toLowerCase()
    .replace(/^www\./u, "");

/** Those whose site or name holds what was typed. */
export function searchLogins(logins: readonly SavedLoginView[], typed: string): SavedLoginView[] {
  const wanted = typed.trim().toLowerCase();
  if (wanted === "") return [...logins];
  return logins.filter(({ host, origin, username }) =>
    [host, origin, username].some((part) => part.toLowerCase().includes(wanted)),
  );
}

/** One group for each site, standing where the first of its logins stood. */
export function groupLogins(logins: readonly SavedLoginView[]): LoginGroup[] {
  const groups = new Map<string, LoginGroup>();
  for (const login of logins) {
    const site = siteOf(login.host);
    const group = groups.get(site);
    if (!group) groups.set(site, { site, logins: [login], mixed: false });
    else {
      group.mixed ||= group.logins[0]!.origin !== login.origin;
      group.logins.push(login);
    }
  }
  return [...groups.values()];
}

/** Whether a site is this computer or a bare address, which has no name of its
 *  own to show an initial of. */
export const isMachine = (site: string) =>
  site === "localhost" ||
  site.endsWith(".localhost") ||
  site.startsWith("[") ||
  /^\d{1,3}(?:\.\d{1,3}){3}$/u.test(site);

export const initialOf = (text: string) => (Array.from(text.trim())[0] ?? "").toUpperCase();
