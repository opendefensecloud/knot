# Page graph (workspace map, per-page view) and pasted page links — design

**Date:** 2026-12-20
**Status:** Draft, awaiting the owner's approval

## Context

knot pages link to each other: `[[` in the editor and the Link dialog insert
a link whose href is `knot://doc/<uuid>` (`DOC_URL_PREFIX`,
`crates/knot-markdown/src/lib.rs`; `DOC_HREF_PREFIX`,
`web/src/features/editor/InternalLinkExtension.ts`). The owner wants an
Obsidian-style graph of those links: pages as dots, links as lines, so the
web of knowledge in a workspace becomes visible. They asked for both
Obsidian views: a **map of the whole workspace** and a **per-page view** of
what surrounds the page being read.

Today knot records links nowhere outside the page content. The only code
that collects link targets is `collect_doc_link_targets` in
`crates/knot-server/src/routes/public.rs`, which parses one page's cached
Markdown to rewrite links on public shares. Backlinks ("linked from") were
deferred in the original doc-links plan
(`docs/superpowers/plans/2026-06-04-doc-links.md`, "Open trade-offs") for
the same reason.

## Goals

- **Workspace map** (`/graph`): every page the user can open, with a line
  for every link between two such pages, laid out by a force simulation.
  Pan, zoom, hover, click to open a page.
- **Per-page view**: from any page, a panel showing that page, the pages it
  links to and the pages that link to it, one or two steps out.
- Both views show only what the user may read. A link never reveals a page
  the user can't open, not even that one exists.
- Existing pages appear in the graph after the upgrade, without anyone
  having to edit them.
- The graph is as fresh as search and tasks: a link added in the editor
  shows up a few seconds after it is saved, the next time the graph loads.
- **Pasting a knot link makes a real page link.** Today "Copy link" copies a
  short link (`https://<host>/<code>`) and pasting it gives an ordinary web
  link that the graph can't see, that doesn't show as a page chip and that
  doesn't follow renames. After this change, pasting a link to a page of
  this knot instance inserts a `knot://doc/<id>` link, the same as `[[`
  does (section 8). The owner chose this over teaching the indexer to read
  pasted URLs.

## Non-goals (this change)

- **Converting links pasted before this change.** They stay ordinary web
  links in the page's content. *Revised 2026-12-21*
  (`2026-12-21-page-graph-followups-design.md` §3): they count in the
  graph, and the editor shows same-host `/doc/…` addresses as page pills.
- Converting a knot URL that is **typed** (autolinked) rather than pasted.
  *Since 2026-12-21* such a link counts in the graph and shows as a pill
  like any `/doc/…` address; it is still not converted. Links to another
  knot instance stay out.

- **A "Linked from" list on the page.** The link index makes it cheap, and
  it is the natural follow-up, but it is a separate change.
- Live updates of an open graph while others edit (no push; the views
  refetch when opened and on window focus, see section 5).
- Links to headings (`knot://doc/<id>#…` counts as a link to the page).
- Groups or colours defined by queries (Obsidian's "Groups"), saved graph
  settings, or per-user layouts. Positions are recomputed every time.
- The graph over MCP, the REST API docs for agents, or on public share pages.
- Boards (Excalidraw) and mentions as nodes. Only page-to-page links count.

## Anti-goals

- Leaking pages the caller can't read: no hidden ids, titles or counts in
  any response; an edge is sent only when both ends are readable.
- Slowing down editing. Link indexing rides the existing background
  reindex; nothing runs on the keystroke path.
- A graph that is a pretty picture and nothing else: it must be possible to
  find a page in it and open it by keyboard.

## Approaches considered

1. **Link index + one edges endpoint + graph drawn by knot (chosen).** A
   `doc_links` table filled by the reindex worker, a read endpoint filtered
   by the caller's visibility, d3-force for layout and knot's own canvas
   drawing. Scales with the workspace, gives backlinks for free later, adds
   no new third-party code (`d3-force`, `d3-quadtree` and `d3-zoom` are
   already installed through mermaid), and keeps the look, skins and
   accessibility in knot's hands. Most work: a migration, a backfill and
   drawing code.
2. **No index; parse links on every request.** No migration, but each open
   reads every page's Markdown, and the per-page view needs a full scan to
   find incoming links. Rejected: works against the per-page view and gets
   slow at thousands of pages.
3. **Link index + an off-the-shelf graph component** (`force-graph`,
   `sigma.js`). Fastest to a first picture and best at 10k+ nodes, but a new
   dependency to vet and keep current, harder to match knot's skins, and
   less control over keyboard and screen-reader access. Rejected: pays off
   only at sizes knot workspaces don't reach.

The owner picked approach 1.

## Design

### 1. Storage: `doc_links`

New migration `migrations/<timestamp>_doc_links.sql` (made with
`make migrate.create NAME=doc_links`):

```sql
CREATE TABLE doc_links (
  workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  source_doc_id  UUID NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  target_doc_id  UUID NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  PRIMARY KEY (source_doc_id, target_doc_id)
);
CREATE INDEX doc_links_workspace ON doc_links(workspace_id);
CREATE INDEX doc_links_target ON doc_links(target_doc_id);
```

- One row per (source, target) pair, however many times the source links
  to the target. Direction is kept: the per-page view and future backlinks
  need it.
- Self-links are not stored.
- A target that is not a page of the **same workspace** (a pasted link from
  another instance, a typo, a purged page) is not stored. The FK plus a
  same-workspace check at write time guarantee it.
- Purging either page deletes its rows (FK cascade). Archiving keeps the
  rows; reads filter archived pages out, so restoring a page brings its
  links back.

A `LinkStore` in `knot-storage` (new `links.rs`, next to `tasks.rs`) with:

- `replace_for_doc(workspace_id, source_doc_id, targets: &[Uuid])`: in one
  transaction, delete the source's rows and insert the new set, keeping only
  targets that exist in `documents` with that `workspace_id`
  (`INSERT … SELECT … FROM documents WHERE id = ANY($3) AND workspace_id = $1
  AND id <> $2`).
- `list_for_workspace(workspace_id, hidden_ids: &[Uuid])`: every
  `(source, target)` where both pages are alive (`archived_at IS NULL`), not
  templates, and in neither `hidden_ids`, the same deny-list pattern search,
  tasks and notifications use.

### 2. Extraction and indexing

- Move `collect_doc_link_targets` and `parse_doc_link` from
  `routes/public.rs` into `knot-markdown` as a public `links` module
  (`doc_link_targets(md: &str) -> Vec<Uuid>`, deduped, order of first
  appearance). `public.rs` uses the moved function. Links inside code
  blocks are not links to pulldown-cmark and so are not counted; image URLs
  are ignored as today.
- In `render_and_index` (`crates/knot-server/src/routes/api/markdown.rs`),
  after the Markdown is cached and only when the render is the newest
  (`newest == true`), call `LinkStore::replace_for_doc` with the targets of
  the rendered text. This runs for every refresh kind except
  `TaskIndex::Skip`. Failure is logged and, like a task-index failure,
  marks the cache row stale so the sweep tries again.
- Every content path already ends in that function: editor saves (room
  persist → dirty channel → reindex worker, `reindex.rs`), Markdown import
  and append, from-template, duplicate and workspace import (their room
  update triggers the same reindex). No new hook is needed.

### 3. Backfill of existing pages

Raise `RENDERER_VERSION` from 2 to 3 in `crates/knot-markdown/src/lib.rs`,
with a doc comment line saying version 3 adds the link index. The existing
sweep (`reindex::spawn_with_sweep`) then re-renders every page once, in the
background, one replica at a time, about five pages a second, through the
same `render_and_index` path, so every page gets its links. Task rows that
didn't change are left alone, as today. The sweep skips archived pages
(`stale_ids` filters `archived_at IS NULL`, `knot-storage/src/markdown_cache.rs`),
so a page archived at upgrade time gets its links when it is restored, on
the sweep's next pass (up to `SWEEP_IDLE`, 10 minutes) or its next edit.
Acceptable; no extra work. The changelog says the graph fills
in over the minutes after the upgrade (about 3 minutes per 1,000 pages).

### 4. API: `GET /api/graph`

New route in `crates/knot-server/src/routes/api/graph.rs`, registered in
`routes/api/mod.rs`.

- **Response:** `{ "links": [[source_id, target_id], …] }`. Only edges; the
  nodes are the pages of `GET /api/docs`, which the client already caches
  under `["docs"]` (visibility-filtered, archived pages and templates
  excluded, hidden parents nulled). The client drops any edge whose end is
  not in its doc list, which covers the window between a page being
  archived or hidden and the next refetch.
- **Filtering, in two passes, as `routes/api/search.rs` and
  `routes/api/tasks.rs` do:**
  1. `acl.visibility(workspace_id, user_id, root_doc_id)` → `hidden_ids()`
     → `list_for_workspace`, to keep the SQL result small.
  2. The cached snapshot can be older than a page: a page created since is
     in neither the readable nor the hidden set, so the deny-list lets it
     through (`Visibility::covers`, `crates/knot-docs/src/cache.rs`). So
     collect every id at either end of the result, call
     `acl.visibility_covering(…, &ids)`, and keep only edges whose two ends
     are both `readable()`. Without this pass, a page just created under a
     restricted parent, or outside a subtree key's root, could leak its id
     as an edge end.
  On a visibility error answer 500, never an unfiltered list.
- **Auth:** any member (viewers too); API keys need the `read` scope (GET
  maps to read automatically). Add `(Method::GET, "/api/graph")` to
  `SUBTREE_OK` in `auth/scope.rs`: visibility already narrows to the key's
  subtree. Not rate limited, like `GET /api/docs` and `GET /api/search`
  (unlisted routes' GETs are not limited in `rate_limit/http.rs`; only
  export and `/p/…` GETs are); add it to the
  `reads_and_unlisted_routes_are_not_limited` test.
- **Size:** at 5,000 pages and ~5 links each this is ~25k pairs, ~2 MB of
  JSON before compression. Acceptable for an on-demand view; if the builder
  finds it heavy, an index-based encoding (`nodes: [ids]`, `links:
  [[i, j]]`) is an allowed variation, as long as it stays one request.

### 5. Web: shared graph module

`web/src/features/graph/`:

- `graph.api.ts`: `graphApi.links()` with a valibot schema; query key
  `["graph"]`. The app's defaults (`web/src/lib/queryClient.ts`: 30 s
  stale time, no refetch on focus) would serve a cached graph when the
  drawer is reopened within 30 s, so both graph views set
  `refetchOnMount: "always"` and `refetchOnWindowFocus: true` on `["graph"]`
  and on their use of `["docs"]` (per-observer options; the sidebar's own
  `["docs"]` observer keeps the defaults). Cached data shows at once while
  the refetch runs.
- `buildGraph.ts` (pure, unit-tested): from the doc list and the link pairs
  build nodes `{ id, title, icon, section, degree }` and edges
  `{ source, target }`. `section` is the top-level ancestor's id, walking
  `parent_id` with a visited set (cycles and hidden parents end the walk,
  so a page under a hidden parent is its own section). `degree` counts
  distinct neighbours in both directions. Also `neighbourhood(graph, id,
  depth)`: the induced subgraph of pages within `depth` steps, ignoring
  direction.
- `useGraphSimulation.ts`: wraps `d3-force` (`forceLink`, `forceManyBody`,
  `forceCenter`, `forceCollide`). Starts hot, cools, stops; reheats on drag.
  Positions live in refs, not React state; drawing runs in
  `requestAnimationFrame` while the simulation is hot or the user
  interacts, and stops when idle.
- `GraphCanvas.tsx`: one `<canvas>` sized to its box at device pixel ratio,
  `d3-zoom` for pan and pinch/wheel zoom, `d3-quadtree` (or
  `simulation.find`) for hit testing. Draws lines, then dots, then labels.
  Shared by both views.

Add `d3-force`, `d3-zoom`, `d3-quadtree`, `d3-selection` (needed by
`d3-zoom`) and their `@types/*` as direct dependencies at the versions
mermaid already resolves, so nothing new is downloaded. The graph code is
lazy-loaded with its route and panel, like `DocAuditPage`.

**Look (both views), following Obsidian:**

- Dots are filled circles; radius grows with `degree` (e.g. `4 + 1.5·√degree`
  px, capped). Lines are thin, in the border colour
  (`--color-border`, `web/src/styles/tokens.css`), semi-transparent.
- Colour by section: a small categorical palette defined as CSS custom
  properties in `tokens.css` for every skin (light and dark variants that
  pass 3:1 against `--bg`), assigned to sections in sidebar order and
  cycled. The current page (per-page view) and the selected page use the
  accent colour with a ring.
- Labels: drawn under dots once zoomed in past a threshold, always for the
  hovered and selected page and its neighbours. Truncated to ~32 chars;
  `icon` (emoji) is drawn before the title when set.
- Hover: the hovered page and its neighbours stay at full opacity, every
  other dot and line fades, the hovered page's lines take the accent
  colour. A tooltip-free design: the label is the tooltip.
- Respect `prefers-reduced-motion`: the simulation runs to rest off-screen
  (fixed number of ticks) and the result is drawn once, no animated
  settling.

### 6. Workspace map: `/graph`

- Route `graph` in `web/src/routes.tsx`, lazy `GraphPage`, inside
  `AppShell`, so the sidebar stays.
- Entry points: an icon link "Graph" (lucide `Waypoints`) in
  `SidebarFooter.tsx` next to Templates, a "Graph" link in
  `ClassicSidebarHeader.tsx` next to Tasks and Templates, and a "Go to
  Graph" command in `CommandPalette.tsx`.
- Layout: the canvas fills `<main>`. A floating control bar at the top
  holds:
  - **Find a page**: a combobox over the visible page titles (reuse
    `pageLinkCandidates` ranking). Choosing a page selects it, centres and
    zooms to it.
  - **Orphans** toggle (pages with no links), on by default, as Obsidian.
  - **Page tree** toggle, off by default: adds parent→child lines, dashed
    and fainter than links, so a workspace organised by nesting still shows
    structure. Tree lines join the simulation only while shown.
  - Zoom in, zoom out and fit buttons.
- Clicking a dot selects it; clicking it again, or Enter, opens the page.
  Ctrl/Cmd-click opens it in a new tab. Dragging a dot moves it and reheats
  the simulation.
- **Selection panel** (the accessible path): when a page is selected, a
  small card in a corner lists its title as a link and its neighbours as
  "Links to" and "Linked from" lists of links. Everything in the card is
  reachable by Tab; the combobox plus this card let a keyboard or
  screen-reader user explore the whole graph without the canvas. The
  canvas itself gets `role="img"` and an `aria-label` with the page and
  link counts.
- `?focus=<id>` in the URL selects and centres that page on load (used by
  the per-page view's "Open full map").
- Empty states: no pages → "No pages yet"; pages but no links and orphans
  hidden → "No links between pages yet. Type [[ in a page to link
  another." with a button to show orphans.

Sketch:

```text
┌ sidebar ┐┌──────────────────────────────────────────────────────┐
│ Pages   ││ [ Find a page…      ]  ◉ Orphans  ○ Page tree  − + ⤢ │
│ …       ││                                                      │
│         ││        •──────●            •                          │
│         ││       /        \          /                           │
│         ││   •──●──•   Runbooks──●──•        ┌────────────────┐  │
│         ││       \        /                  │ Runbooks       │  │
│         ││        •──────•     •   •         │ Links to:      │  │
│         ││                                   │  · On-call     │  │
│ ⚙ 👥 ⧉ ◎ ││                                   │ Linked from:   │  │
└─────────┘└───────────────────────────────────┴─ · Incidents ──┘──┘
```

### 7. Per-page view

- A "Graph" `IconButton` (lucide `Waypoints`, testid `open-graph`) in the
  action row of `DocPage.tsx`, after History, for every role that can read
  the page. Not shown for templates and archived pages (they are not in
  the graph).
- It opens a `GraphDrawer`: a panel from the right with the same shell and
  focus behaviour as `HistoryDrawer` (backdrop, close button, Escape, focus
  trap, focus returns to the button). Full width on phones.
- Content: the `neighbourhood` of the current page at **depth 1** by
  default, with a "1 step / 2 steps" segmented control. The current page is
  pinned at the centre in the accent colour. Same canvas, look, hover and
  click behaviour as the map; clicking another page navigates to it and the
  drawer stays open, now centred on the new page (Obsidian's local graph
  behaviour).
- Below the canvas, the same "Links to" / "Linked from" lists as the map's
  selection card, as the accessible path.
- A footer link "Open full map" → `/graph?focus=<id>`.
- When the page has no links: "This page has no links yet." and the lists
  say "None".

### 8. Pasted knot links become page links

Web only (`web/src/features/editor/`), no server or schema change.

**Which URLs count.** Only URLs whose origin is this instance's
(`window.location.origin`):

- `<origin>/doc/<uuid>`, with anything after the id (`/permissions`,
  `/audit`, `?…`, `#…`) ignored: the link is to the page. The id is known
  at once.
- `<origin>/<code>` where `isShortCode(code)` (`web/src/lib/shortCode.ts`),
  the form "Copy link" copies. The id needs a lookup:
  `shortLinksApi.resolve(code)` (`GET /api/short-links/{code}`), which
  answers only for pages the user can read.

Short links are built from the server's `KNOT_BASE_URL`
(`routes/api/short_links.rs`), which the client doesn't know. Comparing
with `window.location.origin` is enough: in a deployment `KNOT_BASE_URL` is
the address people use (OIDC redirects to it), and the e2e config sets it to
the Vite origin. An instance reached under a second hostname won't convert
links copied under the other one; acceptable, no server change.

**When a URL is converted.** Only when it names a page the user can read:
for `/doc/<uuid>`, the id is in the readable set `useReadableDocIds`
already builds for the locked-link style (doc list, templates, archive);
for a short code, the lookup succeeds. While that set is still loading
(`null`), nothing is converted. Anything else (another host, a dead code,
an unreadable or unknown page, the lookup failing, the user offline) stays
what pasting gives today: an ordinary link.

**The link text.** Where the table below says the text becomes the page's
title, the title comes from a synchronous lookup in the React Query caches
the editor already has (`["docs"]`, `["templates"]`, `["archive"]`), passed
to the extension as an option (e.g. `getPageTitle(id) → string | null`).
An empty title shows as "Untitled", the way `[[` does (`shownTitle` in
`pageLinkCandidates.ts`). When the page isn't in any of those caches (just
created, not refetched yet), the link still becomes a page link but its
text stays the URL as pasted.

**What the paste produces:**

| What is pasted | Selection | Result |
|---|---|---|
| A bare knot URL as plain text (what "Copy link" puts on the clipboard) | empty | A page link whose text is the page's title, caret after it. |
| A bare knot URL as plain text | text selected | The selected text becomes a page link (`knot://doc/<id>`), its text unchanged. Today it becomes a web link to the URL. |
| Plain text with knot URLs among other words or on several lines (not Markdown) | any | Each knot URL becomes a page link; its text stays the URL as written. Other words untouched. |
| Rich text (HTML) or Markdown containing links to knot URLs | any | Each such link's href becomes `knot://doc/<id>`; its text is kept as written, also when that text is the URL itself (what Slack, Teams and Outlook copy). |

**Never converted:**

- A plain paste (Ctrl/Cmd+Shift+V). It keeps today's behaviour, including
  the ordinary web link the Link paste rule makes. The latch for it today
  is `plainPasteRef`, local to `KnotEditor.tsx` and cleared in its
  `handlePaste` before any extension sees the paste, so it has to move
  where the conversion can read it (e.g. extension storage set on keydown
  and consumed at the end of the paste).
- A paste inside a code block or code mark.
- A link that already has a `knot://` href. That is how content copied
  within knot passes through untouched. Detection by `data-pm-slice` is not
  used, because HTML from any other ProseMirror-based app (GitLab's
  editor, for example) carries it too, and links to this knot pasted from
  there should convert.

**How it works.** All four paste routes converge in one step that runs
**after** the paste and after the Link extension's paste rule:

1. Text selected, bare URL: Link's `handlePasteLink` plugin (wrapped by
   `caretAfterPastedLink`) sets an `https://` link on the selection.
2. Nothing selected, bare URL or mixed plain text: ProseMirror's default
   paste inserts the text, then Link's `markPasteRule` (an
   `appendTransaction` in Tiptap's PasteRule) links every URL in it.
   Upstream `handlePasteLink` returns early for an empty selection, so
   `caretAfterPastedLink` doesn't run here.
3. HTML: ProseMirror's clipboard parser keeps the anchors, then the same
   paste rule runs over the pasted text and re-links any text that looks
   like a URL, replacing an existing link mark on it.
4. Markdown: `KnotEditor.tsx`'s `handlePaste` inserts `markdownToHtml(...)`
   with `insertContent`. That bypasses `transformPasted`, and the paste rule
   doesn't run on it. Its transaction gets a meta flag so the step below
   treats it as a paste. Never write `knot://` hrefs into the Markdown
   tokens or the HTML before `sanitizeEditorFragment`: DOMPurify's default
   URI check removes a `knot:` href.

The step itself: an `appendTransaction` plugin, ordered after Link's paste
rule, that acts on the local paste transactions (`uiEvent: "paste"`, or the
Markdown flag) and never on y-sync transactions. It looks at the links in
the ranges the paste changed and, for each `https://` link whose href
`parseKnotUrl` recognises: a `/doc/<uuid>` of a readable page gets its href
rewritten (and, for row 1, its text replaced by the title) in the appended
transaction; a short code is queued for lookup. Its own transaction carries
no `uiEvent: "paste"`, so the paste rule doesn't run again on the title it
inserted (a title like "README.md" would otherwise be linked to
`http://README.md`). Row 1's caret ends after the link, as `[[` leaves it.
Rewriting the result in a step that runs last is what makes rows 3 and 4
safe. A rewrite inside `transformPasted` would be undone by the paste rule
that follows it.

A small pure module, `knotUrl.ts` (`parseKnotUrl(url, origin) → { kind:
"doc", id } | { kind: "short", code } | null`), holds the URL rules for the
step and for tests.

**Short codes are asynchronous.** The paste goes in at once as an ordinary
link, then the lookup runs. When it succeeds, a separate local transaction
rewrites that link. Rules:

- It touches **only the links this paste inserted**, and only if each
  still carries the pasted href. It never scans or rewrites the rest of the
  page. This matters for the reason `localAutolinkOnly` exists: an editor
  must never write into the shared page on behalf of someone else's edit,
  or it is credited as a contributor.
- The links are tracked by **Yjs relative positions** (y-tiptap's
  `absolutePositionToRelativePosition` / `relativePositionToAbsolutePosition`
  against the binding's mapping), or by re-locating them by href and text.
  Not by ProseMirror position mapping: y-tiptap applies every remote change
  as a whole-document replace, which collapses mapped positions, so any
  peer keystroke during the lookup would silently cancel the conversion.
  `PageLinkExtension.ts` meets the same problem for `[[` create.
- For row 1 it also replaces the link text with the title, but only while
  the text is still the pasted URL unchanged. If the user has edited it,
  only the href changes.
- It is its own undo step: the first undo turns the page link back into
  the pasted URL, like an autocorrect, and the second removes the paste.
  Undo belongs to the Yjs UndoManager (y-tiptap's `yUndoPlugin`, default
  500 ms capture window, no options set by knot), which would merge a
  lookup that answers within 500 ms into the paste's undo item. So call the
  UndoManager's `stopCapturing()` (through `yUndoPluginKey` state) right
  before dispatching the rewrite. Do not mark it `addToHistory: false`,
  which would make it impossible to undo.
- The lookups of one paste run in parallel, deduplicated, at most 20
  distinct codes per paste (any more stay ordinary links), and are dropped
  if the editor is destroyed meanwhile.

### 9. Freshness

Both views read `["docs"]` and `["graph"]` through React Query, refetching
every time a view opens and on window focus (section 5). A link typed in the editor reaches
`doc_links` once the room persists and the reindex worker's 2 s flush runs,
so reopening the drawer a few seconds later shows it. No push, no polling
while open.

### 10. Testing

- **knot-markdown:** unit tests for `doc_link_targets` (dedup, ignores code
  blocks and images, accepts `#fragment`/`?query`/trailing slash, rejects
  non-UUIDs and other prefixes). The existing `public.rs` tests move with
  it.
- **knot-storage:** `replace_for_doc` replaces the set, drops self-links,
  other-workspace and unknown targets; `list_for_workspace` drops archived,
  templates and hidden ends; purge cascades.
- **knot-server integration:** an edit with a link appears in
  `GET /api/graph` after reindex; a restricted page the caller can't read
  never appears as either end; a subtree API key sees only edges inside its
  subtree; a viewer gets the graph; the sweep after the version bump fills
  links for pre-existing pages; `SUBTREE_OK` / rate-limit tables pinned.
- **Web unit (vitest):** `buildGraph` (sections with hidden parents and
  cycles, degree, edges to unknown pages dropped), `neighbourhood`,
  `GraphDrawer` open/close/focus, `GraphPage` combobox select and the
  selection card's lists, entry points per sidebar layout.
- **Web unit, paste (vitest, with the bound-editor helpers in
  `web/src/test/`):** `parseKnotUrl` (both forms, trailing parts, other
  origins, non-UUIDs, non-codes); each row of the paste table for both URL
  forms; an HTML anchor whose text is the knot URL; a page titled like a
  domain ("README.md") is not re-linked; a page missing from the caches
  keeps the URL as text; a null readable set converts nothing; unreadable
  page, dead code and failed lookup leave an ordinary link; plain paste
  (Ctrl/Cmd+Shift+V) and code blocks keep today's result; HTML from another
  ProseMirror app converts, content copied within knot is untouched; the
  async rewrite touches only the pasted links, survives a peer editing
  elsewhere during the lookup, keeps user-edited text, and needs two undos
  even when the lookup answers at once (under the 500 ms capture window);
  a peer's mirrored paste in another editor triggers no lookup and no write
  (the `autolink.test.ts` pattern); the caret stays after the link
  (`linkBoundary.test.ts` cases still pass). `mountBoundEditor`
  (`web/src/test/boundEditor.ts`) gains options for page titles, the
  readable set and a fake `resolve`. The plain-paste latch and the Markdown
  branch live in `KnotEditor.tsx`'s editorProps, which that fixture doesn't
  mount: either move them into an extension or pure function the fixture
  can mount, or cover those rows with component tests on `KnotEditor`
  (builder's call).
- **e2e (Playwright):** create two pages, link one to the other with `[[`,
  open `/graph` and see both and the line (assert through the selection
  card, not canvas pixels), open the per-page drawer and navigate through
  it. A second flow: Copy link on page B, paste into page A, see a page
  chip with B's title, and B linked from A in the graph.

### 11. Docs and release

- `CHANGELOG.md` `[Unreleased]`: Added (workspace map and per-page graph;
  pasting a link to a knot page now inserts a page link), plus a note that
  one migration runs and the graph fills in over the minutes after the
  upgrade while existing pages are re-indexed, and that links pasted before
  the upgrade stay ordinary links.
- `ARCHITECTURE.md`: `doc_links` in the table list.
- Plan in `docs/superpowers/plans/`, outcome doc in
  `docs/superpowers/research/`, row in `docs/superpowers/README.md`, per
  `CONTRIBUTING.md`.

## Calls made in this design (not discussed with the owner)

- Links only by default; the page tree is an opt-in toggle on the map.
- Colour by top-level section; size by number of linked pages.
- Orphans shown by default.
- Per-page view as a right-hand drawer like History, depth 1 by default
  with a 2-step option, navigation inside it keeps it open.
- Entry points: sidebar footer/header link, command palette, action-row
  button.
- No arrows on lines; direction shows only in the "Links to / Linked from"
  lists.
- Backfill by raising `RENDERER_VERSION` instead of a dedicated sweep or a
  SQL migration that regex-scans the Markdown cache (the regex would count
  links in code blocks).
- Edges-only endpoint, nodes from the existing doc list.
- Paste: a bare URL with nothing selected gets the page's title as text
  (the URL when the title isn't cached); URLs among other text keep their
  text; only readable pages are converted, nothing while the readable set
  loads; plain paste and code keep today's behaviour; links already
  `knot://` are skipped instead of detecting knot by `data-pm-slice`; the
  short-code rewrite is a separate undo step; at most 20 codes looked up
  per paste; all routes converge in one step after the Link paste rule.

## Left to the builder

- Exact force parameters, radii, label threshold, palette values (within
  the contrast rule above).
- Whether the simulation runs in a Web Worker. Target: smooth at 2,000
  pages, usable at 5,000 on a mid-range laptop; move it to a worker only if
  measurement says so.
- The index-based response encoding (section 4), if measured worthwhile.
- File and component names beyond those fixed above.
