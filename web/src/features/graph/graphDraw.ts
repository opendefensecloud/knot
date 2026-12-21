import { useMemo } from "react";

import { useUi } from "../../stores/ui";
import type { Graph, GraphNode } from "./buildGraph";
import { copy } from "./copy";

export const GRAPH_PALETTE_SIZE = 8;
export const LABEL_MAX = 32;
/** Labels for all nodes from this zoom up. */
export const LABEL_ZOOM = 1.2;

/** Radius in px: grows with the square root of the degree, capped at 16. */
export function nodeRadius(degree: number): number {
  return Math.min(4 + 1.5 * Math.sqrt(degree), 16);
}

const graphemes =
  typeof Intl !== "undefined" && "Segmenter" in Intl
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

/** User-perceived characters (grapheme clusters; code points where
 *  `Intl.Segmenter` is missing), so truncation never splits an emoji. */
function characters(text: string): string[] {
  return graphemes ? Array.from(graphemes.segment(text), (part) => part.segment) : Array.from(text);
}

/** `icon title`, the title cut to 32 characters plus `…`; an empty title
 *  reads "Untitled". The limit applies to the title alone. */
export function labelText(node: Pick<GraphNode, "title" | "icon">): string {
  const trimmed = node.title.trim();
  const parts = characters(trimmed === "" ? copy.untitled : trimmed);
  const title =
    parts.length > LABEL_MAX ? `${parts.slice(0, LABEL_MAX).join("").trimEnd()}…` : parts.join("");
  return node.icon ? `${node.icon} ${title}` : title;
}

/** Section id to palette index, in first-appearance order, cycling. */
export function sectionColours(graph: Graph): ReadonlyMap<string, number> {
  const colours = new Map<string, number>();
  for (const { section } of graph.nodes) {
    if (!colours.has(section)) colours.set(section, colours.size % GRAPH_PALETTE_SIZE);
  }
  return colours;
}

/** The palette index of every section in `graph`. A supplied map (the
 *  whole workspace's `sectionColours`) wins, so a section keeps its colour in
 *  any subgraph; a section it lacks cycles on after the known ones. Without
 *  a map, the graph's own order decides. */
export function resolveSectionColours(
  graph: Graph,
  colours?: ReadonlyMap<string, number>,
): ReadonlyMap<string, number> {
  if (!colours) return sectionColours(graph);
  const resolved = new Map(colours);
  for (const { section } of graph.nodes) {
    if (!resolved.has(section)) resolved.set(section, resolved.size % GRAPH_PALETTE_SIZE);
  }
  return resolved;
}

export type GraphTheme = {
  palette: string[];
  accent: string;
  border: string;
  fg: string;
  fgMuted: string;
  bg: string;
};

export function readGraphTheme(root: HTMLElement = document.documentElement): GraphTheme {
  const style = window.getComputedStyle(root);
  const token = (name: string) => style.getPropertyValue(`--color-${name}`).trim();
  return {
    palette: Array.from({ length: GRAPH_PALETTE_SIZE }, (_, index) => token(`graph-${index + 1}`)),
    accent: token("accent"),
    border: token("border"),
    fg: token("fg"),
    fgMuted: token("fg-muted"),
    bg: token("bg"),
  };
}

/** The graph colours of the skin showing. The store's `skin` changes only
 *  after `stampSkin` has written `<html data-skin>`, so the read in the
 *  render that follows sees the new skin's tokens. */
export function useGraphTheme(): GraphTheme {
  const skin = useUi((state) => state.skin);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `skin` is the invalidation key
  return useMemo(() => readGraphTheme(), [skin]);
}
