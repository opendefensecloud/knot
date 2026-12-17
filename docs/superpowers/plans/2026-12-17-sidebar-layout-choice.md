# Sidebar Layout Choice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each user picks Classic (default, the sidebar from `main`) or Tabs (#131) for their own account; a one-time card offers Tabs.

**Architecture:** One nullable column `users.sidebar_layout`, read through the existing session response and written by one session-only route. The web reads it from the `["session"]` query; `DocTree` keeps the shared tree and renders either the restored classic header/nav/version or the #131 header/tabs/footer around it.

**Tech Stack:** Rust (axum, sqlx/Postgres), React 19 + TypeScript, TanStack Query, Zustand, Vitest, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-17-sidebar-layout-choice-design.md`

## Global Constraints

- Branch `feat/sidebar-tabs` (PR #131); never merge.
- Allowed values exactly `'classic'`, `'tabs'`; NULL = not chosen yet; no API path back to NULL.
- Route: `PUT /api/me/sidebar-layout`, body `{"layout": "classic" | "tabs"}` → 204; bad value → 400 code `validation.sidebar_layout`; no session → 401 `auth.session_required`.
- Route in `SESSION_ONLY` **and** in `SUBTREE_DENIED` (the classification test requires every `/api` route in one of the subtree lists).
- Effective web layout: `sidebar_layout === "tabs"` → Tabs; anything else (null, loading, error, missing field) → Classic.
- Card copy: title "A new sidebar"; body "Pages, Inbox and Tasks as tabs, the rarely used pages in a footer. You can switch back any time in Settings."; buttons "Try it" (primary), "No thanks". No ✕.
- Error toast: "Couldn't change the sidebar."
- Classic code is restored from `origin/main` (`dc2f2e8`), not rewritten.
- Rust checks: `RUSTFLAGS="-D warnings -A deprecated"`, `CARGO_TARGET_DIR=/Users/marco/Projekte/knot/knot/target`.

## Review Focus

1. A bot/API-key session: the card must never show for `auth_kind === "bot"` — test in Task 5.
2. Release day: What's New and the layout card both due → only What's New shows, the layout card follows after dismissing it without reload — test in Task 5.
3. Optimistic switch fails (500/403): layout falls back to the previous one and a toast shows — test in Task 4.
4. Older session payload without `sidebar_layout` (fixtures, older server) still parses and renders Classic — test in Task 4.
5. Phone with the drawer open: card hidden, like What's New — test in Task 5.

---

### Task 1: Storage — column and setter

**Files:**
- Create: `migrations/20261217120000_user_sidebar_layout.sql`
- Modify: `crates/knot-storage/src/user_store.rs` (`User`, `UserRow`, `SELECT_USER_COLS`, `user_from_row`, trait + `PgUserStore`)
- Test: `crates/knot-storage/tests/users.rs`

**Interfaces:**
- Produces: `User.sidebar_layout: Option<String>`; `UserStore::set_sidebar_layout(&self, id: Uuid, layout: &str) -> Result<bool, UserStoreError>` (true = a row was updated).

- [ ] **Step 1: Write the failing test** `sidebar_layout_starts_null_and_is_settable` in `users.rs` (style of `last_seen_version_starts_null_and_is_compare_and_set`): new user → `find_by_id(..).sidebar_layout == None`; `set_sidebar_layout(id, "tabs")` → `true`, then `Some("tabs")`; `set_sidebar_layout(id, "bogus")` → `Err(_)` and value still `Some("tabs")`; unknown id → `Ok(false)`.
- [ ] **Step 2: Run** `cargo nextest run -p knot-storage --test users sidebar_layout` — Expected: compile error (no field / no method).
- [ ] **Step 3: Implement.** Migration: `ALTER TABLE users ADD COLUMN sidebar_layout text NULL CONSTRAINT users_sidebar_layout_check CHECK (sidebar_layout IN ('classic', 'tabs'));`. Append `sidebar_layout` to `SELECT_USER_COLS` and the `UserRow` tuple; `set_sidebar_layout` = `UPDATE users SET sidebar_layout = $2 WHERE id = $1`, returns `rows_affected() == 1`.
- [ ] **Step 4: Run** the test again, then `cargo nextest run -p knot-storage` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(storage): per-user sidebar layout column`.

### Task 2: Server — session field and PUT route

**Files:**
- Create: `crates/knot-server/src/routes/api/me_sidebar_layout.rs`
- Modify: `crates/knot-server/src/routes/api/mod.rs` (mod + merge), `crates/knot-server/src/routes/auth/local.rs` (`SessionResponse.sidebar_layout: Option<String>`), `crates/knot-server/src/auth/scope.rs` (`SESSION_ONLY` entry `(Method::PUT, "/api/me/sidebar-layout")`, `SUBTREE_DENIED` entry, length assert 11 → 12)
- Test: `crates/knot-server/tests/sidebar_layout_integration.rs` (fixture copied from `whats_new_integration.rs`; key minting from `favorites_integration.rs::mint_key`)

**Interfaces:**
- Consumes: Task 1 `User.sidebar_layout`, `set_sidebar_layout`.
- Produces: `GET /auth/session` → `"sidebar_layout": null | "classic" | "tabs"`; `PUT /api/me/sidebar-layout`.

- [ ] **Step 1: Write the failing tests**
  - `a_new_user_has_no_layout_yet`: session JSON `sidebar_layout` is `null`.
  - `put_tabs_is_returned_by_the_session`: PUT `{"layout":"tabs"}` with cookie + `x-csrf-token` → 204; session → `"tabs"`.
  - `a_bogus_layout_is_rejected_and_nothing_stored`: `{"layout":"bogus"}` → 400, code `validation.sidebar_layout`; session still `null`.
  - `without_a_session_it_is_401`: no cookie → 401.
  - `an_api_key_is_refused`: key with `["read","update"]` via Bearer → 403 (whatever `SESSION_ONLY` returns; assert status is not 2xx and session still `null`).
  - `only_the_callers_own_row_changes`: second user Bob; Alice PUTs `{"layout":"tabs","user_id":"<bob>"}` → 204; Bob's `find_by_id` still `None`, Alice's `Some("tabs")`.
- [ ] **Step 2: Run** `cargo nextest run -p knot-server --test sidebar_layout_integration` — Expected: session tests fail on missing field, PUT tests 404/405.
- [ ] **Step 3: Implement** handler `put_sidebar_layout`: `AuthContext` from extensions else 401; parse body as `{ layout: String }` (unknown fields ignored); value not in `["classic","tabs"]` → 400 `validation.sidebar_layout`; call store with `ctx.user_id`; 204. Store error → 500 `internal` (log, no message). Add `sidebar_layout: user.sidebar_layout` to `SessionResponse`.
- [ ] **Step 4: Run** the new tests, `cargo nextest run -p knot-server --lib auth::scope`, `cargo clippy --all-targets`, `cargo fmt --check` — Expected: PASS / clean.
- [ ] **Step 5: Commit** `feat(server): per-user sidebar layout in the session, PUT /api/me/sidebar-layout`.

### Task 3: Web — restore the classic sidebar pieces

**Files:**
- Create (from `git show origin/main:<path>`, content unchanged except the component/export name and imports):
  - `web/src/features/workspace/ClassicSidebarHeader.tsx` ← `web/src/features/workspace/WorkspaceHeader.tsx` (export `ClassicSidebarHeader`)
  - `web/src/features/notifications/NotificationDropdown.tsx` ← same path
  - `web/src/features/about/SidebarVersion.tsx` ← same path
  - `web/src/features/about/SidebarVersion.test.tsx` ← same path
- Test: the restored `SidebarVersion.test.tsx`; DocTree tests in Task 4.

**Interfaces:**
- Produces: `ClassicSidebarHeader(): JSX.Element`, `SidebarVersion(): JSX.Element` — exactly main's behaviour and test ids (`sidebar-inbox`, `sidebar-tasks`, `sidebar-templates`, `sidebar-archive`, `sidebar-members`, `sidebar-settings`, `sidebar-version`, `sidebar-search`).

- [ ] **Step 1: Restore the files** with `git show origin/main:… > …`; rename only the header export.
- [ ] **Step 2: Run** `pnpm -C web vitest run src/features/about/SidebarVersion.test.tsx` and `pnpm -C web tsc --noEmit` — Expected: PASS (refactor-style task: main's test is the spec).
- [ ] **Step 3: Commit** `refactor(web): bring back the classic sidebar header, inbox dropdown and version link`.

### Task 4: Web — layout from the session, DocTree switch

**Files:**
- Modify: `web/src/auth/session.api.ts` (`SessionSchema` gains `sidebar_layout: v.fallback(v.nullable(v.picklist(["classic","tabs"])), null)`), `web/src/features/docs/DocTree.tsx`
- Create: `web/src/features/workspace/useSidebarLayout.ts`, `web/src/features/workspace/useSidebarLayout.test.tsx`
- Revert to `origin/main`: `web/src/features/docs/DocTree.dnd.test.tsx`, `DocTree.favorites.test.tsx`, `DocTree.keyboard.test.tsx`, `DuplicateDialog.test.tsx` (they pin Classic again)
- Modify: `web/src/features/workspace/sidebarTestServer.ts` / Tabs tests so the session they serve says `sidebar_layout: "tabs"` where they render `DocTree`

**Interfaces:**
- Consumes: Task 2 session field; Task 3 components.
- Produces: `useSidebarLayout(): { layout: "classic" | "tabs"; chosen: boolean; setLayout(l: "classic" | "tabs"): void }` — `chosen` false while the session says null; `setLayout` PUTs `/api/me/sidebar-layout`, patches `["session"]` optimistically, on error restores the previous session data, invalidates `["session"]` and `notify("Couldn't change the sidebar.")`. Also `sidebarLayoutApi.set(layout)` in the same file.

- [ ] **Step 1: Write the failing tests**
  - `useSidebarLayout.test.tsx`: session without the field → `layout "classic"`, `chosen false`; session `"tabs"` → `"tabs"`, `chosen true`; `setLayout("tabs")` sends `PUT /api/me/sidebar-layout` body `{"layout":"tabs"}` and `layout` is `"tabs"` before the response; server answers 500 → `layout` back to `"classic"` and the toast text "Couldn't change the sidebar." is in the store.
  - In a DocTree test (new file `DocTree.layout.test.tsx`): default session → `sidebar-version` present, no `role="tablist"`, `sidebar-inbox` click opens the dropdown; session `"tabs"` → `role="tablist"` present, `sidebar-version` is the footer link.
- [ ] **Step 2: Run** `pnpm -C web vitest run src/features/workspace/useSidebarLayout.test.tsx src/features/docs/DocTree.layout.test.tsx` — Expected: FAIL (module missing / tablist rendered for default session).
- [ ] **Step 3: Implement.** In `DocTree`, extract the shared tree block (favorites, Documents header, list, DndContext) into a local `treeBody` element; Classic = `<ClassicSidebarHeader />` + `treeBody` with main's Documents-header `new-doc` button + `<SidebarVersion />`; Tabs = #131's `WorkspaceHeader onNewDoc` + `SidebarTabs pages={treeBody}` + `SidebarFooter`. `tree-live`, dialogs and `NewDocPicker` stay outside both. The `new-doc` button in the Documents header renders only for Classic.
- [ ] **Step 4: Run** the new tests, then reverted DocTree tests, then `pnpm -C web vitest run`, `pnpm -C web tsc --noEmit`, `pnpm -C web eslint . --max-warnings 0` — Expected: all PASS.
- [ ] **Step 5: Commit** `feat(web): sidebar layout from the account, classic by default`.

### Task 5: Web — hint card and Settings choice

**Files:**
- Create: `web/src/features/workspace/SidebarLayoutCard.tsx`, `SidebarLayoutCard.test.tsx`, `SidebarLayoutPicker.tsx`, `SidebarLayoutPicker.test.tsx`
- Modify: `web/src/components/AppShell.tsx` (mount card after `<WhatsNewCard />`), `web/src/features/workspace/SettingsPage.tsx` (picker under `<SkinPicker />`, separated like Document width), `web/src/features/about/WhatsNewCard.tsx` (export `useWhatsNewCardVisible(): boolean` holding its existing show condition, reused by the card)

**Interfaces:**
- Consumes: Task 4 `useSidebarLayout`.
- Produces: `SidebarLayoutCard()`, `SidebarLayoutPicker()` (radio group, name "Sidebar", options "Classic" / "Tabs", test ids `sidebar-layout-classic`, `sidebar-layout-tabs`; card test ids `sidebar-layout-card`, `sidebar-layout-try`, `sidebar-layout-no`).

- [ ] **Step 1: Write the failing tests**
  - Card: session `null` → card with exact title/body/buttons from Global Constraints, no close button; "Try it" → PUT `tabs` and card gone; "No thanks" → PUT `classic` and card gone; session `"classic"` → no card; `auth_kind "bot"` → no card; mobile + `sidebarOpen` → no card; What's New unseen → no card, after its dismiss (unseen emptied in the `["whats-new"]` cache) → card appears.
  - Picker: session `null` → "Classic" checked (that is what renders); clicking "Tabs" → PUT `tabs`, "Tabs" checked, and the card (if mounted) is gone because the choice is made.
- [ ] **Step 2: Run** `pnpm -C web vitest run src/features/workspace/SidebarLayoutCard.test.tsx src/features/workspace/SidebarLayoutPicker.test.tsx` — Expected: FAIL (modules missing).
- [ ] **Step 3: Implement** both; card styled and positioned like `WhatsNewCard` (same wrapper classes, `aria-labelledby`).
- [ ] **Step 4: Run** new tests, `WhatsNewCard.test.tsx`, full vitest, tsc, eslint — Expected: PASS.
- [ ] **Step 5: Commit** `feat(web): one-time sidebar card and Settings choice`.

### Task 6: e2e, changelog, screenshots

**Files:**
- Create: `e2e/flows/sidebar-layout.spec.ts`
- Modify: `e2e/flows/sidebar-tabs.spec.ts` (each signed-in context first picks Tabs via Settings or the card), `CHANGELOG.md` (rewrite the #131 entry as opt-in), `docs/superpowers/specs/assets/sidebar-tabs/` (add `card-light.png`, `settings-sidebar-light.png`)

- [ ] **Step 1: Write** `sidebar-layout.spec.ts`: fresh setup user → Classic (`sidebar-version` visible, no tablist) and card visible (dev build has no What's New) → "Try it" → tablist; reload → tablist, no card; second browser context same user → tablist, no card; Settings → "Classic" → classic sidebar.
- [ ] **Step 2: Run** `pnpm -C e2e playwright test flows/sidebar-layout.spec.ts flows/sidebar-tabs.spec.ts flows/notifications.spec.ts flows/about.spec.ts flows/suggestions.spec.ts flows/mobile.spec.ts flows/sidebar-resize.spec.ts` (vite without `VITE_COLLAB_VIA_PROXY`) — Expected: PASS.
- [ ] **Step 3: Changelog** entry under `[Unreleased]`: "A new sidebar to try: … Classic stays the default; a card offers the new one once, and Settings → Appearance → Sidebar switches either way (#131)."
- [ ] **Step 4: Screenshots** with the helper in `.superpowers/screens/` (not committed).
- [ ] **Step 5: Commit** `test(e2e): sidebar layout choice` and `docs: changelog and screenshots for the sidebar layout choice`.
