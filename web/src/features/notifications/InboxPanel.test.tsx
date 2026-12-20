/** The Inbox tab of the sidebar: the latest notifications as a list. */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Notification } from "../../lib/notifications.api";
import { useUi } from "../../stores/ui";
import { LocationProbe } from "../../test/LocationProbe";

const mutate = vi.fn();
let listState: { isPending: boolean; isError: boolean; isSuccess: boolean; data?: Notification[] };
vi.mock("./useNotifications", () => ({
  useNotificationList: () => listState,
  useMarkRead: () => ({ mutate }),
}));

import { InboxPanel } from "./InboxPanel";

const note = (id: number, read: boolean): Notification => ({
  id,
  kind: "mention",
  doc_id: `d${id}`,
  doc_title: `Page ${id}`,
  target_kind: "comment",
  target_id: "c1",
  actor_display_name: "Tim",
  data: {},
  created_at: "2026-12-17T09:00:00Z",
  read,
});

function renderPanel() {
  render(
    <MemoryRouter initialEntries={["/doc/start"]}>
      <InboxPanel />
      <LocationProbe />
    </MemoryRouter>,
  );
}

beforeEach(() => {
  mutate.mockReset();
  listState = { isPending: false, isError: false, isSuccess: true, data: [note(1, false), note(2, true)] };
  useUi.setState({ navTab: "inbox" });
});
afterEach(cleanup);

describe("InboxPanel", () => {
  it("lists notifications with unread ones marked", () => {
    renderPanel();
    const rows = screen.getAllByTestId("notification-row");
    expect(rows.map((r) => r.getAttribute("data-read"))).toEqual(["false", "true"]);
  });

  it("opening a row marks it read, goes to the page and shows the tree again", () => {
    renderPanel();
    fireEvent.click(screen.getAllByTestId("notification-row")[0]!);
    expect(mutate).toHaveBeenCalledWith([1]);
    expect(screen.getByTestId("location")).toHaveTextContent("/doc/d1");
    expect(useUi.getState().navTab).toBe("pages");
  });

  it("says so when there is nothing", () => {
    listState = { isPending: false, isError: false, isSuccess: true, data: [] };
    renderPanel();
    expect(screen.getByText("Nothing here yet.")).toBeTruthy();
  });

  it("says so when loading fails", () => {
    listState = { isPending: false, isError: true, isSuccess: false };
    renderPanel();
    expect(screen.getByText("Couldn't load your notifications.")).toBeTruthy();
  });

  it("Open inbox goes to the inbox page", () => {
    renderPanel();
    fireEvent.click(screen.getByTestId("notifications-open-inbox"));
    expect(screen.getByTestId("location")).toHaveTextContent("/notifications");
  });
});
