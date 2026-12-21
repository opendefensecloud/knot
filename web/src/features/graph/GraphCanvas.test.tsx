import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { createRef, type Ref } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Graph, GraphEdge, GraphNode } from "./buildGraph";
import { GraphCanvas, type GraphCanvasHandle } from "./GraphCanvas";
import { nodeAt, undirectedEdges, useGraphSimulation, type GraphSimulation } from "./useGraphSimulation";

function graphOf(ids: string[], links: [string, string][]): Graph {
  const degree = new Map<string, number>();
  for (const [source, target] of links) {
    degree.set(source, (degree.get(source) ?? 0) + 1);
    degree.set(target, (degree.get(target) ?? 0) + 1);
  }
  const nodes = ids.map<GraphNode>((id) => ({
    id,
    title: id,
    icon: null,
    parentId: null,
    section: id,
    degree: degree.get(id) ?? 0,
  }));
  const edges = links.map<GraphEdge>(([source, target]) => ({ source, target }));
  return { nodes, edges, byId: new Map(nodes.map((node) => [node.id, node])) };
}

const FIVE = graphOf(
  ["a", "b", "c", "d", "e"],
  [
    ["a", "b"],
    ["a", "c"],
    ["b", "d"],
    ["c", "e"],
  ],
);
const NO_EDGES: GraphEdge[] = [];

type ProbeProps = {
  graph: Graph;
  pinnedId?: string | null;
  reducedMotion?: boolean;
  onTick?: () => void;
  capture: (simulation: GraphSimulation) => void;
};

function Probe({ graph, pinnedId = null, reducedMotion = true, onTick = () => {}, capture }: ProbeProps) {
  const simulation = useGraphSimulation(graph, NO_EDGES, { pinnedId, reducedMotion, onTick });
  capture(simulation);
  return null;
}

function renderProbe(props: Omit<ProbeProps, "capture">) {
  let latest: GraphSimulation | null = null;
  const capture = (simulation: GraphSimulation) => {
    latest = simulation;
  };
  const view = render(<Probe {...props} capture={capture} />);
  return {
    simulation: () => latest!,
    rerender: (next: Omit<ProbeProps, "capture">) => view.rerender(<Probe {...next} capture={capture} />),
    unmount: view.unmount,
  };
}

function snapshot(positions: ReadonlyMap<string, { x: number; y: number }>) {
  return new Map([...positions].map(([id, { x, y }]) => [id, { x, y }]));
}

function stubReducedMotion(matches: boolean) {
  vi.stubGlobal(
    "matchMedia",
    vi.fn((query: string) => ({
      matches: matches && query === "(prefers-reduced-motion: reduce)",
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    })),
  );
}

type CanvasProps = Partial<Parameters<typeof GraphCanvas>[0]> & { ref?: Ref<GraphCanvasHandle> };

function renderCanvas(props: CanvasProps = {}) {
  const onSelect = vi.fn();
  const onOpen = vi.fn();
  const element = (next: CanvasProps) => (
    <GraphCanvas
      graph={FIVE}
      selectedId={null}
      onSelect={onSelect}
      onOpen={onOpen}
      ariaLabel="Graph of 5 pages and 4 links"
      {...next}
    />
  );
  const view = render(element(props));
  return { onSelect, onOpen, rerender: (next: CanvasProps) => view.rerender(element(next)) };
}

/** A 2D context that does nothing but note the alpha of every `fill`. */
function fakeContext() {
  const fillAlphas: number[] = [];
  const state: Record<string | symbol, unknown> = { globalAlpha: 1 };
  const proxy = new Proxy(state, {
    get(target, key) {
      if (key === "fill") return () => fillAlphas.push(target.globalAlpha as number);
      return key in target ? target[key] : () => {};
    },
    set(target, key, value) {
      target[key] = value;
      return true;
    },
  });
  return { context: proxy as unknown as CanvasRenderingContext2D, fillAlphas };
}

type FrameQueue = Map<number, FrameRequestCallback>;

/** Animation frames that run only when `drain` says so. */
function queueFrames(): FrameQueue {
  const pending: FrameQueue = new Map();
  let nextId = 0;
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
    pending.set(++nextId, callback);
    return nextId;
  });
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
    pending.delete(id);
  });
  return pending;
}

/** Runs queued frames in order until none is left (at most 1000); returns how many ran. */
function drain(pending: FrameQueue): number {
  let frames = 0;
  while (pending.size > 0 && frames < 1000) {
    const [id, callback] = pending.entries().next().value!;
    pending.delete(id);
    act(() => callback(0));
    frames++;
  }
  return frames;
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("GraphCanvas", () => {
  it("renders a labelled img canvas and survives a null context", () => {
    renderCanvas();
    const canvas = screen.getByRole("img", { name: "Graph of 5 pages and 4 links" });
    expect(canvas.tagName).toBe("CANVAS");
    expect(canvas).toHaveAttribute("tabindex", "0");
  });

  it("reduced motion settles every node to a finite position without animation frames", () => {
    stubReducedMotion(true);
    const requestFrame = vi.spyOn(window, "requestAnimationFrame");
    const onTick = vi.fn();
    renderCanvas();
    const probe = renderProbe({ graph: FIVE, reducedMotion: window.matchMedia("(prefers-reduced-motion: reduce)").matches, onTick });
    const { positions } = probe.simulation();
    expect(positions.size).toBe(5);
    for (const { x, y } of positions.values()) {
      expect(Number.isFinite(x)).toBe(true);
      expect(Number.isFinite(y)).toBe(true);
    }
    expect(onTick).toHaveBeenCalledTimes(1);
    expect(requestFrame).not.toHaveBeenCalled();
  });

  it("pinned centre stays at 0,0", () => {
    const probe = renderProbe({ graph: FIVE, pinnedId: "c" });
    expect(snapshot(probe.simulation().positions).get("c")).toEqual({ x: 0, y: 0 });
    act(() => {
      probe.simulation().drag("c", 50, 50, "start");
      probe.simulation().drag("c", 80, 80, "end");
    });
    expect(snapshot(probe.simulation().positions).get("c")).toEqual({ x: 0, y: 0 });
  });

  it("zoomBy, fit and centreOn don't throw without a context", () => {
    const ref = createRef<GraphCanvasHandle>();
    renderCanvas({ ref });
    expect(ref.current).not.toBeNull();
    act(() => {
      ref.current!.zoomBy(1.5);
      ref.current!.zoomBy(0.5);
      ref.current!.fit();
      ref.current!.centreOn("a");
      ref.current!.centreOn("missing");
    });
  });

  /** A canvas whose context records where each dot lands on screen. */
  function recordDots() {
    const pending = queueFrames();
    vi.spyOn(HTMLCanvasElement.prototype, "clientWidth", "get").mockReturnValue(200);
    vi.spyOn(HTMLCanvasElement.prototype, "clientHeight", "get").mockReturnValue(100);
    const screenOf: { x: number; y: number; scale: number }[] = [];
    let transform = [1, 0, 0, 1, 0, 0];
    const context = new Proxy<Record<string | symbol, unknown>>(
      {},
      {
        get(target, key) {
          if (key === "setTransform") return (...args: number[]) => (transform = args);
          if (key === "arc") {
            return (x: number, y: number) =>
              screenOf.push({
                x: transform[0]! * x + transform[4]!,
                y: transform[3]! * y + transform[5]!,
                scale: transform[0]!,
              });
          }
          return key in target ? target[key] : () => {};
        },
        set(target, key, value) {
          target[key] = value;
          return true;
        },
      },
    );
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as unknown as CanvasRenderingContext2D);
    return { pending, screenOf };
  }

  it("centreOn keeps the page centred while the layout is still moving", () => {
    const { pending, screenOf } = recordDots();
    const ref = createRef<GraphCanvasHandle>();
    renderCanvas({ ref });
    act(() => ref.current!.centreOn("a"));
    drain(pending);
    // Node "a" is the first dot of the last full draw.
    const lastA = screenOf[screenOf.length - FIVE.nodes.length]!;
    expect(lastA.x).toBeCloseTo(100, 3);
    expect(lastA.y).toBeCloseTo(50, 3);
  });

  it.each([false, true])(
    "a new centre comes back to the middle of the view after a pan, at the same zoom (reduced motion %s)",
    (reducedMotion) => {
      stubReducedMotion(reducedMotion);
      const { pending, screenOf } = recordDots();
      const ref = createRef<GraphCanvasHandle>();
      const view = renderCanvas({ ref, centreId: "a" });
      drain(pending);
      // Look closely at another page: graph origin, where the pin sits, leaves the middle.
      act(() => ref.current!.centreOn("d"));
      drain(pending);
      const zoomed = screenOf[screenOf.length - 1]!.scale;
      expect(zoomed).toBeGreaterThan(1);

      // The drawer navigates to "b": it becomes the centre.
      view.rerender({ ref, centreId: "b" });
      drain(pending);
      // Node "b" is the second dot of the last full draw.
      const lastB = screenOf[screenOf.length - FIVE.nodes.length + 1]!;
      expect(lastB.x).toBeCloseTo(100, 3);
      expect(lastB.y).toBeCloseTo(50, 3);
      expect(lastB.scale).toBeCloseTo(zoomed, 6);
    },
  );

  it("a new centre moves the whole layout with it instead of jumping across it", () => {
    const pending = queueFrames();
    const probe = renderProbe({ graph: FIVE, pinnedId: "a", reducedMotion: false });
    drain(pending);
    const before = snapshot(probe.simulation().positions);
    const oldB = before.get("b")!;
    expect(Math.hypot(oldB.x, oldB.y)).toBeGreaterThan(1);
    probe.rerender({ graph: FIVE, pinnedId: "b", reducedMotion: false });
    // The first frame after the change, before the layout reheats.
    const after = snapshot(probe.simulation().positions);
    expect(after.get("b")).toEqual({ x: 0, y: 0 });
    for (const [id, { x, y }] of before) {
      expect(after.get(id)!.x).toBeCloseTo(x - oldB.x, 6);
      expect(after.get(id)!.y).toBeCloseTo(y - oldB.y, 6);
    }
  });

  it.each([
    ["fit", (handle: GraphCanvasHandle) => handle.fit()],
    ["zoomBy", (handle: GraphCanvasHandle) => handle.zoomBy(0.5)],
  ])("%s ends the follow of a centred page instead of being snapped back", (_name, press) => {
    const { pending, screenOf } = recordDots();
    const ref = createRef<GraphCanvasHandle>();
    renderCanvas({ ref });
    act(() => ref.current!.centreOn("a"));
    act(() => press(ref.current!));
    drain(pending);
    // The layout keeps moving "a" after the press; the view must not chase it
    // back to the centre.
    const lastA = screenOf[screenOf.length - FIVE.nodes.length]!;
    expect(Math.hypot(lastA.x - 100, lastA.y - 50)).toBeGreaterThan(0.5);
  });

  it("a dragged node stays pinned where it was dropped", () => {
    const probe = renderProbe({ graph: FIVE });
    act(() => {
      probe.simulation().drag("e", 200, -120, "start");
      probe.simulation().drag("e", 240, -150, "move");
      probe.simulation().drag("e", 250, -160, "end");
    });
    expect(snapshot(probe.simulation().positions).get("e")).toEqual({ x: 250, y: -160 });
  });

  it("a refetch with the same pages and links keeps every position and schedules no frame", () => {
    const pending = queueFrames();
    const probe = renderProbe({ graph: FIVE, reducedMotion: false });
    drain(pending);
    const before = snapshot(probe.simulation().positions);
    const refetched = graphOf(
      ["a", "b", "c", "d", "e"],
      [
        ["c", "e"],
        ["b", "d"],
        ["a", "c"],
        ["a", "b"],
      ],
    );
    probe.rerender({ graph: refetched, reducedMotion: false });
    expect(snapshot(probe.simulation().positions)).toEqual(before);
    expect(pending.size).toBe(0);
  });

  it("a new page keeps the old positions, starts beside its neighbour and reheats", () => {
    const requestFrame = vi.spyOn(window, "requestAnimationFrame").mockImplementation(() => 7);
    const cancelFrame = vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
    const probe = renderProbe({ graph: FIVE, reducedMotion: false });
    const before = snapshot(probe.simulation().positions);
    requestFrame.mockClear();

    const grown = graphOf(
      ["a", "b", "c", "d", "e", "f"],
      [
        ["a", "b"],
        ["a", "c"],
        ["b", "d"],
        ["c", "e"],
        ["e", "f"],
      ],
    );
    probe.rerender({ graph: grown, reducedMotion: false });
    const after = snapshot(probe.simulation().positions);
    for (const [id, position] of before) expect(after.get(id)).toEqual(position);
    const added = after.get("f")!;
    const neighbour = after.get("e")!;
    expect(Math.hypot(added.x - neighbour.x, added.y - neighbour.y)).toBeLessThan(30);
    expect(requestFrame).toHaveBeenCalledTimes(1);

    cancelFrame.mockClear();
    probe.unmount();
    expect(cancelFrame).toHaveBeenCalledWith(7);
  });

  it("animation stops once the layout cools, leaving no frame behind", () => {
    const pending = queueFrames();
    const onTick = vi.fn();
    renderProbe({ graph: FIVE, reducedMotion: false, onTick });
    const frames = drain(pending);
    expect(pending.size).toBe(0);
    expect(frames).toBeGreaterThan(10);
    expect(frames).toBeLessThan(1000);
    expect(onTick).toHaveBeenCalledTimes(frames);
  });

  it.each([
    ["leaves the graph", { graph: graphOf(["a", "b", "c", "d"], [["a", "b"], ["a", "c"], ["b", "d"]]), pinnedId: null }],
    ["becomes the pinned centre", { graph: FIVE, pinnedId: "e" }],
  ])("a drag still ends when the dragged node %s mid-drag", (_, next) => {
    const pending = queueFrames();
    const probe = renderProbe({ graph: FIVE, reducedMotion: false });
    drain(pending);
    act(() => probe.simulation().drag("e", 200, -120, "start"));
    probe.rerender({ ...next, reducedMotion: false });
    act(() => probe.simulation().drag("e", 210, -120, "end"));
    drain(pending);
    expect(pending.size).toBe(0);
  });

  it("two pages linking each other get one spring, not two", () => {
    const oneWay = graphOf(
      ["a", "b", "c"],
      [
        ["a", "b"],
        ["b", "c"],
      ],
    );
    const twoWay: Graph = { ...oneWay, edges: [...oneWay.edges, { source: "b", target: "a" }] };
    const single = renderProbe({ graph: oneWay });
    const both = renderProbe({ graph: twoWay });
    expect(snapshot(both.simulation().positions)).toEqual(snapshot(single.simulation().positions));
  });

  it("undirectedEdges keeps one line per linked pair and drops self-links", () => {
    expect(
      undirectedEdges([
        { source: "a", target: "b" },
        { source: "b", target: "a" },
        { source: "a", target: "c" },
        { source: "c", target: "c" },
      ]),
    ).toEqual([
      { source: "a", target: "b" },
      { source: "a", target: "c" },
    ]);
  });

  it("nodeAt picks the dot under the point, not the nearest centre", () => {
    const hub = { id: "hub", x: 0, y: 0, radius: 12 };
    const leaf = { id: "leaf", x: 20, y: 0, radius: 4 };
    // On the hub's rim, nearer the leaf's centre but off the leaf's dot.
    expect(nodeAt([hub, leaf], 11, 0, 4)).toBe("hub");
    expect(nodeAt([hub, leaf], 19, 0, 4)).toBe("leaf");
    expect(nodeAt([hub, leaf], 0, 40, 4)).toBeNull();
  });

  it("hit finds the node under a point through the hook", () => {
    const probe = renderProbe({ graph: FIVE });
    const { positions, hit } = probe.simulation();
    const target = positions.get("d")!;
    expect(hit(target.x + 1, target.y - 1, 4)).toBe("d");
    expect(hit(target.x + 10_000, target.y, 4)).toBeNull();
  });

  describe("reduced motion on a large graph", () => {
    const CHAIN_LENGTH = 400;
    const ids = Array.from({ length: CHAIN_LENGTH }, (_, index) => `n${index}`);
    const CHAIN = graphOf(
      ids,
      ids.slice(1).map<[string, string]>((id, index) => [ids[index]!, id]),
    );

    it("settles in chunks over several frames and draws once when done", () => {
      const pending = queueFrames();
      const onTick = vi.fn();
      const probe = renderProbe({ graph: CHAIN, reducedMotion: true, onTick });
      // Not one blocking 300-tick call: the rest waits for the next frame.
      expect(onTick).not.toHaveBeenCalled();
      expect(pending.size).toBe(1);
      const frames = drain(pending);
      expect(frames).toBeGreaterThan(1);
      expect(pending.size).toBe(0);
      expect(onTick).toHaveBeenCalledTimes(1);
      for (const { x, y } of probe.simulation().positions.values()) {
        expect(Number.isFinite(x)).toBe(true);
        expect(Number.isFinite(y)).toBe(true);
      }
    });

    it("re-settles in chunks after a drop instead of blocking", () => {
      const pending = queueFrames();
      const onTick = vi.fn();
      const probe = renderProbe({ graph: CHAIN, reducedMotion: true, onTick });
      drain(pending);
      onTick.mockClear();
      act(() => {
        probe.simulation().drag("n7", 300, 300, "start");
        probe.simulation().drag("n7", 320, 300, "end");
      });
      expect(pending.size).toBe(1);
      const callsAtDrop = onTick.mock.calls.length;
      drain(pending);
      expect(pending.size).toBe(0);
      expect(onTick).toHaveBeenCalledTimes(callsAtDrop + 1);
      expect(snapshot(probe.simulation().positions).get("n7")).toEqual({ x: 320, y: 300 });
    });
  });

  describe("pointer and keyboard", () => {
    // Without layout (jsdom) the view transform is the identity, so screen
    // 0,0 is graph 0,0, where the pinned centre sits.
    const SOLO = graphOf(["a", "b"], []);

    it("a click selects, a click on the selection opens, Ctrl/Cmd-click opens in a new tab", () => {
      stubReducedMotion(true);
      const view = renderCanvas({ graph: SOLO, centreId: "a" });
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 1, clientY: 1, button: 0, pointerId: 1 });
      fireEvent.pointerUp(canvas, { clientX: 2, clientY: 1, button: 0, pointerId: 1 });
      expect(view.onSelect).toHaveBeenCalledWith("a");

      view.rerender({ graph: SOLO, centreId: "a", selectedId: "a" });
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1 });
      fireEvent.pointerUp(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1 });
      expect(view.onOpen).toHaveBeenLastCalledWith("a", false);

      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1, ctrlKey: true });
      fireEvent.pointerUp(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1, ctrlKey: true });
      expect(view.onOpen).toHaveBeenLastCalledWith("a", true);
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1, metaKey: true });
      fireEvent.pointerUp(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1, metaKey: true });
      expect(view.onOpen).toHaveBeenCalledTimes(3);
    });

    it("a click on the background clears the selection; a drag there does not", () => {
      stubReducedMotion(true);
      const view = renderCanvas({ graph: SOLO, centreId: "a", selectedId: "a" });
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 5000, clientY: 5000, button: 0, pointerId: 1 });
      fireEvent.pointerUp(canvas, { clientX: 5040, clientY: 5000, button: 0, pointerId: 1 });
      expect(view.onSelect).not.toHaveBeenCalled();
      fireEvent.pointerDown(canvas, { clientX: 5000, clientY: 5000, button: 0, pointerId: 1 });
      fireEvent.pointerUp(canvas, { clientX: 5001, clientY: 5000, button: 0, pointerId: 1 });
      expect(view.onSelect).toHaveBeenCalledWith(null);
    });

    it("a second pointer does not strand the first pointer's drag", () => {
      // One unpinned node: the centre force holds it at 0,0 once settled.
      const pending = queueFrames();
      renderCanvas({ graph: graphOf(["a"], []) });
      drain(pending);
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1 });
      fireEvent.pointerMove(canvas, { clientX: 20, clientY: 0, button: 0, buttons: 1, pointerId: 1 });
      fireEvent.pointerDown(canvas, { clientX: 5000, clientY: 5000, button: 0, pointerId: 2 });
      fireEvent.pointerMove(canvas, { clientX: 5010, clientY: 5000, button: 0, buttons: 1, pointerId: 2 });
      fireEvent.pointerUp(canvas, { clientX: 20, clientY: 0, button: 0, pointerId: 1 });
      fireEvent.pointerUp(canvas, { clientX: 5010, clientY: 5000, button: 0, pointerId: 2 });
      drain(pending);
      expect(pending.size).toBe(0);
    });

    it("losing pointer capture ends a drag", () => {
      const pending = queueFrames();
      renderCanvas({ graph: graphOf(["a"], []) });
      drain(pending);
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, pointerId: 1 });
      fireEvent.pointerMove(canvas, { clientX: 20, clientY: 0, button: 0, buttons: 1, pointerId: 1 });
      fireEvent.lostPointerCapture(canvas, { clientX: 20, clientY: 0, pointerId: 1 });
      drain(pending);
      expect(pending.size).toBe(0);
    });

    it("a background press released outside the canvas does not leave hover dead", () => {
      stubReducedMotion(true);
      renderCanvas({ graph: SOLO, centreId: "a" });
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 5000, clientY: 5000, button: 0, buttons: 1, pointerId: 1 });
      // Released outside: no pointerup reaches the canvas, the next move has no button down.
      fireEvent.pointerMove(canvas, { clientX: 0, clientY: 0, buttons: 0, pointerId: 1 });
      expect(canvas.style.cursor).toBe("pointer");
    });

    it("a press on a dot whose pointerup was swallowed ends without a click", () => {
      stubReducedMotion(true);
      const view = renderCanvas({ graph: SOLO, centreId: "a" });
      const canvas = screen.getByRole("img");
      // macOS Ctrl-click: the context menu takes the pointerup.
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, buttons: 1, pointerId: 1, ctrlKey: true });
      fireEvent.pointerMove(canvas, { clientX: 1, clientY: 0, buttons: 0, pointerId: 1 });
      expect(canvas.style.cursor).toBe("pointer");
      fireEvent.pointerUp(canvas, { clientX: 1, clientY: 0, button: 0, pointerId: 1 });
      expect(view.onOpen).not.toHaveBeenCalled();
      expect(view.onSelect).not.toHaveBeenCalled();
    });

    it("a drag whose pointerup was missed ends on the next buttonless move", () => {
      const pending = queueFrames();
      renderCanvas({ graph: graphOf(["a"], []) });
      drain(pending);
      const canvas = screen.getByRole("img");
      fireEvent.pointerDown(canvas, { clientX: 0, clientY: 0, button: 0, buttons: 1, pointerId: 1 });
      fireEvent.pointerMove(canvas, { clientX: 20, clientY: 0, buttons: 1, pointerId: 1 });
      fireEvent.pointerMove(canvas, { clientX: 30, clientY: 0, buttons: 0, pointerId: 1 });
      drain(pending);
      expect(pending.size).toBe(0);
    });

    it("a hovered page that leaves the graph drops the hover", () => {
      stubReducedMotion(true);
      const { context, fillAlphas } = fakeContext();
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context);
      const view = renderCanvas({ graph: SOLO, centreId: "a" });
      const canvas = screen.getByRole("img");
      fireEvent.pointerMove(canvas, { clientX: 0, clientY: 0, buttons: 0, pointerId: 1 });
      expect(canvas.style.cursor).toBe("pointer");
      fillAlphas.length = 0;
      view.rerender({ graph: graphOf(["b", "c"], [["b", "c"]]), centreId: null });
      expect(canvas.style.cursor).toBe("");
      expect(fillAlphas.length).toBeGreaterThan(0);
      expect(fillAlphas.every((alpha) => alpha === 1)).toBe(true);
    });

    it("Enter with a selection opens it", () => {
      stubReducedMotion(true);
      const view = renderCanvas({ graph: SOLO, selectedId: null });
      const canvas = screen.getByRole("img");
      fireEvent.keyDown(canvas, { key: "Enter" });
      expect(view.onOpen).not.toHaveBeenCalled();
      view.rerender({ graph: SOLO, selectedId: "b" });
      fireEvent.keyDown(canvas, { key: "Enter" });
      expect(view.onOpen).toHaveBeenCalledWith("b", false);
    });
  });
});
