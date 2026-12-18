/** The Tasks tab of the sidebar: the user's open tasks, compact. */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useUi } from "../../stores/ui";
import { LocationProbe } from "../../test/LocationProbe";
import { TasksPanel } from "./TasksPanel";

const TASK = {
  id: "t1",
  doc_id: "d1",
  doc_title: "Runbooks",
  item_index: 2,
  text: "Backup-Restore testen",
  checked: false,
  completed_at: null,
  due_at: null,
  updated_at: "2026-12-17T09:00:00Z",
};

function json(body: unknown, status = 200) {
  return Promise.resolve(new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }));
}

function renderPanel(tasks: unknown[]) {
  const fetchMock = vi.fn((url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    if (url === "/api/workspace/tasks" && method === "GET") return json(tasks);
    if (url === "/api/docs/d1/tasks/2" && method === "PATCH") return Promise.resolve(new Response(null, { status: 204 }));
    return json({ error: { code: "not_found", message: url, details: {} } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={["/doc/start"]}>
        <TasksPanel />
        <LocationProbe />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return fetchMock;
}

beforeEach(() => useUi.setState({ navTab: "tasks", toasts: [] }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("TasksPanel", () => {
  it("lists open tasks with their page", async () => {
    renderPanel([TASK]);
    expect(await screen.findByText("Backup-Restore testen")).toBeTruthy();
    expect(screen.getByText("Runbooks")).toBeTruthy();
  });

  it("ticking a task checks it off", async () => {
    const fetchMock = renderPanel([TASK]);
    fireEvent.click(await screen.findByRole("checkbox", { name: "Backup-Restore testen" }));
    await waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith(
        "/api/docs/d1/tasks/2",
        expect.objectContaining({ method: "PATCH", body: JSON.stringify({ checked: true }) }),
      ),
    );
  });

  it("opening a task goes to its page and shows the tree again", async () => {
    renderPanel([TASK]);
    fireEvent.click(await screen.findByRole("link", { name: "Backup-Restore testen" }));
    expect(screen.getByTestId("location")).toHaveTextContent("/doc/d1");
    expect(useUi.getState().navTab).toBe("pages");
  });

  it("says so when nothing is open", async () => {
    renderPanel([]);
    expect(await screen.findByText("No open tasks.")).toBeTruthy();
  });

  it("All tasks goes to the tasks page", async () => {
    renderPanel([TASK]);
    fireEvent.click(await screen.findByRole("link", { name: "All tasks" }));
    expect(screen.getByTestId("location")).toHaveTextContent("/tasks");
  });
});
