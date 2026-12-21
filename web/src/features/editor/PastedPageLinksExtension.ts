/**
 * PastedPageLinksExtension — a pasted link to a page of this knot becomes a
 * page link (`knot://doc/<id>`, the link mark `[[` writes), so it counts in
 * the page graph. Spec §8.
 *
 * All four paste routes end in one `appendTransaction` step:
 *
 * 1. A bare URL as plain text, nothing selected: ProseMirror inserts the
 *    text and Link's paste rule links it. The step points the link at the
 *    page and, when the page's title is known, makes the title its text.
 * 2. A bare URL over selected text: Link's `handlePasteLink` links the
 *    selection, and `caretAfterPastedLink` (extensions.ts) tells this step
 *    which range with `PASTED_PAGE_LINKS_META`. The text stays.
 * 3. Plain text with URLs among other words: as 1, but each link keeps the
 *    URL as its text.
 * 4. HTML, and Markdown (KnotEditor inserts that with `insertContent`, which
 *    is no paste to ProseMirror, so it sets `PASTED_PAGE_LINKS_META` to
 *    `true`): each link keeps its text, also when that text is the URL.
 *
 * The step runs last: priority 50 puts its plugin after every paste-rule
 * plugin, whose rule would otherwise re-link a rewritten link's URL text to
 * the URL. Its own transaction carries no `uiEvent` and sets
 * `preventAutolink`, so neither the paste rules nor autolink run on the
 * title it inserts (a title like "README.md" would become `http://README.md`).
 *
 * Never converted: a plain paste (Mod+Shift+V), a paste into a code block or
 * inline code, a link already pointing at `knot://`, a page the user cannot
 * read, and anything while the readable set is still unknown. A short link
 * (`<origin>/<code>`) needs a lookup; the step records it in the plugin
 * state (`PendingShortLink`) and leaves the ordinary link for now.
 *
 * It writes only for the local user's pastes: a peer's paste arrives as a
 * y-sync change, which carries neither trigger, and a batch of nothing but
 * y-sync changes is skipped outright, as `localAutolinkOnly` does.
 */

import { Extension } from "@tiptap/core";
import type { Mark, MarkType, Node as ProseMirrorNode } from "@tiptap/pm/model";
import { Plugin, PluginKey, TextSelection, type EditorState, type Transaction } from "@tiptap/pm/state";
import { ySyncPluginKey } from "@tiptap/y-tiptap";

import { DOC_HREF_PREFIX } from "./InternalLinkExtension";
import { parseKnotUrl } from "./knotUrl";
import { shownTitle } from "./pageLinkCandidates";

/** Transaction meta marking an insert as a paste: `{ from, to }`, the range
 *  `handlePasteLink` linked (row 2), or `true` for the Markdown route, whose
 *  changed range the step works out itself. */
export const PASTED_PAGE_LINKS_META = "knotPastedPageLinks";

export type PastedPageLinksOptions = {
  /** This instance's origin; only URLs on it count. */
  origin: string;
  /** The page's title if the client already has it, else null. */
  getPageTitle: (id: string) => string | null;
  /** The page a short code names, or null; null when there is no lookup. */
  resolveShortCode: ((code: string) => Promise<string | null>) | null;
};

export const DEFAULT_PASTED_PAGE_LINKS: PastedPageLinksOptions = {
  origin: window.location.origin,
  getPageTitle: () => null,
  resolveShortCode: null,
};

/** A pasted short link waiting for its lookup. `from`/`to` are its place in
 *  the document right after the paste; `replaceText` says whether the page
 *  title may replace its text (row 1). */
export type PendingShortLink = {
  code: string;
  href: string;
  text: string;
  from: number;
  to: number;
  replaceText: boolean;
};

type PastedPageLinksState = { pendingShortLinks: PendingShortLink[] };

/** The plugin, and its state: the short links the latest converting paste
 *  recorded. */
export const PASTED_PAGE_LINKS_KEY = new PluginKey<PastedPageLinksState>("knotPastedPageLinksState");

type PastedPageLinksStorage = { plainNext: boolean };

declare module "@tiptap/core" {
  interface Storage {
    knotPastedPageLinks: PastedPageLinksStorage;
  }
}

type Range = { from: number; to: number };

/** Adjacent text with one and the same link mark. */
type LinkRun = Range & { mark: Mark; marks: readonly Mark[]; text: string };

/** True for a transaction y-tiptap dispatched to mirror a Y.Doc change that
 *  did not originate in this editor. The twin of extensions.ts' helper,
 *  which cannot be imported from here without an import cycle. */
function isRemoteSync(tr: Transaction): boolean {
  const meta = tr.getMeta(ySyncPluginKey) as { isChangeOrigin?: boolean } | undefined;
  return meta?.isChangeOrigin === true;
}

function isUiPaste(tr: Transaction): boolean {
  return tr.getMeta("uiEvent") === "paste";
}

function pasteMeta(tr: Transaction): Range | true | undefined {
  return tr.getMeta(PASTED_PAGE_LINKS_META) as Range | true | undefined;
}

/** True when a paste into `state` lands in a code block or in inline code.
 *  Only where the selection starts counts: a selection that merely contains
 *  inline code (select-all on a technical page) is a paste into ordinary
 *  text, so no `rangeHasMark` over it. */
function pasteLandsInCode(state: EditorState): boolean {
  const $from = state.selection.$from;
  if ($from.parent.type.spec.code) return true;
  const code = state.schema.marks.code;
  return code !== undefined && code.isInSet($from.marks()) !== undefined;
}

/** The ranges of `newDoc` that the batch's pastes changed. */
function pastedRanges(transactions: readonly Transaction[], oldDoc: ProseMirrorNode, newDoc: ProseMirrorNode): Range[] {
  const ranges: Range[] = [];
  let diffed = false;
  transactions.forEach((tr, index) => {
    const meta = pasteMeta(tr);
    if (isUiPaste(tr) || meta === true) {
      diffed = true;
    } else if (meta) {
      // Positions in this transaction's document: carry them through the
      // ones appended after it.
      let { from, to } = meta;
      for (const later of transactions.slice(index + 1)) {
        from = later.mapping.map(from, 1);
        to = later.mapping.map(to, -1);
      }
      ranges.push({ from, to });
    }
  });
  if (diffed) {
    // As Tiptap's paste rules find the range they link in.
    const start = oldDoc.content.findDiffStart(newDoc.content);
    const end = oldDoc.content.findDiffEnd(newDoc.content);
    if (start !== null && end) ranges.push({ from: start, to: Math.max(start, end.b) });
  }
  return ranges.filter((range) => range.from < range.to);
}

/** The link runs touching `range`. */
function linkRunsIn(doc: ProseMirrorNode, range: Range, link: MarkType): LinkRun[] {
  const runs: LinkRun[] = [];
  doc.nodesBetween(range.from, range.to, (node, pos) => {
    if (!node.isText) return true;
    const mark = link.isInSet(node.marks);
    if (!mark) return false;
    const text = node.text ?? "";
    const previous = runs[runs.length - 1];
    if (previous && previous.to === pos && previous.mark.eq(mark)) {
      previous.to = pos + node.nodeSize;
      previous.text += text;
    } else {
      runs.push({ from: pos, to: pos + node.nodeSize, mark, marks: node.marks, text });
    }
    return false;
  });
  return runs;
}

export const PastedPageLinksExtension = Extension.create<PastedPageLinksOptions, PastedPageLinksStorage>({
  name: "knotPastedPageLinks",
  // Below every other extension (default 100), so this plugin comes after
  // all paste-rule plugins and its appendTransaction sees their links.
  priority: 50,

  addOptions() {
    return { ...DEFAULT_PASTED_PAGE_LINKS };
  },

  addStorage() {
    return { plainNext: false };
  },

  addProseMirrorPlugins() {
    const { editor, options, storage } = this;
    // Whether the latest paste was parsed as plain text rather than HTML.
    // Set while ProseMirror parses the clipboard, which happens before the
    // paste is dispatched; only route 1 cares (a lone HTML anchor keeps its
    // text, row 4).
    let parsedAsText = false;

    return [
      new Plugin<PastedPageLinksState>({
        key: PASTED_PAGE_LINKS_KEY,
        state: {
          init: () => ({ pendingShortLinks: [] }),
          apply: (tr, value) => {
            const recorded = tr.getMeta(PASTED_PAGE_LINKS_KEY) as PastedPageLinksState | undefined;
            if (recorded) return recorded;
            if (!tr.docChanged || value.pendingShortLinks.length === 0) return value;
            return {
              pendingShortLinks: value.pendingShortLinks.map((pending) => ({
                ...pending,
                from: tr.mapping.map(pending.from, 1),
                to: tr.mapping.map(pending.to, -1),
              })),
            };
          },
        },
        props: {
          handleDOMEvents: {
            // KnotEditor latches plain paste too, but clears its latch before
            // any plugin sees the paste, so this step keeps its own.
            keydown: (_view, event) => {
              if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "v") {
                storage.plainNext = event.shiftKey;
              }
              return false;
            },
          },
          transformPastedText: (text) => {
            parsedAsText = true;
            return text;
          },
          transformPastedHTML: (html) => {
            parsedAsText = false;
            return html;
          },
        },
        appendTransaction: (transactions, oldState, newState) => {
          if (transactions.every(isRemoteSync)) return null;
          if (!transactions.some((tr) => isUiPaste(tr) || pasteMeta(tr) !== undefined)) return null;
          // A paste is here: use up both latches, whatever it brought.
          const plain = storage.plainNext;
          storage.plainNext = false;
          const asText = parsedAsText;
          parsedAsText = false;
          if (plain) return null;

          const readable = editor.storage.knotInternalLink.readableDocIds;
          if (readable === null) return null;
          // Where the paste went: the start of the selection it replaced (for
          // route 2, the text it linked). Not the inserted range: pasted
          // Markdown with inline code in it is still a paste into ordinary text.
          if (pasteLandsInCode(oldState)) return null;
          const link = newState.schema.marks.link;
          if (!link) return null;

          const ranges = pastedRanges(transactions, oldState.doc, newState.doc);
          const runs = ranges.flatMap((range) => linkRunsIn(newState.doc, range, link));
          // Row 1: a URL pasted as plain text onto a caret, and nothing else.
          const [onlyRange] = ranges.length === 1 ? ranges : [];
          const [onlyRun] = runs.length === 1 ? runs : [];
          const lone =
            asText &&
            oldState.selection.empty &&
            transactions.every((tr) => pasteMeta(tr) === undefined) &&
            onlyRange !== undefined &&
            onlyRun !== undefined &&
            newState.doc.textBetween(onlyRange.from, onlyRange.to, "\n") === onlyRun.text;

          const tr = newState.tr;
          const pending: PendingShortLink[] = [];
          for (const run of runs) {
            const href = run.mark.attrs.href as string | null;
            if (!href?.startsWith("http")) continue;
            const target = parseKnotUrl(href, options.origin);
            if (!target) continue;
            if (target.kind === "short") {
              pending.push({ code: target.code, href, text: run.text, from: run.from, to: run.to, replaceText: lone });
              continue;
            }
            if (!readable.has(target.id)) continue;
            const pageLink = link.create({ ...run.mark.attrs, href: `${DOC_HREF_PREFIX}${target.id}` });
            const from = tr.mapping.map(run.from);
            const to = tr.mapping.map(run.to);
            const title = lone ? options.getPageTitle(target.id) : null;
            if (title === null) {
              tr.addMark(from, to, pageLink);
            } else {
              const text = shownTitle(title);
              tr.replaceWith(from, to, newState.schema.text(text, pageLink.addToSet(run.marks)));
              // After the link, as `[[` leaves it; the link is not
              // inclusive, so typing on stays plain.
              tr.setSelection(TextSelection.create(tr.doc, from + text.length));
            }
          }
          if (!tr.docChanged && pending.length === 0) return null;

          if (pending.length > 0) {
            const pendingShortLinks = pending.map((record) => ({
              ...record,
              from: tr.mapping.map(record.from, 1),
              to: tr.mapping.map(record.to, -1),
            }));
            tr.setMeta(PASTED_PAGE_LINKS_KEY, { pendingShortLinks });
          }
          return tr.setMeta("preventAutolink", true);
        },
      }),
    ];
  },
});
