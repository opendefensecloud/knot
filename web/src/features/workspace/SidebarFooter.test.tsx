/** The sidebar's foot: who you are, the version, and the rarely used pages. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";
import { type Role, sidebarServer } from "./sidebarTestServer";
import { SidebarFooter } from "./SidebarFooter";

function renderFooter(role: Role) {
  vi.stubGlobal("fetch", sidebarServer(role));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionProvider>
        <MemoryRouter>
          <SidebarFooter />
        </MemoryRouter>
      </SessionProvider>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("SidebarFooter", () => {
  it("offers templates, members and settings to everyone", async () => {
    renderFooter("viewer");
    expect(await screen.findByText("Marco")).toBeTruthy();
    expect(screen.getByTestId("sidebar-templates")).toHaveAttribute("href", "/templates");
    expect(screen.getByTestId("sidebar-members")).toHaveAttribute("href", "/members");
    expect(screen.getByTestId("sidebar-settings")).toHaveAttribute("href", "/settings");
  });

  it("offers the archive to owners and editors only", async () => {
    renderFooter("viewer");
    await screen.findByText("Marco");
    expect(screen.queryByTestId("sidebar-archive")).toBeNull();
    cleanup();
    renderFooter("editor");
    expect(await screen.findByTestId("sidebar-archive")).toHaveAttribute("href", "/archive");
  });

  it("links the version to About", async () => {
    renderFooter("editor");
    const version = await screen.findByTestId("sidebar-version");
    expect(version).toHaveTextContent("knot 0.12.1");
    expect(version).toHaveAttribute("href", "/about");
  });
});
