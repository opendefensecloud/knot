/**
 * A real Tiptap editor bound to a real Y.Doc, for tests that need the
 * production coupling rather than a stand-in.
 *
 * Several things that matter in knot only exist once the ySyncPlugin has
 * built its binding: comment anchors resolve through `binding.mapping`, and
 * the Y.XmlFragment only gets its snake_case element names when the editor
 * actually writes through the binding. A fake `{ state: {} }` editor cannot
 * exercise any of that — it can only prove the null branches.
 *
 * jsdom is enough. No layout is involved: ProseMirror builds the document and
 * the plugin builds its binding on mount, and neither needs a box model. A
 * mount costs ~40ms, so this is a unit-test fixture, not an e2e substitute.
 *
 * Always uses `createExtensions()` — the shipped extension set — so a test
 * written against this fixture also fails when the extension set drifts.
 */

import { Editor } from "@tiptap/core";
import type { EditorProps } from "@tiptap/pm/view";
import { Awareness } from "y-protocols/awareness";
import * as Y from "yjs";

import { createExtensions } from "../features/editor/extensions";
import { setReadableDocIds } from "../features/editor/InternalLinkExtension";
import {
  DEFAULT_PASTED_PAGE_LINKS,
  type PastedPageLinksOptions,
} from "../features/editor/PastedPageLinksExtension";

export type BoundEditor = {
  editor: Editor;
  ydoc: Y.Doc;
  /** The "default" fragment — the one the server reads and writes. */
  fragment: Y.XmlFragment;
  destroy: () => void;
};

/**
 * Top-level element names of the shared fragment, in document order.
 *
 * Reads the child nodes rather than `fragment.toString()`: the string form is
 * XML, so a comparison against it also depends on attribute order and text
 * content, which is more than these tests mean to assert.
 */
export function fragmentShape(bound: BoundEditor): string[] {
  return bound.fragment.toArray().map((node) => {
    const el = node as { nodeName?: string };
    return el.nodeName ?? "#text";
  });
}

/**
 * The persisted fragment as XML — what actually goes to the server.
 *
 * Y.XmlFragment defines `toString()`, but its type declaration does not, so
 * calling it directly trips `@typescript-eslint/no-base-to-string`. Casting
 * once here keeps that out of every test that needs to look at durable state.
 */
export function fragmentXml(bound: BoundEditor): string {
  return (bound.fragment as unknown as { toString(): string }).toString();
}

/**
 * `readableDocIds` goes in with `setReadableDocIds`, as KnotEditor does once
 * its lists load; left out, the set stays unknown (null).
 */
export function mountBoundEditor(
  opts: {
    user?: { name: string; color: string };
    editable?: boolean;
    pastedPageLinks?: Partial<PastedPageLinksOptions>;
    readableDocIds?: ReadonlySet<string> | null;
    /** ProseMirror props beside the extensions', as KnotEditor passes its own. */
    editorProps?: EditorProps;
  } = {},
): BoundEditor {
  const ydoc = new Y.Doc();
  const awareness = new Awareness(ydoc);
  const element = document.createElement("div");
  document.body.appendChild(element);

  const editor = new Editor({
    element,
    editable: opts.editable ?? true,
    extensions: createExtensions({
      doc: ydoc,
      awareness,
      user: opts.user ?? { name: "Test User", color: "#336699" },
      pastedPageLinks: { ...DEFAULT_PASTED_PAGE_LINKS, ...opts.pastedPageLinks },
    }),
    // Tiptap reads `editorProps.dispatchTransaction` without a guard.
    editorProps: opts.editorProps ?? {},
  });
  if (opts.readableDocIds !== undefined) setReadableDocIds(editor, opts.readableDocIds);

  return {
    editor,
    ydoc,
    fragment: ydoc.getXmlFragment("default"),
    destroy: () => {
      editor.destroy();
      awareness.destroy();
      element.remove();
      ydoc.destroy();
    },
  };
}
