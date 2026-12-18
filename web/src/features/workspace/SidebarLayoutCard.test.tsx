/** The one-time offer of the new sidebar. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";
import type { WhatsNew } from "../../lib/validators";
import { useUi } from "../../stores/ui";

import { SidebarLayoutCard } from "./SidebarLayoutCard";

const realWidth = window.innerWidth;
function setViewportWidth(w: number) {
  Object.defineProperty(window, "innerWidth", { value: w, configurable: true, writable: true });
}

function json(body: unknown, status = 200) {
  return Promise.resolve(
    new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );
}

const CAUGHT_UP: WhatsNew = { version: "0.13.0", commit: "abc", released_on: null, dev: false, last_seen_version: "0.13.0", unseen: [] };

type Opts = { layout?: "classic" | "tabs" | null; authKind?: "local" | "bot"; whatsNew?: WhatsNew };

function setup({ layout = null, authKind = "local", whatsNew = CAUGHT_UP }: Opts = {}) {
  let stored = layout;
  const fetch = vi.fn((url: string, init?: RequestInit) => {
    if (url === "/auth/session") {
      return json({ user_id: "u1", email: "a@x.test", display_name: "A", workspace_id: "w1", role: "editor", auth_kind: authKind, sidebar_layout: stored });
    }
    if (url === "/api/whats-new") return json(whatsNew);
    if (url === "/api/me/sidebar-layout" && init?.method === "PUT") {
      // Stored, as the server does: the session refetched after a save says so.
      stored = (JSON.parse(init.body as string) as { layout: "classic" | "tabs" }).layout;
      return json(null, 204);
    }
    return json({ error: { code: "not_found", message: url, details: {} } }, 404);
  });
  vi.stubGlobal("fetch", fetch);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <SessionProvider>
        <MemoryRouter initialEntries={["/doc/d1"]}>
          <SidebarLayoutCard />
        </MemoryRouter>
      </SessionProvider>
    </QueryClientProvider>,
  );
  return { fetch, qc };
}

/** Both queries the card waits on have answered. */
async function loaded(qc: QueryClient) {
  await waitFor(() => {
    expect(qc.getQueryState(["session"])?.status).toBe("success");
    expect(qc.getQueryState(["whats-new"])?.status).toBe("success");
  });
}

function puts(fetch: ReturnType<typeof setup>["fetch"]) {
  return fetch.mock.calls
    .filter(([u, i]) => u === "/api/me/sidebar-layout" && i?.method === "PUT")
    .map(([, i]) => JSON.parse(i!.body as string) as unknown);
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  setViewportWidth(realWidth);
  useUi.setState({ sidebarOpen: true });
});

describe("SidebarLayoutCard", () => {
  it("offers the new sidebar to someone who has not chosen", async () => {
    setup();
    const card = await screen.findByRole("region", { name: "A new sidebar" });
    expect(card).toHaveAttribute("data-testid", "sidebar-layout-card");
    expect(card).toHaveTextContent(
      "Pages, Inbox and Tasks as tabs, the rarely used pages in a footer. You can switch back any time in Settings.",
    );
    expect(screen.getByTestId("sidebar-layout-try")).toHaveTextContent("Try it");
    expect(screen.getByTestId("sidebar-layout-no")).toHaveTextContent("No thanks");
    // Only an answer makes it go: no close button that would mean neither.
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  });

  it("Try it switches to tabs and the card is gone", async () => {
    const { fetch } = setup();
    fireEvent.click(await screen.findByTestId("sidebar-layout-try"));
    await waitFor(() => expect(screen.queryByTestId("sidebar-layout-card")).toBeNull());
    expect(puts(fetch)).toEqual([{ layout: "tabs" }]);
  });

  it("No thanks keeps classic and the card is gone", async () => {
    const { fetch } = setup();
    fireEvent.click(await screen.findByTestId("sidebar-layout-no"));
    await waitFor(() => expect(screen.queryByTestId("sidebar-layout-card")).toBeNull());
    expect(puts(fetch)).toEqual([{ layout: "classic" }]);
  });

  it.each(["classic", "tabs"] as const)("stays away once %s was chosen", async (layout) => {
    const { qc } = setup({ layout });
    await loaded(qc);
    expect(screen.queryByTestId("sidebar-layout-card")).toBeNull();
  });

  it("is never offered to a bot", async () => {
    const { qc } = setup({ authKind: "bot" });
    await loaded(qc);
    expect(screen.queryByTestId("sidebar-layout-card")).toBeNull();
  });

  it("waits on a phone while the menu drawer is open", async () => {
    setViewportWidth(375);
    useUi.setState({ sidebarOpen: true });
    const { qc } = setup();
    await loaded(qc);
    expect(screen.queryByTestId("sidebar-layout-card")).toBeNull();
    act(() => useUi.setState({ sidebarOpen: false }));
    expect(await screen.findByTestId("sidebar-layout-card")).toBeTruthy();
  });

  it("waits for the What's New card, then shows without a reload", async () => {
    const { qc } = setup({ whatsNew: { ...CAUGHT_UP, last_seen_version: "0.12.1", unseen: ["0.13.0"] } });
    await loaded(qc);
    expect(screen.queryByTestId("sidebar-layout-card")).toBeNull();
    // What's New dismissed: its query no longer has anything unseen.
    await act(async () => {
      qc.setQueryData(["whats-new"], { ok: CAUGHT_UP });
      await Promise.resolve();
    });
    expect(await screen.findByTestId("sidebar-layout-card")).toBeTruthy();
  });
});
