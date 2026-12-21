/**
 * Every user-facing string of the page graph. There is no translation layer
 * in `web/src`; a later i18n pass touches this file only.
 * `…` is U+2026.
 */
export const copy = {
  title: "Graph",
  find: "Find a page",
  findPlaceholder: "Find a page…",
  findNoMatch: "No matching pages",
  orphans: "Orphans",
  tree: "Page tree",
  zoomIn: "Zoom in",
  zoomOut: "Zoom out",
  fit: "Fit",
  linksTo: "Links to",
  linkedFrom: "Linked from",
  none: "None",
  noPages: "No pages yet",
  noLinks: "No links between pages yet. Type [[ in a page to link another.",
  showOrphans: "Show orphans",
  loading: "Loading…",
  loadError: "Couldn't load the graph.",
  retry: "Retry",
  open: "Open full map",
  depth1: "1 step",
  depth2: "2 steps",
  pageNoLinks: "This page has no links yet.",
  untitled: "Untitled",
} as const;
