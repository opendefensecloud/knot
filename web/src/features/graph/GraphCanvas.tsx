import { select } from "d3-selection";
import { zoom, zoomIdentity, type D3ZoomEvent, type ZoomBehavior, type ZoomTransform } from "d3-zoom";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react";

import type { Graph, GraphEdge } from "./buildGraph";
import { labelText, LABEL_ZOOM, nodeRadius, resolveSectionColours, useGraphTheme } from "./graphDraw";
import { undirectedEdges, useGraphSimulation } from "./useGraphSimulation";

export type GraphCanvasHandle = { zoomBy(factor: number): void; fit(): void; centreOn(id: string): void };
export type GraphCanvasProps = {
  graph: Graph;
  /** Page-tree lines: dashed, fainter, and part of the layout too. */
  extraEdges?: GraphEdge[];
  /** Pinned at the centre and drawn in the accent colour (the drawer's page). */
  centreId?: string | null;
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  onOpen: (id: string, newTab: boolean) => void;
  ariaLabel: string;
  /** Section id to palette index for the whole workspace (`sectionColours`
   *  of the unfiltered graph), so colours match across views. */
  colours?: ReadonlyMap<string, number>;
};

const NO_EDGES: GraphEdge[] = [];
const MIN_ZOOM = 0.1;
const MAX_ZOOM = 8;
/** `fit` never zooms in past this, so a tiny graph is not blown up. */
const FIT_MAX_ZOOM = 2;
const FIT_PADDING_PX = 40;
/** A press that moves less than this is a click, not a drag or a pan. */
const CLICK_SLOP_PX = 4;
/** Extra reach around a dot for the pointer to count as on it. */
const HIT_SLOP_PX = 4;
const LINE_ALPHA = 0.6;
const TREE_LINE_ALPHA = 0.35;
const FADED_ALPHA = 0.15;
const RING_WIDTH_PX = 2;
const RING_GAP_PX = 2;
const LABEL_FONT = "12px system-ui, sans-serif";
const LABEL_GAP_PX = 3;

function prefersReducedMotion(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function pixelRatio(): number {
  return window.devicePixelRatio || 1;
}

/** One pointer's press. Other pointers (a second finger) are ignored until
 *  it ends, so they can never strand a drag. */
type Press = { pointerId: number; id: string | null; startX: number; startY: number; dragging: boolean };

/** The page graph on one `<canvas>`: a force layout, pan and zoom, hover
 *  highlighting, click to select, click again (or Enter) to open. Shared by
 *  the workspace map and the page drawer. */
export const GraphCanvas = forwardRef<GraphCanvasHandle, GraphCanvasProps>(function GraphCanvas(
  { graph, extraEdges = NO_EDGES, centreId = null, selectedId, onSelect, onOpen, ariaLabel, colours },
  ref,
) {
  const [reducedMotion] = useState(prefersReducedMotion);
  const theme = useGraphTheme();
  const palette = useMemo(() => resolveSectionColours(graph, colours), [graph, colours]);
  /** One line per linked pair: direction shows only in the lists. */
  const lines = useMemo(() => undirectedEdges(graph.edges), [graph]);
  const neighbours = useMemo(() => {
    const adjacency = new Map<string, Set<string>>();
    for (const { source, target } of [...graph.edges, ...extraEdges]) {
      (adjacency.get(source) ?? adjacency.set(source, new Set()).get(source)!).add(target);
      (adjacency.get(target) ?? adjacency.set(target, new Set()).get(target)!).add(source);
    }
    return adjacency;
  }, [graph, extraEdges]);

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const zoomRef = useRef<ZoomBehavior<HTMLCanvasElement, unknown> | null>(null);
  const transformRef = useRef<ZoomTransform>(zoomIdentity);
  const sizeRef = useRef({ width: 0, height: 0 });
  const hoverRef = useRef<string | null>(null);
  const pressRef = useRef<Press | null>(null);
  const drawFrameRef = useRef<number | null>(null);
  const drawRef = useRef<() => void>(() => {});
  const hitTestRef = useRef<(clientX: number, clientY: number) => string | null>(() => null);

  // The page `centreOn` last asked for, kept centred while the layout moves.
  const followIdRef = useRef<string | null>(null);
  const followRef = useRef<() => void>(() => {});
  const onTick = useCallback(() => {
    followRef.current();
    drawRef.current();
  }, []);
  const simulation = useGraphSimulation(graph, extraEdges, { pinnedId: centreId, reducedMotion, onTick });
  const { positions } = simulation;

  const draw = () => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    const ratio = pixelRatio();
    const { x: panX, y: panY, k: scale } = transformRef.current;
    // A hover on a page that has since left the graph is no hover.
    const hovered = hoverRef.current !== null && graph.byId.has(hoverRef.current) ? hoverRef.current : null;
    const lit = hovered !== null ? new Set([hovered, ...(neighbours.get(hovered) ?? [])]) : null;

    context.setTransform(1, 0, 0, 1, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
    context.setTransform(ratio * scale, 0, 0, ratio * scale, ratio * panX, ratio * panY);

    context.lineWidth = 1 / scale;
    const strokeEdges = (edges: readonly GraphEdge[], baseAlpha: number, dashed: boolean) => {
      context.setLineDash(dashed ? [4 / scale, 4 / scale] : []);
      for (const { source, target } of edges) {
        const from = positions.get(source);
        const to = positions.get(target);
        if (!from || !to || source === target) continue;
        const ofHovered = source === hovered || target === hovered;
        context.globalAlpha = ofHovered ? 1 : lit ? baseAlpha * FADED_ALPHA : baseAlpha;
        context.strokeStyle = ofHovered ? theme.accent : theme.border;
        context.beginPath();
        context.moveTo(from.x, from.y);
        context.lineTo(to.x, to.y);
        context.stroke();
      }
    };
    strokeEdges(lines, LINE_ALPHA, false);
    strokeEdges(extraEdges, TREE_LINE_ALPHA, true);
    context.setLineDash([]);

    for (const node of graph.nodes) {
      const point = positions.get(node.id);
      if (!point) continue;
      const radius = nodeRadius(node.degree);
      const emphasised = node.id === selectedId || node.id === centreId;
      context.globalAlpha = lit && !lit.has(node.id) ? FADED_ALPHA : 1;
      context.fillStyle = emphasised ? theme.accent : (theme.palette[palette.get(node.section) ?? 0] ?? theme.fgMuted);
      context.beginPath();
      context.arc(point.x, point.y, radius, 0, 2 * Math.PI);
      context.fill();
      if (emphasised) {
        context.lineWidth = RING_WIDTH_PX / scale;
        context.strokeStyle = theme.accent;
        context.beginPath();
        context.arc(point.x, point.y, radius + (RING_GAP_PX + RING_WIDTH_PX / 2) / scale, 0, 2 * Math.PI);
        context.stroke();
      }
    }

    // Labels in screen pixels, so their size does not follow the zoom.
    let labelled: Set<string> | null = null;
    if (scale < LABEL_ZOOM) {
      labelled = new Set();
      for (const focus of [hovered, selectedId, centreId]) {
        if (focus === null) continue;
        labelled.add(focus);
        for (const other of neighbours.get(focus) ?? []) labelled.add(other);
      }
    }
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.font = LABEL_FONT;
    context.textAlign = "center";
    context.textBaseline = "top";
    context.lineJoin = "round";
    context.lineWidth = 3;
    const { width, height } = sizeRef.current;
    for (const node of graph.nodes) {
      if (labelled && !labelled.has(node.id)) continue;
      const point = positions.get(node.id);
      if (!point) continue;
      const screenX = panX + scale * point.x;
      const screenY = panY + scale * (point.y + nodeRadius(node.degree)) + LABEL_GAP_PX;
      if (screenX < -200 || screenX > width + 200 || screenY < -20 || screenY > height + 20) continue;
      const text = labelText(node);
      context.globalAlpha = lit && !lit.has(node.id) ? FADED_ALPHA : 1;
      context.strokeStyle = theme.bg;
      context.strokeText(text, screenX, screenY);
      context.fillStyle = theme.fg;
      context.fillText(text, screenX, screenY);
    }
    context.globalAlpha = 1;
  };

  const toGraph = (clientX: number, clientY: number): [number, number] => {
    const rect = canvasRef.current?.getBoundingClientRect();
    return transformRef.current.invert([clientX - (rect?.left ?? 0), clientY - (rect?.top ?? 0)]);
  };

  /** The node whose dot is under a client point (plus a little slack). */
  const hitTest = (clientX: number, clientY: number): string | null => {
    const [graphX, graphY] = toGraph(clientX, clientY);
    return simulation.hit(graphX, graphY, HIT_SLOP_PX / transformRef.current.k);
  };

  useLayoutEffect(() => {
    followRef.current = () => {
      const id = followIdRef.current;
      if (id === null) return;
      const point = positions.get(id);
      const canvas = canvasRef.current;
      if (!point || !canvas || !zoomRef.current) {
        followIdRef.current = null;
        return;
      }
      const { width, height } = sizeRef.current;
      const { k: scale } = transformRef.current;
      zoomRef.current.transform(
        select(canvas),
        zoomIdentity.translate(width / 2, height / 2).scale(scale).translate(-point.x, -point.y),
      );
      if (simulation.isSettled()) followIdRef.current = null;
    };
    drawRef.current = draw;
    hitTestRef.current = hitTest;
  });

  const requestDraw = useCallback(() => {
    if (drawFrameRef.current !== null) return;
    if (typeof window.requestAnimationFrame !== "function") {
      drawRef.current();
      return;
    }
    drawFrameRef.current = window.requestAnimationFrame(() => {
      drawFrameRef.current = null;
      drawRef.current();
    });
  }, []);

  // Pan and zoom, and the backing store following the canvas box.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const selection = select(canvas);
    const behaviour = zoom<HTMLCanvasElement, unknown>()
      .scaleExtent([MIN_ZOOM, MAX_ZOOM])
      .filter((event: MouseEvent | WheelEvent | TouchEvent) => {
        if (event.type === "wheel") return true;
        if (event.ctrlKey || ("button" in event && event.button !== 0)) return false;
        // A press on a dot drags the dot; only the background pans.
        const point = "touches" in event ? (event.touches.length === 1 ? event.touches[0] : null) : event;
        return !point || hitTestRef.current(point.clientX, point.clientY) === null;
      })
      .on("zoom", (event: D3ZoomEvent<HTMLCanvasElement, unknown>) => {
        transformRef.current = event.transform;
        // The user took the view: stop steering it.
        if (event.sourceEvent) followIdRef.current = null;
        requestDraw();
      });
    selection.call(behaviour).on("dblclick.zoom", null);
    zoomRef.current = behaviour;

    const resize = () => {
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      if (width === 0 || height === 0) return;
      const ratio = pixelRatio();
      const previous = sizeRef.current;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      sizeRef.current = { width, height };
      if (previous.width === 0 && previous.height === 0) {
        behaviour.transform(selection, zoomIdentity.translate(width / 2, height / 2));
      } else {
        const { k: scale } = transformRef.current;
        behaviour.translateBy(selection, (width - previous.width) / 2 / scale, (height - previous.height) / 2 / scale);
      }
      drawRef.current();
    };
    resize();
    const observer = typeof window.ResizeObserver === "function" ? new window.ResizeObserver(resize) : null;
    observer?.observe(canvas);

    return () => {
      observer?.disconnect();
      selection.on(".zoom", null);
      zoomRef.current = null;
      if (drawFrameRef.current !== null) window.cancelAnimationFrame(drawFrameRef.current);
      drawFrameRef.current = null;
    };
  }, [requestDraw]);

  // A new centre (the drawer opened another page) comes back to the middle
  // of the view at the current zoom: the layout pins it at graph origin, and
  // a pan or zoom since may have moved origin anywhere.
  const shownCentreRef = useRef(centreId);
  useEffect(() => {
    if (centreId === shownCentreRef.current) return;
    shownCentreRef.current = centreId;
    const canvas = canvasRef.current;
    const { width, height } = sizeRef.current;
    if (centreId === null || !canvas || !zoomRef.current || width === 0 || height === 0) return;
    followIdRef.current = null;
    zoomRef.current.transform(
      select(canvas),
      zoomIdentity.translate(width / 2, height / 2).scale(transformRef.current.k),
    );
  }, [centreId]);

  // A hovered page that leaves the graph takes its hover with it.
  useEffect(() => {
    if (hoverRef.current === null || graph.byId.has(hoverRef.current)) return;
    hoverRef.current = null;
    if (canvasRef.current) canvasRef.current.style.cursor = "";
  }, [graph]);

  useEffect(() => {
    drawRef.current();
  }, [graph, extraEdges, selectedId, centreId, theme, palette]);

  useImperativeHandle(
    ref,
    () => {
      const apply = (transform: ZoomTransform) => {
        const canvas = canvasRef.current;
        if (canvas && zoomRef.current) zoomRef.current.transform(select(canvas), transform);
      };
      return {
        zoomBy(factor) {
          // The user is steering now: stop pulling the followed page to the centre.
          followIdRef.current = null;
          const canvas = canvasRef.current;
          if (canvas && zoomRef.current) zoomRef.current.scaleBy(select(canvas), factor);
        },
        fit() {
          followIdRef.current = null;
          const { width, height } = sizeRef.current;
          if (width === 0 || height === 0) return;
          let [minX, minY, maxX, maxY] = [Infinity, Infinity, -Infinity, -Infinity];
          for (const node of graph.nodes) {
            const point = positions.get(node.id);
            if (!point) continue;
            const radius = nodeRadius(node.degree);
            minX = Math.min(minX, point.x - radius);
            minY = Math.min(minY, point.y - radius);
            maxX = Math.max(maxX, point.x + radius);
            maxY = Math.max(maxY, point.y + radius);
          }
          if (minX > maxX) return;
          const roomX = Math.max(width - 2 * FIT_PADDING_PX, width / 2);
          const roomY = Math.max(height - 2 * FIT_PADDING_PX, height / 2);
          const scale = Math.max(MIN_ZOOM, Math.min(roomX / (maxX - minX), roomY / (maxY - minY), FIT_MAX_ZOOM));
          apply(
            zoomIdentity
              .translate(width / 2, height / 2)
              .scale(scale)
              .translate(-(minX + maxX) / 2, -(minY + maxY) / 2),
          );
        },
        centreOn(id) {
          const point = positions.get(id);
          if (!point) return;
          const { width, height } = sizeRef.current;
          // Close enough to read the labels around it.
          const scale = Math.max(transformRef.current.k, LABEL_ZOOM);
          apply(zoomIdentity.translate(width / 2, height / 2).scale(scale).translate(-point.x, -point.y));
          // The layout may still be moving the page: keep it centred until it settles.
          followIdRef.current = simulation.isSettled() ? null : id;
        },
      };
    },
    [graph, positions, simulation],
  );

  /** The current press if `event` belongs to it. */
  const pressOf = (event: PointerEvent<HTMLCanvasElement>): Press | null => {
    const press = pressRef.current;
    return press && press.pointerId === event.pointerId ? press : null;
  };

  /** Ends `press` without a click, dropping any node it was dragging. */
  const endPress = (press: Press, clientX: number, clientY: number) => {
    pressRef.current = null;
    if (press.dragging && press.id !== null) {
      const [graphX, graphY] = toGraph(clientX, clientY);
      simulation.drag(press.id, graphX, graphY, "end");
    }
  };

  const onPointerDown = (event: PointerEvent<HTMLCanvasElement>) => {
    if (event.button !== 0) return;
    followIdRef.current = null;
    const current = pressRef.current;
    // A press on a dot holds capture and always ends in up, cancel or lost
    // capture; a background press has nothing to end, so a new one replaces it.
    if (current && current.id !== null && current.pointerId !== event.pointerId) return;
    const id = hitTest(event.clientX, event.clientY);
    pressRef.current = { pointerId: event.pointerId, id, startX: event.clientX, startY: event.clientY, dragging: false };
    if (id !== null) event.currentTarget.setPointerCapture?.(event.pointerId);
  };

  const onPointerMove = (event: PointerEvent<HTMLCanvasElement>) => {
    const stale = pressRef.current;
    // No button is down, so the press ended where we could not see it: a
    // background press released outside the canvas (d3-zoom pans without
    // capture), or a pointerup swallowed by a context menu (macOS Ctrl-click).
    if (stale && event.buttons === 0 && (stale.id === null || stale.pointerId === event.pointerId)) {
      endPress(stale, event.clientX, event.clientY);
    }
    if (pressRef.current) {
      const press = pressOf(event);
      if (!press || press.id === null) return; // another pointer, or d3-zoom is panning
      const [graphX, graphY] = toGraph(event.clientX, event.clientY);
      if (press.dragging) {
        simulation.drag(press.id, graphX, graphY, "move");
      } else if (Math.hypot(event.clientX - press.startX, event.clientY - press.startY) >= CLICK_SLOP_PX) {
        press.dragging = true;
        hoverRef.current = press.id;
        simulation.drag(press.id, graphX, graphY, "start");
      }
      return;
    }
    const id = hitTest(event.clientX, event.clientY);
    if (id !== hoverRef.current) {
      hoverRef.current = id;
      event.currentTarget.style.cursor = id !== null ? "pointer" : "";
      requestDraw();
    }
  };

  const onPointerUp = (event: PointerEvent<HTMLCanvasElement>) => {
    const press = pressOf(event);
    if (!press) return;
    pressRef.current = null;
    if (press.dragging && press.id !== null) {
      const [graphX, graphY] = toGraph(event.clientX, event.clientY);
      simulation.drag(press.id, graphX, graphY, "end");
      return;
    }
    if (Math.hypot(event.clientX - press.startX, event.clientY - press.startY) >= CLICK_SLOP_PX) return;
    if (press.id === null) onSelect(null);
    else if (event.ctrlKey || event.metaKey) onOpen(press.id, true);
    else if (press.id === selectedId) onOpen(press.id, false);
    else onSelect(press.id);
  };

  /** Pointer cancelled or capture lost: end the press without a click. */
  const onPointerCancel = (event: PointerEvent<HTMLCanvasElement>) => {
    const press = pressOf(event);
    if (press) endPress(press, event.clientX, event.clientY);
  };

  const onPointerLeave = (event: PointerEvent<HTMLCanvasElement>) => {
    if (pressRef.current || hoverRef.current === null) return;
    hoverRef.current = null;
    event.currentTarget.style.cursor = "";
    requestDraw();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLCanvasElement>) => {
    if (event.key === "Enter" && selectedId !== null) {
      event.preventDefault();
      onOpen(selectedId, false);
    }
  };

  return (
    <canvas
      ref={canvasRef}
      role="img"
      aria-label={ariaLabel}
      tabIndex={0}
      className="block h-full w-full touch-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerCancel}
      onLostPointerCapture={onPointerCancel}
      onPointerLeave={onPointerLeave}
      onKeyDown={onKeyDown}
    />
  );
});
