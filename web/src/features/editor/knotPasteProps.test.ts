/**
 * KnotEditor's paste and keydown props, on a bound editor with the shipped
 * extension set: each paste route, and how they meet the pasted-page-links
 * extension (the Markdown route's meta, the plain-paste latches).
 */

import { afterEach, describe, expect, it, vi } from "vitest";

import { mountBoundEditor, type BoundEditor } from "../../test/boundEditor";
import { allLinkRuns, clipboardPasteEvent, linkRuns, placeSelection, typeText } from "../../test/editorInput";
import { isApplePlatform } from "../../lib/platform";
import { knotPasteProps } from "./knotPasteProps";

const ORIGIN = "http://localhost:3000";
const A = "0b8f2c1e-7a4d-4e1f-9c3b-5d6e7f8a9b0c";
const URL_A = `${ORIGIN}/doc/${A}`;
const DOC_A = `knot://doc/${A}`;

const modifier = () => (isApplePlatform() ? { metaKey: true } : { ctrlKey: true });

describe("knotPasteProps", () => {
  let bound: BoundEditor | null = null;
  let notify = vi.fn();
  let uploadAndInsert = vi.fn(() => Promise.resolve());
  let plainPasteRef = { current: false };

  function mount(opts: { withoutEditor?: boolean } = {}): BoundEditor {
    notify = vi.fn();
    uploadAndInsert = vi.fn(() => Promise.resolve());
    plainPasteRef = { current: false };
    bound = mountBoundEditor({
      readableDocIds: new Set([A]),
      pastedPageLinks: {
        origin: ORIGIN,
        getPageTitle: (id) => (id === A ? "Roadmap" : null),
        resolveShortCode: null,
      },
      editorProps: knotPasteProps({
        getEditor: () => (opts.withoutEditor ? null : (bound?.editor ?? null)),
        notify,
        uploadAndInsert,
        plainPasteRef,
      }),
    });
    return bound;
  }

  function pasteText(target: BoundEditor, text: string): ClipboardEvent {
    const event = clipboardPasteEvent({ text });
    target.editor.view.pasteText(text, event);
    return event;
  }

  function pressPaste(target: BoundEditor, opts: { shift: boolean }) {
    target.editor.view.dom.dispatchEvent(
      new KeyboardEvent("keydown", { key: "v", ...modifier(), shiftKey: opts.shift, bubbles: true, cancelable: true }),
    );
  }

  function pressPlainPaste(target: BoundEditor) {
    pressPaste(target, { shift: true });
  }

  afterEach(() => {
    bound?.destroy();
    bound = null;
    vi.unstubAllGlobals();
  });

  it("Markdown goes to the Markdown route with the paste meta", () => {
    const target = mount();
    const event = pasteText(target, `## Links\n\nsee [the plan](${URL_A})`);

    const firstBlock = target.editor.state.doc.firstChild;
    expect(firstBlock?.type.name).toBe("heading");
    expect(firstBlock?.textContent).toBe("Links");
    expect(allLinkRuns(target)).toContainEqual({ text: "the plan", href: DOC_A });
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith("info", "Pasted as Markdown");
    expect(event.defaultPrevented).toBe(true);
  });

  it("a bare URL falls through to the extension", () => {
    const target = mount();
    const event = pasteText(target, URL_A);

    expect(linkRuns(target)).toEqual([{ text: "Roadmap", href: DOC_A }]);
    expect(notify).not.toHaveBeenCalled();
    expect(event.defaultPrevented).toBe(false);
  });

  it("an HTML anchor falls through, even when its plain text looks like Markdown", () => {
    const target = mount();
    const html = `<a href="${URL_A}">the plan</a>`;
    target.editor.view.pasteHTML(html, clipboardPasteEvent({ html, text: "## the plan" }));

    expect(linkRuns(target)).toEqual([{ text: "the plan", href: DOC_A }]);
    expect(notify).not.toHaveBeenCalled();
  });

  it("Ctrl+Shift+V keeps a knot URL an ordinary link", () => {
    const target = mount();
    pressPlainPaste(target);

    expect(plainPasteRef.current).toBe(true);
    expect(target.editor.storage.knotPastedPageLinks.plainNext).toBe(true);

    pasteText(target, URL_A);
    expect(linkRuns(target)).toEqual([{ text: URL_A, href: URL_A }]);
  });

  it("Ctrl+Shift+V keeps Markdown as plain text, for that paste only", () => {
    const target = mount();
    pressPlainPaste(target);
    pasteText(target, "## Links");

    expect(notify).not.toHaveBeenCalled();
    let headings = 0;
    target.editor.state.doc.descendants((node) => {
      if (node.type.name === "heading") headings += 1;
    });
    expect(headings).toBe(0);
    expect(target.editor.state.doc.firstChild?.type.name).toBe("paragraph");
    expect(target.editor.state.doc.firstChild?.textContent).toBe("## Links");
    expect(plainPasteRef.current).toBe(false);

    pasteText(target, "## Links");
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify).toHaveBeenCalledWith("info", "Pasted as Markdown");
  });

  it("an unshifted Mod+V clears a Ctrl+Shift+V that no paste consumed", () => {
    const target = mount();
    pressPlainPaste(target);
    expect(plainPasteRef.current).toBe(true);

    pressPaste(target, { shift: false });
    expect(plainPasteRef.current).toBe(false);

    pasteText(target, "## Links");
    expect(notify).toHaveBeenCalledWith("info", "Pasted as Markdown");
    expect(target.editor.state.doc.firstChild?.type.name).toBe("heading");
  });

  it("a pasted file is uploaded and the paste stops", () => {
    const target = mount();
    const textBefore = target.editor.state.doc.textContent;
    const file = new File(["x"], "a.png", { type: "image/png" });
    // A browser copying an image gives the file and its HTML: only the
    // upload may land, or the image would come in twice.
    const html = "<p>caption</p>";
    const event = clipboardPasteEvent({ files: [file], html });
    target.editor.view.pasteHTML(html, event);

    expect(uploadAndInsert).toHaveBeenCalledTimes(1);
    expect(uploadAndInsert).toHaveBeenCalledWith([file]);
    expect(event.defaultPrevented).toBe(true);
    expect(notify).not.toHaveBeenCalled();
    expect(target.editor.state.doc.textContent).toBe(textBefore);
  });

  it("a Markdown table pasted into a table fills the cells instead of nesting", () => {
    // The nested pasteHTML builds a ClipboardEvent, and jsdom has none.
    vi.stubGlobal("ClipboardEvent", class extends Event {});
    const target = mount();
    target.editor.commands.insertTable({ rows: 3, cols: 3, withHeaderRow: true });

    let secondRowFirstCell: number | null = null;
    target.editor.state.doc.descendants((node, position) => {
      if (secondRowFirstCell === null && node.type.name === "table_cell") secondRowFirstCell = position;
      return secondRowFirstCell === null;
    });
    expect(secondRowFirstCell).not.toBeNull();
    // Inside the cell's paragraph: past the cell's and the paragraph's openings.
    placeSelection(target, secondRowFirstCell! + 2);

    pasteText(target, "| x | y |\n| --- | --- |\n| 1 | 2 |");

    const counts: Record<string, number> = {};
    const bodyCells: string[] = [];
    target.editor.state.doc.descendants((node) => {
      counts[node.type.name] = (counts[node.type.name] ?? 0) + 1;
      if (node.type.name === "table_cell") bodyCells.push(node.textContent);
      return true;
    });
    expect(counts.table).toBe(1);
    expect(counts.table_header).toBe(3);
    expect(bodyCells).toEqual(["x", "y", "", "1", "2", ""]);
    expect(notify).toHaveBeenCalledWith("info", "Pasted as Markdown");
  });

  it("Markdown pasted into a code block stays verbatim", () => {
    const target = mount();
    target.editor.commands.setCodeBlock();
    pasteText(target, "## Links");

    expect(notify).not.toHaveBeenCalled();
    const firstBlock = target.editor.state.doc.firstChild;
    expect(firstBlock?.type.name).toBe("code_block");
    expect(firstBlock?.textContent).toBe("## Links");
  });

  it("Markdown pasted into an inline code mark stays verbatim", () => {
    const target = mount();
    typeText(target.editor.view, "word");
    placeSelection(target, 1, 5);
    target.editor.commands.toggleCode();
    // The caret between "wo" and "rd", inside the code mark.
    placeSelection(target, 3);
    expect(target.editor.isActive("code")).toBe(true);

    pasteText(target, "## Links");

    expect(notify).not.toHaveBeenCalled();
    const paragraph = target.editor.state.doc.firstChild;
    expect(paragraph?.textContent).toBe("wo## Linksrd");
    const markNames = new Set<string>();
    paragraph?.descendants((node) => {
      for (const mark of node.marks) markNames.add(mark.type.name);
    });
    expect([...markNames]).toEqual(["code"]);
    let uncodedText = "";
    paragraph?.descendants((node) => {
      if (node.isText && !node.marks.some((mark) => mark.type.name === "code")) uncodedText += node.text;
    });
    expect(uncodedText).toBe("");
  });

  it("with no editor the paste falls through", () => {
    const target = mount({ withoutEditor: true });
    pasteText(target, "## Links");

    expect(notify).not.toHaveBeenCalled();
    expect(target.editor.state.doc.textContent).toBe("## Links");
  });

  it("Mod+E is kept from Tiptap's inline-code binding and still bubbles to the window", () => {
    const target = mount();
    typeText(target.editor.view, "word");
    placeSelection(target, 1, 5);
    // DocPage's edit-mode toggle listens here; it needs the event unprevented.
    const windowListener = vi.fn((event: KeyboardEvent) => event.defaultPrevented);
    window.addEventListener("keydown", windowListener);
    try {
      const event = new KeyboardEvent("keydown", { key: "e", ...modifier(), bubbles: true, cancelable: true });
      target.editor.view.dom.dispatchEvent(event);

      expect(windowListener).toHaveBeenCalledTimes(1);
      expect(windowListener).toHaveReturnedWith(false);
      expect(event.defaultPrevented).toBe(false);
      expect(target.editor.isActive("code")).toBe(false);
    } finally {
      window.removeEventListener("keydown", windowListener);
    }
  });
});
