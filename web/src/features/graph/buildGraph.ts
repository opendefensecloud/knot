import type { Doc } from "../../lib/validators";

export type GraphNode = {
  id: string;
  title: string;
  icon: string | null;
  parentId: string | null;
  /** The id of the top-level ancestor this page belongs to. */
  section: string;
  /** Distinct neighbours, in either direction. */
  degree: number;
};
export type GraphEdge = { source: string; target: string };
export type Graph = {
  nodes: GraphNode[];
  edges: GraphEdge[];
  byId: ReadonlyMap<string, GraphNode>;
};

function assemble(nodes: GraphNode[], edges: GraphEdge[]): Graph {
  return { nodes, edges, byId: new Map(nodes.map((node) => [node.id, node])) };
}

/** Nodes keep the doc list's order (sidebar order within each parent). */
export function buildGraph(
  docs: readonly Doc[],
  links: readonly (readonly [string, string])[],
): Graph {
  const docsById = new Map(docs.map((doc) => [doc.id, doc]));

  const sectionOf = (startId: string): string => {
    const visited = new Set<string>([startId]);
    let currentId = startId;
    for (;;) {
      const parentId = docsById.get(currentId)?.parent_id ?? null;
      if (parentId === null || !docsById.has(parentId) || visited.has(parentId))
        return currentId;
      visited.add(parentId);
      currentId = parentId;
    }
  };

  const edges: GraphEdge[] = [];
  const neighbours = new Map<string, Set<string>>();
  for (const [source, target] of links) {
    if (!docsById.has(source) || !docsById.has(target)) continue;
    edges.push({ source, target });
    if (source === target) continue;
    for (const [from, to] of [
      [source, target],
      [target, source],
    ] as const) {
      const set = neighbours.get(from) ?? new Set<string>();
      set.add(to);
      neighbours.set(from, set);
    }
  }

  const nodes = docs.map<GraphNode>((doc) => ({
    id: doc.id,
    title: doc.title,
    icon: doc.icon,
    parentId: doc.parent_id,
    section: sectionOf(doc.id),
    degree: neighbours.get(doc.id)?.size ?? 0,
  }));
  return assemble(nodes, edges);
}

/** Pages within `depth` hops of the centre, links followed in either
 *  direction, with every edge between them. Empty if the centre is unknown. */
export function neighbourhood(
  graph: Graph,
  centreId: string,
  depth: 1 | 2,
): Graph {
  if (!graph.byId.has(centreId)) return assemble([], []);
  const adjacency = new Map<string, string[]>();
  for (const { source, target } of graph.edges) {
    (adjacency.get(source) ?? adjacency.set(source, []).get(source)!).push(
      target,
    );
    (adjacency.get(target) ?? adjacency.set(target, []).get(target)!).push(
      source,
    );
  }
  const included = new Set<string>([centreId]);
  let frontier = [centreId];
  for (let hop = 0; hop < depth; hop++) {
    const next: string[] = [];
    for (const id of frontier) {
      for (const other of adjacency.get(id) ?? []) {
        if (!included.has(other)) {
          included.add(other);
          next.push(other);
        }
      }
    }
    frontier = next;
  }
  const nodes = graph.nodes.filter((node) => included.has(node.id));
  const edges = graph.edges.filter(
    (e) => included.has(e.source) && included.has(e.target),
  );
  return assemble(nodes, edges);
}

/** Parent to child, where both are nodes of the graph. */
export function treeEdges(graph: Graph): GraphEdge[] {
  const edges: GraphEdge[] = [];
  for (const node of graph.nodes) {
    if (node.parentId !== null && graph.byId.has(node.parentId)) {
      edges.push({ source: node.parentId, target: node.id });
    }
  }
  return edges;
}

export function linkLists(
  graph: Graph,
  id: string,
): { linksTo: GraphNode[]; linkedFrom: GraphNode[] } {
  const linksTo = new Map<string, GraphNode>();
  const linkedFrom = new Map<string, GraphNode>();
  for (const { source, target } of graph.edges) {
    if (source === id && target !== id) {
      const node = graph.byId.get(target);
      if (node) linksTo.set(target, node);
    }
    if (target === id && source !== id) {
      const node = graph.byId.get(source);
      if (node) linkedFrom.set(source, node);
    }
  }
  const byTitle = (a: GraphNode, b: GraphNode) =>
    a.title.localeCompare(b.title);
  return {
    linksTo: [...linksTo.values()].sort(byTitle),
    linkedFrom: [...linkedFrom.values()].sort(byTitle),
  };
}
