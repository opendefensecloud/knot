/**
 * The toolbar's table slot: Insert table outside a table, a menu of row,
 * column and table actions inside one. One button either way, so entering a
 * table never wraps the toolbar onto a second row and shifts the page.
 */

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { mountBoundEditor, type BoundEditor } from "../../test/boundEditor";
import { placeSelection } from "../../test/editorInput";
import { EditorToolbar } from "./EditorToolbar";

let bound: BoundEditor | null = null;
afterEach(() => {
  cleanup();
  bound?.destroy();
  bound = null;
});

function renderToolbar(b: BoundEditor) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <EditorToolbar editor={b.editor} docId="doc-1" />
    </QueryClientProvider>,
  );
}

const rows = (b: BoundEditor) => b.editor.view.dom.querySelectorAll("tr").length;

const TABLE_HTML =
  "<table><tr><th><p>H1</p></th><th><p>H2</p></th></tr><tr><td><p>a</p></td><td><p>b</p></td></tr></table>";

/** Each row as `th:<text>` / `td:<text>` per cell, top to bottom. */
function grid(b: BoundEditor): string[][] {
  const out: string[][] = [];
  b.editor.state.doc.descendants((node) => {
    if (node.type.name === "table_row") {
      const cells: string[] = [];
      node.forEach((c) => cells.push(`${c.type.name === "table_header" ? "th" : "td"}:${c.textContent}`));
      out.push(cells);
      return false;
    }
    return true;
  });
  return out;
}

/** Puts the caret inside the text `t`. */
function caretIn(b: BoundEditor, t: string) {
  let at = -1;
  b.editor.state.doc.descendants((node, pos) => {
    if (at < 0 && node.isText && node.text === t) at = pos + 1;
  });
  placeSelection(b, at);
}

function runFromMenu(testId: string) {
  fireEvent.click(screen.getByTestId("toolbar-table-menu"));
  fireEvent.click(screen.getByTestId(testId));
}

describe("toolbar table menu", () => {
  it("inserts a table outside one, then offers the menu instead", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent("<p>text</p>");
    placeSelection(bound, 3);
    renderToolbar(bound);
    expect(screen.queryByTestId("toolbar-table-menu")).toBeNull();

    fireEvent.click(screen.getByTestId("toolbar-table"));
    expect(rows(bound)).toBe(3);
    expect(screen.queryByTestId("toolbar-table")).toBeNull();
    expect(screen.getByTestId("toolbar-table-menu")).toBeTruthy();
    // Nothing more joins the row: the actions wait in the closed menu.
    expect(screen.queryByTestId("toolbar-table-add-row")).toBeNull();
  });

  it("runs a table action from the menu and closes it", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent("<p>text</p>");
    bound.editor.commands.insertTable({ rows: 2, cols: 2, withHeaderRow: true });
    renderToolbar(bound);

    const trigger = screen.getByTestId("toolbar-table-menu");
    fireEvent.click(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByTestId("toolbar-table-add-row"));
    expect(rows(bound)).toBe(3);
    expect(screen.queryByTestId("toolbar-table-add-row")).toBeNull();
  });

  it("goes back to Insert table when the caret leaves the table", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent("<p>text</p>");
    bound.editor.commands.insertTable({ rows: 2, cols: 2, withHeaderRow: true });
    renderToolbar(bound);
    fireEvent.click(screen.getByTestId("toolbar-table-menu"));

    act(() => placeSelection(bound!, 3));
    expect(screen.getByTestId("toolbar-table")).toBeTruthy();
    expect(screen.queryByTestId("toolbar-table-add-row")).toBeNull();
  });

  it("adds a plain row above a body row", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent(TABLE_HTML);
    caretIn(bound, "a");
    renderToolbar(bound);
    runFromMenu("toolbar-table-add-row-above");
    expect(grid(bound)).toEqual([
      ["th:H1", "th:H2"],
      ["td:", "td:"],
      ["td:a", "td:b"],
    ]);
  });

  it("above the header row, the new row becomes the only header and the old one a body row", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent(TABLE_HTML);
    caretIn(bound, "H1");
    renderToolbar(bound);
    runFromMenu("toolbar-table-add-row-above");
    expect(grid(bound)).toEqual([
      ["th:", "th:"],
      ["td:H1", "td:H2"],
      ["td:a", "td:b"],
    ]);
    // The caret stays in its cell, which moved down a row.
    expect(bound.editor.state.selection.$from.parent.textContent).toBe("H1");
  });

  it("above the header row, a cell selection becomes a caret in the cell the drag ended in", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent(TABLE_HTML);
    caretIn(bound, "H1");
    const headerCells: number[] = [];
    bound.editor.state.doc.descendants((node, pos) => {
      if (node.type.name === "table_header") headerCells.push(pos);
    });
    bound.editor.commands.setCellSelection({ anchorCell: headerCells[0]!, headCell: headerCells[1]! });
    expect(bound.editor.state.selection.constructor.name).toBe("CellSelection");
    renderToolbar(bound);
    runFromMenu("toolbar-table-add-row-above");
    const { selection } = bound.editor.state;
    expect(selection.empty).toBe(true);
    expect(selection.$from.parent.type.name).toBe("paragraph");
    expect(selection.$from.parent.textContent).toBe("H2");
  });

  it("above the header row of a table with a header column, the column keeps its header", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent(
      "<table><tr><th><p>H1</p></th><th><p>H2</p></th></tr><tr><th><p>a</p></th><td><p>b</p></td></tr></table>",
    );
    caretIn(bound, "H2");
    renderToolbar(bound);
    runFromMenu("toolbar-table-add-row-above");
    expect(grid(bound)).toEqual([
      ["th:", "th:"],
      ["th:H1", "td:H2"],
      ["th:a", "td:b"],
    ]);
  });

  it("adds a column to the left, a header cell in the header row", () => {
    bound = mountBoundEditor();
    bound.editor.commands.setContent(TABLE_HTML);
    caretIn(bound, "b");
    renderToolbar(bound);
    runFromMenu("toolbar-table-add-col-left");
    expect(grid(bound)).toEqual([
      ["th:H1", "th:", "th:H2"],
      ["td:a", "td:", "td:b"],
    ]);
  });
});
