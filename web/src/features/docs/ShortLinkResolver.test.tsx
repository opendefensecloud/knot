import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { shortLinksApi } from "../../lib/shortLinks.api";

import { ShortLinkResolver } from "./ShortLinkResolver";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function Where() {
  const loc = useLocation();
  return <p data-testid="where">{loc.pathname}</p>;
}

function renderAt(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route index element={<Where />} />
        <Route path="doc/:id" element={<Where />} />
        <Route path=":code" element={<ShortLinkResolver />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe("ShortLinkResolver", () => {
  it("replaces the location with the page", async () => {
    const resolve = vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({ ok: { doc_id: "d1" } });
    renderAt("/k3x9Fa7");
    expect((await screen.findByTestId("where")).textContent).toBe("/doc/d1");
    expect(resolve).toHaveBeenCalledWith("k3x9Fa7");
  });

  it("resolves with a trailing slash", async () => {
    vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({ ok: { doc_id: "d1" } });
    renderAt("/k3x9Fa7/");
    expect((await screen.findByTestId("where")).textContent).toBe("/doc/d1");
  });

  it("shows the not-found text on 404", async () => {
    vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({
      error: { code: "short_link.not_found", message: "", details: {}, status: 404 },
    });
    renderAt("/k3x9Fa7");
    expect(
      await screen.findByText("This link doesn't exist or you don't have access to it."),
    ).toBeTruthy();
  });

  it("doesn't call a link dead when the server fails", async () => {
    vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({
      error: { code: "internal", message: "", details: {}, status: 500 },
    });
    renderAt("/k3x9Fa7");
    expect(await screen.findByText("Couldn't open this link. Try again in a moment.")).toBeTruthy();
    expect(screen.queryByText("This link doesn't exist or you don't have access to it.")).toBeNull();
  });

  it("a proxy page answering 200 asks to try again instead of opening a broken page", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(
      () => Promise.resolve(new Response("<html>Sign in</html>", { status: 200, headers: { "Content-Type": "text/html" } })),
    );
    renderAt("/k3x9Fa7");
    expect(await screen.findByText("Couldn't open this link. Try again in a moment.")).toBeTruthy();
    expect(screen.queryByTestId("where")).toBeNull();
  });

  it("offline asks to try again", async () => {
    vi.spyOn(globalThis, "fetch").mockRejectedValue(new TypeError("Failed to fetch"));
    renderAt("/k3x9Fa7");
    expect(await screen.findByText("Couldn't open this link. Try again in a moment.")).toBeTruthy();
  });

  it("ignores a path that is not a code", async () => {
    const resolve = vi.spyOn(shortLinksApi, "resolve");
    for (const path of ["/abcdefg", "/favicon.ico"]) {
      renderAt(path);
      expect((await screen.findByTestId("where")).textContent).toBe("/");
      cleanup();
    }
    expect(resolve).not.toHaveBeenCalled();
  });
});
