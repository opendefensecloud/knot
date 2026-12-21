import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";

import { docsApi } from "../docs/docs.api";
import { buildGraph, type Graph } from "./buildGraph";
import { graphApi } from "./graph.api";

export type GraphData = {
  status: "loading" | "error" | "ready";
  graph: Graph | null;
  retry: () => void;
};

const FRESH = {
  refetchOnMount: "always",
  refetchOnWindowFocus: "always",
} as const;

/** The page graph: the doc list plus the link pairs, refetched whenever the
 *  view opens so links added since are shown. */
export function useGraphData(): GraphData {
  const docsQuery = useQuery({
    queryKey: ["docs"],
    queryFn: () => docsApi.list(),
    ...FRESH,
  });
  const linksQuery = useQuery({
    queryKey: ["graph"],
    queryFn: () => graphApi.links(),
    ...FRESH,
  });

  const docs =
    docsQuery.data && "ok" in docsQuery.data ? docsQuery.data.ok : null;
  const links =
    linksQuery.data && "ok" in linksQuery.data
      ? linksQuery.data.ok.links
      : null;

  const graph = useMemo(
    () => (docs && links ? buildGraph(docs, links) : null),
    [docs, links],
  );

  // The last graph that was built. A later failed answer (a window-focus
  // refetch, say) must not replace a usable map with the error screen.
  const [lastGood, setLastGood] = useState<Graph | null>(null);
  if (graph && graph !== lastGood) setLastGood(graph);
  const shown = graph ?? lastGood;

  const failed =
    docsQuery.isError ||
    linksQuery.isError ||
    (docsQuery.data !== undefined && "error" in docsQuery.data) ||
    (linksQuery.data !== undefined && "error" in linksQuery.data);

  const { refetch: refetchDocs } = docsQuery;
  const { refetch: refetchLinks } = linksQuery;
  const retry = () => {
    void refetchDocs();
    void refetchLinks();
  };

  if (shown) return { status: "ready", graph: shown, retry };
  const refetching = docsQuery.isFetching || linksQuery.isFetching;
  // With nothing built yet, a failure stays visible only once the refetch has
  // settled, so Retry and a reopened view show progress instead of the stale error.
  if (failed && refetching) return { status: "loading", graph: null, retry };
  if (failed) return { status: "error", graph: null, retry };
  return { status: "loading", graph: null, retry };
}
