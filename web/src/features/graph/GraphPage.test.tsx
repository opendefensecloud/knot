import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Doc } from "../../lib/validators";
import { copy } from "./copy";
import GraphPage from "./GraphPage";

function doc(id: string, title: string, parentId: string | null = null): Doc {
  return {
    id,
    workspace_id: "w",
    parent_id: parentId,
    title,
    sort_key: id,
    icon: null,
    created_by: "u",
    archived: false,
    is_template: false,
    archived_at: null,
    archive_root_id: null,
    restricted: false,
    within_restricted: false,
    parent_hidden: false,
    effective_role: "owner",
  };
}

const json = (body: unknown, status = 200) =>
  Promise.resolve(new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } }));

const DOCS = [doc("a", "Alpha"), doc("b", "Beta"), doc("c", "Gamma"), doc("d", "Delta")];
const LINKS: [string, string][] = [
  ["a", "b"],
  ["c", "a"],
];

function stubFetch({ docs = DOCS, links = LINKS, graphStatus = (): number => 200 } = {}) {
  const stub = vi.fn((url: string) => {
    if (url.endsWith("/api/docs")) return json(docs);
    if (url.endsWith("/api/graph")) {
      const status = graphStatus();
      return status === 200
        ? json({ links })
        : json({ error: { code: "internal", message: "boom", details: {} } }, status);
    }
    return json({}, 404);
  });
  vi.stubGlobal("fetch", stub);
  return stub;
}

function LocationProbe() {
  const location = useLocation();
  return <div data-testid="location">{location.pathname + location.search}</div>;
}

function renderPage(path = "/graph") {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[path]}>
        <GraphPage />
        <LocationProbe />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function pickInFinder(title: string) {
  const input = await screen.findByTestId("graph-find");
  fireEvent.focus(input);
  fireEvent.change(input, { target: { value: title } });
  fireEvent.mouseDown(screen.getByRole("option", { name: new RegExp(title) }));
}

describe("GraphPage", () => {
  it("keeps the control bar clear of the mobile menu button", async () => {
    const realWidth = window.innerWidth;
    Object.defineProperty(window, "innerWidth", {
      value: 400,
      configurable: true,
      writable: true,
    });
    try {
      stubFetch();
      renderPage();
      const bar = await screen.findByTestId("graph-controls");
      expect(bar.className).toContain("left-14");
      expect(bar.className).not.toContain("left-3");
    } finally {
      Object.defineProperty(window, "innerWidth", {
        value: realWidth,
        configurable: true,
        writable: true,
      });
    }
  });

  it("shows a calm loading state before the data is in", async () => {
    stubFetch();
    renderPage();
    expect(screen.getByText(copy.loading)).toBeTruthy();
    expect(screen.queryByTestId("graph-empty")).toBeNull();
    await screen.findByTestId("graph-find");
  });

  it("picking a page in the finder shows its links in the selection card", async () => {
    stubFetch();
    renderPage();
    await pickInFinder("Alpha");
    const card = await screen.findByTestId("graph-selection");
    expect(within(card).getByTestId("graph-selection-title")).toHaveTextContent("Alpha");
    expect(within(screen.getByTestId("graph-links-to")).getByRole("link", { name: "Beta" })).toHaveAttribute(
      "href",
      "/doc/b",
    );
    expect(within(screen.getByTestId("graph-linked-from")).getByRole("link", { name: "Gamma" })).toHaveAttribute(
      "href",
      "/doc/c",
    );
  });

  it("?focus selects the page", async () => {
    stubFetch();
    renderPage("/graph?focus=b");
    expect(await screen.findByTestId("graph-selection-title")).toHaveTextContent("Beta");
    // The param is spent: later selections are not fought by it.
    await waitFor(() => expect(screen.getByTestId("location")).toHaveTextContent("/graph"));
    expect(screen.getByTestId("location").textContent).toBe("/graph");
  });

  it("?focus on an unknown page is ignored", async () => {
    stubFetch();
    renderPage("/graph?focus=nope");
    await screen.findByTestId("graph-find");
    expect(screen.queryByTestId("graph-selection")).toBeNull();
    expect(screen.queryByTestId("graph-error")).toBeNull();
  });

  it("orphans off hides unlinked pages from the finder count and the aria-label", async () => {
    stubFetch();
    renderPage();
    expect(await screen.findByRole("img", { name: "4 pages, 2 links" })).toBeTruthy();
    const input = screen.getByTestId("graph-find");
    fireEvent.focus(input);
    expect(screen.getAllByTestId("graph-find-option")).toHaveLength(4);
    fireEvent.blur(input);

    fireEvent.click(screen.getByTestId("graph-orphans"));
    expect(screen.getByTestId("graph-orphans")).toHaveAttribute("aria-checked", "false");
    expect(screen.getByRole("img", { name: "3 pages, 2 links" })).toBeTruthy();
    fireEvent.focus(input);
    expect(screen.getAllByTestId("graph-find-option")).toHaveLength(3);
  });

  it("with orphans off the finder still shows the full path through unlinked parents", async () => {
    stubFetch({
      docs: [
        doc("r", "Runbooks"),
        doc("p", "Prod", "r"),
        doc("s", "Staging", "r"),
        doc("d1", "Deploy", "p"),
        doc("d2", "Deploy", "s"),
      ],
      links: [["d1", "d2"]],
    });
    renderPage();
    await screen.findByRole("img", { name: "5 pages, 1 link" });
    fireEvent.click(screen.getByTestId("graph-orphans"));
    await screen.findByRole("img", { name: "2 pages, 1 link" });
    const input = screen.getByTestId("graph-find");
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "Deploy" } });
    const options = screen.getAllByTestId("graph-find-option");
    // Candidates stay limited to the pages on the canvas...
    expect(options).toHaveLength(2);
    // ...but their paths run through the hidden parents.
    expect(options.map((option) => option.textContent).sort()).toEqual([
      "DeployRunbooks / Prod",
      "DeployRunbooks / Staging",
    ]);
    fireEvent.change(input, { target: { value: "Prod" } });
    expect(screen.queryAllByTestId("graph-find-option")).toHaveLength(0);
  });

  it("announces a page picked in the finder and names its card, without moving focus", async () => {
    stubFetch();
    renderPage();
    const input = await screen.findByTestId("graph-find");
    input.focus();
    fireEvent.change(input, { target: { value: "Alpha" } });
    fireEvent.keyDown(input, { key: "Enter" });
    const card = await screen.findByTestId("graph-selection");
    expect(card).toHaveAccessibleName("Alpha");
    expect(screen.getByTestId("graph-announcer")).toHaveTextContent("Alpha: 1 link to, 1 linked from");
    expect(screen.getByTestId("graph-announcer")).toHaveAttribute("aria-live", "polite");
    expect(document.activeElement).toBe(input);
  });

  it("the map has a heading and its loading message is a status", async () => {
    stubFetch();
    renderPage();
    expect(screen.getByRole("status")).toHaveTextContent(copy.loading);
    expect(await screen.findByRole("heading", { level: 1, name: copy.title })).toBeTruthy();
  });

  it("clears the selection when its page is hidden with the orphans", async () => {
    stubFetch({ links: [["a", "b"]] });
    renderPage();
    await pickInFinder("Gamma");
    expect(await screen.findByTestId("graph-selection")).toBeTruthy();
    fireEvent.click(screen.getByTestId("graph-orphans"));
    await waitFor(() => expect(screen.queryByTestId("graph-selection")).toBeNull());
    fireEvent.click(screen.getByTestId("graph-orphans"));
    expect(screen.queryByTestId("graph-selection")).toBeNull();
  });

  it("no links with orphans off shows the empty state and Show orphans restores them", async () => {
    stubFetch({ links: [] });
    renderPage();
    await screen.findByRole("img", { name: "4 pages, 0 links" });
    fireEvent.click(screen.getByTestId("graph-orphans"));
    expect(screen.getByTestId("graph-empty")).toHaveTextContent(copy.noLinks);
    fireEvent.click(screen.getByRole("button", { name: copy.showOrphans }));
    expect(screen.queryByTestId("graph-empty")).toBeNull();
    expect(screen.getByRole("img", { name: "4 pages, 0 links" })).toBeTruthy();
  });

  it("Show orphans hands focus to the Orphans switch instead of dropping it to the body", async () => {
    stubFetch({ links: [] });
    renderPage();
    await screen.findByRole("img", { name: "4 pages, 0 links" });
    fireEvent.click(screen.getByTestId("graph-orphans"));
    const showOrphans = screen.getByRole("button", { name: copy.showOrphans });
    showOrphans.focus();
    fireEvent.click(showOrphans);
    expect(screen.queryByRole("button", { name: copy.showOrphans })).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("graph-orphans"));
  });

  it("focus moves to the finder when the selection card holding it disappears", async () => {
    stubFetch({ links: [["a", "b"]] });
    renderPage();
    await pickInFinder("Gamma");
    const title = await screen.findByTestId("graph-selection-title");
    title.focus();
    expect(document.activeElement).toBe(title);
    fireEvent.click(screen.getByTestId("graph-orphans"));
    await waitFor(() => expect(screen.queryByTestId("graph-selection")).toBeNull());
    expect(document.activeElement).toBe(screen.getByTestId("graph-find"));
  });

  it("a vanishing selection card leaves focus alone when it was elsewhere", async () => {
    stubFetch({ links: [["a", "b"]] });
    renderPage();
    await pickInFinder("Gamma");
    await screen.findByTestId("graph-selection");
    const orphans = screen.getByTestId("graph-orphans");
    orphans.focus();
    fireEvent.click(orphans);
    await waitFor(() => expect(screen.queryByTestId("graph-selection")).toBeNull());
    expect(document.activeElement).toBe(orphans);
  });

  it("no pages at all shows the no-pages copy", async () => {
    stubFetch({ docs: [], links: [] });
    renderPage();
    expect(await screen.findByTestId("graph-empty")).toHaveTextContent(copy.noPages);
  });

  it("a 500 from /api/graph shows the error state and Retry refetches", async () => {
    let status = 500;
    const stub = stubFetch({ graphStatus: () => status });
    renderPage();
    expect(await screen.findByTestId("graph-error")).toHaveTextContent(copy.loadError);
    expect(screen.queryByTestId("graph-empty")).toBeNull();
    const before = stub.mock.calls.filter(([url]) => url.endsWith("/api/graph")).length;
    status = 200;
    fireEvent.click(screen.getByRole("button", { name: copy.retry }));
    expect(await screen.findByTestId("graph-find")).toBeTruthy();
    expect(stub.mock.calls.filter(([url]) => url.endsWith("/api/graph")).length).toBeGreaterThan(before);
  });

  it("a 401 from /api/graph shows the error state too", async () => {
    stubFetch({ graphStatus: () => 401 });
    renderPage();
    expect(await screen.findByTestId("graph-error")).toBeTruthy();
  });

  it("a failed /api/docs shows the error state", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string) =>
        url.endsWith("/api/docs")
          ? json({ error: { code: "internal", message: "boom", details: {} } }, 500)
          : json({ links: [] }),
      ),
    );
    renderPage();
    expect(await screen.findByTestId("graph-error")).toBeTruthy();
  });

  it("a link in the selection card navigates to the page, but a modified click is left to the browser", async () => {
    stubFetch();
    renderPage();
    await pickInFinder("Alpha");
    const link = within(await screen.findByTestId("graph-links-to")).getByRole("link", { name: "Beta" });
    // Record whether the page handled the click, then stop jsdom "navigating".
    const handledByPage: boolean[] = [];
    const record = (event: Event) => {
      handledByPage.push(event.defaultPrevented);
      event.preventDefault();
    };
    document.addEventListener("click", record);
    fireEvent.click(link, { ctrlKey: true });
    expect(screen.getByTestId("location")).toHaveTextContent("/graph");
    fireEvent.click(link);
    document.removeEventListener("click", record);
    expect(handledByPage).toEqual([false, true]);
    await waitFor(() => expect(screen.getByTestId("location")).toHaveTextContent("/doc/b"));
  });

  it("the finder follows the combobox pattern with arrow keys, Enter and Escape", async () => {
    stubFetch();
    renderPage();
    const input = await screen.findByTestId("graph-find");
    expect(input).toHaveAttribute("role", "combobox");
    fireEvent.focus(input);
    expect(input).toHaveAttribute("aria-expanded", "true");
    expect(input).toHaveAttribute("aria-controls");
    fireEvent.keyDown(input, { key: "ArrowDown" });
    const options = screen.getAllByTestId("graph-find-option");
    expect(input.getAttribute("aria-activedescendant")).toBe(options[1]!.id);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(await screen.findByTestId("graph-selection")).toBeTruthy();
    fireEvent.focus(input);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input).toHaveAttribute("aria-expanded", "false");
  });

  it("the finder scrolls the highlighted option into view while arrowing", async () => {
    const scrollIntoView = vi.fn();
    Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, value: scrollIntoView });
    try {
      stubFetch();
      renderPage();
      const input = await screen.findByTestId("graph-find");
      fireEvent.focus(input);
      scrollIntoView.mockClear();
      fireEvent.keyDown(input, { key: "ArrowDown" });
      const options = screen.getAllByTestId("graph-find-option");
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalled());
      expect(scrollIntoView.mock.contexts.at(-1)).toBe(options[1]);
      expect(scrollIntoView).toHaveBeenLastCalledWith({ block: "nearest" });
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });
});
