/**
 * Doc links whose target the user can't read (not in the `['docs']` list)
 * get a locked style. The readable set is pushed in from React, and a new
 * set redecorates links that are already in the document.
 */

import { afterEach, describe, expect, it } from "vitest";

import { fragmentXml, mountBoundEditor, type BoundEditor } from "../../test/boundEditor";
import { linkRuns } from "../../test/editorInput";
import { setReadableDocIds } from "./InternalLinkExtension";

const READABLE = "0b8f1c1e-2c1a-4c55-9a39-2f0e6f7f0a11";
const HIDDEN = "7a1d2e3f-4b5c-4d6e-8f90-a1b2c3d4e5f6";

function withDocLinks(bound: BoundEditor) {
  bound.editor.commands.setContent({
    type: "doc",
    content: [
      {
        type: "paragraph",
        content: [
          { type: "text", text: "Open", marks: [{ type: "link", attrs: { href: `knot://doc/${READABLE}` } }] },
          { type: "text", text: " and " },
          { type: "text", text: "Hidden", marks: [{ type: "link", attrs: { href: `knot://doc/${HIDDEN}` } }] },
        ],
      },
    ],
  });
}

/** The decorated span of the link whose text is `text`. */
function chip(bound: BoundEditor, text: string): HTMLElement {
  const found = Array.from(bound.editor.view.dom.querySelectorAll<HTMLElement>(".knot-internal-link")).find(
    (el) => el.textContent === text,
  );
  if (!found) throw new Error(`no doc link "${text}"`);
  return found;
}

describe("InternalLinkExtension locked links", () => {
  let bound: BoundEditor | null = null;

  afterEach(() => {
    bound?.destroy();
    bound = null;
  });

  it("locks no link while the readable pages are unknown", () => {
    bound = mountBoundEditor();
    withDocLinks(bound);
    expect(chip(bound, "Open")).not.toHaveClass("knot-internal-link--locked");
    expect(chip(bound, "Hidden")).not.toHaveClass("knot-internal-link--locked");
  });

  it("locks links to pages the user can't read, and redecorates when the set changes", () => {
    bound = mountBoundEditor();
    withDocLinks(bound);

    setReadableDocIds(bound.editor, new Set([READABLE]));
    expect(chip(bound, "Open")).not.toHaveClass("knot-internal-link--locked");
    expect(chip(bound, "Hidden")).toHaveClass("knot-internal-link--locked");

    setReadableDocIds(bound.editor, new Set([READABLE, HIDDEN]));
    expect(chip(bound, "Hidden")).not.toHaveClass("knot-internal-link--locked");
  });
});

describe("links to pages by address", () => {
  const ORIGIN = window.location.origin;
  const READABLE_ADDRESS = `${ORIGIN}/doc/${READABLE}`;
  let bound: BoundEditor | null = null;
  let titles = new Map<string, string>();

  afterEach(() => {
    bound?.destroy();
    bound = null;
  });

  function mountWithTitles(readableDocIds: ReadonlySet<string> | null = new Set([READABLE])): BoundEditor {
    titles = new Map([[READABLE, "Roadmap"]]);
    return mountBoundEditor({
      readableDocIds,
      pastedPageLinks: { getPageTitle: (id) => titles.get(id) ?? null },
    });
  }

  /** A paragraph holding only one link: `text`, linking to `href`. */
  function withLink(target: BoundEditor, text: string, href: string) {
    target.editor.commands.setContent({
      type: "doc",
      content: [
        { type: "paragraph", content: [{ type: "text", text, marks: [{ type: "link", attrs: { href } }] }] },
      ],
    });
  }

  function titlePills(target: BoundEditor): HTMLElement[] {
    return Array.from(target.editor.view.dom.querySelectorAll<HTMLElement>(".knot-page-title"));
  }

  function hiddenAddresses(target: BoundEditor): HTMLElement[] {
    return Array.from(target.editor.view.dom.querySelectorAll<HTMLElement>(".knot-page-url-hidden"));
  }

  it("a same-origin address whose text is the address shows the page's title as a pill", () => {
    bound = mountWithTitles();
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);

    const pills = titlePills(bound);
    expect(pills).toHaveLength(1);
    expect(pills[0]).toHaveTextContent("Roadmap");
    expect(pills[0]).toHaveClass("knot-internal-link");
    expect(pills[0]).not.toHaveClass("knot-internal-link--locked");
    expect(hiddenAddresses(bound).map((span) => span.textContent).join("")).toBe(READABLE_ADDRESS);
    expect(linkRuns(bound)).toEqual([{ text: READABLE_ADDRESS, href: READABLE_ADDRESS }]);
    expect(fragmentXml(bound)).toContain(READABLE_ADDRESS);
  });

  it("the title pill sits inside the link's anchor", () => {
    bound = mountWithTitles();
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);

    expect(titlePills(bound)[0]?.closest("a")?.getAttribute("href")).toBe(READABLE_ADDRESS);
  });

  it("an address to a page the user can't read shows a locked \"Restricted page\" pill", () => {
    bound = mountWithTitles();
    const hiddenAddress = `${ORIGIN}/doc/${HIDDEN}`;
    withLink(bound, hiddenAddress, hiddenAddress);

    const pills = titlePills(bound);
    expect(pills).toHaveLength(1);
    expect(pills[0]).toHaveTextContent("Restricted page");
    expect(pills[0]).toHaveClass("knot-internal-link", "knot-internal-link--locked");
  });

  it("an address with other text keeps its text as a pill", () => {
    bound = mountWithTitles();
    withLink(bound, "the roadmap", READABLE_ADDRESS);

    expect(chip(bound, "the roadmap")).not.toHaveClass("knot-internal-link--locked");
    expect(titlePills(bound)).toHaveLength(0);
  });

  it("with no title known the address stays visible", () => {
    bound = mountBoundEditor({ readableDocIds: null });
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);

    expect(titlePills(bound)).toHaveLength(0);
    expect(hiddenAddresses(bound)).toHaveLength(0);
    expect(chip(bound, READABLE_ADDRESS)).toBeInTheDocument();
    bound.destroy();

    // With the readable set unknown, a cached title still shows.
    bound = mountWithTitles(null);
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);
    expect(titlePills(bound).map((pill) => pill.textContent)).toEqual(["Roadmap"]);
  });

  it("a host-less address counts, another origin's does not", () => {
    bound = mountWithTitles();
    const hostLess = `/doc/${READABLE}`;
    withLink(bound, hostLess, hostLess);
    expect(titlePills(bound).map((pill) => pill.textContent)).toEqual(["Roadmap"]);

    const foreign = `https://other.example/doc/${READABLE}`;
    withLink(bound, foreign, foreign);
    expect(bound.editor.view.dom.querySelector(".knot-internal-link")).toBeNull();
    expect(titlePills(bound)).toHaveLength(0);
  });

  it("a knot://doc link keeps its own text even when that is its href", () => {
    bound = mountWithTitles();
    const sentinel = `knot://doc/${READABLE}`;
    withLink(bound, sentinel, sentinel);

    expect(titlePills(bound)).toHaveLength(0);
    expect(chip(bound, sentinel)).toBeInTheDocument();
  });

  it("an address split across marks shows one title", () => {
    bound = mountWithTitles();
    const linkMark = { type: "link", attrs: { href: READABLE_ADDRESS } };
    bound.editor.commands.setContent({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: `${ORIGIN}/doc/`, marks: [linkMark] },
            { type: "text", text: READABLE, marks: [{ type: "bold" }, linkMark] },
          ],
        },
      ],
    });

    expect(titlePills(bound).map((pill) => pill.textContent)).toEqual(["Roadmap"]);
    expect(hiddenAddresses(bound)).toHaveLength(2);
  });

  it("an address whose text was edited shows its text again", () => {
    bound = mountWithTitles();
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);
    const end = 1 + READABLE_ADDRESS.length;
    bound.editor.commands.deleteRange({ from: end - 1, to: end });

    expect(titlePills(bound)).toHaveLength(0);
    expect(hiddenAddresses(bound)).toHaveLength(0);
    expect(chip(bound, READABLE_ADDRESS.slice(0, -1))).not.toHaveClass("knot-internal-link--locked");
  });

  it("the shown title follows a rename once the lists refresh", () => {
    bound = mountWithTitles();
    withLink(bound, READABLE_ADDRESS, READABLE_ADDRESS);

    titles.set(READABLE, "Renamed");
    setReadableDocIds(bound.editor, new Set([READABLE]));
    expect(titlePills(bound).map((pill) => pill.textContent)).toEqual(["Renamed"]);
  });
});
