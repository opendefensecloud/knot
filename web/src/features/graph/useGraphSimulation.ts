import {
  forceCenter,
  forceCollide,
  forceLink,
  forceManyBody,
  forceSimulation,
  type ForceLink,
  type Simulation,
  type SimulationLinkDatum,
  type SimulationNodeDatum,
} from "d3-force";
import { useEffect, useMemo, useRef, useState, type RefObject } from "react";

import type { Graph, GraphEdge } from "./buildGraph";
import { nodeRadius } from "./graphDraw";

type SimNode = SimulationNodeDatum & { id: string; x: number; y: number; radius: number };
type SimLink = SimulationLinkDatum<SimNode>;

export type GraphSimulation = {
  /** Graph coordinates by node id; updated in place as the layout moves. */
  positions: ReadonlyMap<string, { x: number; y: number }>;
  /** The node whose dot covers (x, y), give or take `slack`; see `nodeAt`. */
  hit: (x: number, y: number, slack: number) => string | null;
  /** Move a node by hand: it stays pinned where it is dropped. */
  drag: (id: string, x: number, y: number, phase: "start" | "move" | "end") => void;
  /** True once the layout has cooled and nothing is moving any more. */
  isSettled: () => boolean;
};

export type GraphSimulationOptions = {
  /** Held at 0,0 and never dragged (the drawer's current page). */
  pinnedId: string | null;
  /** Settle off-screen and draw once when done, instead of animating. */
  reducedMotion: boolean;
  /** Called after the positions change. */
  onTick: () => void;
};

const SETTLE_TICKS = 300;
/** Node-ticks one frame may spend settling under reduced motion (about
 *  15 ms on a laptop). A small graph settles at once; a large one spreads
 *  its ticks over frames instead of freezing the page. */
const SETTLE_WORK_PER_FRAME = 4000;
/** Alpha for a reheat after a change to the graph or the pin. */
const GENTLE_REHEAT = 0.3;
/** Alpha target while a node is dragged. */
const DRAG_HEAT = 0.3;
const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));

function spiralPoint(index: number): { x: number; y: number } {
  const radius = 10 * Math.sqrt(0.5 + index);
  const angle = index * GOLDEN_ANGLE;
  return { x: radius * Math.cos(angle), y: radius * Math.sin(angle) };
}

function structureKey(graph: Graph, extraEdges: readonly GraphEdge[]): string {
  const ids = graph.nodes.map((node) => `${node.id}:${node.degree}`).sort();
  const edges = [...graph.edges, ...extraEdges].map((edge) => `${edge.source}>${edge.target}`).sort();
  return `${ids.join(",")}|${edges.join(",")}`;
}

/** One edge per linked pair, whichever way the links run, without self-links.
 *  Two pages that link each other get one line and one spring: direction
 *  shows only in the lists. Keeps the first edge seen for each pair. */
export function undirectedEdges(edges: readonly GraphEdge[]): GraphEdge[] {
  const seenPairs = new Set<string>();
  const unique: GraphEdge[] = [];
  for (const edge of edges) {
    if (edge.source === edge.target) continue;
    const pairKey = edge.source < edge.target ? `${edge.source}\n${edge.target}` : `${edge.target}\n${edge.source}`;
    if (seenPairs.has(pairKey)) continue;
    seenPairs.add(pairKey);
    unique.push(edge);
  }
  return unique;
}

/** The node whose dot contains (x, y), give or take `slack`. Where dots
 *  overlap or sit close, the one whose edge is nearest (distance minus
 *  radius) wins, so a big dot's rim beats a small neighbour's centre. */
export function nodeAt(
  nodes: Iterable<{ id: string; x: number; y: number; radius: number }>,
  x: number,
  y: number,
  slack: number,
): string | null {
  let bestId: string | null = null;
  let bestGap = slack;
  for (const node of nodes) {
    const gap = Math.hypot(node.x - x, node.y - y) - node.radius;
    if (gap <= bestGap) {
      bestGap = gap;
      bestId = node.id;
    }
  }
  return bestId;
}

function requestFrame(callback: () => void): number | null {
  return typeof window.requestAnimationFrame === "function" ? window.requestAnimationFrame(callback) : null;
}

/** Runs `SETTLE_TICKS` ticks off-screen, as many per frame as the work budget
 *  allows, then cools the layout and calls `onSettled` once. The pending frame
 *  is kept in `frameRef`, so whoever cancels that frame stops the settle. */
function settleInChunks(
  simulation: Simulation<SimNode, SimLink>,
  frameRef: RefObject<number | null>,
  onSettled: () => void,
): void {
  if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
  const ticksPerFrame = Math.max(1, Math.floor(SETTLE_WORK_PER_FRAME / Math.max(1, simulation.nodes().length)));
  let remaining = SETTLE_TICKS;
  const chunk = () => {
    frameRef.current = null;
    while (remaining > 0) {
      const ticks = Math.min(remaining, ticksPerFrame);
      simulation.tick(ticks);
      remaining -= ticks;
      if (remaining > 0) {
        frameRef.current = requestFrame(chunk);
        if (frameRef.current !== null) return;
      }
    }
    simulation.alpha(0);
    onSettled();
  };
  chunk();
}

/** A `d3-force` layout of `graph` plus `extraEdges`. Positions live in a
 *  stable map, never in React state; animation frames run only while the
 *  layout is hot or a node is dragged. A new `graph` keeps the positions of
 *  the nodes it shares with the old one and reheats gently only if its
 *  nodes or edges differ. */
export function useGraphSimulation(
  graph: Graph,
  extraEdges: GraphEdge[],
  opts: GraphSimulationOptions,
): GraphSimulation {
  const { pinnedId, reducedMotion, onTick } = opts;
  const [positions] = useState(() => new Map<string, SimNode>());
  const simulationRef = useRef<Simulation<SimNode, SimLink> | null>(null);
  const frameRef = useRef<number | null>(null);
  const draggingRef = useRef<string | null>(null);
  const structureRef = useRef<string | null>(null);
  const pinnedRef = useRef<string | null>(null);
  const reducedMotionRef = useRef(reducedMotion);
  const onTickRef = useRef(onTick);
  const stepRef = useRef<() => void>(() => {});

  useEffect(() => {
    onTickRef.current = onTick;
  }, [onTick]);

  useEffect(() => {
    reducedMotionRef.current = reducedMotion;
    const simulation =
      simulationRef.current ??
      (simulationRef.current = forceSimulation<SimNode, SimLink>()
        .stop()
        .force("charge", forceManyBody<SimNode>().strength(-60))
        .force("center", forceCenter<SimNode>(0, 0))
        .force("collide", forceCollide<SimNode>((node) => node.radius + 2))
        .force(
          "link",
          forceLink<SimNode, SimLink>()
            .id((node) => node.id)
            .distance(40),
        ));

    const key = structureKey(graph, extraEdges);
    const structureChanged = key !== structureRef.current;
    const pinChanged = pinnedId !== pinnedRef.current;
    const firstLayout = structureRef.current === null;
    structureRef.current = key;

    if (structureChanged) {
      const allEdges = [...undirectedEdges(graph.edges), ...extraEdges];
      const neighbours = new Map<string, string[]>();
      for (const { source, target } of allEdges) {
        if (source === target) continue;
        (neighbours.get(source) ?? neighbours.set(source, []).get(source)!).push(target);
        (neighbours.get(target) ?? neighbours.set(target, []).get(target)!).push(source);
      }
      const previous = new Map(positions);
      positions.clear();
      const nodes = graph.nodes.map<SimNode>((graphNode, index) => {
        const kept = previous.get(graphNode.id);
        if (kept) {
          kept.radius = nodeRadius(graphNode.degree);
          positions.set(graphNode.id, kept);
          return kept;
        }
        const placed = (neighbours.get(graphNode.id) ?? [])
          .map((id) => previous.get(id))
          .find((node) => node !== undefined);
        // A new node starts beside a neighbour that already has a place,
        // otherwise on the spiral `d3-force` itself would use.
        const offset = spiralPoint(index);
        const seed = placed ? { x: placed.x + offset.x / 4, y: placed.y + offset.y / 4 } : offset;
        const created: SimNode = { id: graphNode.id, radius: nodeRadius(graphNode.degree), ...seed };
        positions.set(graphNode.id, created);
        return created;
      });
      simulation.nodes(nodes);
      const links: SimLink[] = allEdges
        .filter((edge) => edge.source !== edge.target && positions.has(edge.source) && positions.has(edge.target))
        .map((edge) => ({ source: edge.source, target: edge.target }));
      simulation.force<ForceLink<SimNode, SimLink>>("link")!.links(links);
    }

    if (pinChanged || structureChanged) {
      const oldPin = pinnedRef.current !== null ? positions.get(pinnedRef.current) : undefined;
      if (oldPin && pinChanged) {
        oldPin.fx = null;
        oldPin.fy = null;
      }
      pinnedRef.current = pinnedId;
      const pin = pinnedId !== null ? positions.get(pinnedId) : undefined;
      if (pin && pinChanged && !firstLayout) {
        // Move the whole layout so the new pin is at the origin: the pages
        // around it keep their places relative to it instead of the pin
        // jumping across the layout. Dragged dots stay where they were
        // dropped relative to the rest.
        const shiftX = pin.x;
        const shiftY = pin.y;
        for (const node of positions.values()) {
          node.x -= shiftX;
          node.y -= shiftY;
          if (node.fx != null) node.fx -= shiftX;
          if (node.fy != null) node.fy -= shiftY;
        }
      }
      if (pin) {
        pin.fx = 0;
        pin.fy = 0;
        pin.x = 0;
        pin.y = 0;
      }
      simulation.alpha(firstLayout ? 1 : Math.max(simulation.alpha(), GENTLE_REHEAT));
    }

    const step = () => {
      frameRef.current = null;
      simulation.tick();
      onTickRef.current();
      if (simulation.alpha() >= simulation.alphaMin() || draggingRef.current !== null) {
        frameRef.current = requestFrame(step);
      }
    };
    stepRef.current = step;

    if (reducedMotion) {
      if (simulation.alpha() >= simulation.alphaMin()) {
        settleInChunks(simulation, frameRef, () => onTickRef.current());
      } else {
        simulation.alpha(0);
        onTickRef.current();
      }
    } else if (simulation.alpha() >= simulation.alphaMin()) {
      frameRef.current = requestFrame(step);
    } else {
      onTickRef.current();
    }

    return () => {
      if (frameRef.current !== null) window.cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    };
  }, [graph, extraEdges, pinnedId, reducedMotion, positions]);

  useEffect(
    () => () => {
      simulationRef.current?.stop();
    },
    [],
  );

  return useMemo<GraphSimulation>(
    () => ({
      positions,
      hit: (x, y, slack) => nodeAt(positions.values(), x, y, slack),
      isSettled: () => {
        const simulation = simulationRef.current;
        return !simulation || (simulation.alpha() < simulation.alphaMin() && draggingRef.current === null);
      },
      drag: (id, x, y, phase) => {
        const simulation = simulationRef.current;
        if (!simulation) return;
        const node = positions.get(id);
        if (!node || id === pinnedRef.current) {
          // The node left the graph or became the pin mid-drag: there is
          // nothing to move, but the drag itself must still end.
          if (phase === "end" && draggingRef.current !== null) {
            draggingRef.current = null;
            if (reducedMotionRef.current) {
              simulation.alpha(GENTLE_REHEAT);
              settleInChunks(simulation, frameRef, () => onTickRef.current());
            } else {
              simulation.alphaTarget(0);
              if (frameRef.current === null) frameRef.current = requestFrame(() => stepRef.current());
            }
          }
          return;
        }
        node.fx = x;
        node.fy = y;
        node.x = x;
        node.y = y;
        if (reducedMotionRef.current) {
          draggingRef.current = phase === "end" ? null : id;
          // Hold everything still while a dot is dragged; settle after the drop.
          if (phase === "start" && frameRef.current !== null) {
            window.cancelAnimationFrame(frameRef.current);
            frameRef.current = null;
          }
          onTickRef.current();
          if (phase === "end") {
            simulation.alpha(GENTLE_REHEAT);
            settleInChunks(simulation, frameRef, () => onTickRef.current());
          }
          return;
        }
        if (phase === "start") {
          draggingRef.current = id;
          simulation.alphaTarget(DRAG_HEAT);
          if (simulation.alpha() < DRAG_HEAT) simulation.alpha(DRAG_HEAT);
        } else if (phase === "end") {
          draggingRef.current = null;
          simulation.alphaTarget(0);
        }
        if (frameRef.current === null) frameRef.current = requestFrame(() => stepRef.current());
      },
    }),
    [positions],
  );
}
