import { useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Link, useNavigate } from "react-router-dom";

import { IconButton } from "../../components/ui/IconButton";
import { docsApi } from "../docs/docs.api";
import { neighbourhood } from "./buildGraph";
import { copy, graphSummary } from "./copy";
import { GraphCanvas } from "./GraphCanvas";
import { sectionColours } from "./graphDraw";
import { LinkLists } from "./LinkLists";
import { useGraphData } from "./useGraphData";

/** What Tab can reach (as in `HistoryDrawer`). */
const TABBABLE =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

function tabbables(root: HTMLElement): HTMLElement[] {
  return (
    Array.from(root.querySelectorAll<HTMLElement>(TABBABLE))
      .filter((el) =>
        typeof el.checkVisibility === "function" ? el.checkVisibility() : true,
      )
      // Browsers answer in document order; jsdom groups by selector part.
      .sort((a, b) =>
        a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING
          ? -1
          : 1,
      )
  );
}

type Depth = 1 | 2;

const DEPTH_BUTTON_CLASS =
  "h-7 px-3 text-[13px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent";

function Message({ children, role }: { children: ReactNode; role?: "status" }) {
  return (
    <div
      role={role}
      className="flex flex-col items-center justify-center gap-3 p-6 text-center text-sm text-fg-muted"
    >
      {children}
    </div>
  );
}

/**
 * The page's local graph: a modal panel from the right with the pages within
 * one or two links of it, and the same "Links to" / "Linked from" lists as
 * the map. Shell and focus behaviour as `HistoryDrawer`. Opening another page
 * navigates and leaves the drawer open, centred on that page.
 */
export function GraphDrawer({
  docId,
  onClose,
}: {
  docId: string;
  onClose: () => void;
}) {
  const { status, graph, retry } = useGraphData();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const [depth, setDepth] = useState<Depth>(1);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // A selection belongs to the page it was made on.
  const [selectionDocId, setSelectionDocId] = useState(docId);
  if (selectionDocId !== docId) {
    setSelectionDocId(docId);
    setSelectedId(null);
  }

  const titleId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  // The page the latest click is waiting to open; a pending navigation only
  // goes ahead while it is still this one.
  const pendingPageRef = useRef<string | null>(null);
  useEffect(
    () => () => {
      pendingPageRef.current = null;
    },
    [],
  );
  const close = useCallback(() => {
    pendingPageRef.current = null;
    onClose();
  }, [onClose]);

  // Focus moves in on open and back to the opener (the Graph button) on
  // close, however the drawer closes.
  useEffect(() => {
    const opener =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    closeRef.current?.focus();
    return () => {
      if (opener?.isConnected) opener.focus();
    };
  }, []);

  // Another page was opened from inside: the link that held focus may be gone
  // with the old lists, which would drop focus on <body>, outside the dialog.
  useEffect(() => {
    const panel = panelRef.current;
    if (panel && !panel.contains(document.activeElement)) panel.focus();
  }, [docId]);

  const colours = useMemo(
    () => (graph ? sectionColours(graph) : undefined),
    [graph],
  );
  const local = useMemo(
    () => (graph ? neighbourhood(graph, docId, depth) : null),
    [graph, docId, depth],
  );

  // The selection never outlives its page being on the canvas (depth change,
  // refetch).
  const shownSelectedId =
    selectedId !== null && local?.byId.has(selectedId) ? selectedId : null;
  if (selectedId !== null && local && shownSelectedId === null) {
    setSelectedId(null);
  }

  // Fetch the page before navigating: without it `DocPage` shows its loading
  // state, which unmounts this drawer. The prefetch settles either way, so a
  // failure still navigates (DocPage shows its own error), unless the drawer
  // was closed or another page was clicked meanwhile.
  const openPage = useCallback(
    async (id: string, newTab: boolean) => {
      if (newTab) {
        window.open(`/doc/${id}`, "_blank", "noopener");
        return;
      }
      if (id === docId) {
        // A later click on this page supersedes a still-pending earlier one.
        pendingPageRef.current = null;
        return;
      }
      pendingPageRef.current = id;
      // The prefetch never rejects; `retry: false` keeps a network failure
      // from holding the click for the app's retry back-off.
      await queryClient.prefetchQuery({
        queryKey: ["doc", id],
        queryFn: () => docsApi.get(id),
        retry: false,
      });
      if (pendingPageRef.current !== id) return;
      pendingPageRef.current = null;
      void navigate(`/doc/${id}`);
    },
    [docId, navigate, queryClient],
  );

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
      return;
    }
    if (e.key !== "Tab" || !panelRef.current) return;
    // Tab and Shift+Tab go round the panel's controls, never out of it.
    const controls = tabbables(panelRef.current);
    if (controls.length === 0) return;
    const firstControl = controls[0]!;
    const lastControl = controls[controls.length - 1]!;
    const at = document.activeElement;
    if (e.shiftKey && (at === firstControl || at === panelRef.current)) {
      e.preventDefault();
      lastControl.focus();
    } else if (!e.shiftKey && at === lastControl) {
      e.preventDefault();
      firstControl.focus();
    }
  }

  const hasLinks = local !== null && local.nodes.length > 1;

  let body;
  if (status === "error") {
    body = (
      <Message>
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
      </Message>
    );
  } else if (status === "loading" || !graph || !local) {
    body = <Message role="status">{copy.loading}</Message>;
  } else {
    body = (
      <>
        {/* The canvas needs a --color-bg backdrop: the palette is only
            guaranteed legible against it, not against the panel's surface. */}
        <div className="relative h-[min(50vh,420px)] shrink-0 bg-bg border-b border-border">
          {hasLinks ? (
            <GraphCanvas
              graph={local}
              centreId={docId}
              colours={colours}
              selectedId={shownSelectedId}
              onSelect={setSelectedId}
              onOpen={(id, newTab) => void openPage(id, newTab)}
              ariaLabel={graphSummary(local.nodes.length, local.edges.length)}
            />
          ) : (
            <Message>
              <p data-testid="graph-page-empty" className="m-0">
                {copy.pageNoLinks}
              </p>
            </Message>
          )}
        </div>
        <div className="px-4 py-3">
          <LinkLists
            graph={graph}
            id={docId}
            onOpen={(id) => void openPage(id, false)}
          />
        </div>
      </>
    );
  }

  return (
    <>
      <div
        data-testid="graph-backdrop"
        className="fixed inset-0 z-40 bg-black/30"
        onClick={close}
      />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="graph-drawer"
        // Focusable but not a tab stop: a click on its text focuses the
        // panel, not <body>, so its keys still come here.
        tabIndex={-1}
        onKeyDown={onKeyDown}
        className="fixed right-0 top-0 h-dvh z-40 w-[min(1100px,92vw)] max-md:w-full bg-surface border-l border-border shadow-xl flex flex-col outline-none"
      >
        <header className="flex items-center gap-2 px-4 py-3 border-b border-border">
          <h2
            id={titleId}
            className="m-0 flex-1 text-base font-semibold text-fg"
          >
            {copy.title}
          </h2>
          <div className="inline-flex overflow-hidden rounded border border-border">
            <button
              type="button"
              data-testid="graph-depth-1"
              aria-pressed={depth === 1}
              onClick={() => setDepth(1)}
              className={`${DEPTH_BUTTON_CLASS} ${depth === 1 ? "bg-accent text-accent-fg" : "bg-bg text-fg hover:bg-muted"}`}
            >
              {copy.depth1}
            </button>
            <button
              type="button"
              data-testid="graph-depth-2"
              aria-pressed={depth === 2}
              onClick={() => setDepth(2)}
              className={`${DEPTH_BUTTON_CLASS} border-l border-border ${depth === 2 ? "bg-accent text-accent-fg" : "bg-bg text-fg hover:bg-muted"}`}
            >
              {copy.depth2}
            </button>
          </div>
          <IconButton
            ref={closeRef}
            data-testid="graph-close"
            label={copy.close}
            size="sm"
            onClick={close}
          >
            <X size={14} aria-hidden />
          </IconButton>
        </header>
        <div className="flex-1 min-h-0 overflow-auto">{body}</div>
        <footer className="border-t border-border px-4 py-3">
          <Link
            to={`/graph?focus=${docId}`}
            data-testid="graph-open-map"
            className="text-[13px] text-accent hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent rounded"
          >
            {copy.open}
          </Link>
        </footer>
      </div>
    </>
  );
}
