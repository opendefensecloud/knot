import DOMPurify from "dompurify";

/**
 * Sanitize untrusted SVG markup before injecting it via
 * `dangerouslySetInnerHTML`.
 *
 * Excalidraw board previews are authored by other workspace users and stored
 * verbatim. Without sanitization, a crafted board SVG (e.g. a `<script>` tag or
 * an `onload=` handler) is stored XSS running on the app origin for anyone who
 * views the document. We restrict to the SVG element profile and explicitly
 * drop `<script>`, `<foreignObject>` (which can smuggle arbitrary HTML/JS),
 * inline event handlers, and unsafe URL schemes (DOMPurify drops `javascript:`
 * and `on*` by default; the FORBID lists are belt-and-suspenders).
 */
export function sanitizeSvg(svg: string): string {
  return DOMPurify.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ["script", "foreignObject"],
    // `data-tooltip` would make the app's tooltip layer show the author's
    // text as if it were knot's own hint.
    FORBID_ATTR: ["onload", "onerror", "onclick", "data-tooltip"],
  });
}

/** Tags the knot editor schema can actually represent, plus `input` — which
 *  is not a schema node, but must survive sanitization long enough for
 *  `markdownToHtml` to turn `marked`'s task-list checkboxes into
 *  `data-checked` on the `<li>`. */
const EDITOR_ALLOWED_TAGS = [
  "p", "br", "hr",
  "h1", "h2", "h3", "h4", "h5", "h6",
  "blockquote", "pre", "code",
  "ul", "ol", "li",
  "strong", "em", "u", "s", "del",
  "a", "img",
  "table", "thead", "tbody", "tr", "th", "td",
  "input",
];

const EDITOR_ALLOWED_ATTR = [
  "href", "title", "alt", "src", "class", "start",
  "colspan", "rowspan", "align",
  "type", "checked", "data-checked",
  // A pasted `[[_TOC_]]`, until `markdownToHtml` makes it a table of contents.
  "data-knot-toc",
  // A callout box: blockquote[data-kind][data-title] (nodes/Callout.ts).
  "data-kind",
  "data-title",
];

/**
 * Sanitize HTML derived from pasted Markdown before it reaches the editor.
 *
 * Markdown passes raw HTML through untouched, so `<script>` or
 * `<img src=x onerror=…>` in a pasted document would otherwise be handed
 * straight to Tiptap's DOM parser.
 *
 * Returns a `DocumentFragment` rather than a string so callers can
 * post-process the result without an `innerHTML` round-trip — reparsing
 * unsanitized markup into a detached element is enough to start an `<img>`
 * load and fire its `onerror`.
 *
 * DOMPurify returns null when it cannot parse the input at all; that fails
 * closed to an empty fragment, so the paste inserts nothing.
 */
export function sanitizeEditorFragment(html: string): DocumentFragment {
  const sanitizedFragment = DOMPurify.sanitize(html, {
    ALLOWED_TAGS: EDITOR_ALLOWED_TAGS,
    ALLOWED_ATTR: EDITOR_ALLOWED_ATTR,
    RETURN_DOM_FRAGMENT: true,
  });
  return sanitizedFragment ?? document.createDocumentFragment();
}

/** What a CHANGELOG.md section can render to: prose, lists, code, links and
 *  tables. Its own `##` and `###` headings split it up, so only `####` and
 *  below appear inside a section. */
const RELEASE_NOTES_ALLOWED_TAGS = [
  "p", "br", "hr",
  "h4", "h5", "h6",
  "blockquote", "pre", "code",
  "ul", "ol", "li",
  "strong", "em", "del",
  "a",
  "table", "thead", "tbody", "tr", "th", "td",
];

/**
 * Sanitize the release notes from GET /api/release-notes before injecting
 * them via `dangerouslySetInnerHTML`.
 *
 * The server renders them from the CHANGELOG.md compiled into its binary and
 * sanitizes them already, so this is defence in depth: the page never trusts
 * a response with raw HTML, whatever it claims to contain.
 */
export function sanitizeReleaseNotes(html: string): string {
  return DOMPurify.sanitize(html, {
    ALLOWED_TAGS: RELEASE_NOTES_ALLOWED_TAGS,
    ALLOWED_ATTR: ["href", "title", "start"],
  });
}
