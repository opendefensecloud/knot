/** Settings → Appearance → Sidebar: Classic or Tabs. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";

import { SidebarLayoutPicker } from "./SidebarLayoutPicker";

function json(body: unknown, status = 200) {
  return Promise.resolve(
    new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );
}

function setup(layout: "classic" | "tabs" | null) {
  let stored = layout;
  const fetch = vi.fn((url: string, init?: RequestInit) => {
    if (url === "/auth/session") {
      return json({ user_id: "u1", email: "a@x.test", display_name: "A", workspace_id: "w1", role: "viewer", sidebar_layout: stored });
    }
    if (url === "/api/me/sidebar-layout" && init?.method === "PUT") {
      // Stored, as the server does: the session refetched after a save says so.
      stored = (JSON.parse(init.body as string) as { layout: "classic" | "tabs" }).layout;
      return json(null, 204);
    }
    return json({ error: { code: "not_found", message: url, details: {} } }, 404);
  });
  vi.stubGlobal("fetch", fetch);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionProvider>
        <SidebarLayoutPicker />
      </SessionProvider>
    </QueryClientProvider>,
  );
  return fetch;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("SidebarLayoutPicker", () => {
  it("shows Classic as chosen while nothing was chosen, since that is what shows", async () => {
    setup(null);
    expect(await screen.findByRole("group", { name: "Sidebar" })).toBeTruthy();
    await waitFor(() => expect(screen.getByRole("radio", { name: /Classic/ })).toBeChecked());
    expect(screen.getByRole("radio", { name: /Tabs/ })).not.toBeChecked();
  });

  it("shows Tabs as chosen for someone who picked it", async () => {
    setup("tabs");
    await waitFor(() => expect(screen.getByRole("radio", { name: /Tabs/ })).toBeChecked());
  });

  it("saves the choice at once", async () => {
    const fetch = setup(null);
    await waitFor(() => expect(screen.getByTestId("sidebar-layout-classic")).toBeChecked());
    fireEvent.click(screen.getByTestId("sidebar-layout-tabs"));
    await waitFor(() => expect(screen.getByTestId("sidebar-layout-tabs")).toBeChecked());
    const put = fetch.mock.calls.find(([u, i]) => u === "/api/me/sidebar-layout" && i?.method === "PUT");
    expect(JSON.parse(put![1]!.body as string)).toEqual({ layout: "tabs" });
  });
});
