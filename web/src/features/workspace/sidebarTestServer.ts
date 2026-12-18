import { vi } from "vitest";

export type Role = "owner" | "editor" | "viewer";

function json(body: unknown, status = 200) {
  return Promise.resolve(
    new Response(status === 204 ? null : JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
  );
}

/** The calls the sidebar makes, for a user with `role` and `unread` unread notifications. */
export function sidebarServer(role: Role, unread = 0) {
  return vi.fn((url: string) => {
    if (url === "/auth/session") {
      return json({ user_id: "u1", email: "marco@example.test", display_name: "Marco", workspace_id: "w1", role });
    }
    if (url === "/api/workspace") return json({ id: "w1", slug: "default", name: "W", role, archive_retention_days: 14 });
    if (url === "/api/notifications/unread_count") return json({ count: unread, capped: false });
    if (url.startsWith("/api/notifications")) return json({ items: [], next_cursor: null });
    if (url.startsWith("/api/workspace/tasks")) return json([]);
    if (url === "/api/whats-new") return json({ version: "0.12.1", commit: "abc", released_on: null, dev: false, last_seen_version: "0.12.1", unseen: [] });
    if (url === "/api/docs") return json([]);
    return json({ error: { code: "not_found", message: url, details: {} } }, 404);
  });
}
