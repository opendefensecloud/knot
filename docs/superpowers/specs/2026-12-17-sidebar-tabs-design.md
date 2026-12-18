# Sidebar with tabs ("C · Klar") — design

Date: 2026-12-17 · Status: draft, for Marco's approval

## Why

Today the sidebar opens with the user's name, a search field and six
links (Inbox, Tasks, Templates, Archive, Members, Settings) stacked like a
second menu bar. The page tree starts right below without a clear break,
so the wiki, which is what the sidebar is for, reads like an appendix.

## Goals

- The page tree starts high and gets most of the height.
- Daily things (search, new page, Inbox, Tasks) stay one click away.
- Rare things (Archive, Members, Settings, Templates admin) leave the top.
- Same visual language as the rest of knot: flat, thin lines, no dark
  panel ("1 · Klar" from the mockups, works in every skin).

Non-goals: new features in Inbox or Tasks, changes to the tree itself
(drag and drop, favorites, shared), the mobile drawer mechanics.

Anti-goal: a sidebar that needs more clicks for the daily things than
today.

## Layout (top to bottom)

1. **Header row:** workspace mark + "knot", then two icon buttons:
   Search (opens the ⌘K palette, `sidebar-search`) and New page (the
   existing New document picker, blank or from a template, `new-doc`).
2. **Tabs:** `Pages · Inbox · Tasks`, underline style, accent underline on
   the active tab. Inbox shows the unread count as a small pill, as today;
   the count is also in the tab's accessible name. Keyboard: a proper `tablist` (arrow keys move, Enter or
   Space selects).
3. **Tab panel:**
   - *Pages* (default): Favorites, Documents (collapse-all stays in the
     section header), Shared with me — the tree as today.
   - *Inbox*: the latest notifications as a list (today's dropdown
     content, no longer a popup). Click marks read and opens the page;
     "Open inbox" at the end leads to `/notifications`.
   - *Tasks*: the user's open tasks, compact (title, page, due chip),
     with a checkbox to tick off and click to open the page at the item.
     "All tasks" at the end leads to `/tasks`.
4. **Footer** (sticky): avatar, name, version (links to About), then icon
   buttons Templates, Archive (owners and editors only, as today),
   Members, Settings, each with the quick hint from #130.

The active tab is remembered per browser (like the sidebar width). Opening
a page from Inbox or Tasks switches the sidebar back to Pages, so the tree
shows where you are.

## Approaches considered

- **Rebuild WorkspaceHeader into header, tabs and footer components,
  reuse the existing data hooks (picked).** Smallest change: notifications
  and tasks already have queries and mutations; only their presentation
  moves. The tree component stays untouched.
- Tabs as routes (`/inbox` etc. drive the sidebar): makes tabs linkable,
  but couples sidebar state to the page you look at; rejected.
- Icon rail (mockup B) or dark sidebar (style 2): rejected by Marco in
  the mockup round; they set the sidebar apart from the calm page style.

## Decided by Claude (Marco may override)

- Labels stay English like the rest of the UI (`Pages`, `Inbox`, `Tasks`).
- The test ids `sidebar-inbox`, `sidebar-tasks`, `sidebar-search`,
  `sidebar-archive`, `sidebar-members`, `sidebar-settings`,
  `sidebar-templates` stay on the new elements, so e2e flows keep working;
  `notifications-dropdown` becomes the Inbox panel's id.
- Mobile: the same sidebar inside the existing drawer.

## Left to the builder

Exact spacing, the empty states, and how many items the Inbox and Tasks
panels show before "Open inbox" / "All tasks".
