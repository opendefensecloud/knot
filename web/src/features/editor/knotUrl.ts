/**
 * Which URLs name a page of this knot instance (spec §8). Pure, so the
 * paste step, the editor's page pills and their tests share one set of
 * rules.
 *
 * Only this instance's own origin counts: `<origin>/doc/<uuid>`, with
 * anything after the id (`/permissions`, `/audit`, `?…`, `#…`) ignored, and
 * `<origin>/<code>`, the short link "Copy link" copies. A short code needs a
 * digit (`isShortCode`), which keeps the app's own top-level routes
 * (`/tasks`, `/graph`, `/archive`, …) from ever reading as one; the router
 * relies on the same rule for its `:code` route.
 *
 * `instancePageLink` reads a link already in a page: it also takes a
 * host-less `/doc/<uuid>…`, and keeps what followed the id, so a click can
 * open exactly what the address says.
 */

import { isShortCode } from "../../lib/shortCode";

export type KnotUrl = { kind: "doc"; id: string } | { kind: "short"; code: string };

const DOC_PATH =
  /^\/doc\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?:\/|$)/i;

/** A link to a page of this instance, written as an address. */
export type InstancePageLink = { id: string; path: string };

/** A link to a page of the instance at `origin` written as an address:
 *  `<origin>/doc/<uuid>…`, or host-less `/doc/<uuid>…` (starts with "/",
 *  not "//"). `id` is lower case; `path` is the in-app path to open:
 *  `/doc/<id>` with the id lower-cased (so the app's id-keyed caches and
 *  the sidebar's current page match), then whatever followed the id, the
 *  search and the hash, as written. Null for anything else, short links
 *  included. */
export function instancePageLink(href: string, origin: string): InstancePageLink | null {
  const hostLess = href.startsWith("/") && !href.startsWith("//");
  let parsed: URL;
  try {
    parsed = hostLess ? new URL(href, origin) : new URL(href);
  } catch {
    return null;
  }
  if (parsed.origin !== origin) return null;
  const writtenId = DOC_PATH.exec(parsed.pathname)?.[1];
  if (!writtenId) return null;
  // Page ids are stored lowercase; the href should match what `[[` writes.
  const id = writtenId.toLowerCase();
  const afterId = parsed.pathname.slice("/doc/".length + id.length);
  return { id, path: `/doc/${id}${afterId}${parsed.search}${parsed.hash}` };
}

/** The page `url` names on the instance at `origin`, or null when it names
 *  none (another host, not a URL, not a page path). Only absolute URLs. */
export function parseKnotUrl(url: string, origin: string): KnotUrl | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  const page = instancePageLink(url, origin);
  if (page) return { kind: "doc", id: page.id };
  if (parsed.origin !== origin) return null;
  const code = parsed.pathname.slice(1);
  return isShortCode(code) ? { kind: "short", code } : null;
}
