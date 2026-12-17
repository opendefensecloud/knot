/**
 * The sidebar's Inbox tab: the most recent notifications, newest first (the
 * server orders by id DESC; nothing here re-sorts by read state). Opening
 * one marks it read, goes to its page and switches the sidebar back to
 * Pages, so the tree shows where you landed. "Open inbox" goes to the full
 * page.
 */
import { useNavigate } from "react-router-dom";

import type { Notification } from "../../lib/notifications.api";
import { useUi } from "../../stores/ui";
import { notificationText, targetPath } from "./notificationTarget";
import { useMarkRead, useNotificationList } from "./useNotifications";

/** How many notifications the tab lists before "Open inbox". */
const INBOX_PANEL_LIMIT = 20;

export function InboxPanel() {
  const list = useNotificationList("all");
  const markRead = useMarkRead();
  const setNavTab = useUi((s) => s.setNavTab);
  const nav = useNavigate();

  function open(n: Notification) {
    if (!n.read) markRead.mutate([n.id]);
    const path = targetPath(n);
    if (!path) return;
    setNavTab("pages");
    void nav(path);
  }

  const items = (list.data ?? []).slice(0, INBOX_PANEL_LIMIT);

  return (
    <div data-testid="notifications-dropdown" className="py-1">
      {list.isPending && <p className="px-4 py-2 text-[12px] text-fg-muted m-0">Loading…</p>}
      {list.isError && <p className="px-4 py-2 text-[12px] text-destructive m-0">Couldn't load your notifications.</p>}
      {list.isSuccess && items.length === 0 && (
        <p className="px-4 py-2 text-[12px] text-fg-muted m-0">Nothing here yet.</p>
      )}
      <ul className="m-0 p-0 list-none">
        {items.map((n) => {
          const { actor, label } = notificationText(n);
          return (
            <li key={n.id}>
              <button
                type="button"
                data-testid="notification-row"
                data-kind={n.kind}
                data-read={n.read ? "true" : "false"}
                onClick={() => open(n)}
                className="w-[calc(100%-1rem)] mx-2 text-left px-2 py-1.5 rounded text-[13px] text-fg hover:bg-muted transition-colors ease-swift duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                <span className="flex items-start gap-2">
                  <span
                    aria-hidden
                    className={`mt-1.5 h-2 w-2 shrink-0 rounded-full ${n.read ? "bg-transparent" : "bg-accent"}`}
                  />
                  <span className="min-w-0">
                    {!n.read && <span className="sr-only">Unread: </span>}
                    {actor && <strong className="font-semibold">{actor}</strong>}
                    {actor ? " " : ""}
                    {label}
                    {n.doc_title ? <span className="block text-[12px] text-fg-muted truncate">{n.doc_title}</span> : null}
                  </span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
      <button
        type="button"
        data-testid="notifications-open-inbox"
        onClick={() => void nav("/notifications")}
        className="mx-2 mt-1 px-2 py-1.5 rounded text-[12px] text-fg-muted hover:text-fg hover:bg-muted transition-colors ease-swift duration-150"
      >
        Open inbox
      </button>
    </div>
  );
}
