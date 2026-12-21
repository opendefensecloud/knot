import { Maximize2, Minus, Plus } from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";

import { useViewport } from "../../hooks/useViewport";
import { linkLists, treeEdges, type Graph, type GraphEdge } from "./buildGraph";
import { copy, graphSummary, selectionSummary } from "./copy";
import { GraphCanvas, type GraphCanvasHandle } from "./GraphCanvas";
import { sectionColours } from "./graphDraw";
import { LinkLists, PageAnchor } from "./LinkLists";
import { PageFinder } from "./PageFinder";
import { useGraphData } from "./useGraphData";

const NO_EDGES: GraphEdge[] = [];
const ZOOM_IN_FACTOR = 1.25;
const ZOOM_OUT_FACTOR = 0.8;

const BUTTON_CLASS =
  "inline-flex h-8 w-8 items-center justify-center rounded border border-border bg-bg text-fg-muted hover:bg-muted hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent";

/** The same pages without the unlinked ones. */
function withoutOrphans(graph: Graph): Graph {
  const nodes = graph.nodes.filter((node) => node.degree > 0);
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const edges = graph.edges.filter((edge) => byId.has(edge.source) && byId.has(edge.target));
  return { nodes, edges, byId };
}

function Switch({
  label,
  checked,
  onChange,
  testId,
  buttonRef,
}: {
  label: string;
  checked: boolean;
  onChange: (next: boolean) => void;
  testId: string;
  buttonRef?: Ref<HTMLButtonElement>;
}) {
  const labelId = useId();
  return (
    <div className="flex items-center gap-2">
      <span id={labelId} className="text-[13px] text-fg">
        {label}
      </span>
      <button
        ref={buttonRef}
        type="button"
        role="switch"
        data-testid={testId}
        aria-checked={checked}
        aria-labelledby={labelId}
        onClick={() => onChange(!checked)}
        className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border border-border transition-colors focus:outline-none focus-visible:ring-2 focus-visible:ring-accent ${
          checked ? "bg-accent" : "bg-muted"
        }`}
      >
        <span
          aria-hidden
          className={`inline-block h-3.5 w-3.5 rounded-full bg-surface shadow transition-transform ${
            checked ? "translate-x-4" : "translate-x-0.5"
          }`}
        />
      </button>
    </div>
  );
}

function Centred({ children, role }: { children: ReactNode; role?: "status" }) {
  return (
    <div
      role={role}
      className="absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center text-sm text-fg-muted"
    >
      {children}
    </div>
  );
}

function GraphMap({ graph }: { graph: Graph }) {
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const canvasRef = useRef<GraphCanvasHandle>(null);
  // AppShell's fixed menu button covers the top-left corner on phones.
  const mobile = useViewport() === "mobile";
  const [showOrphans, setShowOrphans] = useState(true);
  const [showTree, setShowTree] = useState(false);
  const orphansSwitchRef = useRef<HTMLButtonElement>(null);
  const finderInputRef = useRef<HTMLInputElement>(null);
  // Set when the selection card unmounts while it held keyboard focus.
  const cardHadFocusRef = useRef(false);

  // `?focus=` is read once, when the map first shows; an id the graph does
  // not have is ignored.
  const [focusId] = useState(() => {
    const requested = searchParams.get("focus");
    return requested !== null && graph.byId.has(requested) ? requested : null;
  });
  const [selectedId, setSelectedId] = useState<string | null>(focusId);

  useEffect(() => {
    if (!searchParams.has("focus")) return;
    const rest = new URLSearchParams(searchParams);
    rest.delete("focus");
    setSearchParams(rest, { replace: true });
    // Once, on first show: later selections are not fought by the param.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (focusId !== null) canvasRef.current?.centreOn(focusId);
  }, [focusId]);

  const colours = useMemo(() => sectionColours(graph), [graph]);
  const visible = useMemo(() => (showOrphans ? graph : withoutOrphans(graph)), [graph, showOrphans]);
  const extraEdges = useMemo(() => (showTree ? treeEdges(visible) : NO_EDGES), [showTree, visible]);

  // The card never shows a page that is not on the canvas.
  const shownSelectedId = selectedId !== null && visible.byId.has(selectedId) ? selectedId : null;
  if (selectedId !== null && shownSelectedId === null) setSelectedId(null);
  const selectedNode = shownSelectedId === null ? null : (visible.byId.get(shownSelectedId) ?? null);
  const selectedTitle = selectedNode === null ? "" : selectedNode.title.trim() === "" ? copy.untitled : selectedNode.title;
  // Read out by the polite live region: keyboard and screen-reader users get
  // the pick confirmed without focus leaving the finder.
  const announcement = useMemo(() => {
    if (selectedNode === null) return "";
    const { linksTo, linkedFrom } = linkLists(visible, selectedNode.id);
    return selectionSummary(selectedTitle, linksTo.length, linkedFrom.length);
  }, [selectedNode, selectedTitle, visible]);

  const openPage = useCallback(
    (id: string, newTab: boolean) => {
      if (newTab) window.open(`/doc/${id}`, "_blank", "noopener");
      else void navigate(`/doc/${id}`);
    },
    [navigate],
  );
  const pickFromFinder = useCallback((id: string) => {
    setSelectedId(id);
    canvasRef.current?.centreOn(id);
  }, []);

  // Ref callback with cleanup: React runs it before the card leaves the DOM,
  // while document.activeElement is still inside it.
  const watchCardFocus = useCallback((card: HTMLElement | null) => {
    if (!card) return;
    return () => {
      if (card.contains(document.activeElement)) cardHadFocusRef.current = true;
    };
  }, []);
  useEffect(() => {
    if (selectedNode !== null || !cardHadFocusRef.current) return;
    cardHadFocusRef.current = false;
    finderInputRef.current?.focus();
  }, [selectedNode]);

  const hiddenOnlyOrphans = graph.nodes.length > 0 && visible.nodes.length === 0;

  return (
    <div className="absolute inset-0">
      <h1 className="sr-only">{copy.title}</h1>
      <span role="status" aria-live="polite" className="sr-only" data-testid="graph-announcer">
        {announcement}
      </span>
      {graph.nodes.length === 0 ? (
        <Centred>
          <p data-testid="graph-empty" className="m-0">
            {copy.noPages}
          </p>
        </Centred>
      ) : (
        <>
          {visible.nodes.length > 0 && (
            <GraphCanvas
              ref={canvasRef}
              graph={visible}
              extraEdges={extraEdges}
              colours={colours}
              selectedId={shownSelectedId}
              onSelect={setSelectedId}
              onOpen={openPage}
              ariaLabel={graphSummary(visible.nodes.length, visible.edges.length)}
            />
          )}
          {hiddenOnlyOrphans && (
            <Centred>
              <p data-testid="graph-empty" className="m-0">
                {copy.noLinks}
              </p>
              <button
                type="button"
                onClick={() => {
                  setShowOrphans(true);
                  // This button unmounts: keep keyboard focus on the page.
                  orphansSwitchRef.current?.focus();
                }}
                className="h-8 rounded border border-border bg-bg px-3 text-[13px] text-fg hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                {copy.showOrphans}
              </button>
            </Centred>
          )}
          <div
            data-testid="graph-controls"
            className={`absolute ${mobile ? "left-14" : "left-3"} right-3 top-3 z-10 flex w-fit ${mobile ? "max-w-[calc(100%-4.25rem)]" : "max-w-[calc(100%-1.5rem)]"} flex-wrap items-center gap-x-4 gap-y-2 rounded-md border border-border bg-surface p-2 shadow`}
          >
            <PageFinder graph={visible} allPages={graph} onPick={pickFromFinder} inputRef={finderInputRef} />
            <Switch label={copy.orphans} checked={showOrphans} onChange={setShowOrphans} testId="graph-orphans" buttonRef={orphansSwitchRef} />
            <Switch label={copy.tree} checked={showTree} onChange={setShowTree} testId="graph-tree" />
            <div className="flex items-center gap-1">
              <button
                type="button"
                aria-label={copy.zoomIn}
                title={copy.zoomIn}
                className={BUTTON_CLASS}
                onClick={() => canvasRef.current?.zoomBy(ZOOM_IN_FACTOR)}
              >
                <Plus size={15} aria-hidden />
              </button>
              <button
                type="button"
                aria-label={copy.zoomOut}
                title={copy.zoomOut}
                className={BUTTON_CLASS}
                onClick={() => canvasRef.current?.zoomBy(ZOOM_OUT_FACTOR)}
              >
                <Minus size={15} aria-hidden />
              </button>
              <button
                type="button"
                aria-label={copy.fit}
                title={copy.fit}
                className={BUTTON_CLASS}
                onClick={() => canvasRef.current?.fit()}
              >
                <Maximize2 size={15} aria-hidden />
              </button>
            </div>
          </div>
          {selectedNode && (
            <aside
              ref={watchCardFocus}
              data-testid="graph-selection"
              aria-label={selectedTitle}
              className="absolute bottom-3 right-3 z-10 max-h-[50%] w-64 max-w-[calc(100%-1.5rem)] overflow-y-auto rounded-md border border-border bg-surface p-3 shadow"
            >
              <PageAnchor
                node={selectedNode}
                onOpen={(id) => openPage(id, false)}
                testId="graph-selection-title"
                className="text-sm font-semibold text-fg hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent rounded"
              />
              <LinkLists graph={visible} id={selectedNode.id} onOpen={(id) => openPage(id, false)} />
            </aside>
          )}
        </>
      )}
    </div>
  );
}

/** The workspace map. */
export default function GraphPage() {
  const { status, graph, retry } = useGraphData();
  if (status === "error") {
    return (
      <Centred>
        <p data-testid="graph-error" className="m-0">
          {copy.loadError}
        </p>
        <button
          type="button"
          onClick={retry}
          className="h-8 rounded border border-border bg-bg px-3 text-[13px] text-fg hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
        >
          {copy.retry}
        </button>
      </Centred>
    );
  }
  if (status === "loading" || !graph) return <Centred role="status">{copy.loading}</Centred>;
  return <GraphMap graph={graph} />;
}
