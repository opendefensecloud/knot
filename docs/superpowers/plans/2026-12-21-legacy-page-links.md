# Links to knot pages written as web addresses: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Links to pages of this knot instance that were stored as web addresses count in the page graph. The cases are links pasted before the upgrade, links copied from DOCX/ODT exports, and links agents wrote. Same-host `/doc/<uuid>` addresses also show in the editor as page pills, titled when the link's text is the address. Agents are told to write `knot://doc` links. Page content never changes.

**Architecture:** A new `knot-markdown` matcher, `instance_page_link_targets`, finds `/doc/<uuid>` addresses on any host (or none) and short-link candidates on the `base_url` origin. Only `index_links` calls it. `index_links` resolves the codes with one new `ShortLinkStore::resolve_many` query and merges the result with the `knot://doc` targets. `RENDERER_VERSION` 4 makes the existing sweep re-index every page once. In the web app, `InternalLinkExtension` treats a same-origin or host-less `/doc/<uuid>` link like a `knot://doc` link: pill, lock, and in-app click. When the link's text is the address itself, a widget decoration shows the page's title and the address text is hidden; nothing is written to the Yjs document.

**Tech Stack:** Rust (axum, sqlx 0.9, pulldown-cmark, url 2), Postgres 18, React 19 + TypeScript, TanStack Query 5, Tiptap 3 / ProseMirror, Vitest + jsdom, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-21-page-graph-followups-design.md`, section 3 only ("Links to knot pages pasted before the upgrade"). This branch is stacked on section 1's branch `fix/graph-index-race` (plan `docs/superpowers/plans/2026-12-21-graph-index-race.md`, outcome `docs/superpowers/research/2026-12-21-graph-index-race-outcome.md`). Section 2 (PR #146, plan `docs/superpowers/plans/2026-12-21-paste-wiring-tests.md`) is merged into main and is in this branch's history.

## Global Constraints

- Work in the worktree `/home/chris/odc/knot-wt-graph-followups`, on a new branch `feat/legacy-page-links` created from `fix/graph-index-race`'s HEAD: `git -C /home/chris/odc/knot-wt-graph-followups switch -c feat/legacy-page-links fix/graph-index-race`. If section 1's final review adds commits to `fix/graph-index-race` later, rebase this branch onto it; its interfaces below are stable. Commits are allowed in this worktree: implementers commit after each task. Never stage anything under `.superpowers/` and never use `git add -A` / `git add -f`; add files by path.
- Descriptive variable names.
- DB-backed Rust tests (knot-storage/knot-server integration tests) need Postgres via knot-test-support: the throwaway Postgres on host port `55432`, with `KNOT_TEST_DATABASE_URL=postgres://knot:knot@127.0.0.1:55432/knot` exported for every `cargo test` command below. It is a throwaway Docker compose project with tmpfs Postgres (`postgres:18-alpine`, user/db/password `knot`, `shm_size: 2gb`, `tmpfs: /var/lib/postgresql:size=8g`). Run `timeout 10 docker info` first; if Docker is down, stop and say so. Never touch the user's `knot-dev-postgres` container/volume or the dev DB. A whole-workspace `cargo test` fills the tmpfs, so run crates separately (`cargo test -p <crate> [--test <file>]`, one crate per command), and `compose down`/`up` a fresh container if mass failures panic in `knot-test-support/src/lib.rs` with "No space left" or "could not extend file". This plan adds no migration. If you touch one anyway, `touch crates/knot-test-support/src/lib.rs`, because `sqlx::migrate!` embeds migrations at compile time.
- Web: the worktree has no `web/node_modules` yet. From `web/`, install with `npx --yes pnpm@11.29.1 install --frozen-lockfile` (the `packageManager` in `web/package.json`; `pnpm` is not on PATH). Run tests with `./node_modules/.bin/vitest run <files>` (`web/vitest.config.ts` already passes `--no-experimental-webstorage` to its workers, which Node 26 needs). Type-check with `./node_modules/.bin/tsc --noEmit` and lint with `./node_modules/.bin/eslint src --max-warnings 0`.
- CI runs:
  - `cargo fmt --all -- --check`;
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`;
  - `cargo nextest run --workspace --all-features`;
  - `cargo deny check`;
  - web `pnpm dedupe --check`, `tsc`, `eslint` and `vitest`;
  - Playwright;
  - the previous-release upgrade test (`.github/workflows/helm-upgrade.yaml`).

  `make lint` runs clippy, fmt and `tsc`. `cargo nextest` may be missing outside `nix develop`; `cargo test -p <crate> --test <file>` is equivalent for one file.
- e2e runs only on a Docker-only throwaway stack (knot image built from the repo `Dockerfile`, its own compose project). Task 7 names the specs.
- `CHANGELOG.md` has an `[Unreleased]` section. `RENDERER_VERSION` (`knot_markdown::RENDERER_VERSION`, `crates/knot-markdown/src/lib.rs:24`) is 3 on main and on `fix/graph-index-race`, and was 2 in the released 0.14.0; this plan raises it to 4. `knot_history::pm_json::RENDERER_VERSION` is a different constant: leave it alone.
- Names from section 1 (`fix/graph-index-race`), which this plan uses as they are and does not change:
  - `knot_storage::{IndexSeq, IndexWrite, IndexKind}` (`crates/knot-storage/src/index_seq.rs`): `IndexSeq::from_update_seq(i64)`, `IndexSeq::NEW_PAGE`, `IndexSeq::get() -> i64`; `IndexWrite { Written, Skipped, PageGone }`; `IndexKind { Links, Tasks }` with `column() -> &'static str` (`"links_seq"`, `"tasks_seq"`). The crate-private `claim_index_write(conn, doc_id, IndexKind, seq)` guards each index write; nothing here calls it.
  - `LinkStore::replace_for_doc(&self, workspace_id: Uuid, source_doc_id: Uuid, targets: &[Uuid], seq: IndexSeq) -> Result<IndexWrite, LinkStoreError>`. Its insert joins `documents`, so it keeps only targets that are live pages of `workspace_id` other than the source.
  - The private `async fn index_links(state: &AppState, doc_id: Uuid, markdown: &str, seq: IndexSeq) -> bool` in `crates/knot-server/src/routes/api/markdown.rs:421-454`. It returns `true` when there is no link store, when the page is gone (`docs.get` → `Ok(None)`, before `targets` is computed), and when the write is `Skipped`/`PageGone`; `false` only when the page lookup (`docs.get` → `Err`) or the write failed, and then `render_and_index` (`:363-419`) marks the cache row stale. This plan changes only the `let targets = …` line (`:440`) and the doc comment (`:421-424`); the signature stays.
  - The `doc_index_seqs` table: one row per page, with nullable `links_seq` and `tasks_seq`. The sweep (`MarkdownCacheStore::stale_ids`) treats a live page as stale when its cache row's `renderer_version` is older, or when either column is NULL or below the cache row's `rendered_at_seq`.
  - The `crates/knot-server/tests/refresh_sweep.rs` `Harness` (`:66-600`): `page(sort_key, md) -> Uuid`, `empty_page(sort_key)`, `latest_seq(doc) -> i64`, `seed_cache(doc, version, md)` (at the latest seq), `seed_index_seq(doc, seq: i64)` (sets both columns), `index_seq(doc, IndexKind) -> Option<i64>`, `wait_until_indexed(doc, seq: i64)` (both columns hold `seq`), `links() -> Vec<(Uuid, Uuid)>` (ordered by source, then target), `wait_until_links(&[(Uuid, Uuid)])` (exact equality with `links()`), `stale_ids() -> Vec<Uuid>` (the next sweep pass's pages at `RENDERER_VERSION`), `cache_row(doc) -> Option<(i32, String, DateTime<Utc>)>`, `flaky_links()`, `start_sweep()`, `app() -> (axum::Router, Session)`; the constants `DEADLINE` (15 s) and `STALE`. All async except `flaky_*`, `start_*`, `pool()`. Store swaps (`flaky_*`) go before `start_sweep`/`app`, which copy the state. Task 3 keeps these signatures but reworks the fakes behind `flaky_tasks`/`flaky_links` onto a shared `FailNext` counter and their two stale-page tests onto a new `wait_until_marked_stale` (pre-flight ruling C-P1); if section 1 later edits those fakes, redo that rework on the rebase.
  - HTTP handlers refresh through `refresh_markdown_and_index_detached` (a task of its own, capped at `MAX_DETACHED_REFRESHES` = 8 permits, 120 s timeout) and await it, so `POST /api/docs/{id}/markdown` returns after the links are written. Nothing here changes that.
- Names from section 2 (PR #146, merged), which this plan reuses:
  - `web/src/features/editor/pastedPageLinkOptions.ts`: `cachedPageTitle(queryClient, id): string | null` (the `["docs"]`, `["templates"]`, `["archive"]` caches; the raw title, possibly `""`) and `createPastedPageLinksOptions(queryClient, origin): PastedPageLinksOptions`, whose `getPageTitle` is `(id) => cachedPageTitle(queryClient, id)`. KnotEditor passes `createPastedPageLinksOptions(qc, window.location.origin)` as `pastedPageLinks` (`KnotEditor.tsx:358`).
  - `PastedPageLinksOptions = { origin: string; getPageTitle: (id: string) => string | null; resolveShortCode: … | null }` and `DEFAULT_PASTED_PAGE_LINKS` (`origin: window.location.origin`, `getPageTitle: () => null`) in `PastedPageLinksExtension.ts`.
  - `createExtensions` requires `pastedPageLinks` (tests pass `DEFAULT_PASTED_PAGE_LINKS`, or a spread of it).
  - `mountBoundEditor(opts)` (`web/src/test/boundEditor.ts`): `user`, `editable`, `pastedPageLinks?: Partial<PastedPageLinksOptions>` (spread over the default), `readableDocIds` (pushed in with `setReadableDocIds`), `editorProps`. It has no `navigate`.
  - `web/src/test/editorInput.ts`: `linkRuns(bound)` (first paragraph, one run per equal href), `allLinkRuns(bound)` (every text node), `placeSelection`, `typeText`, `pasteEvent`, `clipboardPasteEvent`.
  - `knotPasteProps.ts` holds KnotEditor's paste and keydown props; this plan does not touch it.
- **Public shares stay exactly as they are.** `routes/public.rs` keeps calling `doc_link_target`/`doc_link_targets`, which keep matching only `knot://doc/`. Share URLs (`/p/<token>`) never count as links.
- **The server and the editor match differently, on purpose.**
  - The server counts `http(s)://<any host>/doc/<uuid>[/…|?…|#…]` and host-less `/doc/<uuid>…`. It counts short codes only on the `base_url` origin, compared with `Url::origin()`, and matches each code exactly (codes are case-sensitive).
  - The editor knows only `window.location.origin` (or host-less), and short links stay ordinary-looking links there.
  - Only the hyphenated 36-character UUID form counts, upper or lower case, on both sides.
- **Page content is never changed.** No Yjs write and no history entry. The pill title is display-only: when the link text equals the href, the editor shows the page's title from `pastedPageLinks.getPageTitle`, which in KnotEditor is `cachedPageTitle` over the `["docs"]`, `["templates"]` and `["archive"]` caches, passed through `shownTitle` (empty → "Untitled"). It shows `"Restricted page"`, the wording the toolbar's doc picker already uses, when the reader can't open the page. With no title found, the address stays visible. `knot://doc` links always keep their own text.
- Commit messages follow Conventional Commits and end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **Clicking a page-address pill in view mode** (the default for a fresh tab). The editor is not contenteditable there, so the browser follows the `<a href="https://…" target="_blank">` on the `click` event; ProseMirror calls `handleClickOn` from `mouseup`, whose `preventDefault` does not cancel that. The reader must land on the page in the same tab, with no second tab. Pinned in Task 4 (`cancels the browser's own click on a page address, so view mode opens no tab`) and Task 6 (the e2e clicks in view mode and waits 2 s for a new tab that must not come).
2. **The short-link lookup fails during a refresh** (DB blip, pool timeout). The page must not be stamped current with its code links missing. `index_links` must write nothing and return `false`, so the page is marked stale and the sweep retries it. Pinned in Task 3 (`sweep_leaves_a_page_stale_when_its_short_link_lookup_fails`).
3. **A bare address whose text is split across marks** (part bold), **or whose text someone then edits.** It shows exactly one title. Once the text no longer equals the address, the address text shows again: the title never hides a link the author has changed. Pinned in Task 4 (`an address split across marks shows one title`, `an address whose text was edited shows its text again`).
4. **A public share page holding an https page address.** It must render the address unchanged: not `#`, not `/p/<token>`. Pinned in Task 1 (`render_markdown_leaves_https_page_addresses_alone`).
5. **A `base_url` written with a trailing slash, an upper-case host or an explicit default port** (`HTTP://Knot.Example:80/`). Short links copied from that instance must still match. Pinned in Task 1 (`short_codes_match_the_base_origin_after_normalising`).

---

### Task 1: `instance_page_link_targets` in knot-markdown

**Files:**
- Modify:
  - `crates/knot-markdown/Cargo.toml`: add `url.workspace = true` under `[dependencies]`;
  - `Cargo.lock`, which cargo updates;
  - `crates/knot-markdown/src/links.rs`: module doc, the new type and function, and a private parser helper shared with `doc_link_targets`;
  - `crates/knot-server/src/routes/public.rs`: one test in `mod tests`, after `render_markdown_leaves_normal_images_alone` (`:665-670`), using the module's `render(md: &str) -> String` helper (`:671-673`).
- Test: `crates/knot-markdown/tests/links.rs`. Extend its `//!` header to name the new matcher.

**Interfaces:**
- Produces (`knot_markdown::links`):
  ```rust
  /// Links to pages of this instance written as web addresses.
  #[derive(Debug, Default, Clone, PartialEq, Eq)]
  pub struct InstancePageLinks {
      /// Ids from `/doc/<uuid>` addresses on any host or none, deduped, first appearance first.
      pub page_ids: Vec<Uuid>,
      /// The single path segment of each address on the `base_url` origin, exactly as written,
      /// deduped, first appearance first. Candidates only: the caller checks the shape
      /// (`knot_storage::is_short_code`) and looks them up.
      pub short_codes: Vec<String>,
  }
  /// Never used for public shares, which must keep reading `knot://doc` only.
  pub fn instance_page_link_targets(markdown: &str, base_url: &str) -> InstancePageLinks;
  ```
  The spec calls the second parameter `base_origin`. It takes the configured `base_url` string and derives the origin itself (`Url::parse(base_url).ok().map(|url| url.origin())`). An empty or unparsable value means no short codes, and an opaque origin never matches.
- Matching rules (link events only, with `doc_link_targets`' parser options; images and code never count):
  - **Host-less.** The href starts with `/` but not `//`. The path is everything before the first `?` or `#`.
  - **Absolute.** The href parses with `Url::parse` and its scheme is `http` or `https`. The path is `url.path()`.
  - **Page ids.** A path `/doc/<id>` or `/doc/<id>/…` counts when `<id>` is exactly 36 characters and `Uuid::parse_str` accepts it.
  - **Short codes.** An absolute href whose `url.origin()` equals the base origin gives a code candidate when its path is `/<segment>`, with no further `/` and a non-empty segment. The query and fragment are ignored.
  - `knot://…` hrefs are not this function's business. `index_links` gets them from `doc_link_targets`.

- [ ] **Step 1: Write the failing tests** in `crates/knot-markdown/tests/links.rs`. Use `const BASE: &str = "https://knot.example";` and a `fn link(href: &str) -> String { format!("[x]({href})\n\n") }` helper, and three page ids `first_id`, `second_id`, `third_id` (`Uuid::new_v4()`).
  - `page_addresses_on_any_host_count`: `https://knot.example/doc/{first_id}`, `http://other.example:8080/doc/{second_id}` and `https://knot.example/doc/{third_id}/permissions?x=1#h` give `page_ids == [first_id, second_id, third_id]` and `short_codes == []`.
  - `host_less_page_addresses_count`: `/doc/{first_id}`, `/doc/{second_id}#part` and `/doc/{third_id}?tab=1` give `[first_id, second_id, third_id]`.
  - `upper_case_ids_count`: `https://knot.example/doc/{first_id_upper}`, with `first_id_upper` the same id upper-cased (`first_id.to_string().to_uppercase()`), gives `[first_id]` (`Uuid` equality).
  - `other_paths_and_forms_do_not_count`. With `BASE`, all of these give an empty `InstancePageLinks::default()`:
    - `https://knot.example/docs/{first_id}`, `https://knot.example/x/doc/{first_id}`, `https://knot.example/doc/not-a-uuid`;
    - the 32-hex simple form `https://knot.example/doc/{first_id.simple()}`;
    - `doc/{first_id}` (relative), `//knot.example/doc/{first_id}`, `ftp://knot.example/doc/{first_id}`, `knot://doc/{first_id}`;
    - `https://knot.example/p/sometoken`.

    `https://knot.example/doc` gives no page ids and the single code candidate `["doc"]`: it is one segment on the base origin, and the shape check is the caller's (`is_short_code` rejects it in Task 3).
  - `addresses_in_code_and_images_do_not_count`: the same three shapes as `targets_ignore_code_and_images`, with `https://knot.example/doc/{first_id}`.
  - `short_codes_come_from_the_base_origin_only`: the hrefs below, in this order, give `short_codes == ["aB3cdE2", "AB3CDE2"]` and no page ids. Codes are case-sensitive, so the last one is a candidate of its own.
    - `https://knot.example/aB3cdE2`
    - `https://knot.example/aB3cdE2?x#y`
    - `https://other.example/k3x9Fa7`
    - `https://knot.example/aB3cdE2/`
    - `https://knot.example/a/b`
    - `https://knot.example/AB3CDE2`
  - `short_codes_match_the_base_origin_after_normalising`: with base `HTTP://Knot.Example:80/`, the href `http://knot.example/aB3cdE2` gives `["aB3cdE2"]`. With base `https://knot.example/` (trailing slash), `https://KNOT.example:443/k3x9Fa7` gives `["k3x9Fa7"]`.
  - `no_base_url_means_no_short_codes`: with base `""` and with base `"not a url"`, `https://knot.example/aB3cdE2` gives no codes, while `https://knot.example/doc/{first_id}` still gives `[first_id]`.
  - `instance_links_dedupe_in_first_appearance_order`: `/doc/{second_id}`, `https://x.example/doc/{first_id}`, `https://knot.example/doc/{second_id}`, then the same code twice, give `page_ids == [second_id, first_id]` and a single code.
- [ ] **Step 2: Write the guard test** in `public.rs` `mod tests`: `render_markdown_leaves_https_page_addresses_alone`. `render(&format!("[p](https://knot.example/doc/{id})\n"))` contains `href="https://knot.example/doc/{id}"`, and contains neither `href="#"` nor `/p/`.
- [ ] **Step 3: Run** `cargo test -p knot-markdown --test links`. Expected: compile error (`instance_page_link_targets` not found). Then run `cargo test -p knot-server --lib routes::public`. Expected: PASS: the guard pins today's behaviour.
- [ ] **Step 4: Implement.**
  - Add the `url` dependency.
  - Move the parser options into a private `fn link_destinations(markdown: &str) -> impl Iterator<Item = CowStr<'_>>` that yields `dest_url` of each `Event::Start(Tag::Link { .. })`, and use it in `doc_link_targets` as well.
  - Write `InstancePageLinks` and `instance_page_link_targets`.
  - Extend the module doc. It should say that addresses are read only for the page-link index, never for public shares, and point to the follow-ups spec §3.
- [ ] **Step 5: Run** `cargo test -p knot-markdown` and `cargo test -p knot-server --lib routes::public`. Expected: PASS.
- [ ] **Step 6: Commit**: `feat(markdown): find links to this instance's pages written as addresses`. Add by path: `crates/knot-markdown/Cargo.toml`, `Cargo.lock`, `crates/knot-markdown/src/links.rs`, `crates/knot-markdown/tests/links.rs`, `crates/knot-server/src/routes/public.rs`.

### Task 2: Batch short-link resolve

**Files:**
- Modify: `crates/knot-storage/src/short_links.rs`: the trait (`:27-36`) and the `PgShortLinkStore` impl, after `resolve` (`:97-104`).
- Test: `crates/knot-storage/tests/short_links.rs`.

**Interfaces:**
- Produces (`ShortLinkStore`):
  ```rust
  /// The links the given codes name, one row per known code, in no
  /// particular order. Unknown codes are left out; codes match exactly
  /// (case-sensitive). No access check: callers check read access.
  async fn resolve_many(&self, codes: &[String]) -> Result<Vec<ShortLink>>;
  ```
  - `PgShortLinkStore`: return `Ok(vec![])` without a query when `codes` is empty. Otherwise run `SELECT code, doc_id, created_by, created_at FROM doc_short_links WHERE code = ANY($1)`, binding `codes`.
  - There is no other implementation to update (`PgShortLinkStore` is the only one).

- [ ] **Step 1: Write the failing tests** in `tests/short_links.rs`:
  - `resolve_many_returns_the_known_codes`:
    1. Create a `second_doc`, and `get_or_create` codes for both docs: `first_code` for `f.doc`, `second_code` for `second_doc`.
    2. Call `resolve_many` with `[first_code, "zzzzzz2", second_code, first_code]`.

    Expected: sorted by `code`, the rows are exactly the two links, with the right `doc_id`s.
  - `resolve_many_matches_codes_exactly`: insert the fixed code `aB3cdE2` for `f.doc` with SQL (`INSERT INTO doc_short_links (code, doc_id, created_by) VALUES ('aB3cdE2', $1, $2)` on `f.pool`), so the case flip is deterministic (a random code can be all digits). `resolve_many(["AB3CDE2", "ab3cde2"])` gives `[]`; `resolve_many(["aB3cdE2"])` gives the one link, with `doc_id == f.doc`.
  - `resolve_many_of_nothing_is_empty`: `resolve_many(&[])` gives `[]`.
- [ ] **Step 2: Run** `cargo test -p knot-storage --test short_links`. Expected: compile error (no method `resolve_many`).
- [ ] **Step 3: Implement** the trait method and the impl.
- [ ] **Step 4: Run** `cargo test -p knot-storage --test short_links`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(storage): resolve many short links in one query`.

### Task 3: Index address links; renderer version 4

**Files:**
- Modify:
  - `crates/knot-server/src/routes/api/markdown.rs`: in `index_links` (`:421-454`), only the `let targets = …` line (`:440`) and the doc comment (`:421-424`). Add the new private helper right below `index_links`, before `record_index_write`.
  - `crates/knot-markdown/src/lib.rs:18-24`: `RENDERER_VERSION = 4` and its doc comment.
- Test:
  - `crates/knot-server/tests/graph_integration.rs`: two tests, plus a `World::short_link(&self, who: &Session, doc: &str) -> String` helper in `impl World` (`:127-243`). It calls `self.send(who, "POST", &format!("/api/docs/{doc}/short-link"), None)`, asserts `StatusCode::OK` and returns `body["url"]` as a `String`.
  - `crates/knot-server/tests/refresh_sweep.rs` (section 1's final review is still editing this file, so find the items below by name; the line numbers drift):
    - **`FailNext`**, a new shared fail counter (see Interfaces), placed before `FlakyTasks`. `FlakyTasks` and `FlakyLinks` drop their own `to_fail`/`failed` fields, their `fail_next`/`failed` methods and their inline `fetch_update(.. checked_sub(1))` blocks. Each holds a `fail: FailNext` instead, and `flaky_tasks`/`flaky_links` build it with `FailNext::default()`. `FlakyTasks::write` becomes `if self.fail.take() { return Err(TaskStoreError::Sqlx(sqlx::Error::PoolTimedOut)); }`, and `FlakyLinks::replace_for_doc` does the same with `LinkStoreError`. Their callers (`sweep_leaves_a_page_stale_when_its_task_write_fails`, `sweep_retries_a_page_whose_edit_reindex_failed`, `sweep_leaves_a_page_stale_when_its_link_write_fails`) call `tasks.fail.fail_next(1)`, `tasks.fail.failed()`, and so on.
    - **`Harness::wait_until_marked_stale`** (see Interfaces), next to `wait_until_rendered`. It replaces the inline poll loops of `sweep_leaves_a_page_stale_when_its_task_write_fails` and `sweep_leaves_a_page_stale_when_its_link_write_fails`. The rest of both tests stays.
    - **`FlakyShortLinks`**, after `FlakyLinks`: an `inner: PgShortLinkStore` and a `fail: FailNext`. It fails only `resolve_many`, when `self.fail.take()` (with `ShortLinkStoreError::Sqlx(sqlx::Error::PoolTimedOut)`), and forwards `get_or_create`, `find_for_doc` and `resolve`. `#[async_trait::async_trait]`, as the other fakes.
    - `Harness::flaky_short_links(&mut self) -> Arc<FlakyShortLinks>`, next to `flaky_links`, which installs it in `self.state.short_links`. Call it before `start_sweep`.
    - Add `PgShortLinkStore, ShortLink, ShortLinkStore, ShortLinkStoreError` to the `use knot_storage::{…}` list (`:26-31`).
    - Two tests, after `sweep_leaves_a_page_stale_when_its_link_write_fails`.

**Interfaces:**
- Consumes:
  - `instance_page_link_targets`, `InstancePageLinks` (Task 1);
  - `ShortLinkStore::resolve_many` (Task 2);
  - `knot_storage::is_short_code(&str) -> bool` (7 symbols of the code alphabet, at least one digit);
  - `index_links`, `IndexSeq`, and the `refresh_sweep.rs` `Harness` helpers listed under Global Constraints.
  - `AppState.short_links: Option<Arc<dyn ShortLinkStore>>` and `AppState.base_url: String`. `AppState::with_pool` sets a `PgShortLinkStore` and `base_url = "http://localhost:3000"`, so the harnesses' short links are `http://localhost:3000/<code>` (`short_links.rs` `link_response` trims a trailing `/` from `base_url`).
- Produces (knot-server, private, in `markdown.rs`):
  ```rust
  /// The pages `markdown` links to: its `knot://doc` links, then `/doc/<uuid>`
  /// addresses (any host or none), then the pages of this instance's short
  /// links (`<base_url origin>/<code>`), looked up in one query. Deduped,
  /// first appearance first. Err when the lookup fails.
  async fn page_link_targets(state: &AppState, markdown: &str) -> Result<Vec<Uuid>, knot_storage::ShortLinkStoreError>;
  ```
  - Keep only the candidates that pass `is_short_code`.
  - Query only when `state.short_links` is `Some` and at least one candidate is left. With no store, or an empty `base_url`, the result has no short-link pages.
  - `resolve_many` returns its rows in no particular order, so put them in a code → `doc_id` map and append the resolved ids in candidate order (the order of `InstancePageLinks::short_codes`, skipping unknown codes). That keeps the doc comment's "first appearance first" true for the short-link part as well.
  - Ids from other workspaces or other instances need no filter here: `replace_for_doc`'s `documents` join drops them.
- Produces (test support, in `crates/knot-server/tests/refresh_sweep.rs`):
  ```rust
  /// A fake store's switch for failing its next calls, as when the database
  /// drops out. Shared by `FlakyTasks`, `FlakyLinks` and `FlakyShortLinks`.
  #[derive(Default)]
  struct FailNext { to_fail: AtomicUsize, failed: AtomicUsize }
  impl FailNext {
      /// Fail the next `n` calls.
      fn fail_next(&self, n: usize);
      /// The calls that failed so far.
      fn failed(&self) -> usize;
      /// Whether this call fails: true while failures are left, counting it
      /// (the `fetch_update(.. checked_sub(1))` the two fakes inline today).
      fn take(&self) -> bool;
  }
  impl Harness {
      /// Wait until `failed()` is 1 and `doc`'s cache row is at `STALE`, as
      /// after a refresh that wrote the render and then failed an index step.
      /// Panics after `DEADLINE` with the cache row and `failed()`.
      async fn wait_until_marked_stale(&self, doc: Uuid, failed: impl Fn() -> usize);
  }
  ```
  Callers pass a closure over their fake, e.g. `h.wait_until_marked_stale(source, || links.fail.failed()).await`.
- `index_links`' `let targets = …` line becomes `let targets = match page_link_targets(state, markdown).await { Ok(targets) => targets, Err(e) => { tracing::warn!(error=?e, %doc_id, "link reindex: short link lookup failed"); return false; } };`. Everything else in it stays as section 1 left it: the gone-page `return true` comes before this line, so a deleted page still counts as success and costs no lookup. Returning `false` makes `render_and_index` mark the page stale, so the sweep retries it.
- `index_links` doc comment: "Write the page's outgoing page links, read from its Markdown `markdown` (its `knot://doc` links, page addresses and short links, see `page_link_targets`), its render at `seq`. Returns false only when a lookup (the page's, or its short links') or the write failed (logged): …", keeping the rest of the existing sentence (today's says "only when the write failed", though a failed page lookup returns false too).
- `RENDERER_VERSION` doc comment: keep the existing sentences and append: "Version 4 also indexes links to this instance's pages written as web addresses (`/doc/<uuid>` on any host, short links on `base_url`); its Markdown is the same as version 3's."

- [ ] **Step 1: Write the failing tests.**
  - `graph_integration.rs` (`let world = world().await;`, pages from `world.create_doc(&world.owner, "<title>", None)`, content from `world.write_markdown(&world.owner, &doc, markdown)`, compared with `BTreeSet::from([pair(&source, &target), …])`):
    - `page_addresses_and_short_links_count_as_links`:
      1. Pages `source_page`, `address_target`, `host_less_target`, `short_link_target` and `foreign_short_link_target`. `let short_url = world.short_link(&world.owner, &short_link_target).await` and `let foreign_short_url = world.short_link(&world.owner, &foreign_short_link_target).await`.
      2. Write `source_page`'s Markdown, joined with `\n\n`:
         - `[https://old.example/doc/{address_target}](https://old.example/doc/{address_target})`
         - `[see](/doc/{host_less_target}#part)`
         - `[{short_url}]({short_url})`
         - `[e](https://elsewhere.example/{foreign_code})`, where `foreign_code` is the last path segment of `foreign_short_url`
         - `[share](http://localhost:3000/p/sometoken)`

      Expected: `world.graph(&world.owner).await == {(source_page, address_target), (source_page, host_less_target), (source_page, short_link_target)}`. The short link on another origin and the share URL don't count.
    - `a_page_address_to_a_restricted_page_is_hidden_from_who_cannot_read_it`: Pages `source_page` and `restricted_page`; `let bob = world.member("bob@graph.test", "Bob", "viewer").await`. `source_page`'s Markdown is `[x](https://knot.example/doc/{restricted_page})`, then `world.restrict(&world.owner, &restricted_page)`. Expected: `world.graph(&bob)` is empty and `world.graph(&world.owner)` is `{(source_page, restricted_page)}`.
  - `refresh_sweep.rs`:
    - `sweep_adds_address_links_to_pages_indexed_by_the_previous_version`:
      1. `address_target = h.empty_page("a").await` and `short_link_target = h.empty_page("b").await`. `let code = PgShortLinkStore::new(h.pool().clone()).get_or_create(short_link_target, h.user).await.unwrap().code`.
      2. `source_page = h.page("c", &markdown).await`, where `markdown` is `[https://old.example/doc/{address_target}](https://old.example/doc/{address_target})\n\n[http://localhost:3000/{code}](http://localhost:3000/{code})\n`.
      3. `h.seed_cache(source_page, RENDERER_VERSION - 1, &markdown).await` and `h.seed_index_seq(source_page, h.latest_seq(source_page).await).await`. Now the page is stale only by its renderer version, as a page indexed by version 3 is.
      4. `h.start_sweep()`, then `h.wait_until_links(&expected_links).await` with `expected_links = [(source_page, address_target), (source_page, short_link_target)]` sorted (`links()` is ordered by source, then target). Not `wait_until_indexed`: the seeded guard row already holds the latest seq, so it would return at once.

      Then assert that `h.cache_row(source_page).await.unwrap().0 == RENDERER_VERSION` and that `h.stale_ids().await` does not contain `source_page`.
    - `sweep_leaves_a_page_stale_when_its_short_link_lookup_fails`. Set it up as `sweep_leaves_a_page_stale_when_its_link_write_fails` does, using the shared helpers rather than a third copy of its poll loop:
      - `let short_links = h.flaky_short_links(); short_links.fail.fail_next(1);` in place of `flaky_links`;
      - `target_page = h.empty_page("a").await`, seeded current with `seed_cache`/`seed_index_seq` as there;
      - the target gets a code (`PgShortLinkStore::new(h.pool().clone()).get_or_create(target_page, h.user)`), after its seeding;
      - `source_page = h.page("b", …)` with the Markdown `[l](http://localhost:3000/{code})\n`.

      Expected:
      - `h.wait_until_marked_stale(source_page, || short_links.fail.failed()).await` returns; then `h.links()` is empty;
      - `h.stale_ids().await == [source_page]`;
      - a direct `refresh_markdown_and_index(&h.state, source_page, None)` then leaves the cache row at `RENDERER_VERSION` and `h.links() == [(source_page, target_page)]`.
    - The three tests that use `FlakyTasks`/`FlakyLinks` still pass unchanged in what they assert, now through `FailNext` and (for the two stale tests) `wait_until_marked_stale`.
- [ ] **Step 2: Run** `cargo test -p knot-server --test graph_integration --test refresh_sweep`. Expected: the four new tests FAIL.
  - The two graph tests are missing the address and short-link edges.
  - The version-bump sweep test times out: the page is re-rendered, but `index_links` doesn't read addresses yet.
  - The lookup-failure test times out in `wait_until_marked_stale` with `failed() == 0`: `resolve_many` is never called.
  - The existing tests reworked onto `FailNext`/`wait_until_marked_stale` PASS: run them before the `markdown.rs` change to confirm the refactor alone changes nothing.
- [ ] **Step 3: Implement** `page_link_targets`, the `index_links` line, the `index_links` doc comment, and `RENDERER_VERSION = 4` with its comment, as the Interfaces block says.
- [ ] **Step 4: Run** `cargo test -p knot-server --test graph_integration --test refresh_sweep --test markdown_compat --test markdown_import_integration --test tasks_live_reindex --test duplicate_integration --test notifications_sweep`, then, separately, `cargo test -p knot-markdown`. Expected: PASS. These tests use `RENDERER_VERSION` symbolically, so the bump needs no other edit. Then run `grep -rn "RENDERER_VERSION" crates --include='*.rs' | grep -v knot_history | grep -E "\b3\b"` (quote the glob: the shell is zsh). Expected: no match.
- [ ] **Step 5: Commit**: `feat(server): count page addresses and short links in the page graph; renderer version 4`.

### Task 4: Page addresses as pills in the editor

**Files:**
- Modify:
  - `web/src/features/editor/knotUrl.ts`: the new function, and the module doc (`:1-11`). Reuse its `DOC_PATH` regex (`:17-18`). `parseKnotUrl` delegates its `/doc/` case to `instancePageLink`: after its `new URL(url)` succeeds (so it still accepts only absolute URLs), `instancePageLink(url, origin)` gives `{ kind: "doc", id }`; only when that is null does it check the origin and try a short code as today. The `new URL` + origin check + `DOC_PATH` + lower-casing then lives in one place.
  - `web/src/features/editor/InternalLinkExtension.ts`: header comment (`:1-22`), options (`:53-61`), `buildDecorations` (`:113-148`), the click router `handleClickOn` (`:84-106`), a new `handleDOMEvents.click` prop beside it, and the two module-private helpers `routedPath` and `docPill` (see Interfaces) that the router, the native click and the decorations share.
  - `web/src/features/editor/pageLinkCandidates.ts:16-19`: export `RESTRICTED_PAGE_TITLE` next to `shownTitle`.
  - `web/src/features/editor/EditorToolbar.tsx:473`: use `RESTRICTED_PAGE_TITLE`.
  - `web/src/features/editor/extensions.ts`: the `createSchemaExtensions` options (`:351-356`), its `InternalLinkExtension.configure` (`:383`), and the `createExtensions` forwarding (`:419-423`). `createExtensions` gains no option: it forwards `opts.pastedPageLinks.origin` and `opts.pastedPageLinks.getPageTitle`, which KnotEditor already builds with `createPastedPageLinksOptions` (section 2).
  - `web/src/features/editor/KnotEditor.tsx`: only the comment above the `setReadableDocIds` effect (`:564-565`). It now also refreshes the titles shown for page addresses, because `getPageTitle` is read on each redecoration and a renamed page's list refetch gives a new readable set. No wiring changes.
  - `web/src/styles/prose.css`: after the `.knot-internal-link--locked::before` rule (`:274-283`).
- Test:
  - `web/src/features/editor/knotUrl.test.ts`
  - `web/src/features/editor/InternalLinkExtension.test.ts`. It mounts with the existing `mountBoundEditor({ readableDocIds, pastedPageLinks: { getPageTitle } })`, so `web/src/test/boundEditor.ts` needs no change.
  - `web/src/features/editor/internalLinkHref.test.ts`. Its local `mount(navigate)` in `describe("clicking internal links")` (`:141-154`) becomes `mount(navigate, getPageTitle?: (id: string) => string | null)`, passing `pastedPageLinks: { ...DEFAULT_PASTED_PAGE_LINKS, getPageTitle }` when it is given (it passes `DEFAULT_PASTED_PAGE_LINKS` today); without it the title widget never renders there.

**Interfaces:**
- Consumes: `shownTitle` (`pageLinkCandidates.ts:19`); `PastedPageLinksOptions`/`DEFAULT_PASTED_PAGE_LINKS` and `mountBoundEditor`, `linkRuns` (section 2, see Global Constraints); `setReadableDocIds` (`InternalLinkExtension.ts:47`).
- Produces:
  ```ts
  // knotUrl.ts
  export type InstancePageLink = { id: string; path: string };
  /** A link to a page of the instance at `origin` written as an address:
   *  `<origin>/doc/<uuid>…`, or host-less `/doc/<uuid>…` (starts with "/",
   *  not "//"). `id` is lower case; `path` is the in-app path to open:
   *  `/doc/<id>` with the id lower-cased (so the app's id-keyed caches and
   *  the sidebar's current page match), then whatever followed the id, the
   *  search and the hash, as written. Null for anything else, short links
   *  included. */
  export function instancePageLink(href: string, origin: string): InstancePageLink | null;
  // pageLinkCandidates.ts
  /** What a link to a page the reader can't open is called (the toolbar's doc picker, the editor's pills). */
  export const RESTRICTED_PAGE_TITLE = "Restricted page";
  // InternalLinkExtension.ts
  export type InternalLinkOptions = {
    navigate: NavigateFunction | null;
    /** The instance's own origin; addresses on it (or host-less) are page links. */
    origin: string;
    /** A page's title from the client's caches, or null when unknown. Read on every redecoration. */
    getPageTitle: ((id: string) => string | null) | null;
  };
  // defaults: { navigate: null, origin: window.location.origin, getPageTitle: null }
  // extensions.ts: createSchemaExtensions's options gain
  //   origin?: string; getPageTitle?: (id: string) => string | null
  // and it configures InternalLinkExtension with
  //   { navigate: opts.navigate ?? null, origin: opts.origin ?? window.location.origin, getPageTitle: opts.getPageTitle ?? null }
  // createExtensions passes createSchemaExtensions
  //   origin: opts.pastedPageLinks.origin, getPageTitle: opts.pastedPageLinks.getPageTitle
  // The history viewer (createSchemaExtensions({ navigate, viewer: true })) keeps the defaults: address pills, no titles.
  // InternalLinkExtension.ts, module-private helpers
  /** The in-app path a primary, unmodified click on `event.target` opens:
   *  `/doc/<id>` for a `knot://doc/<uuid>` link (as today), `link.path` for an
   *  `instancePageLink(href, origin)`; null for a modifier or non-primary
   *  click, no `a[href]` around the target, or any other href. Used by both
   *  `handleClickOn` and `handleDOMEvents.click`. */
  function routedPath(event: MouseEvent, origin: string): string | null;
  /** The inline pill on one text node of a page link: class
   *  `knot-internal-link` (plus `knot-internal-link--locked` when locked) and
   *  `data-knot-doc="true"`. Used for `knot://doc` links and for page
   *  addresses shown with their own text. */
  function docPill(from: number, to: number, locked: boolean): Decoration;
  ```
- Decoration rules (`buildDecorations(doc, readableDocIds, options)`):
  - **Link runs.** A *link run* is a maximal sequence of adjacent text nodes in one textblock that carry the same `link` mark (`mark.eq`). Its text is the concatenation of their text.
  - **`knot://doc/`, `knot://user/`, `knot://time/`.** Exactly as today, per text node.
  - **Page address.** When `instancePageLink(href, options.origin)` gives `{ id }`:
    - `locked = readableDocIds !== null && !readableDocIds.has(id)`.
    - If the run's text equals `href` exactly:
      - `shown` is `RESTRICTED_PAGE_TITLE` when `locked`.
      - Otherwise `shown` is `shownTitle(title)`, where `title = options.getPageTitle?.(id) ?? null`, or `null` when there is no title.
    - When `shown` is not null, add:
      - one `Decoration.widget(run.from, render, { side: 0, ignoreSelection: true, key: \`knot-page-title:${id}:${locked}:${shown}\` })`. `render` returns `<span class="knot-internal-link[ knot-internal-link--locked] knot-page-title" data-knot-doc="true" contenteditable="false">shown</span>`. With `side: 0`, ProseMirror draws the widget inside the marks of the node after it, so it sits in the link's `<a>`.
      - `Decoration.inline(nodeFrom, nodeTo, { class: "knot-page-url-hidden" })` on each text node of the run.
    - Otherwise (text differs from the href, or no title found), add `docPill(nodeFrom, nodeTo, locked)` on each text node of the run, the builder the `knot://doc` branch now uses too, so the text stays visible.
  - **Anything else** (other origins, short links, ordinary links) gets no decoration.
- CSS: `.ProseMirror .knot-page-url-hidden { display: none; }`, with a comment. The comment says: the address of a link pasted before page links existed, shown as its page's title by `InternalLinkExtension`. The stored text is still the address, and browsers move the caret over it as one step.
- Click router (`handleClickOn`):
  - Return `false` when `navigate === null`, as today.
  - Otherwise `const path = routedPath(event, origin)`. `routedPath` holds the modifier and button bail-outs, matches `target.closest("a[href]")` (today `a[href^='knot://doc/']`, `:94`), handles a `knot://doc/` href exactly as today, and otherwise asks `instancePageLink`.
  - When `path` is not null, call `event.preventDefault()` and `navigate(path)`, and return `true`. Otherwise return `false`.
- Native click (`handleDOMEvents.click`). ProseMirror runs `handleClickOn` from `mouseup`, and cancelling `mouseup` does not stop the browser following the link on `click`. In view mode the editor is not contenteditable, so an `https` address with `target="_blank"` would open a second tab as well. When `navigate` is not null and `routedPath(event, origin)` is not null, call `event.preventDefault()`; always return `false`. The router and the native click share `routedPath`, so they cannot disagree about which links are routed. Every other link's click is left alone, so ordinary links still open in a new tab.
- Header comment: replace the "Live-title resolution … is intentionally NOT done here" paragraph (`:9-15`). Say that `knot://doc` links keep the author's text. A page *address* whose text is the address itself, which is how pre-upgrade pastes and typed URLs look, shows the page's current title in a widget. That is display only: nothing is written to the document.

- [ ] **Step 1: Write the failing tests.**
  - `knotUrl.test.ts` (origin `http://localhost:3000`, `ID` a lower-case UUID, `ID_UPPER` the same upper-cased):
    - `instancePageLink reads same-origin and host-less page addresses`:
      - `http://localhost:3000/doc/${ID_UPPER}/permissions?x=1#h` gives `{ id: ID, path: \`/doc/${ID}/permissions?x=1#h\` }`;
      - `/doc/${ID}` gives `{ id: ID, path: \`/doc/${ID}\` }`.
    - `instancePageLink rejects everything else`. Each of these gives `null`:
      - `https://other.example/doc/${ID}`, `//localhost:3000/doc/${ID}`, `doc/${ID}`;
      - `http://localhost:3000/aB3cdE2`, `http://localhost:3000/docs/${ID}`;
      - `knot://doc/${ID}`, `javascript:alert(1)`, `""`.
  - `InternalLinkExtension.test.ts`, new `describe("links to pages by address")`, with the file's `READABLE`/`HIDDEN` ids. Use `const ORIGIN = window.location.origin`, a `titles = new Map([[READABLE, "Roadmap"]])`, `mountBoundEditor({ readableDocIds: new Set([READABLE]), pastedPageLinks: { getPageTitle: (id) => titles.get(id) ?? null } })`, and a `withLink(bound, text, href)` helper that, like `withDocLinks` (`:15-29`), calls `setContent`, but writes a paragraph holding only that one link: a single text node `text` with the link mark `href`, and no other text (so `linkRuns(bound)` has exactly one run). The split-across-marks case builds its own content:
    - `a same-origin address whose text is the address shows the page's title as a pill`:
      - text = href = `${ORIGIN}/doc/${READABLE}`;
      - exactly one `.knot-page-title` with text `"Roadmap"`, class `knot-internal-link`, not `--locked`;
      - `.knot-page-url-hidden` text is the address;
      - the stored content is unchanged: `linkRuns(bound)` (from `../../test/editorInput`) equals `[{ text: address, href: address }]`, and `fragmentXml(bound)` contains the address.
    - `the title pill sits inside the link's anchor`: `.knot-page-title`'s `closest("a")?.getAttribute("href")` equals the address.
    - `an address to a page the user can't read shows a locked "Restricted page" pill`: href to `HIDDEN`, with the text equal to it.
    - `an address with other text keeps its text as a pill`: text `"the roadmap"`. A `.knot-internal-link` has that text, and there is no `.knot-page-title`.
    - `with no title known the address stays visible`: `mountBoundEditor({ readableDocIds: null })`, so `getPageTitle` is the default `() => null`. There is no `.knot-page-title` and no `.knot-page-url-hidden`, and a `.knot-internal-link` has the address as its text. With the readable set unknown, a cached title is still shown (second case: `getPageTitle` gives "Roadmap", readable `null`).
    - `a host-less address counts, another origin's does not`: `/doc/${READABLE}` as text and href gives a `.knot-page-title` "Roadmap". `https://other.example/doc/${READABLE}` gives no `.knot-internal-link`.
    - `a knot://doc link keeps its own text even when that is its href`: no `.knot-page-title`.
    - `an address split across marks shows one title`: two text nodes, `${ORIGIN}/doc/` plain and `${READABLE}` bold, both with the same link mark. Exactly one `.knot-page-title`, and two `.knot-page-url-hidden` spans.
    - `an address whose text was edited shows its text again`: after `bound.editor.commands.deleteRange({ from: end - 1, to: end })` inside the link, there is no `.knot-page-title`, and the link's text is visible as a pill.
    - `the shown title follows a rename once the lists refresh`: `titles.set(READABLE, "Renamed")`, then `setReadableDocIds(bound.editor, new Set([READABLE]))`. The title shows "Renamed".
  - `internalLinkHref.test.ts`, in `describe("clicking internal links")`, with its `clickOn(view, target, pos)` (`:58-65`) and `linkParagraph(text, href)` helpers, and `ID` the id of its `DOC` constant:
    - `navigates in-app for a same-origin page address, keeping its path`: href `${window.location.origin}/doc/${ID}/permissions#x` with other text. `clickOn` gives `true`, and `navigate` is called with `/doc/${ID}/permissions#x`.
    - `clicking the title of a bare address navigates to the page`: `mount(navigate, () => "Roadmap")` (without a `getPageTitle` no title widget renders), text = href = `${origin}/doc/${ID}`. `clickOn` the `.knot-page-title` element gives `true`; `navigate` is called with `/doc/${ID}`.
    - `leaves other origins' addresses and short links to the browser`: for `https://other.example/doc/${ID}` and for `${origin}/aB3cdE2`, `clickOn` with the `<a>` itself as target (`editor.view.dom.querySelector("a")`, asserted not null, not the file's `firstElementChild ?? view.dom` idiom, which would fall back to `view.dom` on an undecorated link and pass whatever the router does) gives `false`, and `navigate` is not called.
    - `cancels the browser's own click on a page address, so view mode opens no tab`: `mount(navigate, () => "Roadmap")`, `editor.setEditable(false)`, text = href = `${origin}/doc/${ID}`. Dispatch `new MouseEvent("click", { button: 0, bubbles: true, cancelable: true })` on the `.knot-page-title`: `event.defaultPrevented` is `true`. The negative cases dispatch on the `<a>` itself (`editor.view.dom.querySelector("a")`, asserted not null), so the event really passes through a link: the same click on a link to `https://other.example/doc/${ID}` leaves `defaultPrevented` `false`, and so does a ctrl-click (`ctrlKey: true`) on the page address's `<a>`.
- [ ] **Step 2: Run**, from `web/` (after the install in Global Constraints), `./node_modules/.bin/vitest run src/features/editor/knotUrl.test.ts src/features/editor/InternalLinkExtension.test.ts src/features/editor/internalLinkHref.test.ts`. Expected: FAIL (`instancePageLink` not exported, no `.knot-page-title`, page-address clicks not routed).
- [ ] **Step 3: Implement** the files above. If the widget does not land inside the `<a>` (the anchor test fails), give it `marks: <the first text node's marks>` instead of relying on `side: 0`.
- [ ] **Step 4: Run** the three files (the existing `parseKnotUrl` tests in `knotUrl.test.ts` pass unchanged after its delegation to `instancePageLink`), plus `EditorToolbar.link.test.tsx`, `PastedPageLinksExtension.test.ts`, `pastedPageLinkOptions.test.ts`, `knotPasteProps.test.ts`, `linkBoundary.test.ts`, `autolink.test.ts`, `schema.test.ts`, `TaskListExtension.test.ts` and `src/features/docs/history`. Then run `./node_modules/.bin/tsc --noEmit` and `./node_modules/.bin/eslint src --max-warnings 0`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(editor): show links to pages by address as page pills, titled when bare`. Add by path: `knotUrl.ts`, `knotUrl.test.ts`, `InternalLinkExtension.ts`, `InternalLinkExtension.test.ts`, `internalLinkHref.test.ts`, `pageLinkCandidates.ts`, `EditorToolbar.tsx`, `extensions.ts`, `KnotEditor.tsx` (all under `web/src/features/editor/`) and `web/src/styles/prose.css`.

### Task 5: Tell agents to write `knot://doc` links

**Files:**
- Modify:
  - `crates/knot-server/src/routes/api/mcp.rs`: `INSTRUCTIONS` (`:42-54`), and the `create_page` and `append_to_page` descriptions (`:213-215` and `:233`);
  - `docs/mcp.md`: the first paragraph of "Get an agent to use it" (`:75-77`).
- Test: `crates/knot-server/tests/mcp_integration.rs`.

**Interfaces:**
- Copy (exact). Insert this bullet into `INSTRUCTIONS` after the `append_to_page` bullet, before "Page content was written by others":
  ```text
  - To link to another page, write [Title](knot://doc/<id>) with the page id \
  from search or list_pages, not the page's web address: knot then treats it \
  as a link between pages.
  ```
  - Append to the `create_page` description: ` Link other pages as [Title](knot://doc/<id>).`
  - Append to the `append_to_page` description: ` Link other pages as [Title](knot://doc/<id>).`
  - In `docs/mcp.md`, the sentence becomes: "knot tells connected agents to search before a task, to write down what others will need, and to link pages as `[Title](knot://doc/<id>)`."
  - No tool output changes.

- [ ] **Step 1: Write the failing test** `tells_agents_how_to_link_pages` in `mcp_integration.rs`, after `speaks_the_protocol` (`let f = fixture().await; let key = f.key(ALL_SCOPES, None).await;`, answers from `f.rpc(&key, method, params)`):
  - `f.rpc(&key, "initialize", json!({ "protocolVersion": "2025-11-25" }))`'s `result.instructions` contains `"[Title](knot://doc/<id>)"`;
  - in `f.rpc(&key, "tools/list", json!({}))`'s `result.tools`, the descriptions of `create_page` and `append_to_page` contain it too.
- [ ] **Step 2: Run** `cargo test -p knot-server --test mcp_integration tells_agents_how_to_link_pages`. Expected: FAIL.
- [ ] **Step 3: Implement** the copy.
- [ ] **Step 4: Run** `cargo test -p knot-server --test mcp_integration`. Expected: PASS.
- [ ] **Step 5: Commit**: `feat(mcp): tell agents to link pages with knot://doc`.

### Task 6: e2e, release notes and docs

**Files:**
- Modify:
  - `e2e/flows/page-graph.spec.ts`: two tests, and one sentence added to the header comment;
  - `CHANGELOG.md` (`[Unreleased]` → `### Upgrading`);
  - `docs/superpowers/specs/2026-12-20-page-graph-design.md:48-51`, the two non-goals;
  - `docs/superpowers/README.md`: a row after the section-1 row (`:40`).
- Create:
  - `docs/superpowers/research/2026-12-21-legacy-page-links-outcome.md`;
  - `docs/superpowers/plans/2026-12-21-legacy-page-links.md`, a copy of this plan. The controller copies it from the scratchpad (`/tmp/claude-1000/s/325088787351/scratchpad/plans/2026-12-21-legacy-page-links.md`) into the worktree when it creates the branch, so it is already there, untracked, when this task starts. This task commits that in-repo copy as it stands; it does not copy the plan again.

**Interfaces:**
- Consumes: the classes `knot-page-title`/`knot-page-url-hidden` (Task 4), the `graphHasLink`, `openPage`, `seedPages`, `setupOwner` and `writeHeaders` helpers already in `page-graph.spec.ts`, and the `toggle-edit-mode` test id (`new-doc-edit-mode.spec.ts` uses it).

- [ ] **Step 1: Write the e2e tests** in `page-graph.spec.ts`:
  - `a page address written before page links shows as a titled pill and counts in the graph`:
    1. `setupOwner`; seed "Alpha" and "Beta"; `const origin = new URL(page.url()).origin`; `const address = \`${origin}/doc/${Beta}\``.
    2. POST `See [${address}](${address})\n` to `/api/docs/${Alpha}/markdown?mode=replace` (as the drawer test does). Expect 204.
    3. `expect.poll(() => graphHasLink(page, Alpha, Beta), { timeout: 15_000 }).toBe(true)`.
    4. `openPage(page, Alpha)`. In the editor, `.knot-page-title` has the text "Beta" and `.knot-page-url-hidden` is hidden.
    5. Click `.knot-page-title` (the suite opens pages in edit mode). The URL becomes `/doc/${Beta}`.
    6. `openPage(page, Alpha)` again and switch to view mode with `page.getByTestId("toggle-edit-mode").click()`. Before the click, arm `const newTab = page.context().waitForEvent("page", { timeout: 2_000 }).catch(() => null)`; then click `.knot-page-title`. The URL becomes `/doc/${Beta}` in the same tab, and `expect(await newTab).toBeNull()`: no second tab opened within 2 s (view mode is where the browser would otherwise follow `target="_blank"`; Playwright registers a popup asynchronously, so checking `pages()` right after the URL change could miss one).
  - `a short link counts in the graph and stays an ordinary link`:
    1. POST `/api/docs/${Beta}/short-link` and read `url`.
    2. POST `[${url}](${url})\n` to Alpha.
    3. Poll `graphHasLink(page, Alpha, Beta)`.
    4. `openPage(page, Alpha)`. `a[href="${url}"]` has the text `url`, and contains no `.knot-internal-link`.
- [ ] **Step 2: CHANGELOG.**
  - **Replace** the bullet (`CHANGELOG.md:35-37`) "Links to knot pages pasted before the upgrade stay ordinary links and don't count in the graph. Linking the page again with `[[`, or pasting the link again, makes it a page link." with:

    > Links to knot pages written as web addresses count in the graph too: links pasted before the upgrade, links copied out of DOCX or ODT exports, and links agents wrote. That covers `/doc/…` addresses, under any host name, and short links under the instance's base URL (`baseUrl` in the Helm chart, `KNOT_BASE_URL`). The editor shows a `/doc/…` address on the host you are using as a page link, with the page's title in place of the address when the link's text is the address itself. The page's content doesn't change. Short links keep looking like ordinary links.

  - **Append** to the bullet (`:31-34`) "The graph fills in over the minutes after the upgrade…":

    > From 0.14.0 this is one pass. An instance built from `main` after the page graph landed re-indexes every page once more, which adds the links written as addresses.

  - The rollback SQL stays as it is: `WHERE renderer_version > 2` covers version 4.
- [ ] **Step 3: Page-graph spec non-goals** (`:48-51`). Replace the two bullets with:
  - **Converting links pasted before this change.** They stay ordinary web links in the page's content. *Revised 2026-12-21* (`2026-12-21-page-graph-followups-design.md` §3): they count in the graph, and the editor shows same-host `/doc/…` addresses as page pills.
  - Converting a knot URL that is **typed** (autolinked) rather than pasted. *Since 2026-12-21* such a link counts in the graph and shows as a pill like any `/doc/…` address; it is still not converted. Links to another knot instance stay out.
- [ ] **Step 4: Outcome doc and README row.**
  - Write the outcome doc, following `research/2026-12-20-page-graph-outcome.md`, with these sections:
    - What landed
    - Tests
    - Deviations (at least: `instance_page_link_targets` takes `base_url`, not an origin)
    - Deferred:
      - short links as pills;
      - addresses under a second hostname are graph edges but plain links in the editor;
      - rewriting addresses to `knot://doc` at ingest (option (d) of the recon);
      - the "Linked from" list.
    - Carryforward
  - Add the README row: `| — | 2026-12-21 | Links to knot pages written as addresses ([spec](specs/2026-12-21-page-graph-followups-design.md) §3) | [plans/2026-12-21-legacy-page-links.md](plans/2026-12-21-legacy-page-links.md) | [2026-12-21-legacy-page-links-outcome.md](research/2026-12-21-legacy-page-links-outcome.md) |`.
  - Check that `docs/superpowers/plans/2026-12-21-legacy-page-links.md` is present (the controller's copy, untracked). If it is missing, stop and ask the controller for it rather than writing one.
- [ ] **Step 5: Commit**: `docs: changelog, spec and outcome for links written as addresses; e2e`. Add by path: `e2e/flows/page-graph.spec.ts`, `CHANGELOG.md`, `docs/superpowers/specs/2026-12-20-page-graph-design.md`, `docs/superpowers/README.md`, the outcome doc and the in-repo plan copy `docs/superpowers/plans/2026-12-21-legacy-page-links.md` (the controller's copy, untracked until this commit).

### Task 7: Final verification

**Files:** none. Fix whatever the checks below turn up in the files of the task that owns them, as fix-up commits on this branch (Conventional Commits, e.g. `fix(editor): …`, with the trailer).

- [ ] **Step 1: Rust.**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  - `cargo deny check`, if installed (`Cargo.lock` changed in Task 1)
  - `cargo test -p knot-markdown`, then `cargo test -p knot-storage`, then `cargo test -p knot-server`, one crate per command (a whole-workspace run fills the throwaway Postgres's tmpfs). Use a fresh throwaway Postgres container if an earlier run filled it.

  Expected: all green.
- [ ] **Step 2: Web.** From `web/`, run `./node_modules/.bin/tsc --noEmit`, `./node_modules/.bin/eslint src --max-warnings 0` and the full `./node_modules/.bin/vitest run`. Expected: all green.
- [ ] **Step 3: e2e on the Docker-only throwaway stack.** Run:

  ```text
  flows/page-graph.spec.ts flows/paste-page-link.spec.ts flows/page-links.spec.ts
  flows/short-links.spec.ts flows/editor.spec.ts flows/editor-toolbar.spec.ts
  flows/import-markdown.spec.ts flows/restricted.spec.ts flows/history.spec.ts
  flows/duplicate.spec.ts
  ```

  Expected: PASS. Stop only the containers this run started.
- [ ] **Step 4:** `git status --porcelain` shows nothing left unstaged except `.superpowers/`, and `git log --oneline fix/graph-index-race..` contains the six task commits (Tasks 1-6, by their subjects above). Fix-up commits from this task may come after them, so check that the six are present, not that the log has exactly six lines.
