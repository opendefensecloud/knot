import { describe, expect, it } from "vitest";

import type { Doc } from "../../lib/validators";
import { buildGraph, linkLists, neighbourhood, treeEdges } from "./buildGraph";

function doc(id: string, parentId: string | null = null, title = id): Doc {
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

describe("buildGraph", () => {
  it("drops edges to unknown pages", () => {
    const graph = buildGraph(
      [doc("a"), doc("b")],
      [
        ["a", "b"],
        ["a", "ghost"],
        ["ghost", "b"],
      ],
    );
    expect(graph.edges).toEqual([{ source: "a", target: "b" }]);
  });

  it("sections follow the top ancestor, a hidden parent starts its own section, a parent cycle ends", () => {
    const graph = buildGraph(
      [
        doc("top"),
        doc("mid", "top"),
        doc("leaf", "mid"),
        doc("orphan", "missing"),
        doc("child-of-orphan", "orphan"),
        doc("x", "y"),
        doc("y", "x"),
      ],
      [],
    );
    const section = (id: string) => graph.byId.get(id)?.section;
    expect(section("leaf")).toBe("top");
    expect(section("mid")).toBe("top");
    expect(section("top")).toBe("top");
    expect(section("orphan")).toBe("orphan");
    expect(section("child-of-orphan")).toBe("orphan");
    expect(section("x")).toBe("y");
    expect(section("y")).toBe("x");
  });

  it("degree counts distinct neighbours both ways", () => {
    const graph = buildGraph(
      [doc("a"), doc("b"), doc("c")],
      [
        ["a", "b"],
        ["b", "a"],
        ["a", "c"],
        ["a", "c"],
      ],
    );
    expect(graph.edges).toHaveLength(4);
    expect(graph.byId.get("a")?.degree).toBe(2);
    expect(graph.byId.get("b")?.degree).toBe(1);
    expect(graph.byId.get("c")?.degree).toBe(1);
  });

  it("keeps the doc list's order", () => {
    const graph = buildGraph([doc("z"), doc("a")], []);
    expect(graph.nodes.map((node) => node.id)).toEqual(["z", "a"]);
  });
});

describe("neighbourhood", () => {
  const docs = ["a", "b", "c", "d", "e"].map((id) => doc(id));
  // a -> b, c -> b (direction ignored), c -> d, d -> e, b -> c
  const graph = buildGraph(docs, [
    ["a", "b"],
    ["c", "b"],
    ["c", "d"],
    ["d", "e"],
  ]);

  it("depth 1 and 2 ignores direction and induces edges", () => {
    const one = neighbourhood(graph, "b", 1);
    expect(one.nodes.map((node) => node.id)).toEqual(["a", "b", "c"]);
    expect(one.edges).toEqual([
      { source: "a", target: "b" },
      { source: "c", target: "b" },
    ]);
    const two = neighbourhood(graph, "b", 2);
    expect(two.nodes.map((node) => node.id)).toEqual(["a", "b", "c", "d"]);
    expect(two.edges).toHaveLength(3);
    expect(two.byId.get("d")).toBeDefined();
  });

  it("is empty for an unknown centre", () => {
    expect(neighbourhood(graph, "nope", 1).nodes).toEqual([]);
  });
});

describe("linkLists", () => {
  it("splits by direction and sorts by title", () => {
    const graph = buildGraph(
      [
        doc("me", null, "Me"),
        doc("p", null, "pear"),
        doc("q", null, "Apple"),
        doc("r", null, "Cherry"),
      ],
      [
        ["me", "p"],
        ["me", "q"],
        ["r", "me"],
        ["me", "me"],
      ],
    );
    const lists = linkLists(graph, "me");
    expect(lists.linksTo.map((node) => node.title)).toEqual(["Apple", "pear"]);
    expect(lists.linkedFrom.map((node) => node.title)).toEqual(["Cherry"]);
  });
});

describe("treeEdges", () => {
  it("only between nodes", () => {
    const graph = buildGraph([doc("a"), doc("b", "a"), doc("c", "gone")], []);
    expect(treeEdges(graph)).toEqual([{ source: "a", target: "b" }]);
  });
});

describe("scale", () => {
  it("5,000 pages and 25,000 links build and take a depth-2 neighbourhood in under 300 ms", () => {
    const pageCount = 5000;
    const docs = Array.from({ length: pageCount }, (_, index) =>
      doc(`p${index}`, index % 10 === 0 ? null : `p${index - (index % 10)}`),
    );
    let seed = 12345;
    const next = () => {
      seed = (seed * 1664525 + 1013904223) % 4294967296;
      return seed;
    };
    const links: [string, string][] = Array.from({ length: 25000 }, () => [
      `p${next() % pageCount}`,
      `p${next() % pageCount}`,
    ]);
    const start = globalThis.performance.now();
    const graph = buildGraph(docs, links);
    const local = neighbourhood(graph, "p42", 2);
    const elapsed = globalThis.performance.now() - start;
    expect(graph.nodes).toHaveLength(pageCount);
    expect(local.nodes.length).toBeGreaterThan(0);
    expect(elapsed).toBeLessThan(300);
  });
});
