import type { QueryClient } from "@tanstack/react-query";

import { shortLinksApi } from "../../lib/shortLinks.api";
import type { PastedPageLinksOptions } from "./PastedPageLinksExtension";

/** The list caches a page's title is looked up in, in order of preference. */
const TITLE_LIST_KEYS = ["docs", "templates", "archive"] as const;

type ListedPages = { ok: { id: string; title: string }[] } | { error: unknown };

/** The cached lists (keys ["docs"], ["templates"], ["archive"], each holding
 *  { ok: {id, title}[] } | { error }), as stored: TanStack Query hands back
 *  the same object until the list changes. */
function cachedTitleLists(queryClient: QueryClient): (ListedPages | undefined)[] {
  return TITLE_LIST_KEYS.map((key) => queryClient.getQueryData<ListedPages>([key]));
}

/** Every listed page's title by id; the first list holding an id wins. */
function titlesById(lists: (ListedPages | undefined)[]): Map<string, string> {
  const titles = new Map<string, string>();
  for (const listed of lists) {
    if (!listed || !("ok" in listed)) continue;
    for (const { id, title } of listed.ok) {
      if (!titles.has(id)) titles.set(id, title);
    }
  }
  return titles;
}

/** A page's title from the doc list, template list or archive cache, or
 *  null. Scans the lists on each call; see `createPastedPageLinksOptions`
 *  for the indexed lookup the editor uses. */
export function cachedPageTitle(queryClient: QueryClient, id: string): string | null {
  return titlesById(cachedTitleLists(queryClient)).get(id) ?? null;
}

/** The options KnotEditor hands PastedPageLinksExtension. Both functions read
 *  live data at call time: the editor keeps the options it was created with.
 *  `getPageTitle` runs for every bare page address on every redecoration, so
 *  it indexes the lists by id and rebuilds the index only when one of them
 *  changes. */
export function createPastedPageLinksOptions(queryClient: QueryClient, origin: string): PastedPageLinksOptions {
  let indexedLists: (ListedPages | undefined)[] = [];
  let titleIndex = new Map<string, string>();
  return {
    origin,
    getPageTitle: (id) => {
      const currentLists = cachedTitleLists(queryClient);
      if (currentLists.some((listed, position) => listed !== indexedLists[position])) {
        indexedLists = currentLists;
        titleIndex = titlesById(currentLists);
      }
      return titleIndex.get(id) ?? null;
    },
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
