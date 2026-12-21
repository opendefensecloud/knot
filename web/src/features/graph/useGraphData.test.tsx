import {
  focusManager,
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Doc } from "../../lib/validators";
import { useGraphData } from "./useGraphData";

function doc(id: string): Doc {
  return {
    id,
    workspace_id: "w",
    parent_id: null,
    title: id,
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
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

function stubFetch(graphStatus: () => number) {
  const fetchStub = vi.fn((input: string) => {
    const url = input;
    if (url.endsWith("/api/docs"))
      return Promise.resolve(json([doc("a"), doc("b")]));
    if (url.endsWith("/api/graph")) {
      const status = graphStatus();
      return Promise.resolve(
        status === 200
          ? json({ links: [["a", "b"]] })
          : json(
              { error: { code: "internal", message: "boom", details: {} } },
              status,
            ),
      );
    }
    return Promise.resolve(json({}, 404));
  });
  vi.stubGlobal("fetch", fetchStub);
  return fetchStub;
}

function wrapperFor(client: QueryClient) {
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}

// staleTime mirrors the app's (src/lib/queryClient.ts) so cached data counts as fresh.
const newClient = () =>
  new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });
const callsTo = (fetchStub: ReturnType<typeof stubFetch>, suffix: string) =>
  fetchStub.mock.calls.filter(([input]) => input.endsWith(suffix)).length;

afterEach(() => {
  cleanup();
  focusManager.setFocused(undefined);
  vi.unstubAllGlobals();
});

describe("useGraphData", () => {
  it("ready with nodes and edges", async () => {
    stubFetch(() => 200);
    const { result } = renderHook(() => useGraphData(), {
      wrapper: wrapperFor(newClient()),
    });
    expect(result.current.status).toBe("loading");
    await waitFor(() => expect(result.current.status).toBe("ready"));
    expect(result.current.graph?.nodes.map((node) => node.id)).toEqual([
      "a",
      "b",
    ]);
    expect(result.current.graph?.edges).toEqual([{ source: "a", target: "b" }]);
  });

  it("error when /api/graph answers 500, and retry refetches both", async () => {
    let graphStatus = 500;
    const fetchStub = stubFetch(() => graphStatus);
    const { result } = renderHook(() => useGraphData(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.status).toBe("error"));
    expect(result.current.graph).toBeNull();
    const docsBefore = callsTo(fetchStub, "/api/docs");
    const graphBefore = callsTo(fetchStub, "/api/graph");
    graphStatus = 200;
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.status).toBe("ready"));
    expect(callsTo(fetchStub, "/api/docs")).toBe(docsBefore + 1);
    expect(callsTo(fetchStub, "/api/graph")).toBe(graphBefore + 1);
  });

  it("retry shows loading while the refetch is in flight, then ready", async () => {
    let resolveGraph: (response: Response) => void = () => {};
    let graphCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn((input: string) => {
        if (input.endsWith("/api/docs"))
          return Promise.resolve(json([doc("a"), doc("b")]));
        if (input.endsWith("/api/graph")) {
          graphCalls += 1;
          if (graphCalls === 1)
            return Promise.resolve(
              json(
                { error: { code: "internal", message: "boom", details: {} } },
                500,
              ),
            );
          return new Promise<Response>((resolve) => {
            resolveGraph = resolve;
          });
        }
        return Promise.resolve(json({}, 404));
      }),
    );
    const { result } = renderHook(() => useGraphData(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.status).toBe("error"));
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.status).toBe("loading"));
    expect(result.current.graph).toBeNull();
    act(() => {
      resolveGraph(json({ links: [["a", "b"]] }));
    });
    await waitFor(() => expect(result.current.status).toBe("ready"));
  });

  it("refetches on window focus", async () => {
    const fetchStub = stubFetch(() => 200);
    const { result } = renderHook(() => useGraphData(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.status).toBe("ready"));
    const graphBefore = callsTo(fetchStub, "/api/graph");
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await waitFor(() =>
      expect(callsTo(fetchStub, "/api/graph")).toBeGreaterThan(graphBefore),
    );
  });

  it("a failed focus refetch keeps the last good graph and never leaves ready", async () => {
    let graphStatus = 200;
    const fetchStub = stubFetch(() => graphStatus);
    const client = newClient();
    const seen: string[] = [];
    const { result } = renderHook(
      () => {
        const data = useGraphData();
        seen.push(data.status);
        return data;
      },
      { wrapper: wrapperFor(client) },
    );
    await waitFor(() => expect(result.current.status).toBe("ready"));
    const firstGraph = result.current.graph;
    const graphBefore = callsTo(fetchStub, "/api/graph");
    seen.length = 0;
    graphStatus = 500;
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await waitFor(() =>
      expect(callsTo(fetchStub, "/api/graph")).toBeGreaterThan(graphBefore),
    );
    await waitFor(() => expect(client.isFetching()).toBe(0));
    expect(result.current.status).toBe("ready");
    expect(result.current.graph?.nodes.map((node) => node.id)).toEqual(
      firstGraph?.nodes.map((node) => node.id),
    );
    expect(seen.every((status) => status === "ready")).toBe(true);
  });

  it("a malformed /api/graph body is an error", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn((input: string) =>
        Promise.resolve(
          input.endsWith("/api/docs")
            ? json([doc("a")])
            : input.endsWith("/api/graph")
              ? json({ links: "nope" })
              : json({}, 404),
        ),
      ),
    );
    const { result } = renderHook(() => useGraphData(), {
      wrapper: wrapperFor(newClient()),
    });
    await waitFor(() => expect(result.current.status).toBe("error"));
    expect(result.current.graph).toBeNull();
  });

  it("refetches on mount even with fresh cache", async () => {
    const fetchStub = stubFetch(() => 200);
    const client = newClient();
    client.setQueryData(["docs"], { ok: [doc("a")] });
    client.setQueryData(["graph"], { ok: { links: [] } });
    renderHook(() => useGraphData(), { wrapper: wrapperFor(client) });
    await waitFor(() => expect(callsTo(fetchStub, "/api/graph")).toBe(1));
    expect(callsTo(fetchStub, "/api/docs")).toBe(1);
  });
});
