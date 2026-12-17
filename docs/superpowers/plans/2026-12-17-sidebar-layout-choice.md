# Sidebar Layout Choice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each person picks Classic (the sidebar on `main`) or Tabs (#131), stored on their account; Classic is the default and a one-time hint card offers Tabs.

**Architecture:** One nullable column `users.sidebar_layout`, delivered in the session response and written by a session-only `PUT /api/me/sidebar-layout`. The web reads it from the `["session"]` query; `DocTree` renders the Classic header/nav (restored byte-identical from `main`) or the Tabs header/tabs/footer around one shared tree body. A hint card and a Settings radio both write the choice.

**Tech Stack:** Rust (axum, sqlx, Postgres), React 19 + TS, TanStack Query, Zustand, valibot, vitest, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-17-sidebar-layout-choice-design.md`

## Global Constraints

- Branch `feat/sidebar-tabs` (PR #131). `main` below means `dc2f2e8` (origin/main); the local `main` ref is stale, never diff against it.
- Allowed values exactly `'classic'`, `'tabs'`; NULL = not chosen. No API path back to NULL.
- Route `PUT /api/me/sidebar-layout`, body `{"layout": "classic" | "tabs"}`, success `204`, any bad body/value `400` with code `validation.sidebar_layout`, no session `401 auth.session_required`.
- API keys refused: row `(Method::PUT, "/api/me/sidebar-layout")` in `SESSION_ONLY` and the path in `SUBTREE_DENIED` (every `/api` route must be in `SUBTREE_DENIED` or `SUBTREE_OK`; a test enforces it).
- User id only from `AuthContext`; unknown body fields ignored.
- Copy (English): card title "A new sidebar"; body "Pages, Inbox and Tasks as tabs, the rarely used pages in a footer. You can switch back any time in Settings."; buttons "Try it" (primary), "No thanks"; no close X. Error toast "Couldn't change the sidebar.". Settings group label "Sidebar", options "Classic" / "Tabs".
- Classic files come back **byte-identical** from `main`: `web/src/features/workspace/WorkspaceHeader.tsx`, `web/src/features/notifications/NotificationDropdown.tsx`, `web/src/features/about/SidebarVersion.tsx`, `web/src/features/about/SidebarVersion.test.tsx`. The #131 header moves to `TabsSidebarHeader.tsx`.
- Marco's rule: each task's red tests are shown to Marco (failing for the right reason, in plain words) and his OK is awaited before implementing. Rust builds with `CARGO_TARGET_DIR=/Users/marco/Projekte/knot/knot/target RUSTFLAGS="-D warnings -A deprecated"`. All shell checks with `set -o pipefail`.
- Before any commit is pushed: tests + linters green → `code-reviewer` agent → `sicherheits-review` (thorough: new endpoint + migration).

## Review Focus

1. **The hint card covers something e2e or a person clicks** (fixed, bottom-left of the content column, for every user on first open): existing specs (`notifications`, `suggestions`, `sidebar-resize`, mobile) must still pass with a NULL user → Task 4 runs them.
2. **Session JSON without `sidebar_layout`** (old fixtures, a stale tab against a new server): must render Classic and **no** card → Task 2 test `session without the field means classic and no hint`.
3. **Optimistic switch fails** (500 / network): layout snaps back, toast shows, card returns if it was a first answer → Task 3 test `a failed save rolls back and says so`.
4. **Both cards due at once** (release day): layout card waits until What's New is gone, then appears without reload → Task 3 test `waits for the What's New card`.
5. **Malformed PUT bodies** (no JSON, `{}`, `{"layout": 1}`, `{"layout":"Tabs"}`): 400, nothing stored, never 422/500 → Task 1 test `bad_values_are_400_and_store_nothing`.

---

### Task 1: Server — column, store, session field, PUT route

**Files:**
- Create: `migrations/20261217120000_user_sidebar_layout.sql`
- Modify: `crates/knot-storage/src/user_store.rs` (`User`, `UserRow`, `user_from_row`, `SELECT_USER_COLS`, trait + `PgUserStore`)
- Modify: `crates/knot-storage/tests/users.rs`
- Create: `crates/knot-server/src/routes/api/me.rs`; Modify: `crates/knot-server/src/routes/api/mod.rs` (merge `me::router()`)
- Modify: `crates/knot-server/src/routes/auth/local.rs` (`SessionResponse`)
- Modify: `crates/knot-server/src/auth/scope.rs` (`SESSION_ONLY`, `SUBTREE_DENIED`)
- Modify: `crates/knot-server/tests/api_keys_integration.rs` (wrapper `UserStore` impl ~l.1130: delegate the new method)
- Create: `crates/knot-server/tests/sidebar_layout_integration.rs` (fixture copied from `whats_new_integration.rs`)

**Interfaces:**
- Produces: `User.sidebar_layout: Option<String>`; `UserStore::set_sidebar_layout(&self, id: Uuid, layout: &str) -> Result<bool, UserStoreError>` (true = row updated); session JSON field `sidebar_layout: null | "classic" | "tabs"`; route as in Global Constraints.

- [ ] **Step 1: Write failing tests**

`crates/knot-storage/tests/users.rs`:
- `sidebar_layout_starts_null_and_round_trips`: new local user → `find_by_id(..).sidebar_layout == None`; `set_sidebar_layout(id, "tabs") == true` → `Some("tabs")`; then `"classic"` → `Some("classic")`; unknown id → `false`.
- `sidebar_layout_rejects_values_outside_the_check`: `set_sidebar_layout(id, "bogus")` is `Err`, value stays `None`.

`crates/knot-server/tests/sidebar_layout_integration.rs`:
- `session_reports_null_for_a_new_user`: `GET /auth/session` → `body["sidebar_layout"] == Value::Null`.
- `put_tabs_then_session_says_tabs`: PUT `{"layout":"tabs"}` with cookie + `X-CSRF-Token` → 204; session → `"tabs"`; PUT `classic` → session `"classic"`.
- `bad_values_are_400_and_store_nothing`: bodies `"not json"`, `{}`, `{"layout":1}`, `{"layout":"Tabs"}`, `{"layout":null}`, `{"layout":"bogus"}` → each 400, `error.code == "validation.sidebar_layout"`; session still `null`.
- `put_without_a_session_is_401`: no cookie → 401.
- `put_without_csrf_is_refused`: cookie but no CSRF header → 403 (whatever code the csrf layer uses; assert not 204 and session still `null`).
- `body_user_id_is_ignored`: second user Bob; Alice PUTs `{"layout":"tabs","user_id":"<bob id>"}` → 204; Alice `tabs`, Bob `null` (read via `users.find_by_id`).
- `api_keys_are_refused`: owner mints an unscoped key with all scopes (helper pattern from `api_keys_integration.rs::matrix_key`) → `PUT` with `Authorization: Bearer` → 403 `api_key.session_required`; session still `null`.

- [ ] **Step 2: Run, verify they fail**

Run: `cargo test -p knot-storage --test users sidebar_layout; cargo test -p knot-server --test sidebar_layout_integration`
Expected: compile errors for missing `sidebar_layout` / `set_sidebar_layout` (storage), and route 404/405 + missing field (server). **Show Marco, wait for OK.**

- [ ] **Step 3: Migration**

```sql
-- user_sidebar_layout
-- Created 2026-12-17
--
-- The sidebar layout a person picked. NULL = not chosen yet: the web shows
-- the classic sidebar and offers the new one once. No backfill, so everyone
-- gets that offer.
ALTER TABLE users ADD COLUMN sidebar_layout text NULL
    CONSTRAINT users_sidebar_layout_known CHECK (sidebar_layout IN ('classic', 'tabs'));
```

- [ ] **Step 4: Storage** — add the column to `SELECT_USER_COLS`, `UserRow`, `user_from_row`; `set_sidebar_layout` = `UPDATE users SET sidebar_layout = $2 WHERE id = $1`, returns `rows_affected() == 1`. Delegate in the test wrapper in `api_keys_integration.rs`.

- [ ] **Step 5: Session + route** — `SessionResponse.sidebar_layout: Option<String>` from `user.sidebar_layout`. `me.rs`: handler takes `AuthContext` (401 `auth.session_required` if absent), reads the body as bytes, `serde_json::from_slice::<SetLayout { layout: String }>` (no `deny_unknown_fields`), checks `layout` ∈ {`classic`,`tabs`}, else 400 `validation.sidebar_layout`; store error → log + 500 `internal`. Add the scope rows with a one-line why ("a person's UI preference; no script needs it").

- [ ] **Step 6: Run, verify green**

Run: `cargo test -p knot-storage --test users && cargo test -p knot-server --test sidebar_layout_integration --test api_keys_integration --test whats_new_integration && cargo clippy --workspace --all-targets`
Expected: all pass (incl. `every_session_only_row_matches_a_real_route`, `every_subtree_denied_route_refuses_a_subtree_key`, the SUBTREE_OK coverage test); clippy clean.

- [ ] **Step 7: Commit** `feat(server): per-user sidebar layout on the session, PUT /api/me/sidebar-layout`

---

### Task 2: Web — Classic back as default, Tabs by choice

**Files:**
- Restore from `dc2f2e8` (byte-identical): `web/src/features/workspace/WorkspaceHeader.tsx`, `web/src/features/notifications/NotificationDropdown.tsx`, `web/src/features/about/SidebarVersion.tsx`, `web/src/features/about/SidebarVersion.test.tsx`
- Move: current #131 `WorkspaceHeader.tsx` → `web/src/features/workspace/TabsSidebarHeader.tsx` (export `TabsSidebarHeader`, same props `{ onNewDoc?: () => void }`)
- Restore from `dc2f2e8`: `web/src/features/docs/DocTree.dnd.test.tsx`, `DocTree.favorites.test.tsx`, `DocTree.keyboard.test.tsx`, `DuplicateDialog.test.tsx` (they pin Classic again)
- Modify: `web/src/auth/session.api.ts` (schema field)
- Create: `web/src/features/workspace/sidebarLayout.ts` (API call + hook)
- Modify: `web/src/features/docs/DocTree.tsx`
- Create: `web/src/features/docs/DocTree.layout.test.tsx`
- Modify: `web/src/features/workspace/sidebarTestServer.ts` (optional `layout` arg, default `null`; handle the PUT)

**Interfaces:**
- Produces: `type SidebarLayout = "classic" | "tabs"`; `Session.sidebar_layout: SidebarLayout | null` (valibot: `v.fallback(v.nullable(v.picklist(["classic","tabs"])), "classic")` — missing/invalid field = `"classic"`, i.e. no hint); `sidebarLayoutApi.set(layout: SidebarLayout): Promise<{ok: void} | {error: ApiError}>` → `apiFetch("/api/me/sidebar-layout", { method: "PUT", body: { layout } })`; `useSidebarLayout(): { layout: SidebarLayout; chosen: boolean; setLayout: (l: SidebarLayout) => void }` — `layout` is `"tabs"` only when the session says `"tabs"` (loading/error/null/classic → `"classic"`), `chosen` is `false` only for an explicit `null`; `setLayout` writes `["session"]` optimistically, PUTs, on failure restores the previous session data and calls `useUi.notify("error", "Couldn't change the sidebar.")`.

- [ ] **Step 1: Write failing tests** in `DocTree.layout.test.tsx` (render `DocTree` with providers as in `SidebarTabs.test.tsx`, fetch from `sidebarServer`):
- `classic is the default`: session `sidebar_layout: null` → `sidebar-version` present, no `role="tablist"`, clicking `sidebar-inbox` opens the dropdown (`role="menu"` or the dropdown's testid from `NotificationDropdown`), `new-doc` present for an editor.
- `tabs when chosen`: `"tabs"` → `role="tablist"` present, `sidebar-pages` tab exists, no `sidebar-version` inside the old nav (version sits in the footer).
- `session without the field means classic and no hint`: fixture without `sidebar_layout` → Classic; `useSidebarLayout().chosen === true` (assert via a tiny probe component).
- `setLayout switches at once and PUTs`: start `null`, call `setLayout("tabs")` from a probe → tablist appears before the fetch resolves; fetch saw `PUT /api/me/sidebar-layout` with body `{"layout":"tabs"}`.
- `a failed save rolls back and says so`: PUT answers 500 → back to Classic, toast text "Couldn't change the sidebar." in `useUi.getState().toasts`.

- [ ] **Step 2: Run, verify they fail**

Run: `cd web && pnpm vitest run src/features/docs/DocTree.layout.test.tsx`
Expected: fails on missing Classic (`sidebar-version` absent — the branch only has Tabs) and missing `sidebarLayout` module. **Show Marco, wait for OK.**

- [ ] **Step 3: Restore + move files** (`git show dc2f2e8:<path> > <path>` for the four Classic files and four tests; `git mv` the #131 header to `TabsSidebarHeader.tsx` *before* restoring `WorkspaceHeader.tsx`; fix its importers).

- [ ] **Step 4: Schema, API, hook** in `session.api.ts` and `sidebarLayout.ts` per Interfaces.

- [ ] **Step 5: DocTree** — build the shared tree body (`FavoritesSection` + Documents header + list + DnD) once as a JSX value. Classic: `<WorkspaceHeader />`, the body with `main`'s Documents header incl. the `new-doc` `IconButton` (`label="New document"`, `Plus`), then `<SidebarVersion />` at the bottom. Tabs: `<TabsSidebarHeader onNewDoc=…/>`, `<SidebarTabs pages={body} />`, `<SidebarFooter />`. `tree-live`, dialogs and `NewDocPicker` stay outside, shared. The Documents header must not render a second `new-doc` in Tabs.

- [ ] **Step 6: Run, verify green**

Run: `cd web && set -o pipefail && pnpm vitest run 2>&1 | tail -5 && pnpm tsc --noEmit && pnpm lint`
Expected: full suite passes (the restored DocTree tests pass against Classic; SidebarTabs/Footer/InboxPanel/TasksPanel tests unchanged and green), tsc 0, eslint 0. `git diff dc2f2e8 -- <the four Classic files>` is empty.

- [ ] **Step 7: Commit** `feat(web): classic sidebar is the default again, tabs by choice`

---

### Task 3: Web — hint card and Settings choice

**Files:**
- Create: `web/src/features/workspace/SidebarLayoutCard.tsx` + `.test.tsx`
- Modify: `web/src/components/AppShell.tsx` (mount after `<WhatsNewCard />`)
- Create: `web/src/features/workspace/SidebarLayoutPicker.tsx` + `.test.tsx`
- Modify: `web/src/features/workspace/SettingsPage.tsx` (render `<SidebarLayoutPicker />` under `<SkinPicker />` in `appearance`)

**Interfaces:**
- Consumes: `useSidebarLayout()` (Task 2), `useWhatsNew()`, `useViewport()`, `useUi(s => s.sidebarOpen)`, `useSession()` (`auth_kind`).
- Produces: card `data-testid="sidebar-layout-card"`, buttons `sidebar-layout-try`, `sidebar-layout-no`; radios `sidebar-layout-classic`, `sidebar-layout-tabs` (native `type="radio"`, `name="sidebar-layout"`, styled like `SkinPicker`).

- [ ] **Step 1: Write failing tests**

`SidebarLayoutCard.test.tsx`:
- `shows for a person who has not chosen`: session `null`, What's New `unseen: []` → card with title "A new sidebar" and the body copy; no element with label "Close".
- `hidden once chosen`: `"classic"` and `"tabs"` → no card.
- `Try it switches to tabs`: click → PUT `{"layout":"tabs"}`, card gone.
- `No thanks keeps classic`: click → PUT `{"layout":"classic"}`, card gone.
- `waits for the What's New card`: What's New `dev:false, unseen:["0.13.0"]` → no layout card; then set the `["whats-new"]` query data to `unseen: []` → layout card appears (no remount).
- `not on a phone with the drawer open` (mock `useViewport` → `"mobile"`, `sidebarOpen: true`) and `not for a bot session` (`auth_kind: "bot"`).

`SidebarLayoutPicker.test.tsx`:
- `reflects the stored layout`: `null` → Classic checked; `"tabs"` → Tabs checked.
- `choosing saves at once`: click Tabs → PUT `{"layout":"tabs"}`, Tabs checked.

- [ ] **Step 2: Run, verify they fail** — `pnpm vitest run src/features/workspace/SidebarLayout*` → module not found. **Show Marco, wait for OK.**

- [ ] **Step 3: Implement** — card copies `WhatsNewCard`'s positioning/classes (same corner, `z-10`, mobile top strip) and shows only when `chosen === false`, session `auth_kind !== "bot"`, not `(mobile && sidebarOpen)`, and the What's New card is not due (`!(info && !info.dev && info.unseen.length > 0 && pathname !== "/about")` — extract that predicate from `WhatsNewCard` into `whatsNewCardDue(info, pathname)` in `features/about/about.ts` and use it in both). Picker mirrors `SkinPicker`'s radio markup with a one-line description per option ("The sidebar as it has always been." / "Pages, Inbox and Tasks as tabs.").

- [ ] **Step 4: Run, verify green** — full `pnpm vitest run`, `tsc`, `lint` as in Task 2 Step 6.

- [ ] **Step 5: Commit** `feat(web): offer the new sidebar once, and a sidebar choice in Settings`

---

### Task 4: e2e, changelog, PR material

**Files:**
- Create: `e2e/flows/sidebar-layout.spec.ts`
- Modify: `e2e/flows/sidebar-tabs.spec.ts` (owner and Mara click `sidebar-layout-try` after first sign-in, before any tab assertion)
- Modify: `CHANGELOG.md` (the #131 entry under `[Unreleased]`)
- Screenshots: `docs/superpowers/specs/assets/sidebar-tabs/` add `hint-card-light.png`, `settings-sidebar-light.png` (helper spec stays in git-ignored `.superpowers/screens/`)

- [ ] **Step 1: Write the failing e2e** `sidebar-layout.spec.ts` (`reset` in `beforeAll`, setup owner like `sidebar-tabs.spec.ts`; e2e builds are `dev`, so no What's New card):
- after setup: `sidebar-version` visible, no tablist, `sidebar-layout-card` visible;
- click `sidebar-layout-try` → tablist visible, card gone; `page.reload()` → still tabs, no card;
- second `browser.newContext()`, sign in as the owner → tabs, no card;
- Settings → `sidebar-layout-classic` → `sidebar-version` visible, no tablist.

- [ ] **Step 2: Prove it can fail, then run it** — first run it with `sidebar-layout-try` replaced by a nonexistent id: Expected FAIL (timeout on the locator), which shows the assertions bite. Restore, then run `KNOT_TEST_BIN=/Users/marco/Projekte/knot/knot/target/debug/knot-server npx playwright test flows/sidebar-layout.spec.ts` from `e2e/` (plain `pnpm dev` in `web/` on 5173, no `VITE_COLLAB_VIA_PROXY`). Expected: PASS. (The behaviour's red state is already pinned by the unit tests of Tasks 1–3.)

- [ ] **Step 3: Update `sidebar-tabs.spec.ts`** and run the affected set: `sidebar-layout`, `sidebar-tabs`, `notifications`, `suggestions`, `sidebar-resize`, `mobile*`.
Expected: all pass; if the card blocks a click in an old spec, fix the spec by answering "No thanks" first — never move the card.

- [ ] **Step 4: CHANGELOG** — replace the #131 entry with:

```
- A new sidebar to try: Pages, Inbox and Tasks as tabs, with Templates,
  Archive, Members and Settings as icons in a footer. The classic sidebar
  stays the default; a one-time hint offers the new one, and Settings →
  Appearance switches between them any time. The choice is stored with
  your account. One small database migration (#131).
```

- [ ] **Step 5: Screenshots** of the card and the Settings choice (light skin, as the existing set).

- [ ] **Step 6: Commit** `test(e2e): sidebar layout choice` and `docs: changelog and screenshots for the sidebar layout choice`

Then: final whole-branch review, `sicherheits-review`, push, update the #131 description; replying to Christian only with Marco's OK.
