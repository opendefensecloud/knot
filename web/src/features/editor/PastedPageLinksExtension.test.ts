/**
 * A pasted link to a page of this knot becomes a page link (`knot://doc/<id>`),
 * so it counts in the page graph. Spec §8: four paste routes, all converging
 * in one appendTransaction step that runs after Link's paste rule.
 */

import { ySyncPluginKey } from "@tiptap/y-tiptap";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as Y from "yjs";

import { fragmentXml, mountBoundEditor, type BoundEditor } from "../../test/boundEditor";
import { linkRuns, pasteEvent, placeSelection, typeText, type LinkRun } from "../../test/editorInput";
import { markdownToHtml } from "./markdownPaste";
import { PASTED_PAGE_LINKS_KEY, PASTED_PAGE_LINKS_META } from "./PastedPageLinksExtension";

const ORIGIN = "http://localhost:3000";
const A = "0b8f2c1e-7a4d-4e1f-9c3b-5d6e7f8a9b0c";
/** A page that exists but this user cannot read. */
const B = "6f1d2e3c-4b5a-4968-8776-655443322110";
const URL_A = `${ORIGIN}/doc/${A}`;
const URL_B = `${ORIGIN}/doc/${B}`;
const DOC_A = `knot://doc/${A}`;
const SHORT_URL = `${ORIGIN}/aB3cdE2`;

const roadmapTitle = (id: string) => (id === A ? "Roadmap" : null);

function mount(
  opts: {
    readableDocIds?: ReadonlySet<string> | null;
    getPageTitle?: (id: string) => string | null;
    resolveShortCode?: (code: string) => Promise<string | null>;
  } = {},
): BoundEditor {
  return mountBoundEditor({
    readableDocIds: "readableDocIds" in opts ? opts.readableDocIds : new Set([A]),
    pastedPageLinks: {
      origin: ORIGIN,
      getPageTitle: opts.getPageTitle ?? roadmapTitle,
      resolveShortCode: opts.resolveShortCode ?? null,
    },
  });
}

const tick = () => new Promise((r) => setTimeout(r, 0));

/** A `resolveShortCode` whose answers the test hands out: `answer(code, id)`
 *  settles every lookup of `code`, `fail(code)` rejects them. */
function controllableLookup() {
  const waiting = new Map<string, { resolve: (id: string | null) => void; reject: (error: Error) => void }[]>();
  const resolveShortCode = vi.fn(
    (code: string) =>
      new Promise<string | null>((resolve, reject) => {
        waiting.set(code, [...(waiting.get(code) ?? []), { resolve, reject }]);
      }),
  );
  return {
    resolveShortCode,
    answer: (code: string, id: string | null) => waiting.get(code)?.forEach((lookup) => lookup.resolve(id)),
    fail: (code: string) => waiting.get(code)?.forEach((lookup) => lookup.reject(new Error("offline"))),
  };
}

/** Distinct valid short codes (`isShortCode`): five letters, two digits. */
function shortCode(index: number): string {
  const digits = "23456789";
  return `abcde${digits[Math.floor(index / digits.length)]}${digits[index % digits.length]}`;
}

/** A peer inserts `text` at the start of the page's first paragraph. */
function peerTypesAtStart(bound: BoundEditor, text: string) {
  const peer = new Y.Doc();
  Y.applyUpdate(peer, Y.encodeStateAsUpdate(bound.ydoc));
  const first = peer.getXmlFragment("default").get(0) as Y.XmlElement;
  (first.get(0) as Y.XmlText).insert(0, text);
  Y.applyUpdate(bound.ydoc, Y.encodeStateAsUpdate(peer, Y.encodeStateVector(bound.ydoc)), "remote");
  peer.destroy();
}

/** Every paragraph's runs, not only the first one's. */
function allLinkRuns(bound: BoundEditor): LinkRun[] {
  const runs: LinkRun[] = [];
  bound.editor.state.doc.descendants((node) => {
    if (!node.isText) return true;
    const link = node.marks.find((mark) => mark.type.name === "link");
    runs.push({ text: node.text ?? "", href: link ? (link.attrs.href as string) : null });
    return false;
  });
  return runs;
}

function pressPlainPaste(bound: BoundEditor) {
  bound.editor.view.dom.dispatchEvent(
    new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }),
  );
}

function pendingShortLinks(bound: BoundEditor) {
  return PASTED_PAGE_LINKS_KEY.getState(bound.editor.state)?.pendingShortLinks;
}

describe("pasted knot URLs", () => {
  let bound: BoundEditor | null = null;

  afterEach(() => {
    bound?.destroy();
    bound = null;
  });

  it("row 1: a lone /doc URL becomes a page link titled with the page", () => {
    bound = mount();
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);
    expect(bound.editor.state.selection.empty).toBe(true);
    expect(bound.editor.state.selection.from).toBe(1 + "Roadmap".length);
    typeText(bound.editor.view, " now");
    expect(linkRuns(bound)).toEqual([
      { text: "Roadmap", href: DOC_A },
      { text: " now", href: null },
    ]);
    expect(fragmentXml(bound)).toContain(DOC_A);
  });

  it("row 1: anything after the id still links to the page", () => {
    bound = mount();
    bound.editor.view.pasteText(`${URL_A}/permissions`, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);
  });

  it("row 1: a page missing from the caches keeps the URL as text", () => {
    bound = mount({ getPageTitle: () => null });
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: URL_A, href: DOC_A }]);
  });

  it("row 1: an empty title shows as Untitled", () => {
    bound = mount({ getPageTitle: () => "  " });
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: "Untitled", href: DOC_A }]);
  });

  it("row 1: a title like README.md is not re-linked", () => {
    bound = mount({ getPageTitle: () => "README.md" });
    bound.editor.view.pasteText(URL_A, pasteEvent());
    typeText(bound.editor.view, " now ");

    expect(linkRuns(bound)).toEqual([
      { text: "README.md", href: DOC_A },
      { text: " now ", href: null },
    ]);
    expect(fragmentXml(bound)).not.toContain("http://README.md");
  });

  it("row 2: a URL pasted over selected text links that text to knot://doc/A, caret after", () => {
    bound = mount();
    bound.editor.commands.setContent("<p>read the plan</p>");
    placeSelection(bound, 6, 14); // "the plan"
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(bound.editor.state.selection.empty).toBe(true);
    typeText(bound.editor.view, " now");
    expect(linkRuns(bound)).toEqual([
      { text: "read ", href: null },
      { text: "the plan", href: DOC_A },
      { text: " now", href: null },
    ]);
  });

  it("row 3: prose with URLs keeps their text; trailing punctuation and brackets stay plain", () => {
    bound = mount();
    bound.editor.view.pasteText(`see (${URL_A}).`, pasteEvent());

    expect(linkRuns(bound)).toEqual([
      { text: "see (", href: null },
      { text: URL_A, href: DOC_A },
      { text: ").", href: null },
    ]);
  });

  it("row 3: every knot URL on several lines converts, other words untouched", () => {
    bound = mount();
    bound.editor.view.pasteText(`one ${URL_A} and https://example.com\ntwo ${URL_A}#notes`, pasteEvent());

    expect(allLinkRuns(bound)).toEqual([
      { text: "one ", href: null },
      { text: URL_A, href: DOC_A },
      { text: " and ", href: null },
      { text: "https://example.com", href: "https://example.com" },
      { text: "two ", href: null },
      { text: `${URL_A}#notes`, href: DOC_A },
    ]);
  });

  it("row 4: an HTML anchor whose text is the URL converts, keeping its text", () => {
    bound = mount();
    bound.editor.view.pasteHTML(`<a href="${URL_A}">${URL_A}</a>`, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: URL_A, href: DOC_A }]);
  });

  it("row 4: an anchor with other text keeps it", () => {
    bound = mount();
    bound.editor.view.pasteHTML(`<p>see <a href="${URL_A}">the plan</a></p>`, pasteEvent());

    expect(linkRuns(bound)).toEqual([
      { text: "see ", href: null },
      { text: "the plan", href: DOC_A },
    ]);
  });

  it("HTML from another ProseMirror app (a data-pm-slice fragment) converts", () => {
    bound = mount();
    bound.editor.view.pasteHTML(`<p data-pm-slice="1 1 []">see <a href="${URL_A}">the plan</a></p>`, pasteEvent());

    expect(linkRuns(bound)).toEqual([
      { text: "see ", href: null },
      { text: "the plan", href: DOC_A },
    ]);
  });

  it("Markdown route via insertContent with the meta converts", () => {
    bound = mount();
    const html = markdownToHtml(`run \`npm i\`, then see [the plan](${URL_A})`);
    bound.editor.chain().focus().insertContent(html).setMeta(PASTED_PAGE_LINKS_META, true).run();

    expect(allLinkRuns(bound)).toContainEqual({ text: "the plan", href: DOC_A });
  });

  it("insertContent without the meta is not a paste", () => {
    bound = mount();
    bound.editor.chain().focus().insertContent(markdownToHtml(`see [the plan](${URL_A})`)).run();

    expect(allLinkRuns(bound)).toContainEqual({ text: "the plan", href: URL_A });
  });

  it("unreadable page, other origin, and a null readable set stay ordinary links", () => {
    bound = mount();
    bound.editor.view.pasteText(URL_B, pasteEvent());
    expect(linkRuns(bound)).toEqual([{ text: URL_B, href: URL_B }]);
    bound.destroy();

    const elsewhere = `https://knot.example/doc/${A}`;
    bound = mount();
    bound.editor.view.pasteText(elsewhere, pasteEvent());
    expect(linkRuns(bound)).toEqual([{ text: elsewhere, href: elsewhere }]);
    bound.destroy();

    bound = mount({ readableDocIds: null });
    bound.editor.view.pasteText(URL_A, pasteEvent());
    expect(linkRuns(bound)).toEqual([{ text: URL_A, href: URL_A }]);
  });

  it("plain paste (keydown Mod+Shift+V first) stays an ordinary link", () => {
    bound = mount();
    pressPlainPaste(bound);
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: URL_A, href: URL_A }]);
  });

  it("the plain-paste latch is used up by that paste, even when it converts nothing", () => {
    bound = mount();
    pressPlainPaste(bound);
    bound.editor.view.pasteText("hello ", pasteEvent());
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([
      { text: "hello ", href: null },
      { text: "Roadmap", href: DOC_A },
    ]);
  });

  it("paste into a code block stays verbatim", () => {
    bound = mount();
    bound.editor.commands.setContent("<pre><code>x</code></pre>");
    placeSelection(bound, 2);
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(bound.editor.state.doc.textContent).toBe(`x${URL_A}`);
    expect(allLinkRuns(bound).every((run) => run.href === null)).toBe(true);
  });

  it("paste into inline code stays verbatim", () => {
    bound = mount();
    bound.editor.commands.setContent("<p><code>ab</code></p>");
    placeSelection(bound, 2);
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(bound.editor.state.doc.textContent).toBe(`a${URL_A}b`);
    expect(allLinkRuns(bound).every((run) => run.href === null)).toBe(true);
  });

  it("row 2: a selection that only contains inline code still converts", () => {
    bound = mount();
    bound.editor.commands.setContent("<p>run <code>npm</code> now</p>");
    placeSelection(bound, 1, 12); // the whole paragraph
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(allLinkRuns(bound)).toEqual([
      { text: "run ", href: DOC_A },
      { text: "npm", href: null },
      { text: " now", href: DOC_A },
    ]);
  });

  it("select-all on a page with inline code, then pasting prose, still converts", () => {
    bound = mount();
    bound.editor.commands.setContent("<p>run <code>npm</code> now</p>");
    bound.editor.commands.selectAll();
    bound.editor.view.pasteText(`see ${URL_A} now`, pasteEvent());

    expect(allLinkRuns(bound)).toEqual([
      { text: "see ", href: null },
      { text: URL_A, href: DOC_A },
      { text: " now", href: null },
    ]);
  });

  it("knot://doc links pasted from within knot are untouched", () => {
    bound = mount({ getPageTitle: () => "Renamed since" });
    bound.editor.view.pasteHTML(`<a href="${DOC_A}">Roadmap</a>`, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);
  });

  it("a peer's mirrored paste writes nothing", () => {
    bound = mount();
    const local = bound;

    const peer = new Y.Doc();
    Y.applyUpdate(peer, Y.encodeStateAsUpdate(local.ydoc));
    const text = new Y.XmlText();
    text.insert(0, URL_A, { link: { href: URL_A } });
    const paragraph = new Y.XmlElement("paragraph");
    paragraph.insert(0, [text]);
    const fragment = peer.getXmlFragment("default");
    fragment.insert(fragment.length, [paragraph]);

    const writes: unknown[] = [];
    local.ydoc.on("update", (_update: Uint8Array, origin: unknown) => {
      if (origin !== "remote") writes.push(origin);
    });
    Y.applyUpdate(local.ydoc, Y.encodeStateAsUpdate(peer, Y.encodeStateVector(local.ydoc)), "remote");

    expect(allLinkRuns(local)).toContainEqual({ text: URL_A, href: URL_A });
    expect(writes).toEqual([]);
    peer.destroy();
  });

  it("the step's plugin comes after every paste-rule plugin", () => {
    bound = mount();
    const plugins = bound.editor.state.plugins;
    const step = plugins.findIndex((plugin) => plugin.spec.key === PASTED_PAGE_LINKS_KEY);
    const pasteRules = plugins.flatMap((plugin, index) =>
      plugin.spec.props?.handleDOMEvents?.paste ? [index] : [],
    );

    expect(step).toBeGreaterThanOrEqual(0);
    // link, bold, italic, strike and code each have one.
    expect(pasteRules.length).toBeGreaterThanOrEqual(5);
    expect(step).toBeGreaterThan(Math.max(...pasteRules));
  });

  it("a lone short link is recorded for lookup and stays an ordinary link for now", () => {
    bound = mount();
    bound.editor.view.pasteText(SHORT_URL, pasteEvent());

    expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: SHORT_URL }]);
    expect(pendingShortLinks(bound)).toEqual([
      { code: "aB3cdE2", href: SHORT_URL, text: SHORT_URL, from: 1, to: 1 + SHORT_URL.length, replaceText: true },
    ]);
  });

  it("a short link in prose is recorded without replacing its text", () => {
    bound = mount();
    bound.editor.view.pasteText(`see ${SHORT_URL} now`, pasteEvent());

    const from = 1 + "see ".length;
    expect(pendingShortLinks(bound)).toEqual([
      { code: "aB3cdE2", href: SHORT_URL, text: SHORT_URL, from, to: from + SHORT_URL.length, replaceText: false },
    ]);
  });

  it("a paste that records no short link clears the earlier records", () => {
    bound = mount();
    bound.editor.view.pasteText(SHORT_URL, pasteEvent());
    expect(pendingShortLinks(bound)).toHaveLength(1);

    bound.editor.view.pasteText(" hello", pasteEvent());
    expect(pendingShortLinks(bound)).toEqual([]);
  });

  it("an existing ordinary link to the same URL next to the paste stays an https link", () => {
    bound = mount();
    bound.editor.commands.setContent(`<p><a href="${URL_A}">the plan</a></p>`);
    placeSelection(bound, 1 + "the plan".length);
    bound.editor.view.pasteText(URL_A, pasteEvent());

    expect(linkRuns(bound)).toEqual([
      { text: "the plan", href: URL_A },
      { text: "Roadmap", href: DOC_A },
    ]);
  });

  it("a y-sync replay that carries the paste trigger writes nothing", () => {
    bound = mount();
    const { state } = bound.editor;
    const link = state.schema.marks.link!.create({ href: URL_A });
    bound.editor.view.dispatch(
      state.tr
        .insert(1, state.schema.text(URL_A, [link]))
        .setMeta(ySyncPluginKey, { isChangeOrigin: true })
        .setMeta("uiEvent", "paste"),
    );

    expect(linkRuns(bound)).toEqual([{ text: URL_A, href: URL_A }]);
  });

  describe("short links resolve after the paste", () => {
    const CODE = "aB3cdE2";

    it("a lone short link becomes a page link titled with the page once resolved", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.commands.setContent("<p>Plan:</p>");
      placeSelection(bound, 1 + "Plan:".length);
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledWith(CODE);
      expect(linkRuns(bound)).toEqual([
        { text: "Plan:", href: null },
        { text: SHORT_URL, href: SHORT_URL },
      ]);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([
        { text: "Plan:", href: null },
        { text: "Roadmap", href: DOC_A },
      ]);
      expect(fragmentXml(bound)).toContain(DOC_A);
      // The caret stays after the link, so typing on stays plain.
      typeText(bound.editor.view, " now");
      expect(linkRuns(bound)).toEqual([
        { text: "Plan:", href: null },
        { text: "Roadmap", href: DOC_A },
        { text: " now", href: null },
      ]);
    });

    it("row 2: a short URL pasted over selected text links that text once resolved, text unchanged", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.commands.setContent("<p>read the plan</p>");
      placeSelection(bound, 6, 14); // "the plan"
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledWith(CODE);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([
        { text: "read ", href: null },
        { text: "the plan", href: DOC_A },
      ]);
      expect(fragmentXml(bound)).toContain(DOC_A);
    });

    it("row 4: an HTML anchor whose text is the short URL converts once resolved, keeping its text", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteHTML(`<a href="${SHORT_URL}">${SHORT_URL}</a>`, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledWith(CODE);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: DOC_A }]);
    });

    it("row 4: an HTML anchor with other text over a short URL keeps the text once resolved", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteHTML(`<p>see <a href="${SHORT_URL}">the plan</a></p>`, pasteEvent());

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([
        { text: "see ", href: null },
        { text: "the plan", href: DOC_A },
      ]);
    });

    it("a failed or null lookup leaves the ordinary link", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      lookup.fail(CODE);
      await tick();
      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: SHORT_URL }]);
      bound.destroy();

      const nullLookup = controllableLookup();
      bound = mount({ resolveShortCode: nullLookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      nullLookup.answer(CODE, null);
      await tick();
      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: SHORT_URL }]);
    });

    it("the rewrite survives a peer editing elsewhere during the lookup", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.commands.setContent("<p>Oben</p><p></p>");
      placeSelection(bound, 1 + "Oben".length + 2);
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());

      peerTypesAtStart(bound, "Bob: ");
      lookup.answer(CODE, A);
      await tick();

      const { doc } = bound.editor.state;
      expect(doc.child(0).textContent).toBe("Bob: Oben");
      expect(doc.child(1).textContent).toBe("Roadmap");
      expect(allLinkRuns(bound)).toContainEqual({ text: "Roadmap", href: DOC_A });
    });

    it("text the user edited during the lookup keeps its text, only the href changes", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      // Typed inside the link, so it carries the link too.
      bound.editor.view.dispatch(bound.editor.state.tr.insertText("X", 1 + "http://".length));
      const edited = SHORT_URL.replace("http://", "http://X");
      expect(linkRuns(bound)).toEqual([{ text: edited, href: SHORT_URL }]);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([{ text: edited, href: DOC_A }]);
    });

    it("a link the user changed during the lookup is left alone", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      bound.editor
        .chain()
        .setTextSelection({ from: 1, to: 1 + SHORT_URL.length })
        .setLink({ href: "https://example.com" })
        .run();

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: "https://example.com" }]);
    });

    it("two undos: the first restores the pasted URL, the second removes the paste, even when the lookup answers at once", async () => {
      bound = mount({ resolveShortCode: () => Promise.resolve(A) });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      await tick();
      expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);

      bound.editor.commands.undo();
      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: SHORT_URL }]);

      bound.editor.commands.undo();
      expect(bound.editor.state.doc.textContent).toBe("");
    });

    it("typing right after the rewrite is its own undo step, apart from the rewrite", async () => {
      bound = mount({ resolveShortCode: () => Promise.resolve(A) });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      await tick();
      typeText(bound.editor.view, " is the plan");
      expect(bound.editor.state.doc.textContent).toBe("Roadmap is the plan");

      bound.editor.commands.undo();
      expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);
      expect(bound.editor.state.doc.textContent).toBe("Roadmap");

      bound.editor.commands.undo();
      expect(linkRuns(bound)).toEqual([{ text: SHORT_URL, href: SHORT_URL }]);
    });

    it("21 distinct codes: 20 lookups, the 21st stays an ordinary link", async () => {
      const resolveShortCode = vi.fn(() => Promise.resolve(A));
      bound = mount({ resolveShortCode });
      const urls = Array.from({ length: 21 }, (_, index) => `${ORIGIN}/${shortCode(index)}`);
      bound.editor.view.pasteText(urls.join(" "), pasteEvent());
      await tick();

      expect(resolveShortCode).toHaveBeenCalledTimes(20);
      expect(resolveShortCode).not.toHaveBeenCalledWith(shortCode(20));
      const links = allLinkRuns(bound).filter((run) => run.href !== null);
      expect(links.slice(0, 20)).toEqual(urls.slice(0, 20).map((url) => ({ text: url, href: DOC_A })));
      expect(links[20]).toEqual({ text: urls[20], href: urls[20] });
    });

    it("the same code twice: one lookup, both converted", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(`${SHORT_URL} and ${SHORT_URL}`, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledTimes(1);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([
        { text: SHORT_URL, href: DOC_A },
        { text: " and ", href: null },
        { text: SHORT_URL, href: DOC_A },
      ]);
    });

    it("destroying the editor before the lookup resolves writes nothing", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      const writes: unknown[] = [];
      bound.ydoc.on("update", (_update: Uint8Array, origin: unknown) => writes.push(origin));
      const dispatch = vi.spyOn(bound.editor.view, "dispatch");

      bound.editor.destroy();
      lookup.answer(CODE, A);
      await tick();

      expect(writes).toEqual([]);
      expect(dispatch).not.toHaveBeenCalled();
    });

    it("a link at the page's first character converts", async () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(`${SHORT_URL} is the plan`, pasteEvent());

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([
        { text: SHORT_URL, href: DOC_A },
        { text: " is the plan", href: null },
      ]);
    });

    it("converts when a Y.Doc listener dispatches while the paste is written to the Y.Doc", async () => {
      // KnotEditor refreshes the comment and suggestion highlights on every
      // Y.Doc update. y-sync writes the paste into the Y.Doc from its plugin
      // view, so that refresh dispatches before this step's view has taken
      // the paste's records.
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      const editor = bound.editor;
      bound.ydoc.on("update", () => {
        if (!editor.isDestroyed) editor.view.dispatch(editor.state.tr.setMeta("highlightRefresh", true));
      });
      editor.view.pasteText(SHORT_URL, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledWith(CODE);

      lookup.answer(CODE, A);
      await tick();

      expect(linkRuns(bound)).toEqual([{ text: "Roadmap", href: DOC_A }]);
    });

    it("a transaction that changes no content does not take the records a second time", () => {
      const lookup = controllableLookup();
      bound = mount({ resolveShortCode: lookup.resolveShortCode });
      bound.editor.view.pasteText(SHORT_URL, pasteEvent());
      expect(lookup.resolveShortCode).toHaveBeenCalledTimes(1);

      bound.editor.view.dispatch(bound.editor.state.tr.setMeta("someMeta", true));
      placeSelection(bound, 1);

      expect(lookup.resolveShortCode).toHaveBeenCalledTimes(1);
    });
  });
});
