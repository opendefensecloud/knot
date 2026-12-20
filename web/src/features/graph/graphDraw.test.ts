import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { useUi } from "../../stores/ui";
import type { Graph, GraphNode } from "./buildGraph";
import {
  GRAPH_PALETTE_SIZE,
  labelText,
  nodeRadius,
  readGraphTheme,
  resolveSectionColours,
  sectionColours,
  useGraphTheme,
} from "./graphDraw";

function node(id: string, section: string, overrides: Partial<GraphNode> = {}): GraphNode {
  return { id, title: id, icon: null, parentId: null, section, degree: 0, ...overrides };
}

describe("nodeRadius", () => {
  it("nodeRadius at 0, 1, 16 and 1000", () => {
    expect(nodeRadius(0)).toBe(4);
    expect(nodeRadius(1)).toBe(5.5);
    expect(nodeRadius(16)).toBe(10);
    expect(nodeRadius(1000)).toBe(16);
  });
});

describe("labelText", () => {
  it("labelText for empty, 200-char, emoji-icon and URL-like titles", () => {
    expect(labelText({ title: "", icon: null })).toBe("Untitled");
    expect(labelText({ title: "   ", icon: null })).toBe("Untitled");
    expect(labelText({ title: "a".repeat(200), icon: null })).toBe(`${"a".repeat(32)}…`);
    expect(labelText({ title: "Launch", icon: "🚀" })).toBe("🚀 Launch");
    expect(labelText({ title: "README.md", icon: null })).toBe("README.md");
    expect(labelText({ title: "", icon: "🚀" })).toBe("🚀 Untitled");
  });

  it("keeps a title of exactly 32 characters whole", () => {
    expect(labelText({ title: "b".repeat(32), icon: null })).toBe("b".repeat(32));
  });

  it("drops the space before the ellipsis when the cut lands on one", () => {
    const title = `${"w".repeat(31)} rest of the title`;
    expect(labelText({ title, icon: null })).toBe(`${"w".repeat(31)}…`);
  });

  it("never splits an emoji when truncating", () => {
    const family = "👨‍👩‍👧"; // one grapheme, eight UTF-16 code units
    const label = labelText({ title: `${"x".repeat(31)}${family}${family}`, icon: null });
    expect(label).toBe(`${"x".repeat(31)}${family}…`);
    const astral = labelText({ title: "😀".repeat(40), icon: null });
    expect(astral).toBe(`${"😀".repeat(32)}…`);
  });
});

describe("sectionColours", () => {
  it("sectionColours cycles after 8", () => {
    const nodes = Array.from({ length: 10 }, (_, index) => node(`n${index}`, `s${index}`));
    nodes.push(node("extra", "s0"));
    const graph: Graph = { nodes, edges: [], byId: new Map(nodes.map((n) => [n.id, n])) };
    const colours = sectionColours(graph);
    expect(colours.size).toBe(10);
    expect(colours.get("s0")).toBe(0);
    expect(colours.get("s7")).toBe(7);
    expect(colours.get("s8")).toBe(0);
    expect(colours.get("s9")).toBe(1);
    expect(GRAPH_PALETTE_SIZE).toBe(8);
  });
});

describe("resolveSectionColours", () => {
  const nodes = ["s0", "s1", "s2", "s3"].map((section) => node(`page-${section}`, section));
  const fullGraph: Graph = { nodes, edges: [], byId: new Map(nodes.map((n) => [n.id, n])) };
  const subNodes = [nodes[2]!, node("stray", "s9")];
  const subgraph: Graph = { nodes: subNodes, edges: [], byId: new Map(subNodes.map((n) => [n.id, n])) };

  it("keeps a node's colour index in a subgraph when the workspace map is supplied", () => {
    const workspace = sectionColours(fullGraph);
    const resolved = resolveSectionColours(subgraph, workspace);
    expect(resolved.get("s2")).toBe(workspace.get("s2"));
    expect(resolved.get("s2")).toBe(2);
    expect(resolved.get("s9")).toBe(4);
  });

  it("falls back to the subgraph's own order without a map", () => {
    expect(resolveSectionColours(subgraph).get("s2")).toBe(0);
  });
});

const TOKEN_NAMES = [
  "bg",
  "fg",
  "fg-muted",
  "border",
  "accent",
  ...Array.from({ length: 8 }, (_, index) => `graph-${index + 1}`),
];

function stampSkinValues(skin: string, hex: (name: string) => string) {
  const root = document.documentElement;
  root.setAttribute("data-skin", skin);
  for (const name of TOKEN_NAMES) root.style.setProperty(`--color-${name}`, hex(name));
}

describe("useGraphTheme", () => {
  const initialSkin = useUi.getState().skin;
  afterEach(() => {
    const root = document.documentElement;
    root.removeAttribute("data-skin");
    for (const name of TOKEN_NAMES) root.style.removeProperty(`--color-${name}`);
    useUi.setState({ skin: initialSkin });
  });

  it("readGraphTheme trims and collects the tokens", () => {
    stampSkinValues("one", (name) => (name === "bg" ? " #010101 " : "#020202"));
    const theme = readGraphTheme();
    expect(theme.bg).toBe("#010101");
    expect(theme.palette).toHaveLength(8);
    expect(theme.palette[7]).toBe("#020202");
  });

  it("useGraphTheme re-reads after a skin change", () => {
    stampSkinValues("one", (name) => (name === "bg" ? "#111111" : "#aaaaaa"));
    useUi.setState({ skin: "one" });
    const { result } = renderHook(() => useGraphTheme());
    expect(result.current.bg).toBe("#111111");
    expect(result.current.palette[0]).toBe("#aaaaaa");

    // The app stamps the attribute before the store's skin changes.
    act(() => {
      stampSkinValues("two", (name) => (name === "bg" ? "#eeeeee" : "#333333"));
      useUi.setState({ skin: "two" });
    });
    expect(result.current.bg).toBe("#eeeeee");
    expect(result.current.palette[0]).toBe("#333333");
  });
});
