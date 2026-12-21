# KnotEditor paste wiring tests and short-link response validation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Short-link API answers are validated, so a proxy or login page that answers 200 can no longer produce `knot://doc/undefined`, `/doc/undefined` or a Copy link click that silently does nothing. KnotEditor's paste wiring moves into two factories that have unit tests of their own.

**Architecture:** `shortLinksApi` checks each body with valibot and returns a bad body (or a rejected fetch) as `{ error }` with a status other than 404, never as a throw. KnotEditor's `pastedPageLinks` options move into `createPastedPageLinksOptions(queryClient, origin)`. Its `handlePaste` and `keydown` editor props move into `knotPasteProps(deps)`. Both are tested on their own, the second on `mountBoundEditor`, which gains an `editorProps` option. `pastedPageLinks` becomes a required option of `createExtensions`. KnotEditor keeps one line per factory.

**Tech Stack:** React 19 + TypeScript, TanStack Query 5, Tiptap 3 / ProseMirror, valibot 1.4, Vitest 4 + jsdom, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-21-page-graph-followups-design.md`, **section 2 only** (sections 1 and 3 ship in their own PRs).

## Global Constraints

- Work in the worktree `/home/chris/odc/knot-wt-paste-wiring`, branch `fix/paste-wiring-tests` (based on `main` at `f5e382f`). This change touches only the web app. It has no Rust, no migration and no `RENDERER_VERSION` change (it stays 3).
- Implementers commit after each task in this worktree (allowed). Never stage anything under `.superpowers/` and never use `git add -A` / `git add -f`; add files by path.
- Descriptive variable names.
- Commit messages: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Web: from `web/`, install with `npx --yes pnpm@11.29.1 install --frozen-lockfile` (`packageManager` is `pnpm@11.29.1`). Run tests with `./node_modules/.bin/vitest run <files>`. Type-check with `./node_modules/.bin/tsc --noEmit` and lint with `./node_modules/.bin/eslint src --max-warnings 0` (the `tsc` and `lint` scripts in `web/package.json`; CI runs both, plus the full `pnpm test`). `NODE_OPTIONS=--no-experimental-webstorage` is no longer needed: `vitest.config.ts` passes it to the workers.
- `vitest.config.ts` has `globals: false`, so RTL's automatic cleanup is off. Component tests call `cleanup()` in `afterEach`, as `ShortLinkResolver.test.tsx` does.
- `apiFetch` (`web/src/lib/api.ts`) itself is not changed (spec §2).
- e2e runs only on a Docker-only throwaway stack (the knot image built from the repo Dockerfile, its own compose project). Never touch the user's `knot-dev-postgres` container, its volume or the dev DB.
- `CHANGELOG.md` has an `## [Unreleased]` section. It has `### Upgrading` and `### Added` today and no `### Fixed` yet.

## Review Focus

1. **An install with an empty `base_url`** (Helm's default): the server answers `url: "/aB3cdE2"`, a relative URL (`short_links.rs` `link_response`). Validation must accept it, or Copy link breaks on every default install. Pinned in Task 1 (`get and getOrCreate accept a relative url`).
2. **Offline, or the request is cut off** (`fetch` rejects): opening `/<code>` must show "Couldn't open this link. Try again in a moment.", not "Opening…" forever. Copy link must show its toast, not an unhandled rejection. `apiFetch` throws on a rejected `fetch`, so `shortLinksApi` catches that and returns the `network` error. Pinned in Task 1 (`no function throws when the network fails`, `offline asks to try again`, `offline copies nothing and says so`).
3. **A 200 whose JSON has the wrong shape** (`{}`, `null`, `[]`, `{"doc_id": "undefined"}`, `{"doc_id": 42}`, an empty body): each must be the `invalid_response` error, never `{ ok }`. Pinned in Task 1's table test.
4. **Rich text whose plain-text twin looks like Markdown** (copying a rendered GitHub README gives both `text/html` and `text/plain` starting with `## `): it must take the HTML path, with no "Pasted as Markdown". Pinned in Task 4.
5. **A paste while the editor is being re-created** (KnotEditor builds a second editor when the session arrives, so `getEditor()` can return null): the paste must fall through as an ordinary paste, not throw. Pinned in Task 4.

---

### Task 1: Validate short-link responses

**Files:**
- Modify: `web/src/lib/validators.ts` (two schemas, next to `GraphLinks` at `:70-71`), `web/src/lib/api.ts:47` (`export` the existing `NETWORK_ERROR`; nothing else in the file changes), `web/src/lib/shortLinks.api.ts`, `CHANGELOG.md` (`### Fixed` under `## [Unreleased]`, after `### Added`)
- Create: `web/src/lib/shortLinks.api.test.ts`
- Test: `web/src/features/docs/ShortLinkResolver.test.tsx`, `web/src/features/docs/CopyLinkButton.test.tsx`

**Interfaces:**
- Produces:
  ```ts
  // validators.ts
  export const ShortLink = v.object({ code: v.pipe(v.string(), v.minLength(1)), url: v.pipe(v.string(), v.minLength(1)) });
  export type ShortLink = v.InferOutput<typeof ShortLink>;
  export const ShortLinkTarget = v.object({ doc_id: v.pipe(v.string(), v.uuid()) });
  export type ShortLinkTarget = v.InferOutput<typeof ShortLinkTarget>;
  // api.ts
  export const NETWORK_ERROR: ApiError; // unchanged value { code: "network", message: "Network error", details: {}, status: 0 }
  // shortLinks.api.ts
  export type { ShortLink };            // re-exported, so existing imports keep working
  export const INVALID_RESPONSE_ERROR: ApiError; // { code: "invalid_response", message: "Unexpected response from the server", details: {}, status: 502 }
  export const shortLinksApi: {
    getOrCreate(docId: string): Promise<ApiResult<ShortLink>>; // POST /api/docs/{id}/short-link
    get(docId: string): Promise<ApiResult<ShortLink>>;         // GET  /api/docs/{id}/short-link
    resolve(code: string): Promise<ApiResult<ShortLinkTarget>>; // GET /api/short-links/{code}
  };
  ```
- Behaviour:
  - All three functions go through one private helper. It calls `apiFetch<unknown>`, returns an `{ error }` answer unchanged (so 404s keep their status and code), and checks `ok` with `v.safeParse`.
  - A body that fails the check becomes `{ error: { ...INVALID_RESPONSE_ERROR } }`.
  - A rejected `fetch` becomes `{ error: { ...NETWORK_ERROR } }`.
  - None of the three ever throws or rejects.
  - Do not check `url` for a scheme: with an empty `base_url` the server sends `/<code>`.

- [ ] **Step 1: Write the failing tests** in `web/src/lib/shortLinks.api.test.ts`. Stub with `vi.spyOn(globalThis, "fetch").mockImplementation(async () => new Response(body, { status, headers: { "Content-Type": … } }))`, building a fresh `Response` per call: a body can be read only once, so a shared `mockResolvedValue(new Response(…))` makes the second call in a test fail as a network error. Call `vi.restoreAllMocks()` in `beforeEach`, as `suggestions.api.test.ts` does. `A = "0b8f2c1e-7a4d-4e1f-9c3b-5d6e7f8a9b0c"`.
  - `resolve answers the page a valid body names`: 200 JSON `{"doc_id": A}` gives `{ ok: { doc_id: A } }`. The fetched path is `/api/short-links/aB3cdE2`.
  - `resolve turns a body that names no page into a non-404 error`: `it.each` over a 200 `text/html` body `"<html>Sign in</html>"`, and 200 JSON bodies `{}`, `null`, `[]`, `{"doc_id":"undefined"}`, `{"doc_id":42}`, plus a 200 with an empty body. Each gives `{ error: { code: "invalid_response", status: 502, … } }`.
  - `resolve passes a 404 through`: 404 JSON `{"error":{"code":"short_link.not_found","message":"","details":{}}}` gives an error with `status: 404` and `code: "short_link.not_found"`.
  - `get and getOrCreate answer a valid link`: 200 JSON `{"code":"aB3cdE2","url":"https://knot.example/aB3cdE2"}` gives `{ ok }` with both fields. `getOrCreate` sends `method: "POST"` to `/api/docs/d1/short-link`.
  - `get and getOrCreate accept a relative url`: `{"code":"aB3cdE2","url":"/aB3cdE2"}` gives `{ ok }`.
  - `get and getOrCreate turn a body without code and url into a non-404 error`: `{"code":"aB3cdE2"}`, `{"url":""}` and 200 `text/html` each give `invalid_response`, status 502, for both functions.
  - `no function throws when the network fails`: `fetch` rejects with `new TypeError("Failed to fetch")`. All three resolve to `{ error: { code: "network", status: 0, … } }`.
- [ ] **Step 2: Write the failing component tests.** These stub `fetch` rather than spying on `shortLinksApi`, so the real validation runs.
  - In `ShortLinkResolver.test.tsx`:
    - `a proxy page answering 200 asks to try again instead of opening a broken page`: fetch answers 200 `text/html`. `findByText("Couldn't open this link. Try again in a moment.")` appears, and `queryByTestId("where")` is null (no navigation to `/doc/undefined`).
    - `offline asks to try again`: fetch rejects. Same text.
  - In `CopyLinkButton.test.tsx` (set `notify` with `useUi.setState({ notify })`, as the file's other tests do):
    - `a proxy page answering 200 copies nothing and says so`: fetch answers 200 JSON `{}` to the POST. `notify` is called exactly once, with `("error", "Couldn't get a link for this page.")`, and `writeText` is not called.
    - `offline copies nothing and says so`: fetch rejects with `new TypeError("Failed to fetch")`. The same single `notify` call, and `writeText` is not called (Review Focus 2).
- [ ] **Step 3: Run** `./node_modules/.bin/vitest run src/lib/shortLinks.api.test.ts src/features/docs/ShortLinkResolver.test.tsx src/features/docs/CopyLinkButton.test.tsx`. Expected: the invalid-body, wrong-shape and network tests FAIL (the invalid bodies come back as `{ ok }`, and the network cases reject), and so do the four component tests. `resolve answers the page a valid body names`, `resolve passes a 404 through`, `get and getOrCreate answer a valid link` and `… accept a relative url` already PASS: they guard that validation keeps today's good answers.
- [ ] **Step 4: Implement** the schemas, the `NETWORK_ERROR` export and the helper in `shortLinks.api.ts`. `ShortLinkResolver.tsx` and `CopyLinkButton.tsx` need no change.
- [ ] **Step 5: Run** the same command. Expected: PASS, including the existing tests in both component files.
- [ ] **Step 6: Write the CHANGELOG entry.** Add `### Fixed` after the `### Added` list of `## [Unreleased]`:
  - While a proxy or sign-in page answers in knot's place, opening a short link no longer opens a broken page, and Copy link no longer does nothing without saying why. knot now says it couldn't open the link and to try again, or that it couldn't get a link. The same happens when the connection drops, where opening a short link used to stay at "Opening…".
- [ ] **Step 7: Run** `./node_modules/.bin/tsc --noEmit` and `./node_modules/.bin/eslint src --max-warnings 0`. Expected: clean.
- [ ] **Step 8: Commit**: `fix(web): validate short-link responses`.
  ```bash
  git add web/src/lib/validators.ts web/src/lib/api.ts web/src/lib/shortLinks.api.ts web/src/lib/shortLinks.api.test.ts web/src/features/docs/ShortLinkResolver.test.tsx web/src/features/docs/CopyLinkButton.test.tsx CHANGELOG.md
  ```

### Task 2: `createPastedPageLinksOptions`

**Files:**
- Create: `web/src/features/editor/pastedPageLinkOptions.ts`, `web/src/features/editor/pastedPageLinkOptions.test.ts`
- Modify: `web/src/features/editor/KnotEditor.tsx`:
  - `:368-382`: the options become `pastedPageLinks: createPastedPageLinksOptions(qc, window.location.origin),`. Keep the comment above it.
  - delete `cachedPageTitle` (`:150-159`);
  - drop the `shortLinksApi` import (`:22`) and `type QueryClient` from the `@tanstack/react-query` import (`:16`); nothing else in the file uses them (`useQueryClient` stays).

**Interfaces:**
- Consumes: `shortLinksApi.resolve` (Task 1); `PastedPageLinksOptions` (`PastedPageLinksExtension.ts:66-73`).
- Produces:
  ```ts
  /** A page's title from the doc list, template list or archive cache (keys ["docs"], ["templates"], ["archive"], each holding { ok: {id, title}[] } | { error }), or null. */
  export function cachedPageTitle(queryClient: QueryClient, id: string): string | null;
  /** The options KnotEditor hands PastedPageLinksExtension. Both functions read live data at call time. */
  export function createPastedPageLinksOptions(queryClient: QueryClient, origin: string): PastedPageLinksOptions;
  ```
  - `cachedPageTitle` is exported because spec §3 reuses it for pill titles.
  - `resolveShortCode(code)` answers `r.ok.doc_id` for `{ ok }`, and null for `{ error }` or a rejection (keep the `try`/`catch`).

- [ ] **Step 1: Write the failing tests** in `pastedPageLinkOptions.test.ts`. Use `new QueryClient()`, seed it with `queryClient.setQueryData([key], …)`, use `vi.spyOn(shortLinksApi, "resolve")`, and call `vi.restoreAllMocks()` in `afterEach`.
  - `origin is the one given`: `createPastedPageLinksOptions(queryClient, "https://knot.example").origin` is `"https://knot.example"`.
  - `getPageTitle finds a page in the doc list, the templates and the archive`: seed `["docs"]` `{ok:[{id:A,title:"Roadmap"}]}`, `["templates"]` `{ok:[{id:T,title:"Weekly"}]}` and `["archive"]` `{ok:[{id:R,title:"Old plan"}]}`. Expect `"Roadmap"`, `"Weekly"` and `"Old plan"`, and null for an unknown id.
  - `getPageTitle is null with nothing cached or a failed list`: an empty client gives null. `["docs"]` set to `{ error: { code: "internal", message: "", details: {}, status: 500 } }` gives null.
  - `getPageTitle reads the cache when called, not when created`: create the options, then seed `["docs"]`. `getPageTitle(A)` is `"Roadmap"`.
  - `resolveShortCode answers the page id`: the spy answers `{ ok: { doc_id: A } }`. The result is `A`, and the spy was called with `"aB3cdE2"`.
  - `resolveShortCode answers null for a refusal or a thrown error`: a 404 `short_link.not_found` gives null, and `mockRejectedValue(new Error("offline"))` gives null.
  - `resolveShortCode answers null when a proxy page answers 200`: no spy. `vi.spyOn(globalThis, "fetch")` answers 200 `text/html`, and the result is null. This pins the `knot://doc/undefined` bug through the real `shortLinksApi`.
- [ ] **Step 2: Run** `./node_modules/.bin/vitest run src/features/editor/pastedPageLinkOptions.test.ts`. Expected: FAIL (module not found).
- [ ] **Step 3: Implement** `pastedPageLinkOptions.ts`, moving `cachedPageTitle` from KnotEditor unchanged. Then switch KnotEditor to the factory.
- [ ] **Step 4: Run** the test file, `./node_modules/.bin/vitest run src/features/editor src/features/docs`, `tsc --noEmit` and `eslint src --max-warnings 0`. Expected: PASS / clean.
- [ ] **Step 5: Commit**: `refactor(editor): pasted-page-link options in their own module, with tests`.
  ```bash
  git add web/src/features/editor/pastedPageLinkOptions.ts web/src/features/editor/pastedPageLinkOptions.test.ts web/src/features/editor/KnotEditor.tsx
  ```

### Task 3: `pastedPageLinks` is a required option of `createExtensions`

**Files:**
- Modify: `web/src/features/editor/extensions.ts`:
  - `:416`: `pastedPageLinks: PastedPageLinksOptions` (no `?`);
  - `:449`: `PastedPageLinksExtension.configure(opts.pastedPageLinks)`;
  - drop the `DEFAULT_PASTED_PAGE_LINKS` import (`:39`) if it is now unused;
  - update the doc comment above `createExtensions` to say callers must pass it.
- Modify (pass `pastedPageLinks: DEFAULT_PASTED_PAGE_LINKS`, imported from `PastedPageLinksExtension`), the 11 test call sites:
  - `web/src/features/editor/schema.test.ts:25,161,194,278,392`
  - `web/src/features/editor/MentionExtension.test.ts:33`
  - `web/src/features/docs/history/pmJsonGolden.test.ts:227`
  - `web/src/features/editor/internalLinkHref.test.ts:145`
  - `web/src/features/editor/PageLinkExtension.test.ts:35`
  - `web/src/features/editor/nodes/Callout.test.tsx:25`
  - `web/src/features/editor/nodes/TableOfContents.test.tsx:20`
- `web/src/test/boundEditor.ts:87` and `KnotEditor.tsx` already pass it.

**Interfaces:**
- Produces: `createExtensions(opts: { …; pastedPageLinks: PastedPageLinksOptions })`. The type requires the option, so dropping it from KnotEditor no longer compiles.

- [ ] **Step 1: Make the option required** in `extensions.ts`.
- [ ] **Step 2: Run** `./node_modules/.bin/tsc --noEmit`. Expected: FAIL with "Property 'pastedPageLinks' is missing" at exactly the 11 sites above, and nowhere else.
- [ ] **Step 3: Pass** `pastedPageLinks: DEFAULT_PASTED_PAGE_LINKS` at each site.
- [ ] **Step 4: Run** `tsc --noEmit`, `eslint src --max-warnings 0` and `./node_modules/.bin/vitest run src/features/editor src/features/docs/history`. Expected: clean / PASS. `schema.test.ts`'s extension-order tests are unchanged.
- [ ] **Step 5: Commit**: `refactor(editor): require pastedPageLinks in createExtensions`, adding the 8 files by path (`extensions.ts` and the seven test files above).

### Task 4: `knotPasteProps` factory, tested on a bound editor

**Files:**
- Create: `web/src/features/editor/knotPasteProps.ts`, `web/src/features/editor/knotPasteProps.test.ts`
- Modify:
  - `web/src/test/boundEditor.ts`: a new option `editorProps?: EditorProps` (type from `@tiptap/pm/view`), passed to `new Editor({ …, editorProps: opts.editorProps })`.
  - `web/src/test/editorInput.ts`: a new `clipboardPasteEvent`, and `allLinkRuns` moved here unchanged from `PastedPageLinksExtension.test.ts:80-89` (the Markdown route puts the link in the second block, which `linkRuns` does not read).
  - `web/src/features/editor/PastedPageLinksExtension.test.ts`: import `allLinkRuns` from `../../test/editorInput` instead of defining it.
  - `web/src/features/editor/KnotEditor.tsx:407-470`: the `keydown` handler and `handlePaste` move out. `editorProps` becomes `{ ...knotPasteProps({ getEditor: () => editorRef.current, notify, uploadAndInsert, plainPasteRef }), handleDrop(…) { …unchanged… } }`. Drop the imports that only those handlers used (`isEditModeShortcut`, `looksLikeMarkdown`, `markdownToHtml`, `PASTED_PAGE_LINKS_META`). `plainPasteRef` and its comment (`:195-198`) stay in KnotEditor.

**Interfaces:**
- Consumes: `isEditModeShortcut` (`features/docs/editMode.ts`), `looksLikeMarkdown` / `markdownToHtml` (`markdownPaste.ts`), `PASTED_PAGE_LINKS_META`, `Notify` (`lib/limitErrors.ts`).
- Produces:
  ```ts
  // knotPasteProps.ts
  export type KnotPasteDeps = {
    getEditor: () => Editor | null;
    notify: Notify;
    uploadAndInsert: (files: File[]) => Promise<void>;
    plainPasteRef: { current: boolean };
  };
  export function knotPasteProps(deps: KnotPasteDeps): Pick<EditorProps, "handlePaste" | "handleDOMEvents">;
  // editorInput.ts
  /** A paste event with a stub clipboardData: `types` lists "text/html", "text/plain" and "Files" for what is given, `getData` answers them ("" otherwise), `files` the files. Cancelable, so `defaultPrevented` shows whether a handler took it. */
  export function clipboardPasteEvent(contents: { text?: string; html?: string; files?: File[] }): ClipboardEvent;
  /** Every text node's run in the document, in order (moved from PastedPageLinksExtension.test.ts). */
  export function allLinkRuns(bound: BoundEditor): LinkRun[];
  // boundEditor.ts
  export function mountBoundEditor(opts?: { …existing; editorProps?: EditorProps }): BoundEditor;
  ```
- Behaviour: the code moves unchanged from KnotEditor, with its comments, into a module doc that lists the routes:
  - **files**: `preventDefault`, `void uploadAndInsert(files)`, return true.
  - **latch**: consume `plainPasteRef`; a plain paste returns false.
  - **HTML**: `text/html` present returns false.
  - **no editor, or in code**: no editor, or the caret in a `code_block` or `code` mark, returns false.
  - **not Markdown**: text that is not Markdown returns false.
  - **Markdown**: `preventDefault`, then:
    - in a table, with a table in the HTML: `view.pasteHTML(…)` (header cells become `td` unless the caret is in a header);
    - otherwise `insertContent(html)` with `setMeta(PASTED_PAGE_LINKS_META, true)`.

    Then `notify("info", "Pasted as Markdown")`, return true.
  - **keydown**:
    - Mod+E returns true;
    - Mod+V sets `plainPasteRef.current = event.shiftKey`;
    - everything else returns false. Never return true for Mod+V: that would skip the extension's own latch.

- [ ] **Step 1: Write the failing tests** in `knotPasteProps.test.ts`. Mount with `mountBoundEditor({ readableDocIds: new Set([A]), pastedPageLinks: { origin: ORIGIN, getPageTitle: (id) => (id === A ? "Roadmap" : null), resolveShortCode: null }, editorProps: knotPasteProps({ getEditor: () => bound?.editor ?? null, notify, uploadAndInsert, plainPasteRef }) })`, where `notify` and `uploadAndInsert` are `vi.fn()` and `plainPasteRef = { current: false }`. Copy the constants `ORIGIN`, `A`, `URL_A` and `DOC_A` from `PastedPageLinksExtension.test.ts:16-22`; import `linkRuns` and `allLinkRuns` from `test/editorInput.ts`. Paste with `view.pasteText(text, event)` / `view.pasteHTML(html, event)`, passing `clipboardPasteEvent(...)` with the same text (and HTML) as the argument: `handlePaste` reads the clipboard data, not the argument. For Mod chords use `isApplePlatform() ? { metaKey: true } : { ctrlKey: true }`. Destroy in `afterEach`, and call `vi.unstubAllGlobals()` there.
  - `Markdown goes to the Markdown route with the paste meta`: paste text `` `## Links\n\nsee [the plan](${URL_A})` ``. The first block is a heading "Links", and `allLinkRuns` contains `{ text: "the plan", href: DOC_A }`, which shows the meta reached the extension. `notify` is called exactly once, with `("info", "Pasted as Markdown")`, and `event.defaultPrevented` is true.
  - `a bare URL falls through to the extension`: paste text `URL_A`. `linkRuns` is `[{ text: "Roadmap", href: DOC_A }]`. `notify` is not called, and `defaultPrevented` is false.
  - `an HTML anchor falls through, even when its plain text looks like Markdown`: with `` html = `<a href="${URL_A}">the plan</a>` ``, `pasteHTML(html, clipboardPasteEvent({ html, text: "## the plan" }))`. `linkRuns` is `[{ text: "the plan", href: DOC_A }]`, and `notify` is not called.
  - `Ctrl+Shift+V keeps a knot URL an ordinary link`: dispatch `keydown` `{ key: "v", …Mod, shiftKey: true, bubbles: true, cancelable: true }` on `view.dom`. `plainPasteRef.current` is true and `editor.storage.knotPastedPageLinks.plainNext` is true (the event reached the extension). Then paste `URL_A`: `linkRuns` is `[{ text: URL_A, href: URL_A }]`.
  - `Ctrl+Shift+V keeps Markdown as plain text, for that paste only`: the same keydown, then paste `"## Links"`. `notify` is not called, there is no heading, the first paragraph's text is `"## Links"`, and `plainPasteRef.current` is false again. Then paste `"## Links"` a second time with no keydown: `notify` is called once with `("info", "Pasted as Markdown")` (the latch does not leak into the next paste).
  - `a pasted file is uploaded and the paste stops`: `clipboardPasteEvent({ files: [new File(["x"], "a.png", { type: "image/png" })] })` with `pasteText("", event)`. `uploadAndInsert` is called with that one file, `defaultPrevented` is true, and the doc text is unchanged.
  - `a Markdown table pasted into a table fills the cells instead of nesting`:
    1. `vi.stubGlobal("ClipboardEvent", class extends Event {})` (the nested `pasteHTML` builds one, and jsdom has none).
    2. `editor.commands.insertTable({ rows: 3, cols: 3, withHeaderRow: true })`.
    3. Put the caret in the second row's first cell.
    4. Paste `"| x | y |\n| --- | --- |\n| 1 | 2 |"`.

    Expect one `table` node, three `table_header` cells (the original header row only), body cells `["x","y","","1","2",""]` in document order, and `notify("info", "Pasted as Markdown")`. A spike on this tree confirmed this result in jsdom.
  - `Markdown pasted into a code block stays verbatim`: `editor.commands.setCodeBlock()`, then paste `"## Links"`. `notify` is not called, and the code block's text is `"## Links"`.
  - `with no editor the paste falls through`: `getEditor: () => null`. Paste `"## Links"`: `notify` is not called and the text lands as `"## Links"`.
  - `Mod+E toggles edit mode, not inline code, and still reaches the window`:
    1. Type "word" and select it (`typeText`, `placeSelection`).
    2. Add a `window` keydown listener (a `vi.fn`).
    3. Dispatch `keydown` `{ key: "e", …Mod, bubbles: true, cancelable: true }` on `view.dom`.

    The listener is called, `defaultPrevented` is false (Tiptap's `Mod-e` binding would have prevented it), and `editor.isActive("code")` is false. Remove the window listener at the end of the test.
- [ ] **Step 2: Run** `./node_modules/.bin/vitest run src/features/editor/knotPasteProps.test.ts`. Expected: FAIL (module not found).
- [ ] **Step 3: Implement** `clipboardPasteEvent`, the `allLinkRuns` move and the `editorProps` option, then `knotPasteProps.ts`, then switch KnotEditor to it.
- [ ] **Step 4: Run** `./node_modules/.bin/vitest run src/features/editor src/features/docs src/test`, `tsc --noEmit` and `eslint src --max-warnings 0`. Expected: PASS / clean. That includes `PastedPageLinksExtension.test.ts`, which also mounts through `mountBoundEditor`.
- [ ] **Step 5: Commit**: `refactor(editor): paste and keydown props in a tested factory`.
  ```bash
  git add web/src/features/editor/knotPasteProps.ts web/src/features/editor/knotPasteProps.test.ts web/src/test/boundEditor.ts web/src/test/editorInput.ts web/src/features/editor/PastedPageLinksExtension.test.ts web/src/features/editor/KnotEditor.tsx
  ```

### Task 5: Final verification

**Files:**
- Commit: `docs/superpowers/plans/2026-12-21-paste-wiring-tests.md`. Also commit `docs/superpowers/specs/2026-12-21-page-graph-followups-design.md` if `git ls-files --error-unmatch` shows that it is untracked here.

- [ ] **Step 1: Run** from `web/`:
  - `./node_modules/.bin/vitest run` (the whole suite, as CI's `pnpm test`);
  - `./node_modules/.bin/tsc --noEmit`;
  - `./node_modules/.bin/eslint src --max-warnings 0`.

  Expected: all pass, with no warnings.
- [ ] **Step 2: Check the scope.** `git diff --stat main...HEAD` lists only files under `web/` plus `CHANGELOG.md`: nothing under `crates/`, `migrations/` or `e2e/`. `git status --porcelain` lists nothing under `.superpowers/`.
- [ ] **Step 3: Run e2e** on the Docker-only throwaway stack, with these specs:
  - `flows/paste-page-link.spec.ts` (the KnotEditor wiring of both factories);
  - `flows/short-links.spec.ts` (Copy link and `/<code>` with the validated API);
  - `flows/import-markdown.spec.ts` (Markdown paste);
  - `flows/editor-markdown-roundtrip.spec.ts` (Markdown paste);
  - `flows/table-editing.spec.ts` (table-in-table paste);
  - `flows/doc-dock.spec.ts` (the Mod+E toggle, now in the factory).

  Expected: PASS.
- [ ] **Step 4: Commit**: `docs: plan for the paste wiring tests`, adding the plan (and the spec, if untracked) by path.
