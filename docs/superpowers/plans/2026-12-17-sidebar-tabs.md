# Sidebar with tabs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the stacked link list at the top of the sidebar with a header row, `Pages · Inbox · Tasks` tabs and a footer, so the page tree starts high.

**Architecture:** `DocTree` stays the sidebar's root and keeps owning the tree, its drag and drop and the New document picker. Its top (`WorkspaceHeader`) becomes a header row; a new `SidebarTabs` wraps the existing Favorites/Documents/Shared block as the Pages panel and adds Inbox and Tasks panels built on the existing query hooks; `SidebarVersion` becomes `SidebarFooter`. The active tab lives in the `useUi` store, persisted like the sidebar width.

**Tech Stack:** React 19, TypeScript, Zustand (`useUi`), TanStack Query, Tailwind, lucide-react, Vitest + Testing Library, Playwright e2e.

**Spec:** `docs/superpowers/specs/2026-12-17-sidebar-tabs-design.md`

## Global Constraints

- Labels in English: tabs `Pages`, `Inbox`, `Tasks`; links `Open inbox`, `All tasks`.
- Style "1 · Klar": flat, thin borders, active tab = accent underline, no dark sidebar; only existing tokens (`bg-bg`, `text-fg`, `text-fg-muted`, `border-border`, `bg-muted`, `accent`).
- Keep test ids: `sidebar-search`, `sidebar-inbox`, `sidebar-tasks`, `sidebar-templates`, `sidebar-archive`, `sidebar-members`, `sidebar-settings`, `sidebar-version`, `new-doc`, `toggle-all`, `notification-row`, `notifications-open-inbox`, `inbox-badge`. `notifications-dropdown` moves to the Inbox panel.
- Icon-only buttons use `IconButton` (quick hint via `data-tooltip`, #130) and an `aria-label`.
- Archive icon only for workspace role `owner` or `editor`; New page only for those too (as today).
- localStorage key for the tab: `knot.sidebarTab`.

## Review Focus

1. A viewer: no New page button, no Archive icon, tabs still work.
2. Inbox or Tasks request pending, failing or empty: a short line instead of an empty panel.
3. `knot.sidebarTab` holds garbage or localStorage throws: the sidebar opens on Pages.
4. Switching to Inbox and back keeps the tree's expanded rows (tree stays mounted, only hidden).
5. Narrowest sidebar (the resize minimum) and the phone drawer: tab labels don't wrap or overflow.

---

### Task 1: Tab state in the UI store

**Files:**
- Modify: `web/src/stores/ui.ts` (next to `readInitialSidebarWidth`, ~line 226, and the store fields ~line 440)
- Test: `web/src/stores/ui.sidebarTab.test.ts`

**Interfaces:**
- Produces: `export type SidebarTab = "pages" | "inbox" | "tasks"`; `export function readInitialSidebarTab(): SidebarTab`; store fields `sidebarTab: SidebarTab`, `setSidebarTab(tab: SidebarTab): void` (persists to `knot.sidebarTab`, ignores storage errors).

- [ ] **Step 1: Write the failing tests**
  - `it("starts on Pages when nothing is stored")` → `readInitialSidebarTab() === "pages"`.
  - `it("restores the stored tab")` → after `localStorage.setItem("knot.sidebarTab", "tasks")`, `"tasks"`.
  - `it("falls back to Pages for an unknown value")` → stored `"bogus"` → `"pages"`.
  - `it("persists a tab change")` → `useUi.getState().setSidebarTab("inbox")`; `localStorage.getItem("knot.sidebarTab") === "inbox"` and state is `"inbox"`.
- [ ] **Step 2: Run** `cd web && npx vitest run src/stores/ui.sidebarTab.test.ts` — expect FAIL (`readInitialSidebarTab` not exported).
- [ ] **Step 3: Implement** in `ui.ts`, following the `knot.sidebarWidth` read/write pattern (try/catch around storage).
- [ ] **Step 4: Run** the same command — expect PASS.
- [ ] **Step 5: Commit** `feat(web): remember the sidebar's active tab`

### Task 2: Inbox panel

**Files:**
- Create: `web/src/features/notifications/InboxPanel.tsx`
- Delete: `web/src/features/notifications/NotificationDropdown.tsx`
- Test: `web/src/features/notifications/InboxPanel.test.tsx`

**Interfaces:**
- Consumes: `useNotificationList("all")`, `useMarkRead()` (`useNotifications.ts`), `notificationText`, `targetPath` (`notificationTarget.ts`), `useUi().setSidebarTab`.
- Produces: `export function InboxPanel(): JSX.Element` — root `data-testid="notifications-dropdown"`, a plain list (no `role="menu"`), rows are buttons `data-testid="notification-row"` with `data-read`, last 20 items, then button `notifications-open-inbox` → `/notifications`.

- [ ] **Step 1: Write the failing tests** (mock `useNotifications` like `NotificationsPage` tests do; render in `MemoryRouter`):
  - `it("lists notifications with unread ones marked")` → two rows, `data-read` `"false"`/`"true"`.
  - `it("opening a row marks it read, goes to the page and shows the tree again")` → click → `markRead.mutate([id])` called, location is `targetPath(n)`, `useUi.getState().sidebarTab === "pages"`.
  - `it("says so when there is nothing")` → text `Nothing here yet.`
  - `it("says so when loading fails")` → text `Couldn't load your notifications.`
  - `it("Open inbox goes to the inbox page")` → location `/notifications`.
- [ ] **Step 2: Run** `npx vitest run src/features/notifications/InboxPanel.test.tsx` — expect FAIL (module missing).
- [ ] **Step 3: Implement** by moving `NotificationDropdown`'s body into an in-flow panel (no absolute positioning, no `onClose`); on open call `setSidebarTab("pages")` before navigating.
- [ ] **Step 4: Run** — expect PASS.
- [ ] **Step 5: Commit** `feat(web): inbox as a sidebar panel`

### Task 3: Tasks panel

**Files:**
- Create: `web/src/features/tasks/useTasks.ts` (extract from `TasksPage.tsx:70-100`)
- Create: `web/src/features/tasks/TasksPanel.tsx`
- Modify: `web/src/features/tasks/TasksPage.tsx` (use the hooks)
- Test: `web/src/features/tasks/TasksPanel.test.tsx`

**Interfaces:**
- Produces: `useTaskList(includeCompleted: boolean)` (same query key `["tasks", { includeCompleted }]`), `useToggleTask(includeCompleted: boolean)` (same optimistic update and error toast as today); `export function TasksPanel(): JSX.Element` — open tasks only, max 15, each row: checkbox (`aria-label` = task text), task text as link to `/doc/{doc_id}`, page title and due chip below; then link `All tasks` → `/tasks`.

- [ ] **Step 1: Write the failing tests** (mock `tasksApi`):
  - `it("lists open tasks with their page")` → task text and `doc_title` visible.
  - `it("ticking a task checks it off")` → click checkbox → `tasksApi.setChecked(doc_id, item_index, true)`.
  - `it("opening a task goes to its page and shows the tree again")` → location `/doc/{doc_id}`, `sidebarTab === "pages"`.
  - `it("says so when nothing is open")` → text `No open tasks.`
  - `it("All tasks goes to the tasks page")` → location `/tasks`.
- [ ] **Step 2: Run** `npx vitest run src/features/tasks` — expect the new file to FAIL, existing TasksPage tests PASS.
- [ ] **Step 3: Implement** the hooks (move, don't change behavior), then the panel.
- [ ] **Step 4: Run** `npx vitest run src/features/tasks` — expect all PASS.
- [ ] **Step 5: Commit** `feat(web): tasks as a sidebar panel`

### Task 4: Header, tabs and footer in the sidebar

**Files:**
- Modify: `web/src/features/workspace/WorkspaceHeader.tsx` (becomes the header row)
- Create: `web/src/features/workspace/SidebarTabs.tsx`
- Create: `web/src/features/workspace/SidebarFooter.tsx` (absorbs `about/SidebarVersion.tsx`, which is deleted)
- Modify: `web/src/features/docs/DocTree.tsx:452-500` and `~595` (wire header/tabs/footer; `new-doc` moves to the header)
- Test: `web/src/features/workspace/SidebarTabs.test.tsx`, `web/src/features/workspace/SidebarFooter.test.tsx`, existing `DocTree` tests

**Interfaces:**
- Consumes: Task 1 store fields, `InboxPanel`, `TasksPanel`, `useUnreadCount`, `formatBadge`, `useSession`, `useWhatsNew`.
- Produces: `WorkspaceHeader({ onNewDoc }: { onNewDoc?: () => void })` — mark + "knot", `IconButton` Search (`sidebar-search`, label `Search (⌘K)`), `IconButton` New page (`new-doc`, label `New page`, rendered only when `onNewDoc`). `SidebarTabs({ pages }: { pages: ReactNode })` — `role="tablist"` with tabs `sidebar-pages`, `sidebar-inbox`, `sidebar-tasks`; Inbox tab shows a dot when unread and has accessible name `Inbox, {badge} unread`; `inbox-badge` stays as the dot's test id. Pages panel always mounted (`hidden` when inactive); Inbox/Tasks panels mounted only when active. `SidebarFooter()` — avatar, display name, `sidebar-version` link, `IconButton`s `sidebar-templates`, `sidebar-archive` (owner/editor), `sidebar-members`, `sidebar-settings`.

- [ ] **Step 1: Write the failing tests**
  - SidebarTabs: `it("shows the pages panel first")`; `it("switches panels from the tabs")` (click `sidebar-inbox` → `notifications-dropdown` visible, pages panel `hidden`); `it("moves between tabs with the arrow keys")` (ArrowRight from Pages focuses and selects Inbox); `it("keeps the pages panel mounted while another tab shows")` (a child of `pages` still in the DOM); `it("marks unread notifications on the Inbox tab")` (`inbox-badge` present, accessible name contains `3 unread`).
  - SidebarFooter: `it("offers templates, members and settings to everyone")`; `it("offers the archive to owners and editors only")` (viewer → no `sidebar-archive`); `it("links the version to About")`.
  - DocTree (existing tests): `new-doc` still opens the New document picker; for a viewer `new-doc` absent.
- [ ] **Step 2: Run** `npx vitest run src/features/workspace src/features/docs` — expect the new tests to FAIL.
- [ ] **Step 3: Implement** the three components, then wire `DocTree`: header (with `onNewDoc` when `canEdit`), `SidebarTabs` whose `pages` is the existing Favorites + Documents (keep `toggle-all`, drop `new-doc` there) + list + live region, footer last. Style per Global Constraints; tabs: `h-9`, underline `border-b-2 border-accent` on the active one, `text-fg-muted` otherwise.
- [ ] **Step 4: Run** `npx vitest run` (whole web suite) — expect PASS; fix tests that looked for the old link list.
- [ ] **Step 5: Commit** `feat(web): sidebar with header, Pages/Inbox/Tasks tabs and footer`

### Task 5: End-to-end flows

**Files:**
- Modify: `e2e/flows/notifications.spec.ts`, `e2e/flows/suggestions.spec.ts`, `e2e/flows/archive.spec.ts`, `e2e/flows/mobile.spec.ts` (only where they assume the dropdown or link list)
- Create: `e2e/flows/sidebar-tabs.spec.ts`

- [ ] **Step 1: Write** `sidebar-tabs.spec.ts`: open Inbox tab, open a notification → page opens and the tree shows with the page selected; reload → last tab restored; at the narrowest sidebar width the three tab labels sit on one line (each tab's bounding box height ≤ 40px).
- [ ] **Step 2: Run** the e2e suite locally per `e2e/README` (Postgres via `make compose.up`) — expect the new spec and the four touched specs to PASS.
- [ ] **Step 3: Commit** `test(e2e): sidebar tabs`

### Task 6: Screenshots, changelog, PR

**Files:**
- Create: `docs/superpowers/specs/assets/sidebar-tabs/*.png`
- Modify: `CHANGELOG.md` (Unreleased → Changed)

- [ ] **Step 1:** With the local app running and seeded with a small tree, notifications and tasks, take Playwright screenshots at 1440×900: `pages-light.png`, `inbox-light.png`, `tasks-light.png`, `pages-paper.png`, and the phone drawer at 390×844 `mobile-light.png`. Include a "before" shot from `origin/main`: `before-light.png`.
- [ ] **Step 2:** Changelog entry under Unreleased → Changed.
- [ ] **Step 3:** Full checks (`vitest`, `tsc --noEmit`, `eslint --max-warnings 0`), `code-reviewer`, `sicherheits-review`.
- [ ] **Step 4:** Commit, push to the fork, `gh pr create` against `opendefensecloud/knot` with the screenshots embedded (raw links to the fork branch) and a note for Christian H.
