/** The sidebar around the tree follows the layout stored on the account. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";

import { DocTree } from "./DocTree";

function json(body: unknown, status = 200) {
  return Promise.resolve(
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );
}

function renderTree(sidebar_layout: "classic" | "tabs" | null) {
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string) => {
      if (url === "/auth/session") {
        return json({ user_id: "u1", email: "a@x.test", display_name: "A", workspace_id: "w1", role: "editor", sidebar_layout });
      }
      if (url === "/api/workspace") return json({ id: "w1", slug: "default", name: "W", role: "editor", archive_retention_days: 14 });
      if (url === "/api/docs" || url === "/api/me/favorites") return json([]);
      if (url === "/api/notifications/unread_count") return json({ count: 0, capped: false });
      if (url.startsWith("/api/notifications")) return json({ items: [], next_cursor: null });
      if (url.startsWith("/api/workspace/tasks")) return json([]);
      if (url === "/api/whats-new") {
        return json({ version: "0.12.1", commit: "abc", released_on: null, dev: false, last_seen_version: "0.12.1", unseen: [] });
      }
      return json({ error: { code: "not_found", message: url, details: {} } }, 404);
    }),
  );
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionProvider>
        <MemoryRouter>
          <DocTree />
        </MemoryRouter>
      </SessionProvider>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("DocTree layout", () => {
  it("shows the classic sidebar to someone who has not chosen", async () => {
    renderTree(null);
    // The classic header shows the user's email under their name.
    await screen.findByText("a@x.test");
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByTestId("sidebar-version")).toBeTruthy();
    expect(await screen.findByTestId("new-doc")).toBeTruthy();
    // Inbox is the classic dropdown, opened from the nav.
    const inbox = screen.getByTestId("sidebar-inbox");
    expect(inbox).toHaveAttribute("aria-haspopup", "menu");
    fireEvent.click(inbox);
    expect(screen.getByTestId("notifications-dropdown")).toBeTruthy();
  });

  it("shows the classic sidebar to someone who chose it", async () => {
    renderTree("classic");
    await screen.findByText("a@x.test");
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByTestId("sidebar-graph")).toHaveAttribute("href", "/graph");
  });

  it("shows the tabs to someone who chose them", async () => {
    renderTree("tabs");
    expect(await screen.findByRole("tablist")).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Pages" })).toBeTruthy();
    // Exactly one New page button, in the header.
    expect(await screen.findAllByTestId("new-doc")).toHaveLength(1);
    expect(await screen.findByTestId("sidebar-graph")).toHaveAttribute("href", "/graph");
    expect(screen.queryByText("a@x.test", { selector: ".text-\\[11px\\]" })).toBeNull();
  });
});
