/** Pages · Inbox · Tasks: the sidebar's tabs. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";
import { useUi } from "../../stores/ui";
import { sidebarServer } from "./sidebarTestServer";
import { SidebarTabs } from "./SidebarTabs";

function renderTabs(unread = 0) {
  vi.stubGlobal("fetch", sidebarServer("editor", unread));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionProvider>
        <MemoryRouter>
          <SidebarTabs pages={<div data-testid="tree-stub">tree</div>} />
        </MemoryRouter>
      </SessionProvider>
    </QueryClientProvider>,
  );
}

const pagesPanel = () => screen.getByTestId("tree-stub").closest('[role="tabpanel"]') as HTMLElement;

beforeEach(() => useUi.setState({ navTab: "pages" }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("SidebarTabs", () => {
  it("shows the pages panel first", () => {
    renderTabs();
    expect(screen.getByRole("tab", { name: "Pages" })).toHaveAttribute("aria-selected", "true");
    expect(pagesPanel().hidden).toBe(false);
  });

  it("switches panels from the tabs", () => {
    renderTabs();
    fireEvent.click(screen.getByTestId("sidebar-inbox"));
    expect(screen.getByTestId("notifications-dropdown")).toBeTruthy();
    expect(pagesPanel().hidden).toBe(true);
    fireEvent.click(screen.getByTestId("sidebar-tasks"));
    expect(screen.queryByTestId("notifications-dropdown")).toBeNull();
  });

  it("moves between tabs with the arrow keys", () => {
    renderTabs();
    const pages = screen.getByRole("tab", { name: "Pages" });
    pages.focus();
    fireEvent.keyDown(pages, { key: "ArrowRight" });
    const inbox = screen.getByTestId("sidebar-inbox");
    expect(document.activeElement).toBe(inbox);
    expect(inbox).toHaveAttribute("aria-selected", "true");
  });

  it("keeps the pages panel mounted while another tab shows", () => {
    renderTabs();
    fireEvent.click(screen.getByTestId("sidebar-tasks"));
    expect(screen.getByTestId("tree-stub")).toBeTruthy();
  });

  it("marks unread notifications on the Inbox tab", async () => {
    renderTabs(3);
    expect(await screen.findByTestId("inbox-badge")).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("sidebar-inbox")).toHaveAccessibleName("Inbox, 3 unread"));
  });
});
