import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { useState } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Doc } from "../../lib/validators";
import { copy, graphSummary } from "./copy";
import { GraphDrawer } from "./GraphDrawer";

// A stand-in canvas: shows what it was given and can select a page.
vi.mock("./GraphCanvas", () => ({
  GraphCanvas: (props: {
    graph: { nodes: { id: string }[] };
    centreId?: string | null;
    selectedId: string | null;
    onSelect: (id: string | null) => void;
    onOpen: (id: string, newTab: boolean) => void;
    ariaLabel: string;
  }) => (
    <div
      role="img"
      aria-label={props.ariaLabel}
      data-testid="canvas"
      data-centre={props.centreId ?? ""}
      data-selected={props.selectedId ?? ""}
    >
      {props.graph.nodes.map((node) => (
        <button
          key={node.id}
          type="button"
          data-testid={`pick-${node.id}`}
          onClick={() => props.onSelect(node.id)}
          onDoubleClick={() => props.onOpen(node.id, false)}
        />
      ))}
    </div>
  ),
}));

function doc(id: string, title: string): Doc {
  return {
    id,
    workspace_id: "w",
    parent_id: null,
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
  Promise.resolve(
    new Response(JSON.stringify(body), {
      status,
      headers: { "content-type": "application/json" },
    }),
  );

// a -> b -> e ; c -> a ; d alone
const DOCS = [
  doc("a", "Alpha"),
  doc("b", "Beta"),
  doc("c", "Gamma"),
  doc("d", "Delta"),
  doc("e", "Epsilon"),
];
const LINKS: [string, string][] = [
  ["a", "b"],
  ["c", "a"],
  ["b", "e"],
];

function stubFetch({ graphStatus = (): number => 200 } = {}) {
  const stub = vi.fn((url: string) => {
    if (url.endsWith("/api/docs")) return json(DOCS);
    if (url.endsWith("/api/graph")) {
      const status = graphStatus();
      return status === 200
        ? json({ links: LINKS })
        : json(
            { error: { code: "internal", message: "boom", details: {} } },
            status,
          );
    }
    const single = /\/api\/docs\/([^/]+)$/.exec(url);
    if (single)
      return json(
        DOCS.find((d) => d.id === single[1]) ?? {},
        single ? 200 : 404,
      );
    return json({}, 404);
  });
  vi.stubGlobal("fetch", stub);
  return stub;
}

function LocationProbe() {
  const location = useLocation();
  return (
    <div data-testid="location">{location.pathname + location.search}</div>
  );
}

function newClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function renderDrawer(docId = "a", client = newClient()) {
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <GraphDrawer docId={docId} onClose={onClose} />
        <LocationProbe />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { onClose, client };
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("GraphDrawer", () => {
  it("is a labelled modal dialog, Tab wraps, Escape closes and focus returns", async () => {
    stubFetch();
    function Page() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button
            type="button"
            data-testid="open-graph"
            onClick={() => setOpen(true)}
          >
            Graph
          </button>
          {open && <GraphDrawer docId="a" onClose={() => setOpen(false)} />}
        </>
      );
    }
    render(
      <QueryClientProvider client={newClient()}>
        <MemoryRouter>
          <Page />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const trigger = screen.getByTestId("open-graph");
    trigger.focus();
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog", { name: "Graph" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    const close = screen.getByTestId("graph-close");
    expect(document.activeElement).toBe(close);

    // The first control is the depth switch, the last the footer link.
    const first = screen.getByTestId("graph-depth-1");
    const last = await screen.findByTestId("graph-open-map");
    last.focus();
    fireEvent.keyDown(last, { key: "Tab" });
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);

    fireEvent.keyDown(close, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("its loading message is a status", async () => {
    stubFetch();
    renderDrawer();
    expect(screen.getByRole("status")).toHaveTextContent(copy.loading);
    await screen.findByTestId("canvas");
  });

  it("closes on the close button and the backdrop, not on a click inside", async () => {
    stubFetch();
    const first = renderDrawer();
    fireEvent.click(await screen.findByTestId("graph-close"));
    expect(first.onClose).toHaveBeenCalledTimes(1);
    cleanup();

    const second = renderDrawer();
    fireEvent.click(screen.getByTestId("graph-backdrop"));
    expect(second.onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("graph-drawer"));
    expect(second.onClose).toHaveBeenCalledTimes(1);
  });

  it("depth 2 adds second-step pages to the lists' graph", async () => {
    stubFetch();
    renderDrawer("a");
    const canvas = await screen.findByRole("img");
    expect(canvas).toHaveAttribute("aria-label", "3 pages, 2 links");
    expect(screen.getByTestId("graph-depth-1")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByTestId("graph-depth-2")).toHaveAttribute(
      "aria-pressed",
      "false",
    );

    fireEvent.click(screen.getByTestId("graph-depth-2"));
    expect(screen.getByRole("img")).toHaveAttribute(
      "aria-label",
      "4 pages, 3 links",
    );
    expect(screen.getByTestId("graph-depth-2")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByTestId("graph-depth-1")).toHaveAttribute(
      "aria-pressed",
      "false",
    );
  });

  it("Open full map links to /graph?focus=<id>", async () => {
    stubFetch();
    renderDrawer("a");
    const link = await screen.findByTestId("graph-open-map");
    expect(link).toHaveAttribute("href", "/graph?focus=a");
    expect(link).toHaveTextContent(copy.open);
  });

  it("opening a linked page prefetches it, then navigates, and the drawer stays open", async () => {
    const stub = stubFetch();
    const { client } = renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("/doc/b"),
    );
    expect(
      stub.mock.calls.some(([url]) => String(url).endsWith("/api/docs/b")),
    ).toBe(true);
    expect(client.getQueryData(["doc", "b"])).toBeDefined();
    expect(screen.getByTestId("graph-drawer")).toBeInTheDocument();
  });

  it("a modified click on a list link leaves the drawer and the page alone", async () => {
    const stub = stubFetch();
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }), {
      ctrlKey: true,
    });
    expect(screen.getByTestId("location")).toHaveTextContent("/");
    expect(screen.getByTestId("location").textContent).toBe("/");
    expect(
      stub.mock.calls.some(([url]) => String(url).endsWith("/api/docs/b")),
    ).toBe(false);
    expect(open).not.toHaveBeenCalled();
  });

  it("still navigates when the prefetch fails", async () => {
    const stub = stubFetch();
    renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    stub.mockImplementation((url: string) => {
      if (String(url).endsWith("/api/docs/b"))
        return Promise.reject(new TypeError("network"));
      return json({}, 404);
    });
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("/doc/b"),
    );
    expect(screen.getByTestId("graph-drawer")).toBeInTheDocument();
  });

  it("does not navigate after the drawer is closed while the prefetch is pending", async () => {
    const stub = stubFetch();
    renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    let release: () => void = () => {};
    stub.mockImplementation((url: string) => {
      if (String(url).endsWith("/api/docs/b")) {
        return new Promise<Response>((resolve) => {
          release = () =>
            resolve(new Response(JSON.stringify(DOCS[1]), { status: 200 }));
        });
      }
      return json({}, 404);
    });
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    fireEvent.keyDown(screen.getByTestId("graph-drawer"), { key: "Escape" });
    release();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByTestId("location").textContent).toBe("/");
  });

  it("does not navigate after unmount while the prefetch is pending", async () => {
    const stub = stubFetch();
    const client = newClient();
    function Host({ open }: { open: boolean }) {
      return (
        <QueryClientProvider client={client}>
          <MemoryRouter>
            {open && <GraphDrawer docId="a" onClose={() => {}} />}
            <LocationProbe />
          </MemoryRouter>
        </QueryClientProvider>
      );
    }
    const view = render(<Host open />);
    const list = await screen.findByTestId("graph-links-to");
    let release: () => void = () => {};
    stub.mockImplementation(
      () =>
        new Promise<Response>((resolve) => {
          release = () =>
            resolve(new Response(JSON.stringify(DOCS[1]), { status: 200 }));
        }),
    );
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    view.rerender(<Host open={false} />);
    release();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByTestId("location").textContent).toBe("/");
  });

  it("the latest click wins when prefetches settle out of order", async () => {
    const stub = stubFetch();
    renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    const releases: Record<string, () => void> = {};
    stub.mockImplementation((url: string) => {
      const single = /\/api\/docs\/([^/]+)$/.exec(String(url));
      if (!single) return json({}, 404);
      return new Promise<Response>((resolve) => {
        releases[single[1]!] = () =>
          resolve(
            new Response(JSON.stringify(DOCS.find((d) => d.id === single[1])), {
              status: 200,
            }),
          );
      });
    });
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    fireEvent.click(
      within(screen.getByTestId("graph-linked-from")).getByRole("link", {
        name: "Gamma",
      }),
    );
    releases["c"]!();
    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("/doc/c"),
    );
    releases["b"]!();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByTestId("location")).toHaveTextContent("/doc/c");
  });

  it("shows the new page's neighbourhood, keeps the depth, and keeps focus in the drawer (centring: GraphCanvas.test)", async () => {
    stubFetch();
    const client = newClient();
    function Host({ docId }: { docId: string }) {
      return (
        <QueryClientProvider client={client}>
          <MemoryRouter>
            <GraphDrawer docId={docId} onClose={() => {}} />
          </MemoryRouter>
        </QueryClientProvider>
      );
    }
    const view = render(<Host docId="a" />);
    fireEvent.click(await screen.findByTestId("graph-depth-2"));
    const link = within(screen.getByTestId("graph-links-to")).getByRole(
      "link",
      { name: "Beta" },
    );
    link.focus();
    view.rerender(<Host docId="e" />);
    await waitFor(() =>
      expect(screen.getByRole("img")).toHaveAttribute(
        "aria-label",
        "3 pages, 2 links",
      ),
    );
    // The canvas is told the new centre; GraphCanvas.test checks the view follows it.
    expect(screen.getByTestId("canvas")).toHaveAttribute("data-centre", "e");
    expect(screen.getByTestId("graph-depth-2")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(
      screen.getByTestId("graph-drawer").contains(document.activeElement),
    ).toBe(true);
  });

  it("says so when the page has no links, and the lists say None", async () => {
    stubFetch();
    renderDrawer("d");
    expect(await screen.findByTestId("graph-page-empty")).toHaveTextContent(
      copy.pageNoLinks,
    );
    expect(screen.queryByRole("img")).toBeNull();
    expect(
      within(screen.getByTestId("graph-links-to")).getByText(copy.none),
    ).toBeInTheDocument();
    expect(
      within(screen.getByTestId("graph-linked-from")).getByText(copy.none),
    ).toBeInTheDocument();
  });

  it("treats a page missing from the graph as having no links", async () => {
    stubFetch();
    renderDrawer("zzz");
    expect(await screen.findByTestId("graph-page-empty")).toHaveTextContent(
      copy.pageNoLinks,
    );
    expect(screen.queryByTestId("graph-error")).toBeNull();
  });

  it("shows an error state with Retry", async () => {
    let status = 500;
    stubFetch({ graphStatus: () => status });
    renderDrawer("a");
    expect(await screen.findByTestId("graph-error")).toHaveTextContent(
      copy.loadError,
    );
    status = 200;
    fireEvent.click(screen.getByRole("button", { name: copy.retry }));
    expect(await screen.findByRole("img")).toBeInTheDocument();
    expect(screen.queryByTestId("graph-error")).toBeNull();
  });

  it("drops the selection when a depth change removes the selected page", async () => {
    stubFetch();
    renderDrawer("a");
    fireEvent.click(await screen.findByTestId("graph-depth-2"));
    fireEvent.click(screen.getByTestId("pick-e"));
    expect(screen.getByTestId("canvas")).toHaveAttribute("data-selected", "e");
    fireEvent.click(screen.getByTestId("graph-depth-1"));
    expect(screen.getByTestId("canvas")).toHaveAttribute("data-selected", "");
    // It does not come back with the page.
    fireEvent.click(screen.getByTestId("graph-depth-2"));
    expect(screen.getByTestId("canvas")).toHaveAttribute("data-selected", "");
  });

  it("a click on the current page cancels a still-pending navigation", async () => {
    const stub = stubFetch();
    renderDrawer("a");
    const list = await screen.findByTestId("graph-links-to");
    let release: () => void = () => {};
    stub.mockImplementation((url: string) => {
      if (String(url).endsWith("/api/docs/b")) {
        return new Promise<Response>((resolve) => {
          release = () =>
            resolve(new Response(JSON.stringify(DOCS[1]), { status: 200 }));
        });
      }
      return json({}, 404);
    });
    fireEvent.click(within(list).getByRole("link", { name: "Beta" }));
    // Opening the page already shown (the canvas's open) supersedes it.
    fireEvent.doubleClick(screen.getByTestId("pick-a"));
    release();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByTestId("location").textContent).toBe("/");
  });
});

describe("graphSummary", () => {
  it("pluralises pages and links on their own counts", () => {
    expect(graphSummary(1, 1)).toBe("1 page, 1 link");
    expect(graphSummary(2, 3)).toBe("2 pages, 3 links");
    expect(graphSummary(2, 1)).toBe("2 pages, 1 link");
    expect(graphSummary(1, 0)).toBe("1 page, 0 links");
  });
});
