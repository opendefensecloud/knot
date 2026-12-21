import { type Editor } from "@tiptap/core";
import { EditorContent, useEditor } from "@tiptap/react";
import {
  type MutableRefObject,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import * as Y from "yjs";
import { useNavigate } from "react-router-dom";

import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";

import { useSession } from "../../auth/SessionContext";
import { colorFor } from "../../components/ui/Avatar";
import { blobsApi } from "../../lib/blobs.api";
import { commentsApi } from "../../lib/comments.api";
import { shortLinksApi } from "../../lib/shortLinks.api";
import { suggestionsApi, type SuggestionWithReplies } from "../../lib/suggestions.api";
import { useUi } from "../../stores/ui";

import { encodeAnchorRange } from "../comments/anchor";
import { encodeSuggestionAnchors } from "../suggestions/anchor";
import { classifySuggestion, type SuggestionLive } from "../suggestions/liveState";
import { SCOPE_TOOLTIP, suggestionScope, type SuggestionScope } from "../suggestions/scope";
import { isEditModeShortcut } from "../docs/editMode";
import { stickyCoverBottom } from "../docs/readingAnchor";
import { workspaceApi } from "../workspace/workspace.api";
import { docsApi } from "../docs/docs.api";
import { SELECTION_FLOAT_WIDTH, computeAddCommentPos } from "./addCommentPos";
import { createExtensions } from "./extensions";
import { scrollToHeading } from "./scrollToHeading";
import { subpageCreator } from "./pageLinkCreate";
import {
  type HighlightedComment,
  refreshHighlights,
  setEditorRef,
} from "./CommentsHighlightExtension";
import { EditorToolbar } from "./EditorToolbar";
import { setReadableDocIds } from "./InternalLinkExtension";
import {
  type DraftRange,
  type HighlightedSuggestion,
  refreshSuggestionHighlights,
  setSuggestionsEditorRef,
} from "./SuggestionsHighlightExtension";
import { KnotProvider, type CommentChangeMsg, type ProviderStatus } from "./KnotProvider";
import { looksLikeMarkdown, markdownToHtml } from "./markdownPaste";
import { PASTED_PAGE_LINKS_META } from "./PastedPageLinksExtension";
import { type KnotEditorHandle, placeCaretAtReadingLine, revealCaretBelowBand } from "./readingCaret";
import { useReadableDocIds } from "./readableDocIds";
import { abortableWait, uploadFiles } from "./uploadFiles";

type Pair = { doc: Y.Doc; provider: KnotProvider };

export function KnotEditor({
  docId,
  onStatus,
  onPendingBytes,
  role,
  editMode,
  toolbarTrailing,
  toolbarTrailingVisible,
  handleRef,
}: {
  docId: string;
  onStatus: (s: ProviderStatus) => void;
  /** Polled snapshot of provider.pendingBytes(); lets the doc-page chrome
   *  surface "Saving…" vs "Saved" while we're connected. Called frequently
   *  — keep the consumer cheap. */
  onPendingBytes?: (bytes: number) => void;
  role: "owner" | "editor" | "viewer";
  editMode: boolean;
  /** Doc-level controls for the end of the formatting toolbar. */
  toolbarTrailing?: ReactNode;
  toolbarTrailingVisible?: boolean;
  /** Filled while the editor is mounted, so DocPage can place the caret. */
  handleRef?: MutableRefObject<KnotEditorHandle | null>;
}) {
  const [pair, setPair] = useState<Pair | null>(null);
  const clearPendingSuggestion = useUi((s) => s.clearPendingSuggestion);

  // An open suggestion composer belongs to this page: its anchors mean
  // nothing in another one, where its draft range would be decoded against
  // the wrong document. Leaving the page drops it. (The focused card and the
  // last `?suggestion=` link are dropped by DocPage, next to where it sets
  // them.)
  useEffect(() => () => { clearPendingSuggestion(); }, [docId, clearPendingSuggestion]);

  // Own the Y.Doc + KnotProvider lifecycle inside an effect so React 18
  // StrictMode's double-mount in dev cannot leak a duplicate WebSocket.
  useEffect(() => {
    const doc = new Y.Doc();
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    const provider = new KnotProvider({
      url: `${proto}//${window.location.host}/collab/doc/${docId}`,
      doc,
    });
    setPair({ doc, provider });
    onStatus(provider.status);
    const fn = (s: ProviderStatus) => onStatus(s);
    provider.on("status", fn);
    // Poll the WS buffer twice a second. Cheaper than wiring per-update
    // bookkeeping and more accurate than counting `send()` calls since
    // bufferedAmount reflects what the OS socket has actually drained.
    let lastBytes = -1;
    const pendingTimer = window.setInterval(() => {
      const bytes = provider.pendingBytes();
      if (bytes !== lastBytes) {
        lastBytes = bytes;
        onPendingBytes?.(bytes);
      }
    }, 500);
    return () => {
      window.clearInterval(pendingTimer);
      provider.off("status", fn);
      provider.destroy();
      doc.destroy();
      setPair(null);
    };
  }, [docId, onStatus, onPendingBytes]);

  if (!pair) {
    return (
      <div data-testid="editor-host" className="rounded border border-border bg-surface px-4 py-6 min-h-[240px] text-fg-muted text-sm">
        Connecting…
      </div>
    );
  }
  return (
    <EditorBody
      pair={pair}
      role={role}
      docId={docId}
      editMode={editMode}
      toolbarTrailing={toolbarTrailing}
      toolbarTrailingVisible={toolbarTrailingVisible}
      handleRef={handleRef}
    />
  );
}

const IMAGE_RE = /^image\/(png|jpe?g|gif|webp)$/;
function isImageType(t: string): boolean { return IMAGE_RE.test(t); }

/** A page's title from the lists the client already holds (the ones the
 *  readable set is built from), or null when none has it yet. */
function cachedPageTitle(qc: QueryClient, id: string): string | null {
  for (const key of ["docs", "templates", "archive"]) {
    const listed = qc.getQueryData<{ ok: { id: string; title: string }[] } | { error: unknown }>([key]);
    const page = listed && "ok" in listed ? listed.ok.find((entry) => entry.id === id) : undefined;
    if (page) return page.title;
  }
  return null;
}

function EditorBody({
  pair,
  role,
  docId,
  editMode,
  toolbarTrailing,
  toolbarTrailingVisible,
  handleRef,
}: {
  pair: Pair;
  role: "owner" | "editor" | "viewer";
  docId: string;
  editMode: boolean;
  toolbarTrailing?: ReactNode;
  toolbarTrailingVisible?: boolean;
  handleRef?: MutableRefObject<KnotEditorHandle | null>;
}) {
  const canEdit = role !== "viewer" && editMode;
  const navigate = useNavigate();
  const qc = useQueryClient();
  const session = useSession();
  const sessionUser = session.data && "ok" in session.data ? session.data.ok : null;
  const userColor = useMemo(() => colorFor(sessionUser?.user_id ?? "anon"), [sessionUser]);
  const notify = useUi((s) => s.notify);
  const openCommentSidebar = useUi((s) => s.openCommentSidebar);
  const setPendingAnchor = useUi((s) => s.setPendingAnchor);
  const setActiveCommentId = useUi((s) => s.setActiveCommentId);
  const activeCommentId = useUi((s) => s.activeCommentId);
  const setPendingSuggestion = useUi((s) => s.setPendingSuggestion);
  const pendingSuggestion = useUi((s) => s.pendingSuggestion);
  const activeSuggestionId = useUi((s) => s.activeSuggestionId);
  const setActiveSuggestionId = useUi((s) => s.setActiveSuggestionId);
  const setSuggestionLive = useUi((s) => s.setSuggestionLive);
  const editorRef = useRef<Editor | null>(null);
  // ⌘⇧V / Ctrl+Shift+V is the conventional "paste without formatting". The
  // paste event carries no modifier state of its own, so latch it from the
  // keydown that triggers the paste.
  const plainPasteRef = useRef(false);

  // Fetch all comments (including resolved) for the highlight overlay.
  // We deliberately use a different cache key from the sidebar's "active
  // threads only" list so toggling Show Resolved doesn't refetch this.
  const commentsForHighlight = useQuery({
    queryKey: ["comments", docId, "all-for-highlight"],
    queryFn: () => commentsApi.list(docId, true),
    staleTime: 0,
  });
  const highlightComments: HighlightedComment[] = useMemo(() => {
    if (!commentsForHighlight.data || "error" in commentsForHighlight.data) return [];
    return commentsForHighlight.data.ok
      .filter((c) => c.parent_id === null && c.position_y && c.position_y_end && !c.resolved_at)
      .map((c) => ({
        id: c.id,
        thread_id: c.thread_id,
        position_y: c.position_y as string,
        position_y_end: c.position_y_end as string,
      }));
  }, [commentsForHighlight.data]);

  // Pending suggestions, for the blue highlights and each card's live state.
  // The sidebar's panel reads the same key, so one fetch serves both.
  const suggestionsQuery = useQuery({
    queryKey: ["suggestions", docId, false],
    queryFn: () => suggestionsApi.list(docId, false),
    staleTime: 0,
  });
  const pendingSuggestions: SuggestionWithReplies[] = useMemo(() => {
    if (!suggestionsQuery.data || "error" in suggestionsQuery.data) return [];
    // `applying` is the server's brief claim during an accept; until it
    // settles the suggestion is still pending as far as the page goes.
    return suggestionsQuery.data.ok.filter((s) => s.status === "pending" || s.status === "applying");
  }, [suggestionsQuery.data]);
  const highlightSuggestions: HighlightedSuggestion[] = useMemo(
    () => pendingSuggestions.map((s) => ({
      id: s.id,
      kind: s.kind,
      position_y: s.position_y,
      position_y_end: s.position_y_end,
    })),
    [pendingSuggestions],
  );
  const suggestionDraft: DraftRange | null = useMemo(
    () => pendingSuggestion && {
      kind: pendingSuggestion.kind,
      position_y: pendingSuggestion.positionY,
      position_y_end: pendingSuggestion.positionYEnd,
    },
    [pendingSuggestion],
  );

  // The pages the user can open, for the locked style on doc links to any
  // other page: the sidebar's list, the templates and the archive.
  const readableDocIds = useReadableDocIds();

  const [presence, setPresence] = useState<Array<{ name: string; color: string }>>([]);

  // Floating "Add comment" button state
  const [addCommentPos, setAddCommentPos] = useState<{ top: number; left: number } | null>(null);
  const [selectionRange, setSelectionRange] = useState<{ from: number; to: number } | null>(null);
  // What "Suggest change" would target for that selection; a refusal
  // disables the button with its reason.
  const [selectionScope, setSelectionScope] = useState<SuggestionScope | null>(null);

  useEffect(() => {
    const { provider } = pair;
    const update = () => {
      const states = Array.from(provider.awareness.getStates().values()) as Array<
        { user?: { name?: string; color?: string } }
      >;
      setPresence(
        states
          .filter((s) => s.user?.name)
          .map((s) => ({ name: s.user!.name!, color: s.user!.color ?? "#666" })),
      );
    };
    provider.awareness.on("change", update);
    update();
    return () => { provider.awareness.off("change", update); };
  }, [pair]);

  // Invalidate the comments query when a peer pushes a MSG_COMMENTS frame,
  // causing the comment sidebar to refetch automatically. Suggestions share
  // the frame and say so with `topic`.
  useEffect(() => {
    const { provider } = pair;
    const onComments = (msg: CommentChangeMsg) => {
      const key = msg.topic === "suggestions" ? "suggestions" : "comments";
      void qc.invalidateQueries({ queryKey: [key, docId] });
    };
    provider.on("comments", onComments);
    return () => { provider.off("comments", onComments); };
  }, [pair, docId, qc]);

  // Drops still uploading. This body stays mounted when DocPage moves to a
  // cached doc, so `editorRef` then points at that doc's editor: a drop is
  // aborted when the doc or its connection changes, or on unmount, before
  // it can upload to the old doc or insert into the new one. A layout
  // effect, so the abort lands in the same commit as the switch.
  const runningUploads = useRef(new Set<AbortController>());
  useLayoutEffect(() => {
    const uploadsForThisDoc = runningUploads.current;
    return () => {
      for (const uploadAbort of uploadsForThisDoc) uploadAbort.abort();
      uploadsForThisDoc.clear();
    };
  }, [docId, pair]);

  const uploadAndInsert = useCallback(async (files: File[]) => {
    const uploadAbort = new AbortController();
    runningUploads.current.add(uploadAbort);
    try {
      await uploadFiles(files, {
        upload: (file) => blobsApi.upload(docId, file),
        insert: (blob, file) => {
          const currentEditor = editorRef.current;
          if (!currentEditor || currentEditor.isDestroyed) return;
          if (isImageType(blob.content_type)) {
            currentEditor.chain().focus().setImage({ src: blob.url }).run();
          } else {
            currentEditor.chain().focus().insertContent({
              type: "attachment",
              attrs: {
                url: blob.url,
                name: blob.original_name ?? file.name,
                size: blob.byte_size,
                contentType: blob.content_type,
              },
            }).run();
          }
        },
        notify,
        wait: (ms) => abortableWait(ms, uploadAbort.signal),
        signal: uploadAbort.signal,
      });
    } finally {
      runningUploads.current.delete(uploadAbort);
    }
  }, [docId, notify]);

  const canComment = role === "owner" || role === "editor";

  const editor = useEditor(
    {
      extensions: createExtensions({
        doc: pair.doc,
        awareness: pair.provider.awareness,
        user: { name: sessionUser?.display_name ?? "Anonymous", color: userColor },
        onSelectComment: (commentId) => {
          setActiveCommentId(commentId);
          openCommentSidebar();
        },
        // Focuses the card, like a click on it; not a link, so it never
        // opens Resolved, and nothing is left to replay later.
        onSelectSuggestion: (id) => {
          setActiveSuggestionId(id);
          openCommentSidebar("suggestions");
        },
        navigate,
        fetchMembers: async () => {
          const r = await workspaceApi.listMembers();
          if ("error" in r) return [];
          return r.ok.map((m) => ({
            user_id: m.user_id,
            display_name: m.display_name,
            email: m.email,
          }));
        },
        // A pasted link to a page of this knot becomes a page link. Both
        // functions read live data: the editor keeps the options it was
        // created with.
        pastedPageLinks: {
          origin: window.location.origin,
          getPageTitle: (id) => cachedPageTitle(qc, id),
          resolveShortCode: async (code) => {
            try {
              const r = await shortLinksApi.resolve(code);
              return "ok" in r ? r.ok.doc_id : null;
            } catch {
              return null;
            }
          },
        },
        // `[[` page links: the sidebar's doc list (readable, not archived,
        // no templates), and for editors of this page a subpage on the fly.
        // The server checks the right to add a subpage here either way.
        pageLinks: {
          listPages: async () => {
            const r = await qc.fetchQuery({
              queryKey: ["docs"],
              queryFn: () => docsApi.list(),
              staleTime: 30_000,
            });
            if ("error" in r) return [];
            return r.ok.map(({ id, title, parent_id }) => ({ id, title, parent_id }));
          },
          currentDocId: docId,
          createSubpage: role === "viewer"
            ? null
            : subpageCreator(docId, {
              create: (body) => docsApi.create(body),
              refreshDocs: () => void qc.invalidateQueries({ queryKey: ["docs"] }),
              notify,
            }),
        },
      }),
      editable: canEdit,
      editorProps: {
        handleDOMEvents: {
          keydown: (_view, event) => {
            // Mod+E (⌘E on a Mac, Ctrl+E elsewhere) toggles edit mode
            // (DocPage listens on window). @tiptap/extension-code binds the
            // same chord, `Mod-e`, to toggleCode; returning true skips
            // ProseMirror's keymaps, and the event still bubbles to the
            // window listener. isEditModeShortcut reads Mod the way
            // prosemirror-keymap does, so a Mac's Ctrl+E is not caught here
            // and reaches Tiptap's end-of-line binding.
            if (isEditModeShortcut(event)) return true;
            if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "v") {
              plainPasteRef.current = event.shiftKey;
            }
            return false;
          },
        },
        handleDrop(_view, event, _slice, _moved) {
          const files = Array.from((event as DragEvent).dataTransfer?.files ?? []);
          if (files.length === 0) return false;
          event.preventDefault();
          void uploadAndInsert(files);
          return true;
        },
        handlePaste(view, event) {
          const clipboard = (event as ClipboardEvent).clipboardData;
          const files = Array.from(clipboard?.files ?? []);
          if (files.length > 0) {
            event.preventDefault();
            void uploadAndInsert(files);
            return true;
          }
          // Consume the latch on every paste, so a plain-text paste never
          // leaks its opt-out into the next one.
          const plainOnly = plainPasteRef.current;
          plainPasteRef.current = false;
          if (plainOnly) return false;
          // A rich-text source already carries structure; ProseMirror's own
          // clipboard parser handles it better than a Markdown round-trip.
          if (clipboard?.types.includes("text/html")) return false;
          const ed = editorRef.current;
          // Inside a code block or a code mark, a paste must stay verbatim.
          if (!ed || ed.isActive("code_block") || ed.isActive("code")) return false;
          const text = clipboard?.getData("text/plain") ?? "";
          if (!looksLikeMarkdown(text)) return false;
          event.preventDefault();
          const html = markdownToHtml(text);
          // A table pasted into a table goes through ProseMirror's own paste,
          // where prosemirror-tables fills the cells from the caret's on
          // instead of nesting a table in the cell, which GFM can't hold.
          // That paste comes back here without clipboard data and falls
          // through. The pasted header row lands on the caret's row, so it
          // stays a header only when that row is one.
          if (ed.isActive("table") && html.includes("<table")) {
            view.pasteHTML(ed.isActive("table_header") ? html : html.replace(/<(\/?)th\b/g, "<$1td"));
          } else {
            // insertContent is no paste to ProseMirror; the meta tells the
            // pasted-page-links step it is one.
            ed.chain().focus().insertContent(html).setMeta(PASTED_PAGE_LINKS_META, true).run();
          }
          notify("info", "Pasted as Markdown");
          return true;
        },
      },
      onSelectionUpdate: ({ editor: ed }) => {
        if (!canComment) return;
        const { from, to } = ed.state.selection;
        if (from === to) {
          setAddCommentPos(null);
          setSelectionRange(null);
          setSelectionScope(null);
          return;
        }
        const coords = ed.view.coordsAtPos(from);
        const host = ed.view.dom.parentElement ?? ed.view.dom;
        const hostRect = host.getBoundingClientRect();
        // The toolbar and the view-mode dock are sticky, so their live rect
        // is the only honest way to tell whether the button would land under
        // one — a host-relative offset says nothing once the host has
        // scrolled beneath it.
        setAddCommentPos(
          computeAddCommentPos({
            caret: { top: coords.top, bottom: coords.bottom, left: coords.left },
            host: { top: hostRect.top, left: hostRect.left, width: hostRect.width },
            toolbarBottom: stickyCoverBottom(ed.view.dom.closest("[data-testid='doc-page']") ?? document),
            buttonWidth: SELECTION_FLOAT_WIDTH,
          }),
        );
        setSelectionRange({ from, to });
        setSelectionScope(suggestionScope(ed.state));
      },
    },
    [pair, sessionUser?.user_id, role, userColor, uploadAndInsert, canComment],
  );

  // Keep ref in sync so uploadAndInsert (stable callback) can reach the
  // latest editor instance. useLayoutEffect ensures the ref is updated
  // before any DOM event handler that might call uploadAndInsert during
  // the commit phase fires (drag/paste).
  useLayoutEffect(() => {
    editorRef.current = editor ?? null;
  }, [editor]);

  // Reflect editMode toggles into the live editor without re-creating it
  // (re-creating would tear down the Y binding, awareness, and history).
  // A layout effect, so DocPage's own layout effect (it runs after this
  // one) restores the reading position and places the caret against the
  // final, editable layout.
  useLayoutEffect(() => {
    if (!editor) return;
    if (editor.isEditable !== canEdit) editor.setEditable(canEdit);
  }, [editor, canEdit]);

  useLayoutEffect(() => {
    if (!handleRef || !editor) return;
    const scope = () => editor.view.dom.closest("[data-testid='doc-page']") ?? document;
    handleRef.current = {
      placeCaretAtReadingLine: () => {
        if (editor.isDestroyed || !editor.isEditable) return;
        placeCaretAtReadingLine(editor.view, scope());
      },
      revealCaretBelowBand: () => {
        if (editor.isDestroyed || !editor.isEditable) return;
        revealCaretBelowBand(editor.view, scope());
      },
    };
    return () => { handleRef.current = null; };
  }, [editor, handleRef]);

  // Register the editor with the highlight extension's ref holder. The
  // plugin needs an editor reference to decode Y.RelativePositions; this
  // closes the loop without a circular import.
  useEffect(() => {
    setEditorRef(editor ?? null);
    setSuggestionsEditorRef(editor ?? null);
    return () => {
      setEditorRef(null);
      setSuggestionsEditorRef(null);
    };
  }, [editor]);

  // Push the latest comments + activeCommentId into the highlight extension's
  // storage, then dispatch a no-op transaction so the plugin re-decorates.
  useEffect(() => {
    // Navigating from one document to another runs this effect twice against
    // the OUTGOING editor before the replacement exists — React commits the
    // new deps first. Tiptap 3 empties extensionStorage on destroy, so the
    // lookup below returns undefined and assigning to it throws, taking the
    // whole route down with an error boundary. In v2 the same write landed on
    // a dead object and did nothing, which is why this was never guarded.
    //
    // e2e/flows/search.spec.ts is the regression test: navigating via the
    // command palette reproduces it. Clicking a sidebar link does not — the
    // timing differs — so do not "simplify" that spec into a plain link click.
    if (!editor || editor.isDestroyed) return;
    const storage = editor.extensionStorage.commentsHighlight;
    storage.comments = highlightComments;
    storage.activeCommentId = activeCommentId;
    storage.doc = pair.doc;
    refreshHighlights(editor);
  }, [editor, highlightComments, activeCommentId, pair.doc]);

  // The Y.Doc this page has seen content in. Until the WebSocket sync fills
  // it, every anchor would read as removed; the cards show "unknown" instead.
  const syncedDocRef = useRef<Y.Doc | null>(null);

  // Each pending suggestion's state in the live document, for its card.
  // Shared by the Y.Doc listener below and the query-data effect.
  const reclassifySuggestions = useCallback(() => {
    if (!editor || editor.isDestroyed) return;
    if (syncedDocRef.current !== pair.doc) {
      if (pair.doc.getXmlFragment("default").length === 0) {
        if (Object.keys(useUi.getState().suggestionLive).length > 0) setSuggestionLive({});
        return;
      }
      syncedDocRef.current = pair.doc;
    }
    const live: Record<string, SuggestionLive> = {};
    for (const s of pendingSuggestions) {
      live[s.id] = classifySuggestion(editor, pair.doc, s);
    }
    if (!sameLive(useUi.getState().suggestionLive, live)) setSuggestionLive(live);
  }, [editor, pair.doc, pendingSuggestions, setSuggestionLive]);

  // The same push for the suggestion highlights: the pending list, the
  // focused card and the composer's draft range. Guarded like the comment
  // effect above, for the same navigation race.
  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    const storage = editor.extensionStorage.suggestionsHighlight;
    storage.suggestions = highlightSuggestions;
    storage.activeSuggestionId = activeSuggestionId;
    storage.draft = suggestionDraft;
    storage.doc = pair.doc;
    refreshSuggestionHighlights(editor);
    reclassifySuggestions();
  }, [editor, highlightSuggestions, activeSuggestionId, suggestionDraft, pair.doc, reclassifySuggestions]);

  // No editor, no live state: the cards fall back to "unknown" (e.g. in the
  // Markdown view) rather than showing what this page last saw.
  useEffect(() => () => { setSuggestionLive({}); }, [setSuggestionLive]);

  // Opening a page at `#<heading id>` (a copied table of contents link):
  // scroll there once that heading has arrived, then stop listening.
  useEffect(() => {
    if (!editor) return;
    let slug = "";
    try {
      slug = decodeURIComponent(window.location.hash.slice(1));
    } catch {
      return;
    }
    if (!slug) return;
    let done = false;
    let frame = 0;
    const attempt = () => {
      if (done || editor.isDestroyed) return;
      if (scrollToHeading(slug, editor.view.dom)) {
        done = true;
        pair.doc.off("update", onUpdate);
      }
    };
    const onUpdate = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(attempt);
    };
    onUpdate();
    pair.doc.on("update", onUpdate);
    return () => {
      done = true;
      cancelAnimationFrame(frame);
      pair.doc.off("update", onUpdate);
    };
  }, [editor, pair.doc]);

  // Push the readable pages into the doc-link decorations. Guarded like the
  // highlight effect above: the outgoing editor may already be destroyed.
  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    setReadableDocIds(editor, readableDocIds);
  }, [editor, readableDocIds]);

  // Re-decorate when the Yjs doc fires an update — the local doc change
  // already triggers a PM tr (docChanged), but a peer update arrives via
  // applyUpdate which may not always carry through. Belt-and-braces.
  useEffect(() => {
    if (!editor) return;
    const onUpdate = () => {
      if (editor.isDestroyed) return;
      syncedDocRef.current = pair.doc;
      refreshHighlights(editor);
      refreshSuggestionHighlights(editor);
      reclassifySuggestions();
    };
    pair.doc.on("update", onUpdate);
    return () => { pair.doc.off("update", onUpdate); };
  }, [editor, pair.doc, reclassifySuggestions]);

  function handleAddComment() {
    if (!editor || !selectionRange) return;
    const { from, to } = selectionRange;
    let anchorText = editor.state.doc.textBetween(from, to, " ").slice(0, 120);
    // Atom blocks (excalidraw_board, etc.) have no text content. Fall back
    // to a node-specific label so the comment doesn't display an empty
    // quote.
    if (!anchorText.trim()) {
      editor.state.doc.nodesBetween(from, to, (node) => {
        if (anchorText.trim()) return false;
        if (node.type.name === "excalidraw_board") {
          const label = (node.attrs.label as string | null)?.trim();
          anchorText = label && label.length > 0 ? `Diagram: ${label}` : "Diagram";
          return false;
        }
        return true;
      });
    }
    const { start, end } = encodeAnchorRange(editor, pair.doc, from, to);
    setPendingAnchor({
      positionY: start ?? "",
      positionYEnd: end ?? "",
      anchorText,
    });
    openCommentSidebar();
    setAddCommentPos(null);
  }

  /** Moves the top-level blocks the selection touches into a new subpage;
   *  the server leaves a link in their place and moves their discussion. */
  async function handleMoveToSubpage() {
    if (!editor || !selectionRange) return;
    const { from, to } = selectionRange;
    const firstBlock = editor.state.doc.resolve(from).node(1).textContent.trim();
    const title = window.prompt(
      "Move the selected blocks to a new subpage titled:",
      firstBlock.slice(0, 120) || "Untitled",
    );
    if (title === null) return;
    const { start, end } = encodeAnchorRange(editor, pair.doc, from, to);
    if (!start || !end) {
      notify("error", "Couldn't move this selection.");
      return;
    }
    setAddCommentPos(null);
    const r = await docsApi.moveToSubpage(docId, { start, end, title });
    if ("error" in r) {
      notify("error", "Couldn't move this selection to a subpage.");
      return;
    }
    await qc.invalidateQueries({ queryKey: ["docs"] });
    notify("info", `Moved to "${r.ok.title}".`);
  }

  /** Opens the suggestion composer for the current selection (a replace) or
   *  caret (an insertion). Read fresh: the selection is what will be sent. */
  function startSuggestion() {
    if (!editor || editor.isDestroyed) return;
    const scope = suggestionScope(editor.state);
    if (!scope.ok) return;
    const anchors = encodeSuggestionAnchors(editor, pair.doc, scope.from, scope.to);
    if (!anchors) {
      notify("error", "Couldn't suggest a change here.");
      return;
    }
    setPendingSuggestion({
      kind: scope.kind,
      positionY: anchors.start,
      positionYEnd: anchors.end,
      originalText: scope.text,
      contextBefore: scope.contextBefore,
    });
    openCommentSidebar("suggestions");
    setAddCommentPos(null);
  }

  return (
    <>
      <PresenceBar presence={presence} />

      {canEdit && (
        <EditorToolbar
          editor={editor}
          docId={docId}
          onUploadFiles={(files) => { void uploadAndInsert(files); }}
          onSuggest={canComment ? startSuggestion : undefined}
          trailing={toolbarTrailing}
          trailingVisible={toolbarTrailingVisible}
        />
      )}
      <div
        data-testid="editor-host"
        className="relative"
      >
        {/* Floating "Add comment" and "Suggest change" buttons */}
        {canComment && addCommentPos && (
          <div
            className="absolute z-20 flex items-center gap-1"
            style={{ top: addCommentPos.top, left: addCommentPos.left }}
          >
            <button
              type="button"
              data-testid="add-comment-float"
              onClick={handleAddComment}
              className="bg-accent text-accent-fg border-none rounded px-2 py-0.5 text-[12px] font-medium cursor-pointer shadow-md hover:opacity-90 transition-opacity"
            >
              Add comment
            </button>
            <button
              type="button"
              data-testid="suggest-change-float"
              onClick={startSuggestion}
              disabled={!selectionScope?.ok}
              data-tooltip={selectionScope && !selectionScope.ok ? SCOPE_TOOLTIP[selectionScope.reason] : undefined}
              aria-description={selectionScope && !selectionScope.ok ? SCOPE_TOOLTIP[selectionScope.reason] : undefined}
              className="bg-surface text-fg border border-border rounded px-2 py-0.5 text-[12px] font-medium cursor-pointer shadow-md hover:bg-muted transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
            >
              Suggest change
            </button>
            {canEdit && (
              <button
                type="button"
                data-testid="move-to-subpage-float"
                onClick={() => { void handleMoveToSubpage(); }}
                className="bg-surface text-fg border border-border rounded px-2 py-0.5 text-[12px] font-medium cursor-pointer shadow-md hover:bg-muted transition-colors"
              >
                Move to subpage
              </button>
            )}
          </div>
        )}
        <EditorContent editor={editor} />
      </div>
    </>
  );
}

/** True when two live-state maps hold the same entries, so an update that
 *  changed nothing a card shows does not re-render the sidebar. */
function sameLive(a: Record<string, SuggestionLive>, b: Record<string, SuggestionLive>): boolean {
  const keys = Object.keys(b);
  if (Object.keys(a).length !== keys.length) return false;
  return keys.every((k) => {
    const x = a[k];
    const y = b[k];
    return x !== undefined && y !== undefined && x.state === y.state && x.currentText === y.currentText && x.from === y.from;
  });
}

type Peer = { name: string; color: string };

function PresenceBar({ presence }: { presence: Peer[] }) {
  if (presence.length === 0) {
    return <div data-testid="presence-bar" className="h-7 mb-2" aria-hidden />;
  }
  const visible = presence.slice(0, 5);
  const overflow = presence.length - visible.length;
  return (
    <div
      data-testid="presence-bar"
      className="mb-2 flex items-center"
      aria-label={`${presence.length} people editing`}
    >
      <div className="flex -space-x-1.5">
        {visible.map((p, i) => (
          <span
            key={i}
            data-tooltip={p.name}
            role="img"
            aria-label={p.name}
            className="inline-flex items-center justify-center h-7 w-7 rounded-full text-white text-[12px] font-semibold ring-2 ring-bg shadow-sm select-none"
            style={{ background: p.color }}
          >
            {p.name.slice(0, 1).toUpperCase()}
          </span>
        ))}
        {overflow > 0 && (
          <span
            data-tooltip={`${overflow} more`}
            role="img"
            aria-label={`${overflow} more`}
            className="inline-flex items-center justify-center h-7 min-w-7 px-1.5 rounded-full bg-muted text-fg-muted text-[11px] font-semibold ring-2 ring-bg shadow-sm"
          >
            +{overflow}
          </span>
        )}
      </div>
      <span className="ml-3 text-[12px] text-fg-muted">
        {presence.length === 1 ? "1 person" : `${presence.length} people`} here
      </span>
    </div>
  );
}
