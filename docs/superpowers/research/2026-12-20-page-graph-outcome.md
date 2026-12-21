# Outcome: page graph and pasted page links

**Date:** 2026-12-20
**Issue:** none
**Spec:** [specs/2026-12-20-page-graph-design.md](../specs/2026-12-20-page-graph-design.md)
**Plan:** [plans/2026-12-20-page-graph.md](../plans/2026-12-20-page-graph.md)
**Goal:** Show how pages link to each other: a workspace map at `/graph` and a per-page graph drawer, both built from an index of the page links (`knot://doc/<id>`) in every page's Markdown. Pasting a link to a knot page (a short link from Copy link or a `/doc/<id>` address) inserts a page link, as `[[` does, so pasted links count in the graph too.

## What landed

- **Migration** `20261220120000_doc_links`. It creates `doc_links (workspace_id, source_doc_id, target_doc_id)`, primary key `(source_doc_id, target_doc_id)`, every FK `ON DELETE CASCADE`, and the indexes `doc_links_workspace (workspace_id)` and `doc_links_target (target_doc_id)`, so the cascade from a purged page finds its rows by index. The FKs need `SHARE ROW EXCLUSIVE` on `documents` and `workspaces`, taken through `knot_lock_tables` under `SET LOCAL lock_timeout = '5s'`. The table is in `migrations_apply` (table list and a lock-lint test) and in `e2e/support/reset.ts` TABLES.
- **Markdown** (`knot-markdown/src/links.rs`): `doc_link_target(&str) -> Option<Uuid>` and `doc_link_targets(&str) -> Vec<Uuid>`, moved out of `routes/public.rs` with their tests. Targets are deduplicated in first-appearance order; links in code and images don't count. `RENDERER_VERSION` is 3.
- **Storage** (`knot-storage/src/links.rs`): `LinkStore`, `PgLinkStore`, `LinkStoreError`.
  - `replace_for_doc(ws, source, targets)` replaces a page's set in one transaction (opened with `knot_storage::begin`), dropping self-links, unknown targets and targets in another workspace.
  - `list_for_workspace(ws, hidden)` drops archived pages, templates and hidden ids at either end, ordered for a stable answer.
- **Server.**
  - `render_and_index` (`routes/api/markdown.rs`) writes a page's links on every refresh, next to its tasks. A failed link write leaves the cache row stale, so the sweep retries it. Duplicate and import trigger the same reindex.
  - Backfill: raising `RENDERER_VERSION` to 3 makes the existing sweep re-render every page, which fills `doc_links` for pages saved before the upgrade (about 3 minutes per 1,000 pages).
  - `GET /api/graph` (`routes/api/graph.rs`) → `{"links": [[source, target], …]}`. Two passes, as search and tasks do: the visibility deny-list in SQL, then `visibility_covering` over every id returned, keeping only edges whose two ends are readable. A visibility error answers 500, never an unfiltered list. Any member, viewers too; API keys need `read`; in `SUBTREE_OK`, so a subtree key sees only its subtree; not rate limited.
- **Web.**
  - Graph data (`features/graph/`): `graph.api.ts`, the `GraphLinks` valibot schema, `buildGraph` (nodes from the `["docs"]` list, sections by top-level page, degree, edges to unknown pages dropped), `neighbourhood`, `linkLists`, `treeEdges`. `useGraphData` reads `["docs"]` and `["graph"]`, refetches on mount and on every window focus, and keeps the last built graph through a failed refetch.
  - Drawing: `--color-graph-1` … `--color-graph-8` in all 13 skins (each at least 3:1 against that skin's `--color-bg`), `graphDraw.ts` (node radius, label text, section colours), `useGraphSimulation` (d3-force) and `GraphCanvas` (canvas, d3-zoom, hover, drag, a pointer hit test, reduced motion settled in chunks per frame).
  - Workspace map `/graph` (`GraphPage`): finder combobox (`PageFinder`, ranked as the `[[` picker ranks), Orphans and Page tree switches, zoom and fit buttons, and a selection card with "Links to" and "Linked from" as real links (`LinkLists`). `?focus=<id>` selects and centres a page once and is then removed from the address.
  - Entry points: a Graph icon in the new sidebar's footer and a Graph link in the classic sidebar header (both `sidebar-graph`), and "Go to Graph" in the command palette.
  - Per-page drawer (`GraphDrawer`, lazy-loaded so d3 stays out of the page chunk): the `open-graph` button in the page's action row (not on archived pages or templates), depth 1 or 2, the same lists, and "Open full map". Opening another page prefetches it and then navigates, so the drawer stays open on the new page; the latest click wins and closing cancels a pending one.
  - Paste (`knotUrl.ts`, `PastedPageLinksExtension.ts`): same-origin `/doc/<uuid>` URLs and short links become `knot://doc/<id>` links in one `appendTransaction` step for every paste route. A bare URL pasted on a caret takes the page's title as its text. Short links are looked up after the paste (at most 20 distinct codes), tracked by Yjs relative positions, and rewritten as their own undo step. Plain paste, code, `knot://` links, unreadable pages and an unknown readable set are left alone.
  - All UI strings are in `features/graph/copy.ts`.
- **Docs.** CHANGELOG `[Unreleased]` (Upgrading, Added), the `doc_links` line in `ARCHITECTURE.md`, this note and the README row.

## Tests

- Markdown (`crates/knot-markdown/tests/links.rs`): `target_accepts_sentinel_with_trailing_parts`, `target_rejects_other_urls`, `targets_dedupe_in_first_appearance_order`, `targets_ignore_code_and_images`, `targets_inside_tables_and_lists_count`.
- Storage (`crates/knot-storage/tests/links.rs`): `replace_sets_and_replaces_the_set`, `replace_drops_self_unknown_and_other_workspace_targets`, `list_skips_archived_templates_and_hidden`, `purge_cascades_both_ends`, `concurrent_replace_does_not_conflict`, `links_store_begins_through_the_helper`; `migrations_apply` gains `doc_links` and `doc_links_migration_takes_its_lock_through_the_helper`.
- Server: `crates/knot-server/tests/graph_integration.rs` (`graph_lists_links_between_readable_pages`, `viewer_gets_the_graph`, `restricted_page_never_appears_at_either_end`, `page_created_after_the_snapshot_is_checked_again`, `archived_and_template_pages_are_left_out`, `subtree_key_sees_only_its_subtree`); `refresh_sweep.rs` (`sweep_fills_links_for_pages_rendered_by_an_older_version`, `sweep_leaves_a_page_stale_when_its_link_write_fails`); `markdown_import_integration.rs` (`import_indexes_page_links`); the `SUBTREE_OK` and rate-limit tables pin `/api/graph`.
- Web: `buildGraph.test.ts`, `useGraphData.test.tsx`, `graphDraw.test.ts`, `tokens.test.ts` (palette contrast in every skin), `GraphCanvas.test.tsx`, `GraphPage.test.tsx`, `GraphDrawer.test.tsx`, `DocPage.graphChunk.test.tsx` (a failed drawer chunk closes the drawer, not the page), `DocPage.archived.test.tsx` (no Graph button on archived pages), the entry-point tests in `SidebarFooter.test.tsx`, `DocTree.layout.test.tsx` and `CommandPalette.test.tsx`, `knotUrl.test.ts`, and `PastedPageLinksExtension.test.ts` (every row of the paste table, short-link rewrite, undo steps, peer edits during the lookup, a peer's mirrored paste, a Y.Doc listener that dispatches during the paste).
- e2e: `e2e/flows/page-graph.spec.ts` ("map shows a link made with [[", "drawer navigates and stays open") and `e2e/flows/paste-page-link.spec.ts` (Copy link on one page, paste into another, a page link with its title, the link in `/api/graph`); `mobile.spec.ts` checks the twelfth action-row control, `open-graph`, is in the viewport.

## Deviations from the spec and plan

- **Sorted link list.** `list_for_workspace` orders its result, which the plan didn't ask for, so the answer is stable.
- **Sweep test.** The plan's test waited for the sweep's next pass; the sweep idles 10 minutes, so the test asserts that `stale_ids` finds the page again and then refreshes it directly, as the existing sweep-retry test does.
- **A failed link write marks the page stale**, and duplicate and import trigger a reindex, so the sweep and those routes fill links as spec §2 asks (settled by the controller in Task 3).
- **Graph freshness.** `refetchOnWindowFocus: "always"`: with the app's 30 s stale time, `true` would not refetch on focus as spec §9 says. While a retry after an error is in flight the views show loading, and a failed background refetch keeps the last graph on screen instead of the error screen (error only while nothing has loaded yet).
- **Section colours** are worked out over the whole workspace and passed to `GraphCanvas` as an optional `colours` map, so a page has the same colour in the map and in the drawer. The drawer's canvas sits on `--color-bg`, the background the palette's contrast rule is measured against.
- **Canvas behaviour added in review:** each pointer's press is tracked (a second pointer or a lost capture no longer strands a drag); a press whose release never reached the canvas ends on the next move; the hit test picks the dot that contains the point; pages that link each other get one line (direction shows only in the lists); `centreOn` zooms in to at least the label zoom and keeps the page centred until the layout settles or the user pans, zooms, fits or presses the canvas. Builder's choices: charge strength −60, link distance 40.
- **Map extras:** copy keys `findPlaceholder`, `findNoMatch`, `loading` and `untitled` beyond the plan's list; on phones the control bar is offset past the menu button; the sidebar footer wraps its icons onto their own row at narrow widths so the Graph icon fits the 200 px minimum sidebar; focus moves to the Orphans switch or the finder when the control that held it disappears.
- **Drawer extras:** the drawer is wrapped in an `ErrorBoundary` (which gained `fallback` and `onError` props), so a failed chunk load closes the drawer instead of the page; DocPage forgets that the drawer was open whenever the page can't show it (loading, no access, archived, template); a selection removed by a depth change or refetch is dropped.
- **Paste:** the plain-paste latch lives in the extension, so the test fixture covers it; the code check looks only at where the paste lands, so a paste over a selection that merely contains inline code still converts; ids are lowercased so the href matches what `[[` writes; pending short-link records live for one dispatch; undo capture is stopped both before and after the rewrite, so typing right after it is its own undo step. Resolved short links are not checked against the readable set: the server's resolve answers 404 for a page the caller can't read.
- **Short links never resolved in the real editor (found by the e2e, fixed in Task 12).** The pending records were cleared by the next dispatch, and in KnotEditor one comes before the plugin view takes them: y-sync writes the paste into the Y.Doc from its plugin view, and KnotEditor's Y.Doc update listener dispatches a highlight refresh from inside that write. The unit fixture has no such listener, so every unit test passed while a pasted short link stayed an ordinary link in the app. Records now survive dispatches that don't change the document (the view still takes them once, by identity), with a regression test that adds such a listener.
- **knot-api skill not updated**, per the spec's non-goal "REST API docs for agents".
- **e2e:**
  - The drawer test seeds its link through the Markdown API instead of typing `[[`. Each test bootstraps its own owner under `beforeEach(reset)`, and the `[[` path is already covered by the map test.
  - "Open full map" is asserted by its `href` (`/graph?focus=<id>`) and by the map selecting that page, since the map removes `?focus=` from the address at once.
  - The paste spec grants clipboard permissions on the `page` fixture's context instead of making a context with `browser.newContext()`, so the project's edit-mode `storageState` applies.
  - Both new specs answer the one-time sidebar card (`answerLayoutCard`).
  - The local run used a Docker-only throwaway stack (knot image, tmpfs Postgres with a `knot_e2e_page_graph` database, Dex, Vite in a container) instead of a host-built `knot-server`.

## Deferred

- **A "Linked from" list on the page itself** (backlinks under the content), beyond the drawer and the map.
- **Converting links pasted before the upgrade.** They stay ordinary `https://` links and don't count in the graph; pasting them again or linking with `[[` fixes one.
- The graph over MCP and in the REST API docs for agents (spec non-goals).
- Moving the simulation into a Web Worker, if measurement on large workspaces asks for it.

## Carryforward

- Release notes: the CHANGELOG's Upgrading entry carries the migration, the background backfill (about 3 minutes per 1,000 pages) and the rollback (`DROP TABLE doc_links`, `DELETE FROM _sqlx_migrations WHERE version = 20261220120000`, then `SELECT set_config('knot.renderer_version', '2', true)` and `UPDATE doc_markdown_cache SET renderer_version = 2 WHERE renderer_version > 2`, all in one transaction). The renderer-version reset matters: without it the rows keep version 3, so after a later re-upgrade the sweep (`stale_ids(3)`) skips every page nobody edited while rolled back, and those pages never get their links back into the recreated, empty `doc_links`. Setting 2 rather than letting the trigger stamp 1 spares 0.14.0 a re-render, since version 3 writes the same Markdown. Copy it into the Helm chart README's upgrading section at release time.
