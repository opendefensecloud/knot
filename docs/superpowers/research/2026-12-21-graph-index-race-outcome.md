# Outcome: graph index race fix

**Date:** 2026-12-21
**Issue:** none
**Spec:** [specs/2026-12-21-page-graph-followups-design.md](../specs/2026-12-21-page-graph-followups-design.md), section 1
**Plan:** [plans/2026-12-21-graph-index-race.md](../plans/2026-12-21-graph-index-race.md)
**Goal:** Two refreshes of one page can no longer leave the page's `doc_links` and `doc_tasks` rows older than its cached Markdown, whatever order they finish in, and a cancelled HTTP refresh can no longer leave them unwritten.

## What landed

- **Migration** `20261221120000_doc_index_seqs`. It creates `doc_index_seqs (doc_id PRIMARY KEY REFERENCES documents ON DELETE CASCADE, links_seq bigint, tasks_seq bigint)`. Both columns are nullable: NULL means that index was never written under the guard. The FK needs `SHARE ROW EXCLUSIVE` on `documents`, taken through `knot_lock_tables` under `SET LOCAL lock_timeout = '5s'`. The table is in `migrations_apply` (table list and a lock-lint test) and in `e2e/support/reset.ts` TABLES.
- **Storage** (`knot-storage/src/index_seq.rs`): `IndexSeq` (a newtype over a page's `doc_updates.seq`, with `NEW_PAGE` = 0), `IndexKind` (`Links`, `Tasks`), `IndexWrite` (`Written`, `Skipped`, `PageGone`) and `claim_index_write`.
  - A claim locks the page row `FOR KEY SHARE`, then upserts its own column (`links_seq` or `tasks_seq`) unless that column already holds a later seq (`coalesce(col, -1) <= new`, `<=` as in `put_rendered`). The row lock serializes every index writer of a page. Links and tasks share the row but not the value, so one refresh's task write at seq S still follows its link write at S.
  - `LinkStore::replace_for_doc`, the task write (`write_for_doc`) and `index_copied_tasks` (at `IndexSeq::NEW_PAGE`) claim first and write only on `Written`.
- **Server.**
  - `render_and_index` passes the refresh's seq to both index writes. `Skipped` is not an error and never calls `mark_stale`; `PageGone` counts as success (the page was purged mid-refresh, including when `docs.get` finds no page).
  - `knot_index_writes_skipped_total{index=links|tasks}` counts skipped writes.
  - HTTP refreshes (`GET` and `POST …/markdown`, workspace import) run detached (`refresh_markdown_and_index_detached`), so a dropped request or the 30 s `TimeoutLayer` cannot cut a refresh off between the cache write and the index writes. A panic in the detached task is resumed in the caller. At most `MAX_DETACHED_REFRESHES` (8) run at a time, the permit is taken before spawning (a request that times out while waiting spawns nothing), and each refresh stops after `DETACHED_REFRESH_TIMEOUT` (120 s) with `Cancelled`; the sweep heals work cut off.
  - `stale_ids` also picks live pages with no `doc_index_seqs` row or whose `links_seq` or `tasks_seq` is NULL or below `rendered_at_seq`. This covers a refresh killed between its link and task writes, and makes the first sweep after the upgrade index every page once and then leave it alone.
  - `markdown_compat` (the check run against a restored backup) reports every live page as stale, and says why, when `doc_index_seqs` is missing (a 0.14.0 backup).
- **Docs.** CHANGELOG `[Unreleased]` (Upgrading, rollback SQL, a new Fixed section), the `doc_index_seqs` line in `ARCHITECTURE.md`, spec section 1 and the plan (updated to the per-index columns), this note and the README row.

## Tests

- Storage: `links.rs` (`an_older_link_write_after_a_newer_one_is_skipped`, `an_equal_seq_link_write_applies`, `overlapping_link_writes_leave_exactly_the_newer_set`, `a_purge_waits_for_an_index_write_instead_of_deadlocking`, `an_index_write_for_a_deleted_page_reports_it_gone`); `tasks.rs` (`an_older_task_write_after_a_newer_one_is_skipped`, `an_equal_seq_task_write_applies`, `overlapping_task_writes_leave_exactly_the_newer_set`, `an_index_write_moves_only_its_own_guard_column`, `links_and_tasks_of_one_refresh_both_apply`, `a_new_page_write_applies_until_a_refresh_writes`); `notifications.rs` (`an_older_refresh_does_not_bring_back_a_removed_assignment`); `markdown_cache.rs` (`stale_ids_takes_pages_whose_indexes_are_missing_or_behind`); `migrations_apply.rs` (the `doc_index_seqs` table and its lock-lint test).
- Server: `markdown.rs` unit test `a_skipped_index_write_is_counted_and_nothing_else_is` (both `index` labels); `refresh_sweep.rs` (`an_older_refresh_finishing_last_leaves_the_newer_links`, `a_detached_refresh_finishes_after_its_caller_is_dropped`, `a_panic_in_a_detached_refresh_reaches_its_caller`, `a_detached_refresh_dropped_while_it_waits_for_a_permit_never_runs`, `a_detached_refresh_past_its_timeout_is_cancelled`, `a_page_deleted_mid_refresh_is_not_marked_stale`, `a_refresh_killed_between_its_link_and_task_writes_leaves_the_page_stale`, `sweep_reindexes_a_page_whose_indexes_are_behind_its_cache`, and HTTP-level `a_markdown_export_dropped_mid_refresh_still_writes_the_links`, `a_markdown_import_dropped_mid_refresh_still_writes_the_links`, `a_workspace_import_dropped_mid_refresh_still_writes_the_links`); `markdown_compat.rs` (`real_data_compat_counts_every_page_stale_before_the_guard_table`).
- Final checks: see the task report. e2e (the page-graph, paste, links, import/export, round-trip, notifications, templates and duplicate specs) is run by the controller on the final tree.

## Deviations from the spec and plan

- **Per-index guard columns** (`links_seq`, `tasks_seq`) instead of the single `indexed_at_seq`. One shared value let a refresh killed between its link write and its task write leave `doc_tasks` behind with nothing for the sweep to see. The migration was edited in place, since it had not landed.
- **Detached refreshes are capped and time out** (8 at a time, 120 s), where the spec only said "spawned task". Without a cap, every timed-out `GET …/markdown` left a task queueing for a connection under database overload.
- **A page gone mid-refresh counts as success**, including when `docs.get` finds nothing, so a purge doesn't produce a warn log and a harmless `mark_stale`.
- **The compatibility check says why** every live page is stale when the guard table is missing.
- **Counter label.** The skip counter carries an `index` label, which the spec left open.
- The spec's section 1 and the plan were updated to match; the spec carries a note that these were refinements made during implementation.

## Deferred

- **Same-seq snapshots that differ.** The room exports edits still being persisted, so two snapshots at one seq can differ. The next `on_applied` refresh heals this.
- **A purge of a link's target** can still deadlock with a refresh. The purge retries (`retry_on_deadlock`), and a refresh that hits it marks the page stale, which the sweep heals.
- **A crafted workspace-import manifest that lists one doc id twice** (Task 2 B1): the second copy's task write is `Skipped` and the following edit refresh notifies the assignee once more. Only a malformed manifest triggers it, and the importer could notify that user by editing anyway. The comment "always a new page" should carry a caveat.

## Known flakes (unrelated)

- `history_view_integration` (process-global metric counter; passes with `--test-threads=1`).
- `duplicate_integration` under parallel load (passes with `--test-threads=1`).
- rev_allocation `a_blocked_append_gives_up_inside_postgres` under load.

## Carryforward

- Section 3 extends `index_links` (it changes only how the targets are computed; the signature `index_links(state, doc_id, markdown, seq: IndexSeq) -> bool` stays) and raises `RENDERER_VERSION` to 4.
- Section 3's plan must refer to `links_seq` and `tasks_seq`, not `indexed_at_seq`, and to the per-index test helpers.
