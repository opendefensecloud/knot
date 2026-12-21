# Page graph follow-ups — design

**Date:** 2026-12-21
**Status:** Approved by the owner 2026-12-21 (reviewed by three builder checks; their questions are answered inline)
**Follows:** `docs/superpowers/specs/2026-12-20-page-graph-design.md` (PR #144)

PR #144 listed three known follow-ups. This document settles all three. Each ships as its own PR.

> **Section 1 was revised during implementation.** The text below is the revised design, not the one the owner approved. The approved design had:
> - a single `indexed_at_seq bigint NOT NULL` per page, shared by the link and the task writes;
> - skipped writes counted "by a counter or debug log";
> - HTTP refreshes in a spawned task, with no cap and no timeout;
> - copied pages' task writes at seq 0, "always new pages".
>
> It changed because review found gaps:
> - **Per-index columns** (ruling A-R3). With one shared value, a refresh killed between its link write and its task write left `doc_tasks` behind with nothing for the sweep to see, so each index got its own column (`links_seq`, `tasks_seq`).
> - **Cap and timeout** (ruling A-R6). Uncapped detached refreshes piled up under database overload, and a stuck room held one forever. They are now capped at 8 per pod and time out after 120 s. A request that finds all 8 busy refreshes in its own future (final review).
> - **A page gone mid-refresh counts as success** (ruling A-R1).
> - **The compatibility check** reports every live page as stale when the guard table is missing.
> - **Skips are a counter** with an `index` label, `knot_index_writes_skipped_total{index}`, and a debug log; the approved text left counter or log open.
> - **Copied tasks claim the page's latest stored seq**, not 0 (final review). A page an import had created but not yet filled could already have been refreshed at a later seq.

## 1. Stale link and task rows after overlapping refreshes

### What goes wrong

`render_and_index` (`crates/knot-server/src/routes/api/markdown.rs`) runs these steps as separate transactions, with no lock held across them:

1. write the Markdown cache, guarded by seq (`put_rendered`, `rendered_at_seq <= new`);
2. replace the page's rows in `doc_links` (`replace_for_doc`);
3. replace the page's rows in `doc_tasks` (`write_for_doc`).

Two refreshes of one page can overlap. Common triggers:

- each replica that holds the page's room refreshes on every edit, so two replicas can refresh the same edit at different seqs;
- the reindex worker and a `GET …/markdown` export run at the same time (MCP `read_page` makes that export on every read);
- an import's own refresh and the worker's refresh of the same persist.

That overlap causes three failures:

- **Order race.** The older refresh passes the cache guard first, then writes its links and tasks *after* the newer one. Removed links and tasks come back. The cache row is current, so the sweep never repairs them, and they stay until the next edit. Rarely, a re-added task assignment notifies the assignee again.
- **Overlapping transactions.** At READ COMMITTED, each writer's DELETE misses the other's uncommitted inserts. `doc_links` ends up holding the union of both link sets, and `doc_tasks` keeps rows from both. The task write can also deadlock (40P01); that path marks the page stale, which heals it.
- **Cancelled HTTP refresh.** Two things can drop a request mid-refresh: a client disconnect, or the 30 s `TimeoutLayer`. If that happens after `put_rendered` and before the index writes, the cache row is stamped current but the indexes are never written. For a page that is only read and never edited, the links never fill in.

### Design

- **New table `doc_index_seqs`**: `doc_id uuid PRIMARY KEY REFERENCES documents ON DELETE CASCADE`, `links_seq bigint`, `tasks_seq bigint` (both nullable; NULL means that index was never written under the guard).
  - It holds derived data: truncating it loses only the protection, never data.
  - The migration header follows the `knot_lock_tables` convention, because migrations run while old pods serve.
- **Each index write takes the page's guard first**, in its own transaction:
  1. `SELECT 1 FROM documents WHERE id = $1 FOR KEY SHARE` (reuse `DOC_KEY_SHARE_SQL`, `updates_store.rs`), so the page row comes first, following the rule in `migrations/20261107120001_history_heads.sql` and `crates/knot-history/src/store.rs`. This removes the purge deadlock for the *source* page.
   - A purge of a link's *target* can still deadlock with a refresh. That is out of scope: purge already retries on deadlock (`retry_on_deadlock`, `doc_store.rs`), and a refresh that hits it marks the page stale, which the sweep heals.
  2. `INSERT INTO doc_index_seqs … ON CONFLICT (doc_id) DO UPDATE SET <own column> = EXCLUDED.<own column> WHERE coalesce(doc_index_seqs.<own column>, -1) <= EXCLUDED.<own column>`, where `<own column>` is `links_seq` for a link write and `tasks_seq` for a task write.
  3. If no row was affected, a newer refresh has already written, so skip the write and report `Skipped`. This is not an error and does not call `mark_stale`.
  4. Otherwise, do the existing delete and insert in the same transaction.

  `<=`, not `<`, matches `put_rendered`, so a renderer-version re-render at the same seq still rewrites the indexes. Because the guard row stays locked until commit, a second writer waits, then re-checks against the committed value. That closes both the order race and the overlap.
- **`LinkStore::replace_for_doc` and the task writes** take the refresh's seq. A newtype (`IndexSeq`) stops a revision or board sequence from being passed by mistake.
  - Links and tasks share the guard *row*, so the two writes of one refresh run one after the other (the row lock serializes every index writer of a page), but each write claims its own column. A single shared value would let a refresh killed between its link write and its task write leave `doc_tasks` behind with nothing for the sweep to see.
  - The tasks of pages created by import or from a template (`index_copied_tasks`) are written before the content goes to the room. They claim the page's latest stored `doc_updates.seq`, or 0 for a page with none. The page is new, but someone may have opened it while it was still empty: the editor then stores a first update and the worker refreshes the page at that seq, so a copy at 0 would be skipped. A refresh of the empty page at the *same* seq that commits after the copy still replaces the copied rows, and the content's refresh then notifies the assignees. This window is milliseconds wide and is deferred (see the outcome doc).
- **Skipped writes are counted** by `knot_index_writes_skipped_total{index=links|tasks}`, so a guard that blocks writes all the time would be visible.
- **HTTP refreshes run in a spawned task**, as the worker's `refresh_caught` already does, so cancelling the request cannot cut the work off between the cache write and the index writes.
  - The detached refreshes are capped: at most `MAX_DETACHED_REFRESHES` (8) run at a time, and each has a `DETACHED_REFRESH_TIMEOUT` (120 s). The permit is taken in the request context, without waiting, before spawning. A request that finds every permit taken refreshes in its own future, as before, so one stuck page can't hold up requests for other pages and nothing outlives the request. Work cut off by the timeout or by a dropped request is healed by the sweep.
  - A page that is gone (purged) while its refresh is in flight counts as success: no `mark_stale`.
- **The sweep also picks pages whose indexes are behind the cache.** Besides `renderer_version < current`, `stale_ids` selects live pages that have no `doc_index_seqs` row, or whose `links_seq` or `tasks_seq` is NULL or below `rendered_at_seq`. This covers a refresh killed between the cache write and the index writes (for example by a process kill during a rolling deploy), which the spawned task cannot prevent.
  - It also repairs rows the race already damaged in released versions. The new table starts empty, so the first sweep after the upgrade re-indexes every page once, with no `RENDERER_VERSION` bump needed for this section.
- **Left alone:** two snapshots at the *same* seq can differ, because the room exports edits still being persisted. The next `on_applied` refresh corrects this.

### Tests

Storage-level, against Postgres:

- an older-seq write after a newer one is skipped;
- two overlapping transactions leave exactly the newer set, using `lock_waiters`-style polling as in `tests/rev_allocation.rs`;
- an equal-seq rewrite still applies;
- a purge while an index write holds its locks does not deadlock.

Server-level: a gated `LinkStore` holds the older refresh, the newer refresh completes, the older one is then released, and the edge stays gone. A refresh whose request future is dropped after `put_rendered` still writes its indexes.

## 2. KnotEditor paste wiring has no unit test, plus a short-link response bug

### Bug found while mapping it

`shortLinksApi.resolve` does not validate the response. `apiFetch` puts a non-JSON 200 body (a proxy or login page) into `ok` as a string, so `r.ok.doc_id` is `undefined`. The paste then rewrites the link to `knot://doc/undefined`, and `ShortLinkResolver` navigates to `/doc/undefined`.

**Fix:** validate every response in `web/src/lib/shortLinks.api.ts` with valibot (`resolve`: `doc_id` as a UUID string; `get` and `getOrCreate`: the `url` and `code` fields). `CopyLinkButton` has the same flaw: its link is `undefined`, so Copy link writes nothing to the clipboard and shows nothing, a silent no-op.
- A body that fails validation is returned as `{ error }` with a non-404 status. It is never thrown, because `ShortLinkResolver` has no `.catch`.
- So the `/<code>` route shows "Couldn't open this link. Try again": a proxy or login page answering 200 is a transient fault, not a dead link. The paste keeps the ordinary link.
- `apiFetch` itself is not changed in this follow-up.

### Design

Mounting the whole `KnotEditor` in a unit test needs about six workarounds: valibot API fixtures, the session, a fake WebSocket, the second editor instance created when the session arrives, Range rect stubs and a `ClipboardEvent` stub. So instead:

- **Move the extension options** into `web/src/features/editor/pastedPageLinkOptions.ts` as `createPastedPageLinksOptions(queryClient, origin)`. It covers the title lookup from the query cache, the short-code resolver and the origin. Unit-test it with a seeded `QueryClient` and `vi.spyOn(shortLinksApi, "resolve")`.
- **Move the paste and keydown editor props** (`handlePaste` with its file-upload and table-in-table branches, and the keydown handler with the Ctrl+Shift+V plain-paste latch and the Mod+E edit-mode toggle) into a factory, `knotPasteProps(…)`. The factory receives the editor getter, `notify`, `uploadAndInsert` and the plain-paste ref. `mountBoundEditor` gains an `editorProps` option. Test the factory on it, which covers:
  - Markdown pastes go to the Markdown route with the paste meta;
  - bare URLs and HTML anchors fall through to the extension;
  - a plain paste stays plain.
- **Make `pastedPageLinks` a required option** of `createExtensions`, so dropping it fails to compile. This means updating the roughly 10 test call sites.
- `KnotEditor` keeps one line per factory. The end-to-end paste spec still covers how the editor wires them in.

## 3. Links to knot pages pasted before the upgrade

**Owner's decision (2026-12-21):** these links count in the graph, and the editor shows them as page pills. Page content is not changed: no Yjs rewrite and no history entries.

### Graph (server)

- **New function in `knot-markdown`**, `instance_page_link_targets(markdown, base_origin)`. It is separate from `doc_link_targets`, so public-share link rewriting stays exactly as it is. It returns:
  - the UUID from any `http(s)://<any host>/doc/<uuid>[/…|?…|#…]` href, and from host-less `/doc/<uuid>` hrefs;
  - short codes from `<base_url origin>/<code>` hrefs. The code is matched exactly (codes are case-sensitive); the origin is compared through `Url::origin()`.
- **`index_links`** merges these with the `knot://doc` targets and resolves the codes in one query through a new batch method on `ShortLinkStore`.
  - An empty or unparsable `base_url`, or no short-link store, means no codes are matched.
  - UUIDs from other instances or workspaces are already dropped by the insert's `documents` join.
- **Share URLs (`/p/<token>`) do not count**, because a share can be revoked.
- **`RENDERER_VERSION` goes to 4**, so the sweep re-indexes every page once. Section 3 is stacked on section 1's PR, and both ship in the release after 0.14.0, the same one as the page graph.
  - Released installs pay nothing extra: 0.14.0 is at version 2, so they go 2 → 4 in one sweep.
  - The rollback SQL (`renderer_version > 2`) stays valid.

### Editor

- **`InternalLinkExtension`** decorates links whose href is a `/doc/<uuid>` URL on `window.location.origin` (or host-less) exactly as it decorates `knot://doc` links: a pill, and locked when the page isn't in the readable set. Its click router routes them in-app.
- **Pill text (owner's decision, 2026-12-21).** When such a link's text is the URL itself, as with a bare paste, the pill *shows* the page's current title, or the existing locked-page wording if the reader can't open the page. It uses a display-only decoration and changes no stored text. Links whose text differs from the URL keep their text.
  - The title comes from the query caches the editor already reads (`cachedPageTitle`: doc list, templates, archive). If no title is found, the URL stays visible.
  - This applies only to legacy https links. `knot://doc` links keep the author's text, as the extension's header comment documents.
- **The server and the editor match differently, on purpose.** The server counts `/doc/<uuid>` on any host, because Helm's default `baseUrl` is empty and an instance can have several hostnames. Import and Duplicate mint new ids, so a link to another host only matches a page here when it is this same instance under another name. The editor knows only its own origin, so such links are graph edges but plain links in the editor.
- **Duplicate does not remap legacy links.** In a copied subtree a legacy https link keeps pointing at the original page, which is what its URL says. `remap_refs` stays `knot://doc`-only.
- **Short links stay ordinary-looking links**: telling readable from unreadable ones would need a lookup per link.

### Agents

Add guidance to the MCP `INSTRUCTIONS` and to the `create_page` and `append_to_page` descriptions: link another page as `[Title](knot://doc/<id>)`, using the id from `search` or `list_pages`. No tool output changes. Today nothing tells agents about `knot://doc`; they receive https page URLs, which still count in the graph under this section, but only `knot://doc` links get titles from `[[`, share-safe rewriting and export mapping.

### Docs

- **CHANGELOG:** replace "Links pasted before the upgrade stay ordinary links".
- **Page-graph spec:** update the two non-goals this reverses.
- **`RENDERER_VERSION`:** update its doc comment.

### Tests

- `knot-markdown`: matcher cases covering any host, host-less, query/fragment, wrong path, uppercase UUID, codes on the base origin only, and an empty `base_url`.
- Graph integration: a legacy https link and a short link both become edges, and the readability filter still applies.
- Batch short-link resolve.
- Web: pill and locked pill for same-origin https links, in-app click routing, and a foreign-origin link left alone.

## Approaches considered

- **Race:**
  - Chosen: per-page guard table.
  - Locking the cache row inside each index transaction would need no migration. It was not chosen because it couples the link and task SQL to the cache table.
  - A post-write re-check plus `mark_stale` is only eventually correct and leaves the overlap union.
  - An in-process mutex does not cover replicas.
- **Wiring test:**
  - Chosen: factories plus unit tests.
  - A full `KnotEditor` mount pins slightly more, but needs the heaviest test harness in the repo.
- **Legacy links:**
  - Chosen: graph plus pills, as the owner decided.
  - A one-off rewrite of stored Yjs content adds history entries and is hard to undo.
  - Lazy rewrite when a page is opened writes on read and creates surprise history entries.

## Left to the builder

- Names of the new modules and of the skip counter.
- Whether `IndexSeq` lives in knot-storage or knot-core.
- How to arrange the server-level race test's gate. A new `GatedLinks` must disarm after its first hold; `GatedTasks` holds every write.
