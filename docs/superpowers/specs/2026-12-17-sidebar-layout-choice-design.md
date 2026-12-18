# Sidebar layout as a personal choice — design

Status: approved by Marco (2026-12-17). Builds on
`2026-12-17-sidebar-tabs-design.md` (PR #131).

## Why

Christian asked on #131: "can we make this configurable in the settings for
people to switch back to the old design if they like it better?" Marco wants
it as a safety net — nobody is forced into a new sidebar — and as the start
of a layout choice that can grow later, the way skins already did for colour
and type.

## Decisions (Marco)

- **Per person.** Each user picks their own layout; nobody decides for
  others.
- **Stored on the account**, not the browser: the choice follows the person
  to every device, and the hint shows once per person.
- **The default stays the old sidebar** ("Classic"). The tabs sidebar is an
  offer.
- **Everyone gets a one-time hint** that a new sidebar exists and how to
  switch — existing users and people invited later alike.
- **Approach A:** everything in PR #131, one column on `users`, "not chosen
  yet" is what triggers the hint.

## Goals

- Classic sidebar (exactly as on `main` today) for everyone who has not
  chosen otherwise.
- A hint card offering "Try it" (switch to Tabs) and "No thanks" (stay
  Classic). Either answer is stored and the card never returns.
- A "Sidebar" choice under Settings → Appearance: Classic / Tabs, switchable
  any time, applied at once.
- Room for later layouts: one more allowed value, not a redesign.

## Non-goals

- A workspace-wide default set by the owner.
- Moving skins to the server.
- A generic per-user settings store (JSON). Rejected: the database could not
  reject bad values and we would fix a format for things that do not exist.
- Any change to the tree itself (rows, favorites, drag and drop) — both
  layouts render the same tree.

## Anti-goals

- Anyone sees the new sidebar without having chosen it.
- The hint nags: it shows until answered, once per person, never again.
- The classic sidebar drifts from `main` (missing items, changed order).

## Server

- Migration: `ALTER TABLE users ADD COLUMN sidebar_layout text NULL CHECK
  (sidebar_layout IN ('classic', 'tabs'))`. NULL = not chosen yet. No
  backfill: everyone starts NULL, so everyone gets the hint.
- `UserStore`: `sidebar_layout(id) -> Option<String>` is not needed
  separately; `find_by_id` already loads the user row, so the field rides on
  the `User` struct. Add `set_sidebar_layout(id, layout)`.
- `GET /api/auth/session` (`SessionResponse`) gains
  `sidebar_layout: "classic" | "tabs" | null`.
- `PUT /api/me/sidebar-layout` with `{"layout": "classic" | "tabs"}` → 204.
  Anything else → 400 (`validation.sidebar_layout`). Session required, own
  account only (user id from the session, never from the body or URL).
  CSRF like every other write. API keys: refused outright — the route goes
  in `SESSION_ONLY` in `auth/scope.rs` (like key management and members),
  not in `SUBTREE_DENIED`/`OVERRIDES` like `/api/whats-new/seen`. It is a UI
  preference; no script needs it. *(Builder call.)*
- No way to set it back to NULL from the API; the hint is a one-time thing.

## Web

- `SessionInfo` gains `sidebar_layout`. A `useSidebarLayout()` hook returns
  the effective layout (`null` → `"classic"`) and a setter that PUTs, then
  updates the `["session"]` query cache optimistically and rolls back with a
  toast on error ("Couldn't change the sidebar.").
- `DocTree` renders the top part by layout:
  - **Classic:** the header and nav block from `main` (`dc2f2e8`):
    `WorkspaceHeader` as it was there (user, search, Inbox with
    `NotificationDropdown` and badge, Tasks, Templates, Archive, Members,
    Settings), then Favorites / Documents with New page in the Documents
    header, then `SidebarVersion` at the bottom. Restored from git, renamed
    where names collide (e.g. `ClassicSidebarHeader`), not rewritten.
  - **Tabs:** what #131 built (header, `SidebarTabs`, `SidebarFooter`).
  - Shared by both: favorites, the tree list, the new-doc picker, the
    `tree-live` region. These are extracted once so neither layout copies
    them.
- `navTab` (remembered tab) only matters for Tabs; Classic ignores it.
- **Hint card** `SidebarLayoutCard`: shown when the session says
  `sidebar_layout === null`, not on a phone while the drawer is open, not
  for bot sessions. Same place and style as `WhatsNewCard`. The two never
  stack: while the What's New card is showing, the layout card waits, and
  it appears as soon as What's New is closed or its notes opened — in the
  same session, no reload needed. *(Builder call: release day is exactly
  when both would show.)* No close (X) button: the card only goes away by an
  answer, so "closed" never has to mean either choice. *(Builder call.)* Text: title "A new sidebar", body "Pages,
  Inbox and Tasks as tabs, the rarely used pages in a footer. You can switch
  back any time in Settings." Buttons "Try it" (primary) and "No thanks".
- **Settings → Appearance:** a "Sidebar" radio group, Classic / Tabs, next
  to the skin picker. Choosing there also answers the hint.
- Screenshots in the PR: the existing before/after set plus the card and the
  Settings choice.

## Tests (each fails first)

- Server: session returns `sidebar_layout: null` for a new user; PUT
  `tabs` then session returns `tabs`; PUT `bogus` → 400 and nothing stored;
  PUT without session → 401; a workspace-wide API key with Update scope →
  refused; user A cannot change user B
  (no id in the request at all — the test pins that the body's extra
  `user_id` is ignored).
- Web: Classic renders by default (old test ids: `sidebar-inbox` opens the
  dropdown, `sidebar-version` present); `tabs` renders the tablist; card
  shows only for `null`, "Try it" switches at once and PUTs `tabs`, "No
  thanks" PUTs `classic`; Settings radio switches and PUTs; failed PUT rolls
  back and toasts.
- e2e: new user (What's New marked seen first, or a dev build) sees Classic + card → "Try it" → tabs; reload keeps tabs; a
  second browser context for the same user shows tabs and no card. The
  existing `sidebar-tabs.spec.ts` first picks Tabs. The pre-#131 specs that
  used the classic sidebar (notifications etc.) run unchanged against the
  default.

## Left to the builder

- Exact file split for the shared tree part.
- Whether `User` gets the field or a separate query is cheaper — prefer the
  field on `User` if `find_by_id` already selects `*`-like columns.
- Card wording polish within the meaning above.
