/** The sidebar layout comes from the account; switching is optimistic. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { SessionProvider } from "../../auth/SessionContext";
import { useUi } from "../../stores/ui";
import { useSidebarLayout } from "./useSidebarLayout";

const BASE = { user_id: "u1", email: "a@x.test", display_name: "A", workspace_id: "w1", role: "editor" };

function json(body: unknown, status = 200) {
  return Promise.resolve(
    new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );
}

/** Shows `layout/chosen` and switches to Tabs on a click. */
function Probe() {
  const { layout, chosen, setLayout } = useSidebarLayout();
  return (
    <>
      <button type="button" data-testid="probe" onClick={() => setLayout("tabs")}>
        {layout}/{String(chosen)}
      </button>
      <button type="button" data-testid="probe-classic" onClick={() => setLayout("classic")}>
        classic
      </button>
    </>
  );
}

/** `session` is what /auth/session answers; `put` answers the PUT. */
function setup(session: Record<string, unknown>, put: () => Promise<Response> = () => json(null, 204)) {
  const fetch = vi.fn((url: string, init?: RequestInit) => {
    if (url === "/auth/session") return json(session);
    if (url === "/api/me/sidebar-layout" && init?.method === "PUT") return put();
    return json({ error: { code: "not_found", message: url, details: {} } }, 404);
  });
  vi.stubGlobal("fetch", fetch);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionProvider>
        <Probe />
      </SessionProvider>
    </QueryClientProvider>,
  );
  return fetch;
}

const shown = () => screen.getByTestId("probe").textContent;

beforeEach(() => useUi.setState({ toasts: [] }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useSidebarLayout", () => {
  it("is classic and not chosen while the account says null", async () => {
    setup({ ...BASE, sidebar_layout: null });
    await waitFor(() => expect(shown()).toBe("classic/false"));
  });

  it("treats a session without the field as classic, already chosen (no hint)", async () => {
    setup(BASE);
    await waitFor(() => expect(shown()).toBe("classic/true"));
  });

  it("is tabs when the account says tabs", async () => {
    setup({ ...BASE, sidebar_layout: "tabs" });
    await waitFor(() => expect(shown()).toBe("tabs/true"));
  });

  it("switches at once and saves the choice", async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const fetch = setup({ ...BASE, sidebar_layout: null }, () => gate.then(() => json(null, 204)));
    await waitFor(() => expect(shown()).toBe("classic/false"));
    fireEvent.click(screen.getByTestId("probe"));
    await waitFor(() => expect(shown()).toBe("tabs/true"));
    const put = fetch.mock.calls.find(([u, i]) => u === "/api/me/sidebar-layout" && i?.method === "PUT");
    expect(put).toBeTruthy();
    expect(JSON.parse(put![1]!.body as string)).toEqual({ layout: "tabs" });
    release();
  });

  it("saves one switch after the other, so the last click wins on the account", async () => {
    const gates: Array<() => void> = [];
    const fetch = setup({ ...BASE, sidebar_layout: null }, () =>
      new Promise<void>((r) => gates.push(r)).then(() => json(null, 204)),
    );
    await waitFor(() => expect(shown()).toBe("classic/false"));
    fireEvent.click(screen.getByTestId("probe")); // tabs
    fireEvent.click(screen.getByTestId("probe-classic")); // classic, right after
    await waitFor(() => expect(shown()).toBe("classic/true"));
    const putBodies = () =>
      fetch.mock.calls
        .filter(([u, i]) => u === "/api/me/sidebar-layout" && i?.method === "PUT")
        .map(([, i]) => JSON.parse(i!.body as string) as unknown);
    // The second save waits for the first: no two PUTs race each other.
    await waitFor(() => expect(putBodies()).toEqual([{ layout: "tabs" }]));
    gates.shift()!();
    await waitFor(() => expect(putBodies()).toEqual([{ layout: "tabs" }, { layout: "classic" }]));
    gates.shift()!();
    await waitFor(() => expect(shown()).toBe("classic/true"));
  });

  it("a failed save rolls back and says so", async () => {
    setup({ ...BASE, sidebar_layout: null }, () =>
      json({ error: { code: "internal", message: "", details: {} } }, 500),
    );
    await waitFor(() => expect(shown()).toBe("classic/false"));
    fireEvent.click(screen.getByTestId("probe"));
    await waitFor(() =>
      expect(useUi.getState().toasts.map((t) => t.text)).toContain("Couldn't change the sidebar."),
    );
    await waitFor(() => expect(shown()).toBe("classic/false"));
  });
});

