import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";

vi.mock("../editor/KnotEditor", () => ({
  KnotEditor: () => <div data-testid="editor" />,
}));
// The drawer's chunk fails to load.
vi.mock("../graph/GraphDrawer", () => {
  throw new Error("Failed to fetch dynamically imported module");
});

import DocPage from "./DocPage";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const json = (body: unknown, status = 200) =>
  Promise.resolve(
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );

describe("DocPage — graph drawer chunk", () => {
  it("drops only the drawer when its chunk fails to load, never the page", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string) => {
        if (url === "/auth/session") {
          return json({ user_id: "u1", email: "a@x.test", display_name: "A", workspace_id: "w1", role: "editor" });
        }
        if (url === "/api/docs/d1") {
          return json({
            id: "d1",
            workspace_id: "w1",
            parent_id: null,
            title: "One",
            sort_key: "a",
            icon: null,
            created_by: "u1",
            archived: false,
            is_template: false,
            effective_role: "editor",
            archived_at: null,
            archived_by: null,
            purge_at: null,
            archive_root_id: null,
            archive_root_title: null,
          });
        }
        if (url === "/api/docs/d1/contributors") {
          return json({ created_by: null, created_at: "2026-03-03T10:00:00Z", contributors_since: "2026-03-03T10:00:00Z", contributors: [] });
        }
        return json({ error: { code: "not_found", message: url, details: {} } }, 404);
      }),
    );
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <SessionProvider>
          <MemoryRouter initialEntries={["/doc/d1"]}>
            <Routes>
              <Route path="/doc/:id" element={<DocPage />} />
            </Routes>
          </MemoryRouter>
        </SessionProvider>
      </QueryClientProvider>,
    );

    fireEvent.click(await screen.findByTestId("open-graph"));
    await waitFor(() => expect(console.error).toHaveBeenCalled());
    expect(screen.queryByTestId("graph-drawer")).toBeNull();
    expect(screen.queryByText("Something went wrong")).toBeNull();
    expect(screen.getByTestId("open-graph")).toBeInTheDocument();
  });
});
