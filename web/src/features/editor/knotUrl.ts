/**
 * Which URLs name a page of this knot instance (spec §8). Pure, so the
 * paste step and its tests share one set of rules.
 *
 * Only this instance's own origin counts: `<origin>/doc/<uuid>`, with
 * anything after the id (`/permissions`, `/audit`, `?…`, `#…`) ignored, and
 * `<origin>/<code>`, the short link "Copy link" copies. A short code needs a
 * digit (`isShortCode`), which keeps the app's own top-level routes
 * (`/tasks`, `/graph`, `/archive`, …) from ever reading as one; the router
 * relies on the same rule for its `:code` route.
 */

import { isShortCode } from "../../lib/shortCode";

export type KnotUrl = { kind: "doc"; id: string } | { kind: "short"; code: string };

const DOC_PATH =
  /^\/doc\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?:\/|$)/i;

/** The page `url` names on the instance at `origin`, or null when it names
 *  none (another host, not a URL, not a page path). */
export function parseKnotUrl(url: string, origin: string): KnotUrl | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.origin !== origin) return null;
  const id = DOC_PATH.exec(parsed.pathname)?.[1];
  // Page ids are stored lowercase; the href should match what `[[` writes.
  if (id) return { kind: "doc", id: id.toLowerCase() };
  const code = parsed.pathname.slice(1);
  return isShortCode(code) ? { kind: "short", code } : null;
}
