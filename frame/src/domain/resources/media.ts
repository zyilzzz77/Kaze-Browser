import { IS_MAC } from "$shared/platform";

const DIGEST = /^[0-9a-f]{64}$/;
const PROFILE = /^[0-9A-HJKMNP-TV-Z]{26}$/;
const base = IS_MAC ? "zephium-media://localhost/" : "http://zephium-media.localhost/";

/**
 * The privileged media route for one admitted blob. Rust serves only images
 * from the profile's own store to main chrome; anything else is a 404. It
 * sends the picture scaled down to `width` pixels when it is wider, so a card
 * decodes what it shows and not the 1600 px the store keeps; a large view asks
 * for more.
 */
export function mediaUrl(profile: string, digest: string, width = 720): string | null {
  if (!DIGEST.test(digest) || !PROFILE.test(profile)) return null;
  return `${base}${profile}/${digest}?w=${width}`;
}

export function mediaSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kilobytes = Math.round(bytes / 1024);
  // Rounding inside a unit can fill it: 1023.6 KB reads as 1024 KB, which is
  // 1.0 MB, so step into the next unit rather than print its base twice.
  if (kilobytes < 1024) return `${kilobytes} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
