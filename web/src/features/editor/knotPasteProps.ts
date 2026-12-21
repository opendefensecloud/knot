/**
 * KnotEditor's paste and keydown props, out of the component so a bound
 * editor can test them.
 *
 * A paste takes the first route that applies:
 * - **files**: the clipboard holds files; they are uploaded and inserted, and
 *   the paste stops.
 * - **latch**: the keydown before it was Mod+Shift+V, "paste without
 *   formatting"; ProseMirror's own paste takes it. The latch is consumed by
 *   every paste that is not a file paste: the files route returns before
 *   reading it, so a Mod+Shift+V that pasted a file leaves it set for the
 *   next paste (a known gap, kept as a follow-up).
 * - **HTML**: the clipboard has `text/html`; ProseMirror's own paste takes it,
 *   even when its plain-text twin looks like Markdown.
 * - **no editor, or in code**: no editor (KnotEditor is re-creating it), or
 *   the caret in a code block or a code mark; ProseMirror's own paste.
 * - **not Markdown**: plain text that does not look like Markdown;
 *   ProseMirror's own paste.
 * - **Markdown**: the text goes in as the HTML it renders to, and a toast
 *   says so. A table pasted into a table goes through ProseMirror's paste, so
 *   prosemirror-tables fills the cells; anything else is inserted with the
 *   pasted-page-links meta, as no paste reaches that step otherwise.
 *
 * Every route but files and Markdown returns false, so the paste still
 * reaches the other plugins (pasted page links among them).
 *
 * keydown: Mod+E is claimed for the edit-mode toggle, and Mod+V latches
 * whether Shift was held. It never returns true for Mod+V: that would skip
 * the pasted-page-links extension's own latch.
 */

import { type Editor } from "@tiptap/core";
import type { EditorProps } from "@tiptap/pm/view";

import type { Notify } from "../../lib/limitErrors";
import { isEditModeShortcut } from "../docs/editMode";
import { looksLikeMarkdown, markdownToHtml } from "./markdownPaste";
import { PASTED_PAGE_LINKS_META } from "./PastedPageLinksExtension";

export type KnotPasteDeps = {
  /** The live editor; null while KnotEditor builds a new one. */
  getEditor: () => Editor | null;
  notify: Notify;
  uploadAndInsert: (files: File[]) => Promise<void>;
  /** Set on Mod+V to whether Shift was held, consumed by the next paste. */
  plainPasteRef: { current: boolean };
};

export function knotPasteProps(deps: KnotPasteDeps): Pick<EditorProps, "handlePaste" | "handleDOMEvents"> {
  const { getEditor, notify, uploadAndInsert, plainPasteRef } = deps;
  return {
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
    handlePaste(view, event) {
      const clipboard = event.clipboardData;
      const files = Array.from(clipboard?.files ?? []);
      if (files.length > 0) {
        event.preventDefault();
        void uploadAndInsert(files);
        return true;
      }
      // Consume the latch on every paste that gets this far (a file paste
      // has returned already), so a plain-text paste never leaks its
      // opt-out into the next one.
      const plainOnly = plainPasteRef.current;
      plainPasteRef.current = false;
      if (plainOnly) return false;
      // A rich-text source already carries structure; ProseMirror's own
      // clipboard parser handles it better than a Markdown round-trip.
      if (clipboard?.types.includes("text/html")) return false;
      const ed = getEditor();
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
  };
}
