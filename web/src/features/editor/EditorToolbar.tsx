import { useEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";

import type { Editor } from "@tiptap/react";
import { useQuery } from "@tanstack/react-query";

import { docsApi } from "../docs/docs.api";
import {
  Bold,
  Calendar as CalendarIcon,
  Code,
  Code2,
  Heading1,
  Heading2,
  Heading3,
  Italic,
  Link as LinkIcon,
  List,
  ListChecks,
  ListIndentDecrease,
  ListIndentIncrease,
  ListOrdered,
  ListTree,
  Lock,
  MessageSquarePlus,
  Network,
  Paperclip,
  PenSquare,
  Quote,
  Strikethrough,
} from "lucide-react";

import { boardsApi } from "../../lib/boards.api";
import { notifyFailure } from "../../lib/limitErrors";
import { useUi } from "../../stores/ui";
import { SCOPE_TOOLTIP, suggestionScope } from "../suggestions/scope";
import { CALLOUT_ICON, CALLOUT_KINDS, CALLOUT_LABEL, calloutKind } from "./callouts";
import { RESTRICTED_PAGE_TITLE } from "./pageLinkCandidates";
import { TableMenu } from "./TableMenu";
import { ToolbarMenu } from "./ToolbarMenu";
import { applyLinkUrl, toolbarLinkState } from "./toolbarLink";

type ToolbarBtnProps = {
  testId: string;
  label: string;
  /** The hover tooltip, `label` by default; e.g. why the button is disabled. */
  title?: string;
  active?: boolean;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
};

const BTN_CLS =
  "inline-flex items-center justify-center h-8 min-w-8 px-2 rounded text-fg-muted hover:text-fg hover:bg-muted transition-colors ease-swift duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-40 disabled:cursor-not-allowed";

function Btn({ testId, label, title, active, disabled, onClick, children }: ToolbarBtnProps) {
  return (
    <button
      type="button"
      data-testid={testId}
      data-tooltip={title ?? label}
      aria-label={label}
      aria-description={title && title !== label ? title : undefined}
      aria-pressed={active}
      disabled={disabled}
      onClick={onClick}
      className={`${BTN_CLS} ${active ? "bg-muted text-fg" : ""}`}
    >
      {children}
    </button>
  );
}

function Sep() {
  return <span className="mx-1 h-5 w-px bg-border" aria-hidden />;
}

export function EditorToolbar({
  editor,
  docId,
  onUploadFiles,
  onSuggest,
  trailing,
  trailingVisible = true,
}: {
  editor: Editor | null;
  docId: string;
  onUploadFiles?: (files: File[]) => void;
  /** Opens the suggestion composer for an insertion at the caret. Without
   *  it the "Suggest an insertion" button is disabled. */
  onSuggest?: () => void;
  /** Document controls (Edit, Comments) shown at the row's end once the
   *  header's action row has scrolled away. */
  trailing?: ReactNode;
  /** The slot is always laid out while `trailing` is set; this only toggles
   *  visibility, so crossing the scroll threshold never re-wraps the row. */
  trailingVisible?: boolean;
}) {
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [linkOpen, setLinkOpen] = useState(false);
  const [linkUrl, setLinkUrl] = useState("");
  const [linkMode, setLinkMode] = useState<"url" | "doc">("url");
  const [docQuery, setDocQuery] = useState("");
  const docs = useQuery({
    queryKey: ["docs"],
    queryFn: () => docsApi.list(),
    staleTime: 30_000,
    enabled: linkOpen && linkMode === "doc",
  });
  const docList = useMemo(() => (docs.data && "ok" in docs.data ? docs.data.ok : []), [docs.data]);
  const docMatches = useMemo(() => {
    const q = docQuery.trim().toLowerCase();
    const filtered = q ? docList.filter((d) => d.title.toLowerCase().includes(q)) : docList;
    return filtered.slice(0, 8);
  }, [docList, docQuery]);
  // A link's text is stored in this page: a restricted target's title would
  // reach everyone who can read this page. That holds inside a restricted
  // page too: who may read differs from one branch of it to the next, and
  // from one restricted page to another. So a restricted target is always
  // linked as "Restricted page".
  const notify = useUi((s) => s.notify);

  // Every `active` below reads editor.isActive(...) during render, but
  // Tiptap 3's useEditor doesn't re-render on transactions. Without this the
  // pressed states only caught up when something unrelated re-rendered.
  const [, rerender] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    if (!editor) return;
    editor.on("transaction", rerender);
    return () => { editor.off("transaction", rerender); };
  }, [editor]);

  if (!editor) return null;
  const c = () => editor.chain().focus();
  // Insertions need a caret; a selection is a replace, offered by the
  // selection float instead. Only a refusal has a reason worth a tooltip.
  const scope = suggestionScope(editor.state);
  const canSuggest = Boolean(onSuggest) && scope.ok && scope.kind === "insert";
  const suggestTitle = onSuggest && !scope.ok ? SCOPE_TOOLTIP[scope.reason] : undefined;
  const inListItem = editor.isActive("list_item");
  const inQuote = editor.isActive("blockquote");
  const quoteKind = inQuote ? calloutKind(editor.getAttributes("blockquote").kind) : null;

  return (
    // The band spans the full shell so wide content scrolling under it is
    // properly occluded; the buttons align to the text column via `measure`.
    // `relative` moved to the inner row (it anchors the link popover) — on the
    // outer element it only ever lost to `sticky` by Tailwind's emit order,
    // which is not a contract worth depending on.
    // `data-sticky-band` lets the reading-position and add-comment code find
    // whichever band covers the top. On a phone, `pl-7` keeps Bold clear of
    // AppShell's fixed menu button.
    <div
      data-testid="editor-toolbar"
      data-sticky-band
      className="sticky top-0 z-10 py-2 mb-4 bg-bg/80 backdrop-blur border-b border-border"
    >
      {/* No gap between the buttons: at the default width the whole set,
          with the room kept for the doc controls, fits one row only so. */}
      <div className="measure relative flex items-center flex-wrap max-sm:pl-7">
        <Btn testId="toolbar-bold" label="Bold" active={editor.isActive("bold")}
          onClick={() => c().toggleBold().run()}>
          <Bold size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-italic" label="Italic" active={editor.isActive("italic")}
          onClick={() => c().toggleItalic().run()}>
          <Italic size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-strike" label="Strikethrough" active={editor.isActive("strike")}
          onClick={() => c().toggleStrike().run()}>
          <Strikethrough size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-code" label="Inline code" active={editor.isActive("code")}
          onClick={() => c().toggleCode().run()}>
          <Code size={15} aria-hidden />
        </Btn>
        <Sep />
        <Btn testId="toolbar-h1" label="Heading 1" active={editor.isActive("heading", { level: 1 })}
          onClick={() => c().toggleHeading({ level: 1 }).run()}>
          <Heading1 size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-h2" label="Heading 2" active={editor.isActive("heading", { level: 2 })}
          onClick={() => c().toggleHeading({ level: 2 }).run()}>
          <Heading2 size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-h3" label="Heading 3" active={editor.isActive("heading", { level: 3 })}
          onClick={() => c().toggleHeading({ level: 3 }).run()}>
          <Heading3 size={15} aria-hidden />
        </Btn>
        <Sep />
        <Btn testId="toolbar-bullet-list" label="Bullet list" active={editor.isActive("bullet_list")}
          onClick={() => c().toggleBulletList().run()}>
          <List size={15} aria-hidden />
        </Btn>
        <Btn testId="toolbar-ordered-list" label="Ordered list" active={editor.isActive("ordered_list")}
          onClick={() => c().toggleOrderedList().run()}>
          <ListOrdered size={15} aria-hidden />
        </Btn>
        <Btn
          testId="toolbar-attachment"
          label="Attach file"
          disabled={!onUploadFiles}
          onClick={() => fileInputRef.current?.click()}
        >
          <Paperclip size={15} aria-hidden />
        </Btn>
        <input
          ref={fileInputRef}
          type="file"
          multiple
          className="hidden"
          data-testid="toolbar-attachment-input"
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            if (files.length > 0) onUploadFiles?.(files);
            // Reset so the same file can be re-uploaded.
            e.target.value = "";
          }}
        />
        <Btn
          testId="toolbar-datetime"
          label="Insert date/time (//)"
          onClick={() => editor.commands.openDateTimePicker()}
        >
          <CalendarIcon size={15} aria-hidden />
        </Btn>
        <TableMenu editor={editor} btnClass={BTN_CLS} />
        <Btn
          testId="toolbar-task-list"
          label="Task list"
          active={editor.isActive("list_item", { checked: false }) || editor.isActive("list_item", { checked: true })}
          onClick={() =>
            c().toggleList("bullet_list", "list_item").updateAttributes("list_item", { checked: false }).run()
          }
        >
          <ListChecks size={15} aria-hidden />
        </Btn>
        {/* Quote and the five callout boxes share one slot. In a quote a kind
            turns it into a box; in a box, a kind changes it and Quote lifts
            the text out. */}
        <ToolbarMenu
          editor={editor}
          btnClass={BTN_CLS}
          testId="toolbar-blockquote"
          label="Quote or callout"
          icon={<Quote size={15} aria-hidden />}
          active={inQuote}
          items={[
            {
              testId: "toolbar-quote",
              // In a quote or box it lifts the text out, so it says so
              // rather than showing as the selected choice.
              label: inQuote ? "Remove quote" : "Quote",
              icon: <Quote size={15} aria-hidden />,
              checked: false,
              run: () => c().toggleBlockquote().run(),
            },
            ...CALLOUT_KINDS.map((kind) => {
              const Icon = CALLOUT_ICON[kind];
              return {
                testId: `toolbar-callout-${kind}`,
                label: CALLOUT_LABEL[kind],
                icon: <Icon size={15} aria-hidden />,
                checked: quoteKind === kind,
                run: () => c().setCallout(kind).run(),
              };
            }),
          ]}
        />
        <Btn testId="toolbar-code-block" label="Code block" active={editor.isActive("code_block")}
          onClick={() => c().toggleCodeBlock().run()}>
          <Code2 size={15} aria-hidden />
        </Btn>
        {/* In a list item, Indent and Outdent take the slots of the diagram
            menu and the table of contents. They do what Tab and Shift-Tab do,
            but a touch screen has no Tab, and nothing else told anyone those
            nest (#78). Shown next to the rest, they would push the row past
            its width and wrap it, moving the page under the caret every time
            it entered a list — what the table actions sharing one menu
            avoids. A diagram or a table of contents can still be inserted
            after the list. */}
        {inListItem ? (
          <>
            <Btn
              testId="toolbar-indent"
              label="Indent (Tab)"
              disabled={!editor.can().sinkListItem("list_item")}
              onClick={() => c().sinkListItem("list_item").run()}
            >
              <ListIndentIncrease size={15} aria-hidden />
            </Btn>
            <Btn
              testId="toolbar-outdent"
              label="Outdent (Shift+Tab)"
              disabled={!editor.can().liftListItem("list_item")}
              onClick={() => c().liftListItem("list_item").run()}
            >
              <ListIndentDecrease size={15} aria-hidden />
            </Btn>
          </>
        ) : (
          <>
            <ToolbarMenu
              editor={editor}
              btnClass={BTN_CLS}
              testId="toolbar-diagram"
              label="Insert diagram"
              icon={<Network size={15} aria-hidden />}
              items={[
                {
                  testId: "toolbar-mermaid",
                  label: "Mermaid diagram",
                  icon: <Network size={15} aria-hidden />,
                  run: () =>
                      c()
                        .insertContent({
                          type: "code_block",
                          attrs: { language: "mermaid" },
                          content: [
                            {
                              type: "text",
                              text: "graph TD\n  A[Start] --> B{Decision}\n  B -->|Yes| C[OK]\n  B -->|No| D[End]",
                            },
                          ],
                        })
                        .run(),
                },
                {
                  testId: "toolbar-excalidraw",
                  label: "Excalidraw drawing",
                  icon: <PenSquare size={15} aria-hidden />,
                  run: () => {
                      void (async () => {
                        const res = await boardsApi.create(docId, null);
                        if ("error" in res) {
                          // The menu item that had the focus is gone.
                          editor.commands.focus();
                          notifyFailure(notify, res.error, "Failed to create diagram.");
                          return;
                        }
                        c()
                          .insertContent({
                            type: "excalidraw_board",
                            attrs: { board_id: res.ok.id, label: null },
                          })
                          .run();
                      })();
                  },
                },
              ]}
            />
            <Btn
              testId="toolbar-toc"
              label="Table of contents"
              onClick={() => c().insertContent({ type: "table_of_contents", attrs: { maxLevel: 3 } }).run()}
            >
              <ListTree size={15} aria-hidden />
            </Btn>
          </>
        )}
        <Btn
          testId="toolbar-suggest"
          label="Suggest an insertion"
          title={suggestTitle}
          disabled={!canSuggest}
          onClick={() => onSuggest?.()}
        >
          <MessageSquarePlus size={15} aria-hidden />
        </Btn>
        <Sep />
        <Btn
          testId="toolbar-link"
          label="Link"
          active={toolbarLinkState(editor).active}
          onClick={() => {
            const current = toolbarLinkState(editor).href;
            setLinkUrl(current ?? "");
            setLinkMode(current?.startsWith("knot://doc/") ? "doc" : "url");
            setDocQuery("");
            setLinkOpen(true);
          }}
        >
          <LinkIcon size={15} aria-hidden />
        </Btn>
        {linkOpen && (
          <LinkPopoverWrap onClose={() => setLinkOpen(false)}>
          <div
            data-testid="link-popover"
            className="absolute top-full left-0 mt-1 p-2 rounded-md bg-surface border border-border shadow-lg z-20 min-w-[300px]"
            onKeyDown={(e) => { if (e.key === "Escape") setLinkOpen(false); }}
          >
            <div className="flex items-center gap-1 mb-2 p-0.5 rounded bg-muted/40 text-[11px] font-medium">
              <button
                data-testid="link-mode-url"
                type="button"
                className={`flex-1 h-6 rounded transition-colors ${linkMode === "url" ? "bg-surface text-fg shadow-sm" : "text-fg-muted hover:text-fg"}`}
                onClick={() => setLinkMode("url")}
              >
                URL
              </button>
              <button
                data-testid="link-mode-doc"
                type="button"
                className={`flex-1 h-6 rounded transition-colors ${linkMode === "doc" ? "bg-surface text-fg shadow-sm" : "text-fg-muted hover:text-fg"}`}
                onClick={() => setLinkMode("doc")}
              >
                Document
              </button>
            </div>
            {linkMode === "url" ? (
              <div className="flex items-center gap-1">
                <input
                  data-testid="link-input"
                  type="url"
                  value={linkUrl}
                  onChange={(e) => setLinkUrl(e.target.value)}
                  placeholder="https://"
                  className="h-8 px-2 flex-1 min-w-[200px] rounded border border-border bg-bg text-fg text-sm focus:outline-none focus:ring-2 focus:ring-accent"
                  autoFocus
                />
                <button
                  data-testid="link-apply"
                  type="button"
                  className="h-8 px-2.5 rounded bg-accent text-accent-fg text-[13px] font-medium hover:opacity-90 transition-opacity"
                  onClick={() => {
                    if (linkUrl) applyLinkUrl(editor, linkUrl);
                    else c().unsetLink().run();
                    setLinkOpen(false);
                  }}
                >
                  Apply
                </button>
                <button
                  data-testid="link-remove"
                  type="button"
                  className="h-8 px-2.5 rounded text-fg-muted hover:text-fg hover:bg-muted text-[13px] transition-colors"
                  onClick={() => {
                    c().unsetLink().run();
                    setLinkOpen(false);
                  }}
                >
                  Remove
                </button>
              </div>
            ) : (
              <div>
                <input
                  data-testid="link-doc-search"
                  type="text"
                  value={docQuery}
                  onChange={(e) => setDocQuery(e.target.value)}
                  placeholder="Search documents…"
                  className="h-8 px-2 w-full rounded border border-border bg-bg text-fg text-sm focus:outline-none focus:ring-2 focus:ring-accent"
                  autoFocus
                />
                <ul className="mt-1 max-h-56 overflow-auto" data-testid="link-doc-results">
                  {docMatches.length === 0 ? (
                    <li className="px-2 py-1.5 text-xs text-fg-muted">
                      {docs.isLoading ? "Loading…" : "No matching documents"}
                    </li>
                  ) : (
                    docMatches.map((d) => (
                      <li key={d.id}>
                        <button
                          type="button"
                          className="flex w-full items-center gap-1.5 text-left px-2 py-1.5 rounded text-sm text-fg hover:bg-muted focus:bg-muted focus:outline-none"
                          onClick={() => {
                            const href = `knot://doc/${d.id}`;
                            // If no text is selected, insert the doc title as the
                            // link's text (or "Restricted page", see above).
                            // Otherwise wrap the current selection.
                            const { from, to } = editor.state.selection;
                            if (from === to) {
                              const text = d.within_restricted ? RESTRICTED_PAGE_TITLE : d.title || "Untitled";
                              c()
                                .insertContent({
                                  type: "text",
                                  text,
                                  marks: [{ type: "link", attrs: { href } }],
                                })
                                .run();
                            } else {
                              c().extendMarkRange("link").setLink({ href }).run();
                            }
                            setLinkOpen(false);
                          }}
                        >
                          <span className="min-w-0 truncate">
                            {d.title || <span className="text-fg-muted">Untitled</span>}
                          </span>
                          {d.within_restricted && (
                            <Lock
                              size={12}
                              role="img"
                              aria-label="Restricted"
                              className="shrink-0 text-fg-muted"
                            />
                          )}
                        </button>
                      </li>
                    ))
                  )}
                </ul>
              </div>
            )}
          </div>
          </LinkPopoverWrap>
        )}
        {trailing && (
          <div
            data-testid="toolbar-doc-controls"
            className={`ml-auto flex items-center pl-1 border-l border-border transition-opacity duration-150 ease-swift motion-reduce:transition-none ${
              trailingVisible ? "" : "invisible opacity-0"
            }`}
          >
            {trailing}
          </div>
        )}
      </div>
    </div>
  );
}

/** Closes its children when a `mousedown` lands outside the wrapped subtree.
 *  Used to dismiss the link popover on outside click — Esc/Apply/Remove
 *  still work as before. */
function LinkPopoverWrap({ onClose, children }: { onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    function onDown(e: MouseEvent) {
      const root = ref.current;
      if (!root) return;
      if (!root.contains(e.target as Node)) onClose();
    }
    // mousedown fires before focus moves; capture outside-click cleanly.
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [onClose]);
  return <div ref={ref}>{children}</div>;
}
