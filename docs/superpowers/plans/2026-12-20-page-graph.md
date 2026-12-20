# Page graph and pasted page links Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An Obsidian-style graph of page links (a `/graph` workspace map and a per-page drawer), fed by a server-side link index, plus pasting a link to a knot page inserts a real `knot://doc/<id>` page link.

**Architecture:** The reindex worker's `render_and_index` writes each page's link targets into a new `doc_links` table; a `RENDERER_VERSION` bump backfills existing pages through the existing sweep. `GET /api/graph` returns the visibility-filtered edges; the web app joins them with the cached doc list, lays them out with d3-force and draws them on a canvas, with keyboard-reachable link lists beside it. A new editor extension, ordered after every paste rule, rewrites pasted knot URLs into page links (short codes after an async lookup).

**Tech Stack:** Rust (axum, sqlx 0.9, pulldown-cmark), Postgres 18, React 19 + TypeScript, TanStack Query 5, Tiptap 3 / ProseMirror / y-tiptap, d3-force/d3-zoom/d3-quadtree/d3-selection 3, Vitest + jsdom, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-20-page-graph-design.md` (approved 2026-12-20). Section numbers below (§N) refer to it.

## Global Constraints

- Work in the worktree `/home/chris/odc/knot-wt-page-graph`, branch `feat/page-graph`. Commits are allowed there; pushing is the user's.
- Integration tests use `knot_test_support::fresh_db()`; never testcontainers. Before any DB test run `timeout 10 docker info`; if Docker is down, stop and ask the user to start Docker Desktop. Never run tests or e2e against the user's `knot-dev-postgres` volume: use a throwaway compose project (`COMPOSE_PROJECT_NAME=knot-claude-e2e`, `postgres:18-alpine`, tmpfs, `shm_size: 2gb`, port `55432`, `KNOT_TEST_DATABASE_URL=postgres://knot:knot@127.0.0.1:55432/knot`).
- `cargo nextest` may be missing outside `nix develop`; `cargo test -p <crate> --test <file>` is equivalent for single files.
- Web: install with `cd web && npx --yes pnpm@11.29.1 install --frozen-lockfile` (the worktree has no `node_modules`; don't use main's). Run tests as `NODE_OPTIONS=--no-experimental-webstorage ./node_modules/.bin/vitest run <files>`. Lint: `./node_modules/.bin/tsc --noEmit` and `./node_modules/.bin/eslint src --max-warnings 0` (eslint is not in `make lint`).
- Migrations are forward-only; never edit a landed one.
- A doc's edges are sent only when both ends are readable; on a visibility error answer 500, never an unfiltered list (§4).
- No new third-party code beyond the four d3 packages already resolved through mermaid, pinned as direct deps: `d3-force ^3.0.0`, `d3-quadtree ^3.0.1`, `d3-selection ^3.0.0`, `d3-zoom ^3.0.0`; dev: `@types/d3-force ^3.0.10`, `@types/d3-quadtree ^3.0.6`, `@types/d3-selection ^3.0.11`, `@types/d3-zoom ^3.0.8`. `pnpm dedupe --check` must pass (CI runs it).
- Graph palette: 8 colours (`--color-graph-1` … `--color-graph-8`), `#rrggbb`, in all 13 `[data-skin]` blocks of `tokens.css`, each ≥ 3:1 against that skin's `--color-bg`.
- Node radius `min(4 + 1.5·√degree, 16)` px; labels truncated to 32 characters plus `…`; an empty title shows as "Untitled".
- Paste: at most 20 distinct short codes looked up per paste; plain paste (Ctrl/Cmd+Shift+V) and code blocks/marks keep today's behaviour; a link whose href already starts with `knot://` is never touched (§8).
- UI copy is English, no translation layer; each feature keeps its strings in a `copy.ts`.
- Commit messages: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **`GET /api/graph` fails or the session ended** (500, 401, offline): both views must show "Couldn't load the graph." with a Retry button, not an empty canvas that reads as "no links". Pinned in Task 8 and Task 9.
2. **A large workspace** (5,000 pages, 25,000 links): building the graph and a depth-2 neighbourhood must stay fast enough to not freeze the tab. Pinned in Task 5 (`buildGraph` + `neighbourhood` on 5,000/25,000 under 300 ms).
3. **Switching skin while the graph is open**: colours must follow the new skin without a reload. Pinned in Task 6.
4. **A knot URL inside prose with trailing punctuation or brackets** ("see (https://host/aB3cdE2).", "…/doc/<id>/permissions,"): it must convert like a bare one, and the punctuation must stay plain text. Pinned in Task 10.
5. **Odd titles**: empty, 200 characters, emoji icon, or a title that looks like a URL or domain ("README.md"). Labels must truncate and show "Untitled", and a pasted link's inserted title must not be re-linked. Pinned in Task 6 (labels) and Task 10 (paste).

---

### Task 1: Link extraction in knot-markdown

**Files:**
- Create: `crates/knot-markdown/src/links.rs`, `crates/knot-markdown/tests/links.rs`
- Modify: `crates/knot-markdown/src/lib.rs:3-13` (add `pub mod links;` between `legacy` and `normalise`), `crates/knot-server/src/routes/public.rs:99,395,476-505` (use the moved functions; delete the local ones and their three tests at `:994-1020`)

**Interfaces:**
- Produces: `pub fn doc_link_target(url: &str) -> Option<Uuid>` (strip `DOC_URL_PREFIX`, cut at the first `?`, `#` or `/`, parse a UUID) and `pub fn doc_link_targets(md: &str) -> Vec<Uuid>` (pulldown-cmark with `ENABLE_STRIKETHROUGH | ENABLE_TABLES | ENABLE_TASKLISTS`, `Event::Start(Tag::Link { dest_url, .. })` only, deduped, first-appearance order).

- [ ] **Step 1: Write the failing tests** in `crates/knot-markdown/tests/links.rs` (`//!` header like `tests/slug.rs`):
  - `target_accepts_sentinel_with_trailing_parts`: `doc_link_target(&format!("knot://doc/{id}"))`, `…/{id}#h`, `…/{id}?x=1` and `…/{id}/permissions` all equal `Some(id)`.
  - `target_rejects_other_urls`: `https://example.com`, `knot://doc/not-a-uuid`, `knot://board/<uuid>.svg` and `knot://user/<uuid>` give `None`.
  - `targets_dedupe_in_first_appearance_order`: `"[a](knot://doc/B) [b](knot://doc/A) [c](knot://doc/B)"` gives `vec![B, A]`.
  - `targets_ignore_code_and_images`: a fenced code block containing `[x](knot://doc/A)`, an inline `` `[x](knot://doc/A)` ``, and `![img](knot://doc/A)` give `vec![]`.
  - `targets_inside_tables_and_lists_count`: a GFM table cell and a task item each linking `C` give `vec![C]`.
- [ ] **Step 2: Run** `cargo test -p knot-markdown --test links`. Expected: FAIL (module `links` not found).
- [ ] **Step 3: Implement** `links.rs` by moving `parse_doc_link` and `collect_doc_link_targets` from `public.rs` under the names above. In `public.rs`, `use knot_markdown::links::{doc_link_target, doc_link_targets};` and replace the call sites at `:99` and `:395`.
- [ ] **Step 4: Run** `cargo test -p knot-markdown --test links` and `cargo test -p knot-server --lib routes::public`. Expected: PASS. The two `render_markdown_*` tests still pass.
- [ ] **Step 5: Commit**: `refactor(markdown): move page-link extraction into knot-markdown`.

### Task 2: `doc_links` table and `LinkStore`

**Files:**
- Create: `migrations/<ts>_doc_links.sql` (`make migrate.create NAME=doc_links`), `crates/knot-storage/src/links.rs`, `crates/knot-storage/tests/links.rs`
- Modify: `crates/knot-storage/src/lib.rs` (`pub mod links;` between `lexorank` and `markdown_cache`; `pub use links::{LinkStore, LinkStoreError, PgLinkStore};` after the `grant_store` re-export), `crates/knot-server/src/lib.rs` (AppState field + `in_memory()` `links: None` + `with_pool()` construction), `crates/knot-storage/tests/migrations_apply.rs` (table list `:60-95`: add `"doc_links"` between `"doc_history_state"` and `"doc_markdown_cache"`; add a lock-lint test), `e2e/support/reset.ts:45-76` (add `"doc_links"` to `TABLES` before `"doc_markdown_cache"`)

**Interfaces:**
- Produces (knot-storage):
  ```rust
  #[derive(Debug, Error)] pub enum LinkStoreError { #[error("sqlx: {0}")] Sqlx(#[from] sqlx::Error) }
  #[async_trait] pub trait LinkStore: Send + Sync + 'static {
      /// Replace the page's outgoing links. Keeps only targets that are pages
      /// of `workspace_id` other than the source; duplicates collapse.
      async fn replace_for_doc(&self, workspace_id: Uuid, source_doc_id: Uuid, targets: &[Uuid]) -> Result<(), LinkStoreError>;
      /// Every (source, target) pair whose two pages are alive, not templates
      /// and not in `hidden`.
      async fn list_for_workspace(&self, workspace_id: Uuid, hidden: &[Uuid]) -> Result<Vec<(Uuid, Uuid)>, LinkStoreError>;
  }
  pub struct PgLinkStore { pool: PgPool }  impl PgLinkStore { pub fn new(pool: PgPool) -> Self }
  ```
- Produces (knot-server): `AppState.links: Option<Arc<dyn knot_storage::LinkStore>>`.

- [ ] **Step 1: Write the migration** following `migrations/20261114120000_user_favorites.sql`: `SET LOCAL lock_timeout = '5s';`, then `SELECT knot_lock_tables('doc_links', ARRAY['documents', 'workspaces']::regclass[], 'SHARE ROW EXCLUSIVE');`, then the §1 DDL (PK `(source_doc_id, target_doc_id)`, indexes `doc_links_workspace` and `doc_links_target`), with a comment that `doc_links_target` serves the purge cascade.
- [ ] **Step 2: Write the failing storage tests** in `crates/knot-storage/tests/links.rs` (setup copied from `tests/tasks.rs:10-26`; distinct sibling sort keys via `sort_key_between`):
  - `replace_sets_and_replaces_the_set`: replace A→[B,C], then A→[C]; `list_for_workspace(ws, &[])` gives `[(A,C)]`.
  - `replace_drops_self_unknown_and_other_workspace_targets`: A→[A, random uuid, D-in-other-workspace, B, B] gives exactly `[(A,B)]`.
  - `list_skips_archived_templates_and_hidden`: with A→B, A→C, A→D, archive B, `set_template(C, true)`, and pass `&[D]`: result `[]`. Restore B: `[(A,B)]` comes back.
  - `purge_cascades_both_ends`: archive, `begin_purge`, `purge` B; `SELECT count(*) FROM doc_links WHERE source_doc_id = $1 OR target_doc_id = $1` gives 0.
  - `concurrent_replace_does_not_conflict`: two `replace_for_doc(A, [B])` joined with `tokio::join!` both return `Ok`.
  - `links_store_begins_through_the_helper`: `include_str!("../src/links.rs")` contains `crate::begin(&self.pool)` and not `.begin()` (copy `tests/favorites.rs:311-322`).
- [ ] **Step 3: Write the failing migration tests**: the table-list edit above, and `doc_links_migration_takes_its_lock_through_the_helper` copying `user_sidebar_layout_migration_takes_its_lock_through_the_helper` (`:4671-4690`).
- [ ] **Step 4: Run** `cargo test -p knot-storage --test links` and `cargo test -p knot-storage --test migrations_apply`. Expected: links FAIL (no module); `migrations_apply_cleanly` passes only once the migration exists.
- [ ] **Step 5: Implement `PgLinkStore`.** `replace_for_doc`: in one `crate::begin(&self.pool)` transaction, `DELETE FROM doc_links WHERE source_doc_id = $1`, then `INSERT INTO doc_links (workspace_id, source_doc_id, target_doc_id) SELECT $1, $2, d.id FROM documents d WHERE d.id = ANY($3) AND d.workspace_id = $1 AND d.id <> $2 ON CONFLICT DO NOTHING`. `list_for_workspace`: join `documents` twice (source s, target t) with `archived_at IS NULL AND NOT is_template` on both, and `NOT (l.source_doc_id = ANY($2)) AND NOT (l.target_doc_id = ANY($2))`. Wire `AppState.links`.
- [ ] **Step 6: Run** both test files, plus `cargo test -p knot-storage --test documents every_documents_foreign_key_cascades`. Expected: PASS.
- [ ] **Step 7: Commit**: `feat(storage): doc_links table and LinkStore`.

### Task 3: Index links on every refresh; backfill by renderer version

**Files:**
- Modify: `crates/knot-server/src/routes/api/markdown.rs:286-337` (`render_and_index`), `crates/knot-markdown/src/lib.rs:17-22` (`RENDERER_VERSION = 3` and a doc line "Version 3 adds the page-link index (`doc_links`)."), `crates/knot-server/src/reindex.rs:1-36` (module doc mentions links)
- Test: `crates/knot-server/tests/refresh_sweep.rs`, `crates/knot-server/tests/markdown_import_integration.rs`

**Interfaces:**
- Consumes: `doc_link_targets` (Task 1), `AppState.links`, `LinkStore::replace_for_doc` (Task 2).
- Produces: `async fn index_links(state: &AppState, doc_id: Uuid, markdown: &str) -> bool` (private; looks up the workspace with `docs.get(doc_id)`, logs and returns false on failure, returns true when `state.links` is `None`).

- [ ] **Step 1: Write the failing tests.**
  - In `markdown_import_integration.rs` (uses `wire_rooms` and `post_import`): `import_indexes_page_links`. Create A and B, POST `[b](knot://doc/{B})` to A with `mode=replace`, then assert `PgLinkStore::list_for_workspace(ws, &[])` gives `[(A,B)]`. A second replace with plain text gives `[]`. The import refreshes synchronously, so no polling is needed.
  - In `refresh_sweep.rs`:
    - `sweep_fills_links_for_pages_rendered_by_an_older_version`: `target = h.empty_page("a")`, `source = h.page("b", "[t](knot://doc/{target})\n")`, `h.start_sweep()`, `h.wait_until_rendered(&[source])`, then the link list contains `(source, target)`.
    - `sweep_leaves_a_page_stale_when_its_link_write_fails`: a `FlakyLinks` wrapper modelled on `FlakyTasks` (`:400-477`), installed with `h.state.links = Some(..)` and `fail_next(1)`. After the sweep the row's version is `STALE`. On the next pass it becomes `RENDERER_VERSION` and the link exists.
- [ ] **Step 2: Run** `cargo test -p knot-server --test markdown_import_integration import_indexes_page_links` and `cargo test -p knot-server --test refresh_sweep`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement.** In `render_and_index`, after the `if !newest || task_index == TaskIndex::Skip { return Ok(text) }` guard, compute `let links_ok = index_links(state, doc_id, &text).await;`. Make it independent of the `(Some(tasks), Some(docs)) else` early return: compute `tasks_ok` (true when the stores are absent), and call `mark_stale` when `!(tasks_ok && links_ok)`. Raise `RENDERER_VERSION` to 3.
- [ ] **Step 4: Run** the two files above plus `cargo test -p knot-server --test tasks_live_reindex --test duplicate_integration --test markdown_compat`. Expected: PASS. Those tests use `RENDERER_VERSION` symbolically.
- [ ] **Step 5: Commit**: `feat(server): index page links on refresh; renderer version 3 backfills them`.

### Task 4: `GET /api/graph`

**Files:**
- Create: `crates/knot-server/src/routes/api/graph.rs`, `crates/knot-server/tests/graph_integration.rs`
- Modify: `crates/knot-server/src/routes/api/mod.rs:8-30,37-51` (`pub mod graph;` between `grants` and `history`; `.merge(graph::router())`), `crates/knot-server/src/auth/scope.rs:203-207` (add `(Method::GET, "/api/graph"),` to `SUBTREE_OK` after `/api/search`), `crates/knot-server/src/rate_limit/http.rs:502-530` (add `(Method::GET, "/api/graph")` to the `unlimited` list)

**Interfaces:**
- Consumes: `LinkStore::list_for_workspace` (Task 2).
- Produces: `GET /api/graph` → `200 {"links": [[source_id, target_id], …]}`, order unspecified. Write the route literally as `.route("/api/graph", get(graph))`; `every_api_route_is_classified_for_subtree_keys` scans source text.

- [ ] **Step 1: Write the failing integration tests** in `graph_integration.rs`. Base them on the `World` helpers of `archive_integration.rs` and `wire_rooms` from `markdown_import_integration.rs`, and seed links by POSTing Markdown:
  - `graph_lists_links_between_readable_pages`: A→B, B→C; the owner gets both pairs.
  - `viewer_gets_the_graph`: a viewer member gets the same pairs.
  - `restricted_page_never_appears_at_either_end`: R restricted by the owner, A→R, R→A; viewer bob gets `[]`.
  - `page_created_after_the_snapshot_is_checked_again`, the §4 two-pass recipe:
    1. alice restricts R;
    2. bob calls GET `/api/graph`, which caches his snapshot;
    3. alice creates S under R;
    4. alice imports `[s](knot://doc/S)` into P, which bob can read;
    5. bob's next GET does not contain S anywhere.
  - `archived_and_template_pages_are_left_out`: A→B with B archived, and A→T with T a template: `[]`.
  - `subtree_key_sees_only_its_subtree`: a key with root X (`subtree_key` helper pattern from `api_keys_integration.rs:3666`), with X→X1 and A→X1 seeded. Bearer GET gives `[[X,X1]]`.
- [ ] **Step 2: Run** `cargo test -p knot-server --test graph_integration`, plus `cargo test -p knot-server --lib auth::scope` and `--lib rate_limit::http` (the scope test fails until the table row exists). Expected: FAIL (404 / unclassified route).
- [ ] **Step 3: Implement** `graph.rs` after `routes/api/tasks.rs` `list_mine`:
  1. take `AuthContext`, `state.links` and `state.acl` (500 if absent);
  2. pass 1: `acl.visibility(..).hidden_ids()` → `list_for_workspace`;
  3. pass 2: `acl.visibility_covering(.., &ids_at_either_end)`, then keep the pairs whose two ends are `readable()`;
  4. answer `Json(GraphResponse { links })`, where `links: Vec<[Uuid; 2]>`. Use a local `fn internal()`.
- [ ] **Step 4: Run** the three commands above plus `cargo test -p knot-server --test api_keys_integration subtree_ok_rows_match_the_real_router_methods`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(server): GET /api/graph returns the links between pages the caller can read`.

### Task 5: Graph data on the client

**Files:**
- Modify: `web/package.json` and `web/pnpm-lock.yaml` (the d3 deps from Global Constraints, added with `npx --yes pnpm@11.29.1 add …` / `add -D …`), `web/src/lib/validators.ts` (schema `GraphLinks`)
- Create: `web/src/features/graph/graph.api.ts`, `web/src/features/graph/buildGraph.ts`, `web/src/features/graph/buildGraph.test.ts`, `web/src/features/graph/useGraphData.ts`, `web/src/features/graph/useGraphData.test.tsx`

**Interfaces:**
- Produces:
  ```ts
  // validators.ts
  export const GraphLinks = v.object({ links: v.array(v.tuple([v.string(), v.string()])) });
  export type GraphLinks = v.InferOutput<typeof GraphLinks>;
  // graph.api.ts
  export const graphApi: { links(): Promise<ApiResult<GraphLinks>> };
  // buildGraph.ts
  export type GraphNode = { id: string; title: string; icon: string | null; parentId: string | null; section: string; degree: number };
  export type GraphEdge = { source: string; target: string };
  export type Graph = { nodes: GraphNode[]; edges: GraphEdge[]; byId: ReadonlyMap<string, GraphNode> };
  export function buildGraph(docs: readonly Doc[], links: readonly (readonly [string, string])[]): Graph;
  export function neighbourhood(graph: Graph, centreId: string, depth: 1 | 2): Graph;
  export function treeEdges(graph: Graph): GraphEdge[];          // parent→child where both are nodes
  export function linkLists(graph: Graph, id: string): { linksTo: GraphNode[]; linkedFrom: GraphNode[] }; // by title, localeCompare
  // useGraphData.ts
  export type GraphData = { status: "loading" | "error" | "ready"; graph: Graph | null; retry: () => void };
  export function useGraphData(): GraphData;
  ```
- Rules:
  - `section` is the top-level ancestor's id. Walk `parentId` with a visited set; a cycle or a parent missing from `docs` ends the walk at the current page.
  - `degree` counts distinct neighbours in either direction.
  - Edges whose end is not in `docs` are dropped. A→B and B→A give two edges but degree 1 each.
  - Nodes keep the doc list's order, which is sidebar order within each parent.
  - `useGraphData` runs `useQuery(["docs"], docsApi.list)` and `useQuery(["graph"], graphApi.links)`, both with `refetchOnMount: "always"` and `refetchOnWindowFocus: true`. Its status is `error` when either answer has `error` or the query errors, and `retry` refetches both.

- [ ] **Step 1: Write the failing tests** in `buildGraph.test.ts`:
  - `drops edges to unknown pages`
  - `sections follow the top ancestor, a hidden parent starts its own section, a parent cycle ends`
  - `degree counts distinct neighbours both ways`
  - `neighbourhood depth 1 and 2 ignores direction and induces edges`
  - `linkLists splits by direction and sorts by title`
  - `treeEdges only between nodes`
  - `5,000 pages and 25,000 links build and take a depth-2 neighbourhood in under 300 ms`: a deterministic generator, measured with `performance.now()`.
- [ ] **Step 2: Write the failing tests** in `useGraphData.test.tsx`, stubbing fetch like `SidebarFooter.test.tsx`:
  - `ready with nodes and edges`
  - `error when /api/graph answers 500, and retry refetches both`
  - `refetches on mount even with fresh cache`: prefill the cache, mount, assert the fetch was called.
- [ ] **Step 3: Run** `vitest run src/features/graph`. Expected: FAIL (modules missing).
- [ ] **Step 4: Implement** the four files. Add the deps, then run `npx --yes pnpm@11.29.1 dedupe --check`.
- [ ] **Step 5: Run** `vitest run src/features/graph`, `tsc --noEmit` and `eslint src --max-warnings 0`. Expected: PASS.
- [ ] **Step 6: Commit**: `feat(web): graph data model from the doc list and /api/graph`.

### Task 6: Graph palette and drawing helpers

**Files:**
- Modify: `web/src/styles/tokens.css` (add `--color-graph-1..8` to all 13 skin blocks), `web/src/styles/tokens.test.ts` (new `it`)
- Create: `web/src/features/graph/graphDraw.ts`, `web/src/features/graph/graphDraw.test.ts`

**Interfaces:**
- Produces:
  ```ts
  export const GRAPH_PALETTE_SIZE = 8;
  export const LABEL_MAX = 32;
  export const LABEL_ZOOM = 1.2;                      // labels for all nodes from this zoom up
  export function nodeRadius(degree: number): number; // min(4 + 1.5*sqrt(degree), 16)
  export function labelText(node: Pick<GraphNode, "title" | "icon">): string; // icon + " " + title; "Untitled"; >32 chars → first 32 + "…"
  export function sectionColours(graph: Graph): ReadonlyMap<string, number>;  // section id → palette index, in first-appearance order, cycled
  export type GraphTheme = { palette: string[]; accent: string; border: string; fg: string; fgMuted: string; bg: string };
  export function readGraphTheme(root?: HTMLElement): GraphTheme; // getComputedStyle(...).getPropertyValue("--color-…").trim()
  export function useGraphTheme(): GraphTheme;  // re-reads when useUi((s) => s.skin) changes
  ```

- [ ] **Step 1: Write the failing tests**:
  - `tokens.test.ts`: `every skin has 8 graph colours at 3:1 against its background`, reusing `skinColors()` and `contrast()` over `SKINS`.
  - `graphDraw.test.ts`:
    - `nodeRadius at 0, 1, 16 and 1000`: 4, 5.5, 10, 16.
    - `labelText for empty, 200-char, emoji-icon and URL-like titles`: "Untitled"; 32 chars + "…"; "🚀 Launch"; "README.md" unchanged.
    - `sectionColours cycles after 8`.
    - `useGraphTheme re-reads after a skin change`: render the hook, set `data-skin` and inline custom properties on `<html>`, call `useUi.setState({ skin })`, expect new values.
- [ ] **Step 2: Run** `vitest run src/styles/tokens.test.ts src/features/graph/graphDraw.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the palette: choose values per skin that pass the test. Then implement `graphDraw.ts`.
- [ ] **Step 4: Run** the same files. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(web): graph palette for every skin and drawing helpers`.

### Task 7: `GraphCanvas` and the simulation

**Files:**
- Create: `web/src/features/graph/useGraphSimulation.ts`, `web/src/features/graph/GraphCanvas.tsx`, `web/src/features/graph/GraphCanvas.test.tsx`

**Interfaces:**
- Consumes: `Graph`, `GraphEdge` (Task 5); `nodeRadius`, `labelText`, `sectionColours`, `useGraphTheme`, `LABEL_ZOOM` (Task 6).
- Produces:
  ```ts
  export type GraphCanvasHandle = { zoomBy(factor: number): void; fit(): void; centreOn(id: string): void };
  export type GraphCanvasProps = {
    graph: Graph; extraEdges?: GraphEdge[];          // page-tree lines, dashed, also in the simulation
    centreId?: string | null;                        // pinned at the centre, accent colour (drawer)
    selectedId: string | null; onSelect: (id: string | null) => void;
    onOpen: (id: string, newTab: boolean) => void; ariaLabel: string;
  };
  export const GraphCanvas: ForwardRefExoticComponent<GraphCanvasProps & RefAttributes<GraphCanvasHandle>>;
  export function useGraphSimulation(graph: Graph, extraEdges: GraphEdge[], opts: { pinnedId: string | null; reducedMotion: boolean; onTick: () => void }):
    { positions: ReadonlyMap<string, { x: number; y: number }>; find(x: number, y: number, radius: number): string | null; drag(id: string, x: number, y: number, phase: "start" | "move" | "end"): void };
  ```
- Behaviour (§5, §6):
  - Layout: `forceLink` + `forceManyBody` + `forceCenter` + `forceCollide(nodeRadius + 2)`. Positions are kept in refs.
  - Drawing: rAF only while the simulation is hot or during an interaction. Draw lines, then dots, then labels (all labels at zoom ≥ `LABEL_ZOOM`, otherwise only the hovered or selected node and its neighbours). The selected node and `centreId` are drawn in the accent colour with a 2 px ring.
  - Hover fades the non-neighbours to 0.15 alpha, and the hovered node's lines take the accent colour.
  - Mouse: click selects; a click on the selected node, or Enter with a selection, calls `onOpen(id, false)`; Ctrl/Cmd-click calls `onOpen(id, true)`. Dragging a node pins it and reheats the simulation.
  - `d3-zoom` on the canvas handles pan and pinch/wheel zoom. Hit testing goes through `find`.
  - `prefers-reduced-motion`: tick 300 times synchronously, then draw once.
  - The canvas has `role="img"` and `aria-label={ariaLabel}`.
  - In jsdom (`getContext` returns null, no `ResizeObserver`), skip drawing and sizing without throwing.

- [ ] **Step 1: Write the failing tests** in `GraphCanvas.test.tsx`, with `vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null)`:
  - `renders a labelled img canvas and survives a null context`
  - `reduced motion settles every node to a finite position without animation frames`: stub `matchMedia`; read positions through `useGraphSimulation` in a probe component.
  - `pinned centre stays at 0,0`
  - `find returns the nearest node within radius`
  - `zoomBy, fit and centreOn don't throw without a context`
- [ ] **Step 2: Run** `vitest run src/features/graph/GraphCanvas.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** both files.
- [ ] **Step 4: Run** it, plus `tsc --noEmit` and `eslint`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(web): force-directed graph canvas`.

### Task 8: Workspace map `/graph` and its entry points

**Files:**
- Create: `web/src/features/graph/copy.ts`, `web/src/features/graph/LinkLists.tsx`, `web/src/features/graph/PageFinder.tsx`, `web/src/features/graph/GraphPage.tsx` (default export), `web/src/features/graph/GraphPage.test.tsx`
- Modify: `web/src/routes.tsx:11-24,62-85` (lazy `GraphPage`; `{ path: "graph", … }` before `:code`), `web/src/features/workspace/SidebarFooter.tsx:55-70` (Graph `IconLink` after Templates, `Waypoints size={15}`, testid `sidebar-graph`), `web/src/features/workspace/ClassicSidebarHeader.tsx:106-112` (Graph link after Templates, `Waypoints size={14}`, testid `sidebar-graph`), `web/src/components/CommandPalette.tsx:138-143` (`{ id: "nav:graph", label: "Go to Graph", kind: "nav", … nav("/graph") }`), `web/src/features/workspace/SidebarFooter.test.tsx`, `web/src/features/docs/DocTree.layout.test.tsx`, `web/src/components/CommandPalette.test.tsx`

**Interfaces:**
- Consumes: `useGraphData`, `linkLists`, `treeEdges` (Task 5); `GraphCanvas`, `GraphCanvasHandle` (Task 7); `pageLinkCandidates(pages, query, null)` (`features/editor/pageLinkCandidates.ts`).
- Produces:
  - `LinkLists({ graph, id, onOpen }: { graph: Graph; id: string; onOpen: (id: string) => void })` renders "Links to" and "Linked from" as lists of `<a href="/doc/<id>">` links (testids `graph-links-to` and `graph-linked-from`), or "None".
  - `PageFinder({ graph, onPick }: { graph: Graph; onPick: (id: string) => void })` is an ARIA combobox copied from `features/permissions/MemberPicker.tsx` (input testid `graph-find`, options `graph-find-option`).
  - Copy (`copy.ts`):

    | Key | Text |
    |---|---|
    | title | "Graph" |
    | find | "Find a page" |
    | orphans | "Orphans" |
    | tree | "Page tree" |
    | zoomIn | "Zoom in" |
    | zoomOut | "Zoom out" |
    | fit | "Fit" |
    | linksTo | "Links to" |
    | linkedFrom | "Linked from" |
    | none | "None" |
    | noPages | "No pages yet" |
    | noLinks | "No links between pages yet. Type [[ in a page to link another." |
    | showOrphans | "Show orphans" |
    | loadError | "Couldn't load the graph." |
    | retry | "Retry" |
    | open | "Open full map" |
    | depth1 | "1 step" |
    | depth2 | "2 steps" |
    | pageNoLinks | "This page has no links yet." |

- Page behaviour (§6):
  - Layout: `absolute inset-0` inside `<main>`, with a control bar holding `PageFinder`, the Orphans switch (on, testid `graph-orphans`), the Page tree switch (off, testid `graph-tree`) and the zoom buttons. Both switches use the `role="switch"` pattern from `VersionView.tsx:305-325`.
  - The canvas gets `graph` with degree-0 nodes removed while Orphans is off, and `extraEdges={tree ? treeEdges(graph) : []}`.
  - With a page selected, a card with its title link and `LinkLists` (testid `graph-selection`) appears.
  - `?focus=<id>` selects and centres that page on load.
  - Canvas `aria-label`: `${n} pages, ${m} links`.
  - Opening a page navigates to `/doc/<id>`; a new tab uses `window.open`.
  - Empty and error states use the copy above, with testids `graph-empty` and `graph-error`, and a Retry button calling `retry`.

- [ ] **Step 1: Write the failing tests**:
  - `GraphPage.test.tsx` (fetch stub, `MemoryRouter` with `LocationProbe`, `getContext` → null):
    - `picking a page in the finder shows its links in the selection card`
    - `?focus selects the page`
    - `orphans off hides unlinked pages from the finder count and the aria-label`
    - `no links with orphans off shows the empty state and Show orphans restores them`
    - `a 500 from /api/graph shows the error state and Retry refetches`
    - `a link in the selection card navigates to the page`
  - `SidebarFooter.test.tsx`: `sidebar-graph` has href `/graph` and title "Graph".
  - `DocTree.layout.test.tsx`: `sidebar-graph` exists in the classic layout and in the tabs layout.
  - `CommandPalette.test.tsx`: typing "graph" shows `cmdk-item-nav:graph`, and Enter navigates to `/graph`.
- [ ] **Step 2: Run** `vitest run src/features/graph src/features/workspace/SidebarFooter.test.tsx src/features/docs/DocTree.layout.test.tsx src/components/CommandPalette.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** the files and edits above.
- [ ] **Step 4: Run** the same command, plus `tsc` and `eslint`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(web): workspace graph map at /graph`.

### Task 9: Per-page graph drawer

**Files:**
- Create: `web/src/features/graph/GraphDrawer.tsx`, `web/src/features/graph/GraphDrawer.test.tsx`
- Modify: `web/src/features/docs/DocPage.tsx` (import `Waypoints`; `const [graphOpen, setGraphOpen] = useState(false)`; button after History at `:584-592`: `{!archived && !meta.is_template && <IconButton data-testid="open-graph" label="Graph" onClick={() => setGraphOpen(true)}><Waypoints size={16} aria-hidden /></IconButton>}`; render `{graphOpen && id && !archived && !meta.is_template && <GraphDrawer docId={id} onClose={() => setGraphOpen(false)} />}` beside `HistoryDrawer` at `:683-687`), `web/src/features/docs/DocPage.archived.test.tsx:132` (add `"open-graph"` to the absent controls)

**Interfaces:**
- Consumes: `useGraphData`, `neighbourhood`, `linkLists` (Task 5); `GraphCanvas` (Task 7); `LinkLists` and `copy` (Task 8).
- Produces: `export function GraphDrawer({ docId, onClose }: { docId: string; onClose: () => void })`.
- Behaviour (§7):
  - Shell: copy `HistoryDrawer`'s shell exactly (backdrop and dialog at z-40, `role="dialog" aria-modal`, labelled by the "Graph" heading, close button, Escape, the Tab trap, focus returned to the opener, `max-md:w-full`). Testids `graph-backdrop`, `graph-drawer`, `graph-close`.
  - Depth: a two-button group "1 step" / "2 steps" with `aria-pressed` (testids `graph-depth-1` and `graph-depth-2`).
  - Content: the canvas uses `neighbourhood(graph, docId, depth)` with `centreId={docId}`, and `LinkLists` sits below it.
  - Footer: a `<Link to={`/graph?focus=${docId}`}>` "Open full map" (testid `graph-open-map`).
  - Empty and error states as in Task 8.
  - Opening another page first runs `await qc.prefetchQuery({ queryKey: ["doc", id], queryFn: () => docsApi.get(id) })`, then navigates. That way `DocPage` doesn't hit its loading early return, which would unmount the drawer, and the drawer stays open centred on the new page.

- [ ] **Step 1: Write the failing tests**:
  - `GraphDrawer.test.tsx`, modelled on `HistoryDrawer.test.tsx:402-467`:
    - `labelled modal dialog, Tab wraps, Escape closes and focus returns`
    - `depth 2 adds second-step pages to the lists' graph`: assert through the canvas `aria-label` counts.
    - `Open full map links to /graph?focus=<id>`
    - `opening a linked page prefetches it, then navigates, and the drawer stays open`
    - `error state with Retry`
  - `DocPage.archived.test.tsx`: `open-graph` absent on archived pages. Add a case: absent on a template.
- [ ] **Step 2: Run** `vitest run src/features/graph/GraphDrawer.test.tsx src/features/docs/DocPage.archived.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** the drawer and the DocPage edits.
- [ ] **Step 4: Run** the same tests and the whole `src/features/docs` folder, plus `tsc` and `eslint`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(web): per-page graph drawer`.

### Task 10: Pasted knot URLs become page links (synchronous part)

**Files:**
- Create: `web/src/features/editor/knotUrl.ts`, `web/src/features/editor/knotUrl.test.ts`, `web/src/features/editor/PastedPageLinksExtension.ts`, `web/src/features/editor/PastedPageLinksExtension.test.ts`
- Modify:
  - `web/src/features/editor/extensions.ts`:
    - `createExtensions` gains the option `pastedPageLinks?: PastedPageLinksOptions` and appends `PastedPageLinksExtension.configure(opts.pastedPageLinks ?? DEFAULT_PASTED_PAGE_LINKS)` after `SuggestionsHighlight`. It is not added in `createSchemaExtensions`, so the viewer doesn't get it.
    - `caretAfterPastedLink` puts `tr.setMeta(PASTED_PAGE_LINKS_META, { from, to })` (the linked selection before the caret moves) on its caret transaction.
  - `web/src/features/editor/pageLinkCandidates.ts` (`export const shownTitle`)
  - `web/src/features/editor/schema.test.ts` (add `"knotPastedPageLinks"` to `REGISTERED_EXTENSIONS` in alphabetical order, and at the end of `CREATE_EXTENSIONS_ORDER`)
  - `web/src/test/boundEditor.ts` (`mountBoundEditor` options `pastedPageLinks?: Partial<PastedPageLinksOptions>` and `readableDocIds?: ReadonlySet<string> | null`, the latter applied with `setReadableDocIds`)
  - `web/src/features/editor/KnotEditor.tsx`:
    - pass `pastedPageLinks: { origin: window.location.origin, getPageTitle, resolveShortCode }`. `getPageTitle` reads `qc.getQueryData` for `["docs"]`, `["templates"]` and `["archive"]` and finds the id. `resolveShortCode` calls `shortLinksApi.resolve(code)` → `doc_id`, or `null` on any error.
    - the Markdown route becomes `ed.chain().focus().insertContent(html).setMeta(PASTED_PAGE_LINKS_META, true).run()`.

**Interfaces:**
- Produces:
  ```ts
  // knotUrl.ts
  export type KnotUrl = { kind: "doc"; id: string } | { kind: "short"; code: string };
  export function parseKnotUrl(url: string, origin: string): KnotUrl | null; // same origin only; /doc/<uuid>[/…|?…|#…]; /<code> with isShortCode
  // PastedPageLinksExtension.ts
  export const PASTED_PAGE_LINKS_META = "knotPastedPageLinks";
  export type PastedPageLinksOptions = { origin: string; getPageTitle: (id: string) => string | null; resolveShortCode: ((code: string) => Promise<string | null>) | null };
  export const DEFAULT_PASTED_PAGE_LINKS: PastedPageLinksOptions; // { origin: window.location.origin, getPageTitle: () => null, resolveShortCode: null }
  export const PastedPageLinksExtension: Extension<PastedPageLinksOptions, { plainNext: boolean }>; // name "knotPastedPageLinks", priority 50
  ```
- Behaviour (§8):
  - **Plain-paste latch.** The extension latches plain paste itself: its `handleDOMEvents.keydown` sets `storage.plainNext = event.shiftKey` on Mod+V (KnotEditor's keydown returns false for Mod+V). It is consumed by the next paste the step sees.
  - **When the step runs.** It is an `appendTransaction` that acts when any transaction in the batch has:
    - `uiEvent: "paste"` (rows 1, 3 and 4 via `pasteHTML` and the table branch). The changed range is `findDiffStart`/`findDiffEnd` of the old and new doc.
    - or `PASTED_PAGE_LINKS_META` set to `{from, to}` (row 2) or `true` (the Markdown route, same diff).

    It skips the batch when every transaction is a y-sync change, when `plainNext` is set, or when the range's start is in a code block or code mark (the `allowedHere` logic of `PageLinkExtension.ts:53-60`).
  - **What it converts.** For each link mark in the range whose href starts with `http`, `parseKnotUrl` decides:
    - `doc` with the id in `editor.storage.knotInternalLink.readableDocIds` (a `null` set converts nothing): set the href to `knot://doc/<id>`. When the link text equals the pasted URL and the paste was a lone URL with an empty selection (row 1), replace the text with `shownTitle(getPageTitle(id))` if a title is known, and leave the caret after the link.
    - `short`: record `{ code, href, text, from, to, replaceText }` in plugin state for Task 11.
  - **Its transaction** carries `preventAutolink` and no `uiEvent`.
  - **Order.** Priority 50 puts the step's plugin after every paste-rule plugin; a test pins that.

- [ ] **Step 1: Write the failing tests**:
  - `knotUrl.test.ts` (origin `http://localhost:3000`):
    - `doc URL with trailing parts`: `/doc/<uuid>`, `/doc/<uuid>/permissions`, `?x`, `#h` give `{kind:"doc"}`.
    - `short code`: `/aB3cdE2` gives `{kind:"short"}`.
    - `rejects other origins, non-UUID doc ids, non-code paths, /tasks, /graph, /doc/<uuid>/audit is still the page`
  - `PastedPageLinksExtension.test.ts` (`mountBoundEditor({ readableDocIds: new Set([A]), pastedPageLinks: { origin: "http://localhost:3000", getPageTitle } })`, `view.pasteText` / `view.pasteHTML` with `pasteEvent()`, `linkRuns`):
    - `row 1: a lone /doc URL becomes a page link titled with the page`: `[{text:"Roadmap", href:"knot://doc/A"}]`, and typing " now" stays plain.
    - `row 1: a page missing from the caches keeps the URL as text`.
    - `row 1: a title like README.md is not re-linked`.
    - `row 2: a URL pasted over selected text links that text to knot://doc/A, caret after` (variant of `linkBoundary.test.ts:211-226`).
    - `row 3: prose with URLs keeps their text; trailing punctuation and brackets stay plain`: `"see (http://localhost:3000/doc/A)."` gives the link text `http://localhost:3000/doc/A` with href `knot://doc/A`; `(` and `).` are plain.
    - `row 4: an HTML anchor whose text is the URL converts`, and `an anchor with other text keeps it`.
    - `Markdown route via insertContent with the meta converts`.
    - `unreadable page, other origin, and a null readable set stay ordinary links`.
    - `plain paste (keydown Mod+Shift+V first) stays an ordinary link`, simulated as in `PageLinkExtension.test.ts:71-73`.
    - `paste into a code block stays verbatim`.
    - `knot://doc links pasted from within knot are untouched` (`internalLinkHref.test.ts:90-94` control).
    - `a peer's mirrored paste writes nothing` (`autolink.test.ts:47-77` pattern, with a knot URL).
    - `the step's plugin comes after every paste-rule plugin`: compare indices in `editor.state.plugins`, finding the paste-rule plugins by `spec.props?.handleDOMEvents?.paste`.
  - `schema.test.ts`: the list edits above.
- [ ] **Step 2: Run** `vitest run src/features/editor/knotUrl.test.ts src/features/editor/PastedPageLinksExtension.test.ts src/features/editor/schema.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the files and edits above.
- [ ] **Step 4: Run** those tests plus `linkBoundary.test.ts`, `autolink.test.ts`, `internalLinkHref.test.ts`, `markdownPaste.test.ts`, `PageLinkExtension.test.ts`, then `tsc` and `eslint`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(editor): pasting a link to a knot page inserts a page link`.

### Task 11: Short links resolve after the paste

**Files:**
- Modify: `web/src/features/editor/PastedPageLinksExtension.ts`, `web/src/features/editor/PastedPageLinksExtension.test.ts`

**Interfaces:**
- Consumes: the pending short-code records (Task 10); `encodeSuggestionAnchors(editor, ydoc, from, to)` and `decodeSuggestionRange(editor, ydoc, start, end)` (`features/suggestions/anchor.ts:293,328`). These are used instead of y-tiptap's `relativePositionToAbsolutePosition`, which returns null for a link at the page's first character. Also consumes `yUndoPluginKey` and `ySyncPluginKey` from `@tiptap/y-tiptap`.
- Behaviour (§8 "Short codes are asynchronous"):
  - The plugin's `view().update` takes the pending records once the paste is dispatched (only then has the binding mapped the new text). It encodes anchors for each record, dedupes the codes, keeps the first 20, and calls `resolveShortCode` in parallel.
  - On each success it decodes the range. It skips when the range is `null` or `anchorLost`, or when the text there no longer carries `href`. Otherwise it calls `undoManager.stopCapturing()` and dispatches one transaction. That transaction sets `knot://doc/<id>`, and replaces the text with the title only when `replaceText` is set, the text still equals the pasted text, and `getPageTitle` knows the page. It carries `preventAutolink`.
  - Failure, `null`, or a destroyed editor: nothing happens.
  - No `addToHistory: false`.

- [ ] **Step 1: Write the failing tests**, with `resolveShortCode` as a `vi.fn` returning controllable promises and `const tick = () => new Promise((r) => setTimeout(r, 0))`:
  - `a lone short link becomes a page link titled with the page once resolved`
  - `a failed or null lookup leaves the ordinary link`
  - `the rewrite survives a peer editing elsewhere during the lookup`: a remote `Y.applyUpdate` before resolving (pattern from `PageLinkExtension.test.ts:198-218`).
  - `text the user edited during the lookup keeps its text, only the href changes`
  - `two undos: the first restores the pasted URL, the second removes the paste, even when the lookup answers at once`
  - `21 distinct codes: 20 lookups, the 21st stays an ordinary link`; `the same code twice: one lookup, both converted`
  - `destroying the editor before the lookup resolves writes nothing`
  - `a link at the page's first character converts` (the misresolution case)
- [ ] **Step 2: Run** `vitest run src/features/editor/PastedPageLinksExtension.test.ts`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement** the code.
- [ ] **Step 4: Run** the editor folder (`vitest run src/features/editor`), plus `tsc` and `eslint`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(editor): pasted short links turn into page links once resolved`.

### Task 12: End-to-end flows, docs and release notes

**Files:**
- Create: `e2e/flows/page-graph.spec.ts`, `e2e/flows/paste-page-link.spec.ts`, `docs/superpowers/research/2026-12-20-page-graph-outcome.md`
- Modify: `e2e/flows/mobile.spec.ts:75-95` (twelve action-row controls; add `"open-graph"` to the `toBeInViewport` list), `CHANGELOG.md` (`[Unreleased]`), `ARCHITECTURE.md:20-26` (add `├─ doc_links (page link index, graph)` after `doc_markdown_cache`), `docs/superpowers/README.md` (append a row after `:39`)

**Interfaces:**
- Consumes: testids from Tasks 8–9 (`sidebar-graph`, `graph-find`, `graph-find-option`, `graph-selection`, `graph-links-to`, `graph-linked-from`, `open-graph`, `graph-drawer`, `graph-depth-2`, `graph-open-map`), `copy-link`, and the `seedPages`/`setupOwner` helpers (`e2e/flows/tree-helpers.ts`).

- [ ] **Step 1: Write `page-graph.spec.ts`.** Its header says it adds a migration and runs against `KNOT_E2E_DB`, and it uses `test.beforeEach(reset)`.
  - `map shows a link made with [[`:
    1. `setupOwner`; seed "Alpha" and "Beta";
    2. on Alpha, type `[[bet` and press Enter (as `page-links.spec.ts`);
    3. `expect.poll` GET `/api/graph` until it contains `[Alpha, Beta]` (timeout 15 s);
    4. click `sidebar-graph`; pick "Alpha" in `graph-find`;
    5. `graph-links-to` contains "Beta".
  - `drawer navigates and stays open`: on Beta, click `open-graph`; `graph-linked-from` contains "Alpha"; click it. The URL becomes Alpha's, `graph-drawer` is still visible, and `graph-links-to` contains "Beta". `graph-open-map` leads to `/graph?focus=<Alpha>`.
- [ ] **Step 2: Write `paste-page-link.spec.ts`**, using the clipboard context from `short-links.spec.ts:74-78,108-112` and the synthetic paste from `editor-markdown-roundtrip.spec.ts:94-101`:
  1. On Beta, click `copy-link` and read the short link.
  2. On Alpha, dispatch a paste with `text/plain` = the link.
  3. `expect(editor.locator('a[href="knot://doc/<Beta>"]')).toHaveText("Beta")` (timeout 10 s).
  4. Poll `/api/graph` for `[Alpha, Beta]`.
- [ ] **Step 3: Run e2e on a per-run database.**
  1. Confirm `timeout 10 docker info`.
  2. Bring up the throwaway compose project with Dex.
  3. `createdb knot_e2e_page_graph`.
  4. Build and start `knot-server` with the `playwright.config.ts` env and that DB.
  5. Run `cd e2e && KNOT_E2E_DB=knot_e2e_page_graph npx playwright test flows/page-graph.spec.ts flows/paste-page-link.spec.ts flows/page-links.spec.ts flows/mobile.spec.ts flows/short-links.spec.ts flows/command-palette.spec.ts`.

  Expected: PASS. Afterwards, drop the database and stop only the processes started here.
- [ ] **Step 4: Write the docs.**
  - CHANGELOG `### Added`:
    - The workspace graph and the per-page graph.
    - Pasting a link to a knot page inserts a page link.

    An `### Upgrading` note:
    - One migration runs (`doc_links`).
    - The graph fills in as existing pages are re-indexed in the background, about 3 minutes per 1,000 pages.
    - Links pasted before the upgrade stay ordinary links.
    - A rollback needs `DROP TABLE doc_links` together with `DELETE FROM _sqlx_migrations WHERE version = <ts>` in one transaction.
  - ARCHITECTURE line.
  - README row.
  - The outcome doc, following `research/2026-11-14-favorites-outcome.md`: What landed, Tests, Deviations, Deferred ("Linked from" list on the page; converting old pasted links), Carryforward.
- [ ] **Step 5: Final checks**:
  - `make lint`;
  - `cd web && ./node_modules/.bin/eslint src --max-warnings 0 && NODE_OPTIONS=--no-experimental-webstorage ./node_modules/.bin/vitest run`;
  - `cargo test -p knot-markdown -p knot-storage -p knot-server` (or `make test.rust` in `nix develop`).

  Expected: all green.
- [ ] **Step 6: Commit**: `test(e2e): page graph and pasted page links; docs and changelog`.
