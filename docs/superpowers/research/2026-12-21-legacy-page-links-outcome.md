# Outcome: links to knot pages written as addresses

**Date:** 2026-12-21
**Issue:** none
**Spec:** [specs/2026-12-21-page-graph-followups-design.md](../specs/2026-12-21-page-graph-followups-design.md), section 3
**Plan:** [plans/2026-12-21-legacy-page-links.md](../plans/2026-12-21-legacy-page-links.md)
**Goal:** Links to pages of this knot instance that are stored as web addresses count in the page graph. These are links pasted before page links existed, links copied out of DOCX or ODT exports, and links agents wrote. In the editor, same-host `/doc/<uuid>` addresses show as page pills, with the page's title when the link's text is the address itself. Agents are told to write `knot://doc` links. Page content never changes.

## What landed

- **Markdown** (`knot-markdown/src/links.rs`): `instance_page_link_targets(markdown, base_url) -> InstancePageLinks { page_ids, short_codes }`.
  - It finds `/doc/<uuid>` addresses on any `http(s)` host, and host-less `/doc/<uuid>` hrefs, with anything after the id: a path, a query or a fragment. Only the hyphenated 36-character form counts, in upper or lower case.
  - It takes short-code candidates only from single-segment paths on the `base_url` origin, compared with `Url::origin()` (so `HTTP://Knot.Example:80/` matches `http://knot.example`). The codes are kept exactly as written. An empty or unparsable `base_url`, or an opaque origin, gives no codes.
  - Both lists are deduped, with first appearance first. Links in code and images don't count. `doc_link_targets` and the new function share a private `link_destinations` parser.
  - `RENDERER_VERSION` is 4. Its doc comment says that version 4 writes the same Markdown as version 3 and adds the address links to the index.
  - Public shares are unchanged. `routes/public.rs` still reads only `knot://doc`, and a guard test pins that an https page address renders as it was written.
- **Storage** (`knot-storage/src/short_links.rs`): `ShortLinkStore::resolve_many(&[String]) -> Vec<ShortLink>`. It runs one `code = ANY($1)` query and matches codes exactly. Empty input returns at once, without a query.
- **Server** (`routes/api/markdown.rs`): a private `page_link_targets(state, markdown)` collects the `knot://doc` targets, then the address ids, then the short-link pages.
  - Only candidates that pass `is_short_code` are looked up, in one `resolve_many` call. The call is made only when there is a short-link store and at least one candidate.
  - The resolved ids come in candidate order (code → id map), and unknown codes are skipped. The whole list is deduped.
  - In `index_links`, only the `let targets = …` line and the doc comment changed. A failed short-link lookup logs `link reindex: short link lookup failed`, writes nothing and returns `false`. `render_and_index` then marks the page stale, and the sweep retries it. A page that is gone still returns `true` before any lookup.
  - The insert's `documents` join still drops ids that aren't live pages of the workspace, which covers pages of other instances. The graph's readability filter applies to the new edges as it does to the others.
- **Web.**
  - `knotUrl.ts`: `instancePageLink(href, origin) -> { id, path } | null`. It accepts same-origin and host-less (`/…`, not `//…`) `/doc/<uuid>` addresses and lower-cases the id. `path` keeps the rest of the path, the search and the hash. `parseKnotUrl` delegates its `/doc/` case to it.
  - `InternalLinkExtension.ts` takes the options `origin` and `getPageTitle`. `createExtensions` passes them on from `pastedPageLinks`, which KnotEditor already builds with `createPastedPageLinksOptions`. The history viewer keeps the defaults.
    - Decorations work on link runs: adjacent text nodes in one textblock that carry an equal link mark. A same-origin or host-less address gets the same pill as a `knot://doc` link (`knot-internal-link`, `--locked` when the page isn't readable).
    - When the run's text is the href itself, the address shows a title instead. A `side: 0` widget (`.knot-internal-link.knot-page-title`, `contenteditable="false"`) sits inside the link's `<a>`. It shows `shownTitle` of the cached title, or "Restricted page" (`RESTRICTED_PAGE_TITLE`, now shared with the toolbar's doc picker) when the page is locked. The address text gets `knot-page-url-hidden` (`display: none` in `prose.css`).
    - With no cached title, the address stays visible. When the text no longer equals the href, the text shows again. `knot://doc` links always keep their own text.
    - Clicks go through one router, `routedPath`, used by `handleClickOn` (mouseup) and by a new `handleDOMEvents.click`. The `click` handler cancels the browser's own click on a routed link. In view mode the editor is not contenteditable, so the browser would otherwise follow `target="_blank"` and open a second tab.
    - The `click` handler also routes clicks that ProseMirror did not: keyboard activation (Enter on a focused link, `detail` 0), and, in view mode only, a mouse click where the pointer moved between mousedown and mouseup and no text is selected. In edit mode that moved click is the end of a drag-select, and contenteditable never follows the link, so it is left alone. A flag set by `handleClickOn` stops a mouse click from navigating twice, and the second click of a double-click (`detail` 2 and up) never navigates.
    - An address of the page already open, with a `#heading`, also scrolls to that heading, as a table of contents link does.
  - `KnotEditor.tsx`: only the comment above the `setReadableDocIds` effect changed. Redecorating rereads the titles, so a renamed page's pill follows once the lists refetch.
  - `pastedPageLinkOptions.ts`: `getPageTitle` runs for every bare address on every transaction that changes the page. It indexes the `["docs"]`, `["templates"]` and `["archive"]` caches by id and rebuilds the index only when one of those lists changes, instead of scanning all three on each call.
- **MCP** (`routes/api/mcp.rs`): `INSTRUCTIONS` gained a bullet: link to another page with `[Title](knot://doc/<id>)`, using the id from `search` or `list_pages`, not the page's web address. The `create_page` and `append_to_page` descriptions gained "Link other pages as [Title](knot://doc/<id>)." No tool output changed. `docs/mcp.md` says the same in "Get an agent to use it".
- **Docs.**
  - CHANGELOG `[Unreleased]` → Upgrading. The "stay ordinary links" bullet is replaced by one on links written as addresses. The background re-index bullet says that an upgrade from 0.14.0 is one pass, and that a build from `main` re-indexes once more. The rollback note now names renderer version 4.
  - The page-graph spec's two non-goals are revised.
  - This note, the README row, and the plan in `plans/`.

## Tests

- Markdown (`crates/knot-markdown/tests/links.rs`):
  - `renderer_version_is_raised_for_the_address_link_reindex` pins `RENDERER_VERSION` at 4, which the sweep test (seeding `RENDERER_VERSION - 1`) would not notice losing;
  - `page_addresses_on_any_host_count`, `host_less_page_addresses_count`, `upper_case_ids_count`;
  - `other_paths_and_forms_do_not_count`, `addresses_in_code_and_images_do_not_count`;
  - `short_codes_come_from_the_base_origin_only`, `short_codes_match_the_base_origin_after_normalising`, `no_base_url_means_no_short_codes`;
  - `instance_links_dedupe_in_first_appearance_order`.
- Public shares: `routes/public.rs` `render_markdown_leaves_https_page_addresses_alone`.
- Storage (`crates/knot-storage/tests/short_links.rs`): `resolve_many_returns_the_known_codes`, `resolve_many_matches_codes_exactly`, `resolve_many_of_nothing_is_empty` (with the pool closed, so it proves no query runs).
- Server:
  - `graph_integration.rs`: `page_addresses_and_short_links_count_as_links`, `a_page_address_to_a_restricted_page_is_hidden_from_who_cannot_read_it`.
  - `refresh_sweep.rs`: `sweep_adds_address_links_to_pages_indexed_by_the_previous_version` and `sweep_leaves_a_page_stale_when_its_short_link_lookup_fails`. The `FlakyShortLinks` fake fails only `resolve_many`. The failing page also holds a `knot://doc` link and an address link, and a short-link edge an earlier refresh indexed: the test checks that edge and the link guard's seq are untouched after the failure, so a partial write fails it.
  - `mcp_integration.rs`: `tells_agents_how_to_link_pages`.
- Web:
  - `knotUrl.test.ts`: `instancePageLink` reads same-origin and host-less addresses, and rejects everything else (8 cases).
  - `InternalLinkExtension.test.ts`, "links to pages by address":
    - the title pill, and that it sits inside the `<a>`;
    - the locked "Restricted page" pill;
    - other text kept, and no title known;
    - host-less counts, another origin doesn't;
    - a `knot://doc` link keeps its text;
    - an address split across marks shows one title;
    - an edited address shows its text again;
    - the title follows a rename.
  - `pastedPageLinkOptions.test.ts`: `getPageTitle` reads each listed page once while the lists are unchanged, follows a changed list, and prefers the doc list over the templates and the archive.
  - `internalLinkHref.test.ts`:
    - in-app navigation for an address, keeping its path, and from its title;
    - another origin and a short link are left to the browser;
    - "cancels the browser's own click on a page address, so view mode opens no tab";
    - keyboard activation, a click ProseMirror did not route, one navigation per gesture, and a keyboard activation after a routed mouseup with no click;
    - an unrouted mouse click left alone in edit mode (a drag-select) on a `knot://doc` link and on an address, and in view mode when it selected text; one navigation on a double-click;
    - same-page heading scroll on a routed click and on keyboard activation, and none for another page's heading or a sub-route.
- e2e (`e2e/flows/page-graph.spec.ts`):
  - "a page address written before page links shows as a titled pill and counts in the graph" writes a bare `<origin>/doc/<Beta>` link through the Markdown API and waits for the edge in `/api/graph`. It checks that the editor shows "Beta" with the address present and hidden. It clicks the title in edit mode and lands on Beta. It then clicks it again in view mode: it lands on Beta in the same tab, and no new tab opens within 2 s.
  - "a short link counts in the graph and stays an ordinary link" writes a short link from `POST /api/docs/{id}/short-link` and waits for the edge. It checks that the editor shows the link with its own text and no `.knot-internal-link`. The short link is absolute only when the stack sets `KNOT_BASE_URL`. `playwright.config.ts` sets it to the Vite origin, and `short-links.spec.ts` relies on the same.
- Final checks: run by the controller on the final tree (Task 7): Rust fmt, clippy, `cargo test` per crate, web `tsc`, `eslint`, `vitest`, and e2e on the Docker-only throwaway stack (the page-graph, paste-page-link, page-links, short-links, editor, editor-toolbar, import-markdown, restricted, history and duplicate specs). Results, after the final review's fix wave: those ten specs plus `editor-markdown-roundtrip`, `import-export`, `notifications` and `templates` passed, 25 tests in all, on a throwaway stack whose server image was built from the final tree. Rust fmt, clippy, cargo-deny and the per-crate tests are clean apart from known flakes that pass on rerun (`rev_allocation` a_blocked_append_gives_up_inside_postgres, `history_view_integration`); web tsc, eslint and vitest are clean. The server log held only the warnings the per-test database reset causes (a Markdown cache write failing a foreign key, and the room writer finding its page gone), which main logs on the same specs too.

## Deviations from the spec and plan

- **`instance_page_link_targets` takes `base_url`, not an origin.** The spec names the parameter `base_origin`. The function takes the configured `base_url` string and derives the origin itself, so every caller handles an empty or unparsable value the same way (no codes). It returns a struct of page ids and short-code *candidates*. The server checks each candidate's shape with `is_short_code` before the lookup, so `knot-markdown` doesn't depend on `knot-storage`. An opaque origin never matches.
- **Clicks beyond the spec's "routes them in-app".** The plan added the native `click` handler that keeps view mode from opening a second tab. Task 4's fix round added two cases the plan had missed: keyboard activation (and clicks ProseMirror skips) is routed rather than only cancelled, and an address of the open page with a `#heading` scrolls there.
- **Hidden address text.** The title is a widget, and the address text is hidden with `display: none`. It stays in the document. In edit mode the caret steps over the hidden text. This is an accepted trade-off, since the spec rules out changing content. How the caret and Backspace behave next to the pill has not been checked by hand in a browser.
- **The rollback SQL.** The plan says the CHANGELOG's rollback SQL stays valid because `WHERE renderer_version > 2` covers version 4. Section 1 had already replaced that SQL with dropping both tables, which needs no renderer-version reset, so nothing changed there. Only the sentence after it changed: it named renderer version 3 and now names version 4.
- **Process choices made during the build**, none of which changes the design:
  - `refresh_sweep.rs`'s three failing fakes share one `FailNext` counter and one `wait_until_marked_stale` helper, rather than a third copy of the poll loop.
  - Resolved short-link ids are ordered by candidate order (a code → id map), so `page_link_targets` keeps its "first appearance first" promise.
  - One routing function, `routedPath`, serves both click paths; one `docPill` builds every page pill; `parseKnotUrl` delegates its `/doc/` case to `instancePageLink`.
  - The negative click tests dispatch on the `<a>` itself, so they can't pass by missing the link; the e2e view-mode click waits 2 s for a new tab that must not come.

## Deferred

- **Short links as pills.** They stay ordinary-looking links in the editor. Showing one as locked or unlocked would need a lookup per link. A click still opens it through the resolver.
- **Addresses under a second hostname** (an instance reached by more than one name, or after a hostname change) are graph edges but plain links in the editor, which knows only `window.location.origin`.
- **Short links under any origin but `base_url`'s**, including ones copied before a hostname change, don't count.
- **Host-less short links never count.** An install with an empty `base_url` (Helm's default `baseUrl`) copies short links as `/aB3cdE2`. The spec says an empty `base_url` matches no codes: with no origin to compare against, a single-segment path could be any relative link, so counting it would guess. On such installs those links stay out of the graph until someone links the page with `[[`. Pasting a host-less short link again leaves it an ordinary link, because the paste step only reads absolute addresses.
- **Rewriting addresses to `knot://doc` at ingest** (option (d) of the pre-plan recon): the Markdown API and agents' writes would store page links instead of addresses, inside the writer's own history entry. This change only tells agents to write `knot://doc`.
- **A "Linked from" list on the page** (carried over from the page-graph outcome).
- By design, not deferred: Duplicate does not remap address links (`remap_refs` stays `knot://doc`-only), so in a copied subtree an address keeps pointing at the original page.

## Carryforward

- MCP tools still hand agents https page addresses (the `url` that `search`, `read_page` and `create_page` return). Links written from those count in the graph now, but only `knot://doc` links get `[[` titles, share-safe rewriting and export mapping. If agents keep writing addresses despite the guidance, the ingest rewrite above is the next step.
- At release, copy the CHANGELOG's re-index note into the Helm chart README's upgrading section, with the page-graph rollback. An upgrade from 0.14.0 goes from renderer version 2 to 4 in one background pass.
- The final review's fix wave landed the minors deferred to it: the closed-pool `resolve_many(&[])` test, the partial-write check in the lookup-failure test, the `docs/mcp.md` rewrap and its `CLAUDE.md` example's `knot://doc` line, and the e2e's non-vacuous hidden-address check. It also fixed two click bugs (a drag-select inside a page link navigated in edit mode; a double-click navigated twice) and indexed the cached titles by id.
