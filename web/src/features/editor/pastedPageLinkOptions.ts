import type { QueryClient } from "@tanstack/react-query";

import { shortLinksApi } from "../../lib/shortLinks.api";
import type { PastedPageLinksOptions } from "./PastedPageLinksExtension";

/** A page's title from the doc list, template list or archive cache (keys
 *  ["docs"], ["templates"], ["archive"], each holding
 *  { ok: {id, title}[] } | { error }), or null. */
export function cachedPageTitle(queryClient: QueryClient, id: string): string | null {
  for (const key of ["docs", "templates", "archive"]) {
    const listed = queryClient.getQueryData<{ ok: { id: string; title: string }[] } | { error: unknown }>([key]);
    const page = listed && "ok" in listed ? listed.ok.find((entry) => entry.id === id) : undefined;
    if (page) return page.title;
  }
  return null;
}

/** The options KnotEditor hands PastedPageLinksExtension. Both functions read
 *  live data at call time: the editor keeps the options it was created with. */
export function createPastedPageLinksOptions(queryClient: QueryClient, origin: string): PastedPageLinksOptions {
  return {
    origin,
    getPageTitle: (id) => cachedPageTitle(queryClient, id),
    resolveShortCode: async (code) => {
      try {
        const result = await shortLinksApi.resolve(code);
        return "ok" in result ? result.ok.doc_id : null;
      } catch {
        return null;
      }
    },
  };
}
