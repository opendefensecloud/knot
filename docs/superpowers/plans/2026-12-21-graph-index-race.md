# Stale link and task rows after overlapping refreshes: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Two refreshes of one page can no longer leave the page's `doc_links` and `doc_tasks` rows older than its cached Markdown, whatever order they finish in, and a cancelled HTTP refresh can no longer leave them unwritten.

**Architecture:** A new per-page guard table, `doc_index_seqs`, records, in one nullable column per index (`links_seq`, `tasks_seq`), the seq of the newest refresh that wrote that index of the page. Every link or task write first locks the page row (`FOR KEY SHARE`), then upserts its own column of the guard only when its seq is not older, and writes nothing (`Skipped`) when it is older. That row lock also serializes overlapping writers. The refresh sweep also picks pages whose guard row is missing or whose `links_seq` or `tasks_seq` is unset or behind their cache row. The HTTP export and import refreshes run in a detached task (at most 8 at a time, 120 s each, work cut off is healed by the sweep), so a dropped request can't cut them off; a page gone mid-refresh counts as success.

> **Updated to what landed.** The task bodies below were written for a single `indexed_at_seq` and have since been updated to the per-index columns `links_seq` and `tasks_seq`, `IndexKind`, and the migration file as it landed (rulings A-R1, A-R3, A-R6). Two changes from the final review are marked where they apply: copied tasks claim the page's latest stored seq instead of 0, and a request that finds every detached-refresh permit taken refreshes in its own future instead of waiting. The spec's section 1 says what was approved and what changed.

**Tech Stack:** Rust (axum, tokio, sqlx 0.9, async-trait, metrics), Postgres 18.

**Spec:** `docs/superpowers/specs/2026-12-21-page-graph-followups-design.md`, section 1 only ("Stale link and task rows after overlapping refreshes"). Sections 2 and 3 are separate plans and PRs. Section 3 is stacked on this branch.

## Global Constraints

- Work in the worktree `/home/chris/odc/knot-wt-graph-followups` on branch `fix/graph-index-race` (based on main `f5e382f`). Implementers commit after each task in this worktree (allowed). Never stage anything under `.superpowers/` and never use `git add -A` / `git add -f`; add files by path.
- Descriptive variable names.
- DB-backed Rust tests (knot-storage/knot-server integration tests) need Postgres via knot-test-support. Use a throwaway Docker compose project with tmpfs Postgres (`postgres:18-alpine`, user/db/password `knot`, `shm_size: 2gb`, `tmpfs: /var/lib/postgresql:size=8g`) on host port `55432` and `KNOT_TEST_DATABASE_URL=postgres://knot:knot@127.0.0.1:55432/knot`. Never touch the user's `knot-dev-postgres` container/volume or the dev DB. Run `timeout 10 docker info` first; if Docker is down, stop and say so. Every `cargo test` command below assumes that variable is exported.
- After adding or editing a migration, `touch crates/knot-test-support/src/lib.rs` (`sqlx::migrate!` embeds the migrations at compile time).
- Migrations are forward-only. Never edit a landed one, `20261220120000_doc_links.sql` included. The new migration is `migrations/20261221120000_doc_index_seqs.sql`, and its header follows the `knot_lock_tables` convention, because migrations run while old pods serve.
- CI runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo nextest run --workspace --all-features`, Playwright, and the previous-release upgrade test (`.github/workflows/helm-upgrade.yaml`). `make lint` runs clippy, fmt and `tsc` (this plan changes no web code). `cargo nextest` may be missing outside `nix develop`; `cargo test -p <crate> --test <file>` is equivalent for one file.
- e2e runs only on a Docker-only throwaway stack (knot image built from the repo `Dockerfile`, its own compose project). Task 5 names the specs.
- `CHANGELOG.md` has an `[Unreleased]` section. `RENDERER_VERSION` is 3 on main and was 2 in the released 0.14.0. This plan does **not** change it. Section 3 raises it to 4.
- The seq that guards an index write is the page's `doc_updates.seq` that the refresh rendered. It always travels as `knot_storage::IndexSeq`, never as a bare `i64`, so that a rev or a board seq can't be passed by mistake.
- Comparison is `<=`, as in `put_rendered`, so a re-render at the same seq still rewrites the indexes. A `Skipped` write is not an error and never calls `mark_stale`.
- Section 3 changes only how `index_links` computes its targets. Its signature after this plan is final: `async fn index_links(state: &AppState, doc_id: Uuid, markdown: &str, seq: IndexSeq) -> bool`.
- Commit messages follow Conventional Commits and end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **Upgrading from 0.14.0, or from main before this PR.** No page has a guard row yet. One sweep pass must index each live page once and then leave it alone: no page is picked again on every pass. Pinned in Task 3 (`sweep_reindexes_a_page_whose_indexes_are_behind_its_cache` asserts that `stale_ids` is empty afterwards).
2. **The compatibility check run against a restored 0.14.0 backup.** That database has `renderer_version` but no `doc_index_seqs`, so `stale_ids` would fail and `markdown_compat` would panic. The check must report every live page as stale instead. Pinned in Task 3 (`real_data_compat_counts_every_page_stale_before_the_guard_table`).
3. **A page purged while its refresh is mid-flight.** The index write must report `PageGone` cleanly, never deadlock with the purge, and must not count as a skip. Pinned in Task 1 (`a_purge_waits_for_an_index_write_instead_of_deadlocking`, `an_index_write_for_a_deleted_page_reports_it_gone`, and the counter unit test).
4. **Links and tasks of one refresh share the guard row.** The links write at seq S must not make the same refresh's task write at S skip. A copied page's tasks written at `IndexSeq::NEW_PAGE` (0) right after an empty-page refresh at 0 must still land. Pinned in Task 2 (`links_and_tasks_of_one_refresh_both_apply`, `a_new_page_write_applies_until_a_refresh_writes`).
5. **A panic inside the detached HTTP refresh.** It must still reach the handler as a panic, as today. It must not turn into an `Ok` or a swallowed error. Pinned in Task 4 (`a_panic_in_a_detached_refresh_reaches_its_caller`).

---

### Task 1: Guard table, `IndexSeq`, and guarded link writes

**Files:**
- Create: `migrations/20261221120000_doc_index_seqs.sql`, `crates/knot-storage/src/index_seq.rs`
- Modify:
  - `crates/knot-storage/src/lib.rs`: add `pub mod index_seq;` after `grant_store` (`:12`), and `pub use index_seq::{IndexKind, IndexSeq, IndexWrite};` after the `grant_store` re-export.
  - `crates/knot-storage/src/links.rs`: trait doc, `replace_for_doc`, module doc.
  - `crates/knot-server/src/routes/api/markdown.rs`: `render_and_index` `:286-339`, `index_links` `:344-368`, and a counter unit test in `mod tests` `:629`.
  - `crates/knot-obs/src/metrics.rs`: describe the counter under `// Markdown`, `:148`.
  - `crates/knot-storage/tests/migrations_apply.rs`: in the table list `:60-95`, add `"doc_index_seqs"` between `"doc_history_state"` and `"doc_links"`. Add a lock test after `:4716`.
  - `e2e/support/reset.ts`: in `TABLES`, add `"doc_index_seqs"` before `"doc_links"`.
  - `crates/knot-server/tests/refresh_sweep.rs`: `FlakyLinks::replace_for_doc` `:518-536`.
- Test: `crates/knot-storage/tests/links.rs` (update its 9 call sites and add the race tests below).

**Interfaces:**
- Produces (knot-storage, `index_seq.rs`):
  ```rust
  /// The `doc_updates.seq` a refresh rendered, which guards its index writes.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
  pub struct IndexSeq(i64);
  impl IndexSeq {
      /// For the first index write of a page that was just created (template, workspace import): 0.
      pub const NEW_PAGE: IndexSeq;
      pub const fn from_update_seq(update_seq: i64) -> Self;
      pub const fn get(self) -> i64;
  }
  /// One of a page's derived indexes, each guarded by its own column of the page's guard row.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
  pub enum IndexKind {
      /// `doc_links`, guarded by `links_seq`.
      Links,
      /// `doc_tasks`, guarded by `tasks_seq`.
      Tasks,
  }
  impl IndexKind {
      /// The `doc_index_seqs` column that guards this index (tests read it).
      pub const fn column(self) -> &'static str;
  }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum IndexWrite {
      /// The rows were replaced and the index's guard column now holds this seq.
      Written,
      /// A refresh of a later seq already wrote this index of the page; nothing was written.
      Skipped,
      /// The page no longer exists; nothing was written.
      PageGone,
  }
  /// The first two statements of every write of the `index` of a page, in
  /// `conn`'s transaction: `DOC_KEY_SHARE_SQL` (`updates_store.rs:289`), then
  /// the upsert of that index's guard column, which moves only that column.
  /// `Written` means the caller now holds the guard row and must write its rows.
  /// `Skipped` and `PageGone` mean it must write nothing.
  pub(crate) async fn claim_index_write(conn: &mut sqlx::PgConnection, doc_id: Uuid, index: IndexKind, seq: IndexSeq) -> Result<IndexWrite, sqlx::Error>;
  ```
- Produces (`LinkStore`): `async fn replace_for_doc(&self, workspace_id: Uuid, source_doc_id: Uuid, targets: &[Uuid], seq: IndexSeq) -> Result<IndexWrite, LinkStoreError>;`
- Produces (knot-server, private): `async fn index_links(state: &AppState, doc_id: Uuid, markdown: &str, seq: IndexSeq) -> bool` (the final signature; see Global Constraints), and `fn record_index_write(doc_id: Uuid, index: &'static str, seq: IndexSeq, outcome: IndexWrite)`.
  - `index` is `"links"` or `"tasks"`.
  - On `Skipped`, it increments `knot_index_writes_skipped_total` with the label `"index" => index` and logs at debug with `%doc_id`, `index` and `seq = seq.get()`.
  - On `PageGone`, it logs at debug only.
  - On `Written`, it does nothing.

- [ ] **Step 1: Write the migration.** This is the file as it landed; the lock test pins it.
  ```sql
  -- doc_index_seqs
  --
  -- One row per page: for each of the page's derived indexes, the seq
  -- (doc_updates.seq) of the newest refresh that wrote it. links_seq guards
  -- doc_links and tasks_seq guards doc_tasks; NULL means that index was never
  -- written under the guard. Every index write takes the page row FOR KEY
  -- SHARE, then upserts its own column of this row unless it already holds a
  -- later seq, and writes nothing if it does. So a refresh that finishes after
  -- a newer one can't bring back links or tasks the newer one removed, and two
  -- overlapping index writes of one page, of either index, run one after the
  -- other. The refresh sweep re-indexes a page that has no row here, or whose
  -- links_seq or tasks_seq is NULL or older than its cached render, as after a
  -- refresh that died between its link write and its task write.
  --
  -- Derived data: emptying the table only removes that protection, until the
  -- sweep has indexed every page again.
  --
  -- The documents FK takes SHARE ROW EXCLUSIVE on documents. Take it up front
  -- in bounded attempts (knot_lock_tables, 20261107120000), so a long
  -- transaction on documents makes this migration give up instead of queueing
  -- every page write behind it.
  SET LOCAL lock_timeout = '5s';
  SELECT knot_lock_tables('doc_index_seqs',
                          ARRAY['documents']::regclass[],
                          'SHARE ROW EXCLUSIVE');

  CREATE TABLE doc_index_seqs (
      doc_id    uuid   PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
      links_seq bigint,
      tasks_seq bigint
  );
  ```
  Then `touch crates/knot-test-support/src/lib.rs`, and edit the `migrations_apply.rs` table list and `reset.ts`.
- [ ] **Step 2: Write the failing tests.**
  - In `migrations_apply.rs`, add `doc_index_seqs_migration_takes_its_lock_through_the_helper`. Copy `doc_links_migration_takes_its_lock_through_the_helper` (`:4697-4716`) and change three things: the file, the helper string (`'doc_index_seqs'`, `ARRAY['documents']::regclass[]`, same 24-space continuation indent), and `CREATE TABLE doc_index_seqs`.
  - In `crates/knot-storage/tests/links.rs`:
    - Add `fn seq(update_seq: i64) -> IndexSeq { IndexSeq::from_update_seq(update_seq) }`.
    - Add `Fixture::index_seq(&self, doc: Uuid, index: IndexKind) -> Option<i64>`, which reads that index's seq column (`index.column()`: `links_seq` or `tasks_seq`).
    - The existing 9 call sites pass `seq(0)`.
    - New tests:
      - `an_older_link_write_after_a_newer_one_is_skipped`: A→[B] at `seq(6)` gives `Written`. A→[C] at `seq(5)` gives `Skipped`. Links are `[(A,B)]` and `index_seq(A, IndexKind::Links)` is `Some(6)`.
      - `an_equal_seq_link_write_applies`: A→[B] at 6, then A→[C] at 6. Both give `Written`; links are `[(A,C)]`.
      - `overlapping_link_writes_leave_exactly_the_newer_set`:
        1. Write A→[] at `seq(1)`, so the guard row exists.
        2. A `holder` transaction runs `SELECT 1 FROM doc_index_seqs WHERE doc_id = $1 FOR UPDATE`.
        3. Spawn the newer write, A→[C] at 6, then `knot_test_support::locks::wait_for_lock_waits(&pool, 1)`.
        4. Spawn the older write, A→[B] at 5, then `wait_for_lock_waits(&pool, 2)`.
        5. Roll back `holder`, then join both writes (each under a 10 s timeout).

        Expected: the newer write gives `Written` and the older gives `Written` or `Skipped` (the waiters' order is not deterministic). Links are exactly `[(A,C)]` and `index_seq(A, IndexKind::Links) == Some(6)`.
      - `a_purge_waits_for_an_index_write_instead_of_deadlocking`:
        1. Write A→[B] at 1.
        2. `holder` locks A's guard row as above.
        3. Spawn A→[B] at 2, then `wait_for_lock_waits(1)`. That write already holds A's page row.
        4. Spawn a raw `DELETE FROM documents WHERE id = $1` for A on its own connection, then `wait_for_lock_waits(2)`. Use the raw delete because `purge`'s `retry_on_deadlock` would hide a 40P01.
        5. Roll back `holder`.

        Expected: both finish `Ok` within 10 s, the write gives `Written`, and no `doc_links` or `doc_index_seqs` row for A remains.
      - `an_index_write_for_a_deleted_page_reports_it_gone`: raw-delete A, then A→[B] at 1 gives `PageGone`. There are no rows.
  - In `markdown.rs` `mod tests`, add `a_skipped_index_write_is_counted_and_nothing_else_is`. With the file's `Counters` recorder, call `record_index_write` with `Written`, `PageGone` and `Skipped`. Expected: the recorded names are `["knot_index_writes_skipped_total"]` and the total is 1.
- [ ] **Step 3: Run** `cargo test -p knot-storage --test links --test migrations_apply` and `cargo test -p knot-server --lib routes::api::markdown`. Expected: compile errors (`IndexSeq` unresolved, `replace_for_doc` takes 3 arguments, `record_index_write` not found).
- [ ] **Step 4: Implement.**
  - Write `index_seq.rs`. The guard SQL is `INSERT INTO doc_index_seqs AS s (doc_id, <col>) VALUES ($1, $2) ON CONFLICT (doc_id) DO UPDATE SET <col> = EXCLUDED.<col> WHERE coalesce(s.<col>, -1) <= EXCLUDED.<col>` (`<col>` is `links_seq` or `tasks_seq`). If it affects 0 rows, the result is `Skipped`. If the page-row query finds no row, the result is `PageGone`.
  - In `PgLinkStore::replace_for_doc`, run `claim_index_write(&mut tx, source_doc_id, IndexKind::Links, seq)` first. Return early unless it gave `Written`, then run the existing DELETE and INSERT.
  - Update the trait doc: what each outcome means, and that the page row is locked first.
  - In `render_and_index`, build `let index_seq = knot_storage::IndexSeq::from_update_seq(seq);` and pass it to `index_links`.
  - In `index_links`, on `Ok(outcome)`, call `record_index_write(doc_id, "links", seq, outcome)` and return `true`. Leave the `let targets = …` line as the only place that computes targets, because section 3 extends it.
  - Describe the counter: `"Page index writes (links, tasks) skipped because a refresh of a later seq had already written them, by index"`.
  - Forward `seq` in `FlakyLinks`, and return its `IndexWrite`.
- [ ] **Step 5: Run** the commands from Step 3, plus `cargo test -p knot-storage --test documents every_documents_foreign_key_cascades` and `cargo test -p knot-server --test refresh_sweep --test graph_integration --test markdown_import_integration`. Expected: PASS.
- [ ] **Step 6: Commit**: `fix(storage): guard page link writes with the refresh seq`.

### Task 2: Guarded task writes

**Files:**
- Modify:
  - `crates/knot-storage/src/tasks.rs`: the trait `:67-118`, `write_for_doc` `:132-225`, and both impl methods `:234-253`.
  - `crates/knot-server/src/routes/api/markdown.rs`: `index_copied_tasks` `:264-273`, `render_and_index`, and `index_tasks` `:371-420`.
- Update call sites (each passes the seq and gets `IndexWrite` back):
  - `crates/knot-storage/tests/tasks.rs` (12)
  - `crates/knot-storage/tests/notifications.rs` (10, including `TaskFixture::write`)
  - `crates/knot-server/tests/notifications_sweep.rs` (7)
  - `crates/knot-server/tests/refresh_sweep.rs` (`seed_tasks`, `FlakyTasks`)
  - `crates/knot-server/tests/duplicate_integration.rs` (`GatedTasks` `:976-1005`)

**Interfaces:**
- Consumes: `IndexSeq`, `IndexWrite`, `claim_index_write`, `record_index_write` (Task 1).
- Produces:
  ```rust
  async fn upsert_for_doc(&self, workspace_id: Uuid, doc_id: Uuid, items: &[DocTaskInput], write: TaskWrite, seq: IndexSeq) -> Result<IndexWrite>;
  async fn sync_for_doc_quiet(&self, workspace_id: Uuid, doc_id: Uuid, items: &[DocTaskInput], seq: IndexSeq) -> Result<IndexWrite>;
  // knot-server, private
  async fn index_tasks(tasks: &dyn TaskStore, docs: &dyn DocStore, doc_id: Uuid, page: &DocHandle, task_index: TaskIndex, seq: IndexSeq) -> bool;
  ```
- Call-site rule: tests that don't race pass `IndexSeq::from_update_seq(0)`. Bind it once per file as `const SEQ_ZERO: IndexSeq = IndexSeq::from_update_seq(0);`. A test that seeds rows after a real refresh of the same page must pass that page's latest seq instead, or its seed is skipped.

- [ ] **Step 1: Write the failing tests.**
  - In `crates/knot-storage/tests/tasks.rs`, add `setup_with_pool()` returning the pool as well, and have `setup()` delegate to it. New tests:
    - `an_older_task_write_after_a_newer_one_is_skipped`:
      1. `upsert_for_doc` writes `[(0,"new")]` at 6 and gives `Written`.
      2. `upsert_for_doc` with `[(0,"old"),(1,"old two")]` at 5 gives `Skipped`.
      3. `sync_for_doc_quiet` with the same items at 5 gives `Skipped`.

      Expected: `list_for_doc` holds only `(0,"new")`.
    - `an_equal_seq_task_write_applies`: two writes at 6; the second one's set wins.
    - `overlapping_task_writes_leave_exactly_the_newer_set`: the holder recipe from Task 1, including its step 1 (a write at 1 first, here `upsert_for_doc(&[], Edit(None), 1)`, so the guard row exists for `holder` to lock). The newer write is `upsert_for_doc([(0,"new")], Edit(None), 6)`; the older is `sync_for_doc_quiet([(0,"old"),(1,"old two")], 5)`. Expected: exactly `[(0,"new")]` remains.
    - `links_and_tasks_of_one_refresh_both_apply`: `PgLinkStore::replace_for_doc(.., seq 6)`, then `upsert_for_doc(.., seq 6)`. Both give `Written`.
    - `a_new_page_write_applies_until_a_refresh_writes`:
      1. A links write at `SEQ_ZERO` (an empty-page refresh).
      2. `upsert_for_doc(.., TaskWrite::Copy, IndexSeq::NEW_PAGE)` gives `Written`.
      3. A write at 3 gives `Written`.
      4. Another write at `NEW_PAGE` gives `Skipped`.
  - In `crates/knot-storage/tests/notifications.rs`, add `an_older_refresh_does_not_bring_back_a_removed_assignment` (with `task_fixture()`):
    1. `[task(0, "ship it", f.bob, false)]` with `Edit(None)` at seq 4 gives `Written`; `f.inbox(f.bob)` has 1 entry.
    2. `&[]` with `Edit(None)` at seq 6 gives `Written` (the assignment is removed).
    3. The seq 4 items again, with `Edit(None)` at seq 5 (the older refresh finishing last), gives `Skipped`.

    Expected: `f.inbox(f.bob)` still has exactly 1 entry, and `list_for_doc(f.doc)` is empty.
- [ ] **Step 2: Run** `cargo test -p knot-storage --test tasks --test notifications`. Expected: compile errors (wrong argument count).
- [ ] **Step 3: Implement.**
  - In `write_for_doc`, run `claim_index_write(&mut tx, doc_id, IndexKind::Tasks, seq)` right after `crate::begin`. Return the outcome unless it is `Written`. Nothing else runs on a skip: no previous-rows read, no notifications.
  - Thread `seq` through both trait methods.
  - In markdown.rs:
    - `render_and_index` passes `index_seq` to `index_tasks`.
    - `index_tasks` calls `record_index_write(doc_id, "tasks", seq, outcome)` on `Ok`.
    - `index_copied_tasks` passes `IndexSeq::NEW_PAGE`, with a comment: the page was just created, so a seq 0 write can only follow the empty page's own refresh. *(Changed in the final review: it claims the page's latest stored `doc_updates.seq`, 0 for a page with none, because a teammate can open an imported page while it is still empty and the worker then refreshes it at a later seq. Pinned by `refresh_sweep.rs` `copied_tasks_land_after_the_empty_page_was_refreshed`.)*
  - Update every listed call site.
- [ ] **Step 4: Run** `cargo test -p knot-storage --test tasks --test notifications --test links` and `cargo test -p knot-server --test notifications_sweep --test refresh_sweep --test duplicate_integration --test tasks_live_reindex --test markdown_import_integration --test templates_integration --test workspace_import_integration` (the last two cover `index_copied_tasks` at `NEW_PAGE`, e.g. `instantiating_a_template_notifies_nobody`). Expected: PASS.
- [ ] **Step 5: Commit**: `fix(storage): guard task index writes with the refresh seq`.

### Task 3: The sweep re-indexes pages whose indexes are behind

**Files:**
- Modify:
  - `crates/knot-storage/src/markdown_cache.rs`: the trait doc of `stale_ids` `:76-84`, and the query `:235-267`.
  - `crates/knot-server/src/reindex.rs`: the module doc `:14-27`, which should say the sweep also re-indexes pages whose links or tasks are behind their render.
  - `crates/knot-server/tests/markdown_compat.rs`: `stale_pages` `:680-695`, the seeded healthy page `:1421-1432`, and a new test.
- Test:
  - `crates/knot-storage/tests/markdown_cache.rs`
  - `crates/knot-server/tests/refresh_sweep.rs`:
    - Add `Harness::seed_index_seq(&self, doc: Uuid, seq: i64)`, an upsert into `doc_index_seqs` that sets both `links_seq` and `tasks_seq`.
    - Add `Harness::index_seq(&self, doc: Uuid, index: IndexKind) -> Option<i64>`, and `Harness::wait_until_indexed(&self, doc: Uuid, seq: i64)`, which polls until both columns hold `seq`.
    - Call `seed_index_seq(doc, latest_seq)` for `fresh` (`:669-670`) and for `target` (`:1160`), both seeded current and expected to be left alone.

**Interfaces:**
- Consumes: the `doc_index_seqs` table (Task 1).
- Produces: `stale_ids` keeps its signature. A live page is now stale when any of these holds:
  - it has no cache row;
  - its `renderer_version < current`;
  - it has no `doc_index_seqs` row;
  - its `links_seq` or `tasks_seq` is NULL or `< rendered_at_seq`.

  Its query adds `LEFT JOIN doc_index_seqs i ON i.doc_id = d.id` and the predicate `(c.doc_id IS NULL OR c.renderer_version < $1 OR i.doc_id IS NULL OR coalesce(i.links_seq, -1) < c.rendered_at_seq OR coalesce(i.tasks_seq, -1) < c.rendered_at_seq)`. Keep `.persistent(false)` and the cursor, and update the comment: the query now probes both tables by primary key.
- Produces (tests): `Pages::indexed(&self, doc: Uuid, seq: i64)` in `markdown_cache.rs`, which sets both guard columns (and `Pages::index_written(doc, index, seq)`, which sets one), and the `Harness` helpers above. Task 4 uses `index_seq`.

- [ ] **Step 1: Write the failing tests and fix the old ones.**
  - `markdown_cache.rs`:
    - Add `Pages::indexed`.
    - In `stale_ids_returns_old_renders_only_and_pages_by_cursor`, call `p.indexed(legacy, 1)` and `p.indexed(fresh, 1)`. In `legacy_put_marks_row_stale`, call `p.indexed(doc, 2)` before the first `stale_ids`: at 2, not 1, so that after the legacy `put` at seq 2 the page is stale only by its renderer version, which is what the test pins. In `mark_stale_makes_a_current_row_stale_again`, call `p.indexed(doc, 3)` before `mark_stale`, for the same reason (without it the page would be stale for lack of a guard row, and the assertion would pass even if `mark_stale` did nothing). Their assertions stay as they are.
    - New test `stale_ids_takes_pages_whose_indexes_are_missing_or_behind`: pages `missing`, `behind`, `equal` and `ahead`, each `put_rendered(_, 4, "x", 2)`, then indexed at none, 3, 4 and 5. `stale_ids(2, None, 10)` gives exactly `missing` and `behind`, sorted. An archived page with no guard row is never returned.
  - `refresh_sweep.rs`, new test `sweep_reindexes_a_page_whose_indexes_are_behind_its_cache`:
    1. `target = h.empty_page("a")`, then `h.seed_index_seq(target, 0)` and `h.seed_cache(target, RENDERER_VERSION, "")`.
    2. `source = h.page("b", "[t](knot://doc/{target})\n")`, with `h.seed_cache(source, RENDERER_VERSION, …)` holding the same text, and no guard row. This is a page refreshed by 0.14.0, or one whose refresh was killed after its cache write.
    3. `h.start_sweep()`, then poll until `h.links()` is `[(source, target)]`.

    Then assert:
    - `h.index_seq(source, IndexKind::Links)` and `h.index_seq(source, IndexKind::Tasks)` are both `Some(h.latest_seq(source).await)`;
    - `stale_ids(RENDERER_VERSION, None, 10)` is empty, so no page is swept on every pass.
  - `markdown_compat.rs`:
    - In `real_data_compat_runs_on_a_seeded_db`, insert `doc_index_seqs (doc_id, links_seq, tasks_seq) = (healthy_id, 1, 1)` next to its cache row. The assertion `stale_pages == 1` stays.
    - New test `real_data_compat_counts_every_page_stale_before_the_guard_table`:
      1. `knot_test_support::migrate::bare_db(2)`, then `migrate_up_to(&pool, 20261220120000)`.
      2. `Seed::new`, one page with `HEALTHY`, and a cache row at `RENDERER_VERSION`.
      3. Run `compat_report` on `read_only_pool`.

      Expected: `renderer_version_column` is true and `stale_pages == 1`, with no panic.
- [ ] **Step 2: Run** `cargo test -p knot-storage --test markdown_cache` and `cargo test -p knot-server --test refresh_sweep --test markdown_compat`. Expected:
  - `stale_ids_takes_pages_whose_indexes_are_missing_or_behind` FAILS: `missing` and `behind` are not returned.
  - The sweep test FAILS: links are never filled, and the poll times out.
  - `real_data_compat_counts_every_page_stale_before_the_guard_table` FAILS: `stale_pages` is 0, not 1.

  The updated old tests pass. After the query change, and without `has_index_seqs`, the compat test would instead panic with `relation "doc_index_seqs" does not exist`. That is the case it guards.
- [ ] **Step 3: Implement.**
  - Change the `stale_ids` query and its doc.
  - In `markdown_compat.rs`, add `has_index_seqs(pool) -> bool`, an `information_schema.tables` lookup. `stale_pages` uses `stale_ids` only when both the column and the table exist; otherwise it counts every live page.
  - Update the `reindex.rs` doc.
- [ ] **Step 4: Run** the commands from Step 2, plus `cargo test -p knot-server --test tasks_live_reindex --test duplicate_integration`. Expected: PASS.
- [ ] **Step 5: Commit**: `fix(reindex): sweep pages whose links or tasks are behind their render`.

### Task 4: Detached HTTP refresh and server-level race tests

**Files:**
- Modify: `crates/knot-server/src/routes/api/markdown.rs`:
  - `RefreshError` `:41-52`: add a variant.
  - Add the new function after `refresh_markdown_and_index`.
  - `export_inline` `:475` and `import_inline` `:614` call it.
- Modify: `crates/knot-server/src/routes/api/export_import.rs:881`: the workspace import's per-page refresh calls it too. The spec detaches every HTTP refresh, and this one runs under the same 30 s `TimeoutLayer`.
- Test: `crates/knot-server/tests/refresh_sweep.rs`:
  - `GatedLinks`, next to `FlakyLinks`;
  - `Harness::gated_links(&mut self) -> Arc<GatedLinks>`, which installs it armed in `self.state.links`;
  - `Harness::replace_content(&self, doc: Uuid, md: &str) -> i64`;
  - the three tests below.

**Interfaces:**
- Consumes: `IndexWrite` (Task 1), `Harness::index_seq` (Task 3), `PanickyCache` (`refresh_sweep.rs:549`).
- Produces:
  ```rust
  /// `RefreshError` variant: the detached refresh did not finish: it ran past
  /// `DETACHED_REFRESH_TIMEOUT`, or the runtime cancelled it (shutdown).
  #[error("refresh task cancelled for {0}")]
  Cancelled(Uuid),
  /// [`refresh_markdown_and_index`] in a task of its own, awaited: dropping the
  /// caller (client gone, `TimeoutLayer`) no longer cuts the refresh off between
  /// its cache write and its index writes. A panic in it resumes in the caller.
  pub async fn refresh_markdown_and_index_detached(state: &AppState, doc_id: Uuid, actor_id: Option<Uuid>) -> Result<String, RefreshError>;
  ```
  - The function clones `state` into `tokio::spawn`.
  - It runs at most `MAX_DETACHED_REFRESHES` (8) at once (`AppState::detached_refresh_permits`), each for at most `DETACHED_REFRESH_TIMEOUT` (120 s, `AppState::detached_refresh_timeout`), after which it returns `Cancelled` (ruling A-R6). The permit is taken in the caller's future before spawning. *(Changed in the final review: it is taken without waiting; a caller that finds every permit taken runs `refresh_markdown_and_index` in its own future, so one stuck page can't hold up every request on the pod. Pinned by `a_refresh_finding_every_permit_taken_runs_in_its_callers_future` and `a_refresh_without_a_permit_ends_with_its_caller`.)*
  - On a `JoinError` that `is_panic()`, it calls `std::panic::resume_unwind(join_error.into_panic())`. Any other `JoinError` becomes `Cancelled(doc_id)`.
  - The reindex worker keeps calling `refresh_markdown_and_index` through `refresh_caught`, which already spawns.
- `GatedLinks` wraps `PgLinkStore` with `armed: AtomicBool`, `entered: Notify` and `open: Semaphore`.
  - `replace_for_doc`: if `armed.swap(false)`, call `entered.notify_one()`, wait for one permit, and give the permit back. Then forward the call.
  - It holds only the first write and disarms after it. (`GatedTasks` in `duplicate_integration.rs` holds every write; do not copy that.)
  - Methods: `entered()` (with a 10 s timeout) and `open()`.
- `replace_content`: `self.rooms.acquire(doc)`, then send `knot_crdt::Event::ReplaceWithMarkdown { update_bytes: from_markdown::parse(md)?.1, by_user: Some(self.user), source: UpdateSource::Import, meta: None, reply }`. It returns the seq that `reply` carries.

- [ ] **Step 1: Write the tests.**
  - `an_older_refresh_finishing_last_leaves_the_newer_links`. This is a regression test for Tasks 1–2 at the server level; it passes once they are in.
    1. `target = h.empty_page("a")`, `source = h.page("b", "[t](knot://doc/{target})\n")`, and `gate = h.gated_links()`.
    2. Spawn the older refresh: `refresh_markdown_and_index(&state, source, None)`, with a cloned state. Then `gate.entered()`.
    3. `let newer_seq = h.replace_content(source, "plain\n")`, then `refresh_markdown_and_index(&h.state, source, None)`. It passes the disarmed gate.
    4. `h.links()` is `[]`.
    5. `gate.open()` and join the older refresh. It is `Ok`, and its text still holds the link.

    Then assert:
    - `h.links()` is still `[]`;
    - `h.cache_row(source)` is `(RENDERER_VERSION, "plain\n", _)`: not `STALE`, because a skip doesn't mark the page stale;
    - `h.index_seq(source, IndexKind::Links)` and `h.index_seq(source, IndexKind::Tasks)` are both `Some(newer_seq)`.
  - `a_detached_refresh_finishes_after_its_caller_is_dropped`:
    1. `target`/`source` as above, and `gate = h.gated_links()`.
    2. `let request = tokio::spawn(async move { refresh_markdown_and_index_detached(&state, source, None).await })`, then `gate.entered()`.
    3. `request.abort()`, and assert that `request.await.unwrap_err().is_cancelled()`.
    4. `gate.open()`, then poll until `h.links() == [(source, target)]` (within `DEADLINE`).

    Then `h.wait_until_indexed(source, h.latest_seq(source).await)` (both columns), and assert that the cache row is at `RENDERER_VERSION`.
  - `a_panic_in_a_detached_refresh_reaches_its_caller`: `doc = h.page("a", "- [ ] boom\n")`, `let cache = h.panicky_cache(doc)`, `let state = h.state.clone()`, then `tokio::spawn(async move { refresh_markdown_and_index_detached(&state, doc, None).await })` (the function borrows `state`, so it can't be spawned directly). Awaited, the handle gives a `JoinError` with `is_panic()`, and `cache.panicked() == 1`.
- [ ] **Step 2: Run** `cargo test -p knot-server --test refresh_sweep`. Expected: compile error (`refresh_markdown_and_index_detached` not found). The first test pins Tasks 1–2 and passes once the file compiles. The other two fail until Step 3.
- [ ] **Step 3: Implement** `RefreshError::Cancelled` and `refresh_markdown_and_index_detached`. Then switch `export_inline`, `import_inline` and the workspace import (`export_import.rs:881`) to it. Update the doc comment on `refresh_markdown_and_index` so it points HTTP callers at the detached form.
- [ ] **Step 4: Run** `cargo test -p knot-server --test refresh_sweep --test markdown_import_integration --test workspace_import_integration --test graph_integration --test api_keys_integration` and `cargo test -p knot-server --lib`. Expected: PASS. The import tests still see their indexes without polling, because the handler awaits the task.
- [ ] **Step 5: Commit**: `fix(server): finish HTTP markdown refreshes when the request is dropped`.

### Task 5: Docs, release notes and final verification

**Files:**
- Modify:
  - `CHANGELOG.md` (`[Unreleased]`: Upgrading, rollback SQL, and a new `### Fixed` after `### Added`);
  - `ARCHITECTURE.md:25`: add `├─ doc_index_seqs` right after `doc_links`, aligned with its neighbours, with `(seqs of the last link and task index writes per page)`;
  - `docs/superpowers/README.md`: append a row after `:39`.
- Create: `docs/superpowers/research/2026-12-21-graph-index-race-outcome.md`
- Add (untracked until now): `docs/superpowers/specs/2026-12-21-page-graph-followups-design.md` and this plan.

**Interfaces:**
- Consumes: everything above. No code changes.

- [ ] **Step 1: CHANGELOG.**
  - **Upgrading.** "One database migration runs" becomes two. Add `20261221120000_doc_index_seqs`: it creates the empty `doc_index_seqs` table, and its FK takes `SHARE ROW EXCLUSIVE` on `documents` only, through `knot_lock_tables`, like `doc_links`. The background re-indexing already described also fills this table. It is the same single pass, not a second one.
  - **Rollback SQL.** Add `DROP TABLE doc_index_seqs;` before `DROP TABLE doc_links;`, and replace the migration delete with `DELETE FROM _sqlx_migrations WHERE version IN (20261220120000, 20261221120000);`. *(Revised in the final review: the SQL uses `DROP TABLE IF EXISTS` and comes after a `_sqlx_migrations` check, so it also works when the upgrade halted between the two migrations; the `set_config` and `UPDATE` lines are gone, because upgrading again re-creates `doc_index_seqs` empty and so re-indexes every page anyway. The Upgrading section also names the detached-refresh cap and the new skip counter.)*
  - **`### Fixed`.** *(Revised in the final review: the graph is new in this release, so the entry covers tasks only.)* Removed links no longer come back in the graph, and removed or reassigned tasks no longer come back on `/tasks` or notify their assignee again, when two refreshes of a page overlap. This happened with several replicas, or when an agent read a page while someone edited it. A page whose Markdown export request was cancelled midway still gets its links and tasks indexed. After the upgrade, every page is re-indexed once in the background, which also repairs rows this left behind.
- [ ] **Step 2: Write the outcome doc** following `research/2026-12-20-page-graph-outcome.md`, with these sections:
  - What landed
  - Tests
  - Deviations
  - Deferred:
    - same-seq snapshots that differ, which the next `on_applied` heals;
    - a purge of a link's *target* can still deadlock with a refresh, which the purge retries and the sweep heals.
  - Carryforward: section 3 extends `index_links`.

  Add the README row.
- [ ] **Step 3: Final checks.**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  - `cargo test -p knot-storage -p knot-server -p knot-markdown -p knot-obs`, or `cargo nextest run --workspace --all-features`. Use a fresh throwaway Postgres container if an earlier run filled its tmpfs.

  Expected: all green.
- [ ] **Step 4: e2e on the Docker-only throwaway stack.** Run `flows/page-graph.spec.ts flows/paste-page-link.spec.ts flows/page-links.spec.ts flows/import-markdown.spec.ts flows/import-export.spec.ts flows/editor-markdown-roundtrip.spec.ts flows/notifications.spec.ts flows/templates.spec.ts flows/duplicate.spec.ts`. Expected: PASS. Stop only the containers this run started.
- [ ] **Step 5: Commit**: `docs: changelog, architecture and outcome for the index race fix`. Add by path: `CHANGELOG.md`, `ARCHITECTURE.md`, `docs/superpowers/README.md`, the outcome doc, the spec and this plan.
