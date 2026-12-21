/**
 * InternalLinkExtension — intercepts clicks on links to this instance's
 * pages and navigates via react-router instead of a full page reload or a
 * new tab. Those are `knot://doc/<uuid>` sentinels and page *addresses*:
 * `<origin>/doc/<uuid>…` on the instance's own origin, or host-less
 * `/doc/<uuid>…` (`instancePageLink`). An address of the page already open
 * with a `#<heading>` also scrolls to that heading. Also decorates page links,
 * @-mentions and date chips with a class (`knot-internal-link`,
 * `knot-mention`, `knot-datetime`) that prose.css styles as a pill.
 * ProseMirror renders the decoration as a span inside the link's `<a>`, so
 * the class is not on the `<a>` itself.
 *
 * `knot://doc` links keep the author's text (typically the page's title
 * when the link was made); rewriting it to the current title would write
 * to the Yjs document on every render. A page address whose text is the
 * address itself, which is how pre-upgrade pastes and typed URLs look,
 * shows the page's current title (`getPageTitle`) in a widget in front of
 * the hidden address. That is display only: nothing is written to the
 * document, and once the text differs from the address it shows again.
 *
 * Page links whose target the user can't read get
 * `knot-internal-link--locked` as well, and a bare address to one reads
 * "Restricted page". React pushes the ids of the readable pages (the doc
 * list, the templates and the archive, see `readableDocIds.ts`) in with
 * `setReadableDocIds`, which redecorates (and so rereads the titles).
 * Until it does, no link is locked.
 */

import { Extension, type Editor } from "@tiptap/core";
import type { Mark, Node as ProseMirrorNode } from "@tiptap/pm/model";
import { Plugin, PluginKey } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import { type NavigateFunction } from "react-router-dom";

import { instancePageLink } from "./knotUrl";
import { RESTRICTED_PAGE_TITLE, shownTitle } from "./pageLinkCandidates";
import { scrollToHeading } from "./scrollToHeading";

export const DOC_HREF_PREFIX = "knot://doc/";
const USER_HREF_PREFIX = "knot://user/";
const TIME_HREF_PREFIX = "knot://time/";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const DECORATIONS_KEY = new PluginKey<DecorationSet>("knotInternalLinkDecorations");

/** The ids of the pages the user can read; null while unknown. */
type InternalLinkStorage = { readableDocIds: ReadonlySet<string> | null };

export type InternalLinkOptions = {
  navigate: NavigateFunction | null;
  /** The instance's own origin; addresses on it (or host-less) are page links. */
  origin: string;
  /** A page's title from the client's caches, or null when unknown. Read on every redecoration. */
  getPageTitle: ((id: string) => string | null) | null;
};

declare module "@tiptap/core" {
  interface Storage {
    knotInternalLink: InternalLinkStorage;
  }
}

/** Tells the editor which pages the user can read, and redecorates its doc
 *  links: those to any other page are locked. */
export function setReadableDocIds(editor: Editor, readableDocIds: ReadonlySet<string> | null) {
  if (editor.isDestroyed) return;
  editor.extensionStorage.knotInternalLink.readableDocIds = readableDocIds;
  editor.view.dispatch(editor.state.tr.setMeta(DECORATIONS_KEY, "refresh"));
}

export const InternalLinkExtension = Extension.create<InternalLinkOptions, InternalLinkStorage>({
  name: "knotInternalLink",

  addOptions() {
    return { navigate: null, origin: window.location.origin, getPageTitle: null };
  },

  addStorage() {
    return { readableDocIds: null };
  },

  addProseMirrorPlugins() {
    const options = this.options;
    const { navigate, origin } = options;
    const storage = this.storage;
    // Whether `handleClickOn` already routed the current mouse gesture, so
    // the `click` that ends it must not navigate a second time. Cleared on
    // each mousedown and each click.
    let routedOnMouseup = false;
    return [
      new Plugin<DecorationSet>({
        key: DECORATIONS_KEY,
        state: {
          init: (_, { doc }) => buildDecorations(doc, storage.readableDocIds, options),
          apply: (tr, old) =>
            tr.docChanged || tr.getMeta(DECORATIONS_KEY) === "refresh"
              ? buildDecorations(tr.doc, storage.readableDocIds, options)
              : old,
        },
        props: {
          decorations(state) {
            return this.getState(state) ?? null;
          },
          handleClickOn(view, _pos, _node, _nodePos, event, _direct) {
            if (!navigate) return false;
            const path = routedPath(event, origin);
            if (path === null) return false;
            event.preventDefault();
            routedOnMouseup = true;
            openInApp(navigate, path, view.dom);
            return true;
          },
          handleDOMEvents: {
            mousedown() {
              routedOnMouseup = false;
              return false;
            },
            // ProseMirror runs `handleClickOn` from `mouseup`, and cancelling
            // that does not stop the browser following the link on `click`.
            // In view mode the editor is not contenteditable, so an address
            // with `target="_blank"` would open a second tab as well. Only
            // the links the router takes are cancelled; every other link
            // still opens as the browser opens it.
            //
            // Not every click comes through `handleClickOn`: Enter on a
            // focused link (view mode) fires `click` alone (`detail` 0), and
            // ProseMirror skips `handleClickOn` when the pointer moved
            // between mousedown and mouseup. Keyboard activations are routed
            // here. Of the unrouted mouse clicks, only those in view mode
            // that leave no text selected are: in edit mode a moved press is
            // a drag-select, and contenteditable never follows the link, so
            // there is nothing to cancel. A second click of a double-click
            // (`detail` 2 and up) never navigates again: ProseMirror hands
            // its press to `handleDoubleClick`, so the flag can't tell.
            click(view, event) {
              const routedAlready = (routedOnMouseup && event.detail !== 0) || event.detail > 1;
              routedOnMouseup = false;
              if (!navigate) return false;
              const path = routedPath(event, origin);
              if (path === null) return false;
              const fromMouse = event.detail !== 0;
              if (fromMouse && !routedAlready && view.editable) return false;
              event.preventDefault();
              if (routedAlready || (fromMouse && selectsText())) return false;
              openInApp(navigate, path, view.dom);
              return false;
            },
          },
        },
      }),
    ];
  },
});

/** Opens `path` in-app. A `#<heading>` on the page already open also
 *  scrolls there, as a table of contents link does: the route does not
 *  change, so the editor's open-at-heading effect does not run again. */
function openInApp(navigate: NavigateFunction, path: string, editorRoot: HTMLElement) {
  void navigate(path);
  const slug = headingOnOpenPage(path);
  if (slug) scrollToHeading(slug, editorRoot);
}

/** Whether the page has text selected: a mouse click that ends a selection
 *  is the end of a drag, not a request to open the link. */
function selectsText(): boolean {
  const selection = window.getSelection();
  return selection !== null && selection.rangeCount > 0 && !selection.isCollapsed;
}

/** The heading slug `path` names when it is the page already open plus a
 *  hash; null otherwise (another page, a sub-route, no hash, bad escapes). */
function headingOnOpenPage(path: string): string | null {
  const { location } = window;
  const target = new URL(path, location.origin);
  if (!target.hash || target.pathname !== location.pathname || target.search !== location.search) return null;
  try {
    return decodeURIComponent(target.hash.slice(1)) || null;
  } catch {
    return null;
  }
}

/** The in-app path a primary, unmodified click on `event.target` opens:
 *  `/doc/<id>` for a `knot://doc/<uuid>` link (as today), `link.path` for an
 *  `instancePageLink(href, origin)`; null for a modifier or non-primary
 *  click, no `a[href]` around the target, or any other href. Used by both
 *  `handleClickOn` and `handleDOMEvents.click`. */
function routedPath(event: MouseEvent, origin: string): string | null {
  // Let the browser handle modifier-clicks (open-in-new-tab etc.).
  // Also bail on middle/right clicks so context menus still work.
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return null;
  if (event.button !== 0) return null;
  const target = event.target as HTMLElement | null;
  // By href, not the decoration: its attributes land on a span inside the
  // <a>, and the href is there as soon as the link is.
  const anchor = target?.closest<HTMLAnchorElement>("a[href]");
  if (!anchor) return null;
  const href = anchor.getAttribute("href") ?? "";
  if (href.startsWith(DOC_HREF_PREFIX)) {
    // A pasted link can carry anything after the prefix, such as
    // `<id>/permissions`; only a page id is a page to go to.
    const docId = href.slice(DOC_HREF_PREFIX.length);
    return UUID.test(docId) ? `/doc/${docId}` : null;
  }
  return instancePageLink(href, origin)?.path ?? null;
}

/** The inline pill on one text node of a page link: class
 *  `knot-internal-link` (plus `knot-internal-link--locked` when locked) and
 *  `data-knot-doc="true"`. Used for `knot://doc` links and for page
 *  addresses shown with their own text. */
function docPill(from: number, to: number, locked: boolean): Decoration {
  return Decoration.inline(from, to, { class: pillClass(locked), "data-knot-doc": "true" });
}

function pillClass(locked: boolean): string {
  return locked ? "knot-internal-link knot-internal-link--locked" : "knot-internal-link";
}

/** One text node of a link run, by its document range. */
type RunNode = { from: number; to: number };

/** A maximal sequence of adjacent text nodes in one textblock carrying the
 *  same `link` mark; `from` is where it starts, `text` is their text,
 *  concatenated. */
type LinkRun = { link: Mark; from: number; nodes: RunNode[]; text: string };

/** The link runs of one textblock whose content starts at `contentStart`. */
function linkRunsOf(textblock: ProseMirrorNode, contentStart: number): LinkRun[] {
  const runs: LinkRun[] = [];
  let currentRun: LinkRun | null = null;
  textblock.forEach((child, offset) => {
    const link = child.isText ? child.marks.find((mark) => mark.type.name === "link") : undefined;
    if (!link) {
      currentRun = null;
      return;
    }
    const node = { from: contentStart + offset, to: contentStart + offset + child.nodeSize };
    if (currentRun?.link.eq(link)) {
      currentRun.nodes.push(node);
      currentRun.text += child.text ?? "";
    } else {
      currentRun = { link, from: node.from, nodes: [node], text: child.text ?? "" };
      runs.push(currentRun);
    }
  });
  return runs;
}

function buildDecorations(
  doc: ProseMirrorNode,
  readableDocIds: ReadonlySet<string> | null,
  options: InternalLinkOptions,
): DecorationSet {
  const decos: Decoration[] = [];
  const decorateEachNode = (run: LinkRun, decorate: (node: RunNode) => Decoration) => {
    for (const node of run.nodes) decos.push(decorate(node));
  };
  doc.descendants((textblock, pos) => {
    if (!textblock.isTextblock) return true;
    for (const run of linkRunsOf(textblock, pos + 1)) {
      const href = (run.link.attrs.href as string | undefined) ?? "";
      if (href.startsWith(DOC_HREF_PREFIX)) {
        const locked = readableDocIds !== null && !readableDocIds.has(href.slice(DOC_HREF_PREFIX.length));
        decorateEachNode(run, (node) => docPill(node.from, node.to, locked));
      } else if (href.startsWith(USER_HREF_PREFIX)) {
        decorateEachNode(run, (node) =>
          Decoration.inline(node.from, node.to, { class: "knot-mention", "data-knot-mention": "true" }),
        );
      } else if (href.startsWith(TIME_HREF_PREFIX)) {
        decorateEachNode(run, (node) =>
          Decoration.inline(node.from, node.to, { class: "knot-datetime", "data-knot-datetime": "true" }),
        );
      } else {
        const page = instancePageLink(href, options.origin);
        if (!page) continue;
        const locked = readableDocIds !== null && !readableDocIds.has(page.id);
        const shown = run.text === href ? bareAddressTitle(page.id, locked, options) : null;
        if (shown === null) {
          decorateEachNode(run, (node) => docPill(node.from, node.to, locked));
          continue;
        }
        decos.push(
          Decoration.widget(run.from, () => titlePill(shown, locked), {
            side: 0,
            ignoreSelection: true,
            key: `knot-page-title:${page.id}:${locked}:${shown}`,
          }),
        );
        decorateEachNode(run, (node) => Decoration.inline(node.from, node.to, { class: "knot-page-url-hidden" }));
      }
    }
    return false;
  });
  return DecorationSet.create(doc, decos);
}

/** What a bare page address shows instead of itself: "Restricted page"
 *  when the reader can't open the page, else its cached title; null when
 *  no title is known, so the address stays visible. */
function bareAddressTitle(id: string, locked: boolean, options: InternalLinkOptions): string | null {
  if (locked) return RESTRICTED_PAGE_TITLE;
  const title = options.getPageTitle?.(id) ?? null;
  return title === null ? null : shownTitle(title);
}

/** The widget a bare page address shows: a pill with the page's title. */
function titlePill(shown: string, locked: boolean): HTMLElement {
  const pill = document.createElement("span");
  pill.className = `${pillClass(locked)} knot-page-title`;
  pill.setAttribute("data-knot-doc", "true");
  pill.setAttribute("contenteditable", "false");
  pill.textContent = shown;
  return pill;
}
