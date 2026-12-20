# Frontend dependency audit notes

`make audit.web` runs `pnpm audit --prod`. Both it and a full (dev-inclusive)
`pnpm audit` report **no** advisories; anything they report is new.

Keep it that way: re-run both after any dependency change, and prefer bumping a
parent over adding an override.

## How the remaining risk is held down

Everything below lives in [`pnpm-workspace.yaml`](pnpm-workspace.yaml). pnpm
≥ 11 no longer reads the `pnpm` field in `package.json`, which is where these
used to live — if you see a `[WARN] The "pnpm" field in package.json is no
longer read`, something has been moved back by mistake.

Transitive packages are held at a patched release by overrides. For nanoid and
lodash-es there is no other way: their parents pin them to **exact** versions.

- **nanoid** — `@excalidraw/excalidraw` hard-pins `3.3.3`, and
  `@excalidraw/mermaid-to-excalidraw` hard-pins `4.0.2`. Overridden to
  `^3.3.18` and `^5.1.16` respectively. The 4.x line has no patched release;
  5.x is the first fixed major and exports the same named symbol, which is all
  the consumer uses.
- **lodash-es** — `chevrotain` and `@chevrotain/{gast,cst-dts-gen}` hard-pin
  `4.17.21`. Overridden to `^4.18.1`, which patches the `_.template` code
  injection and both prototype-pollution advisories.
- **dompurify** — floored at `^3.5.0` regardless of what mermaid or Excalidraw
  request. This is knot's HTML/SVG sanitiser (`src/lib/sanitize.ts`), whose
  output feeds `dangerouslySetInnerHTML` in `ExcalidrawBoardView.tsx` and
  `MermaidCodeBlock.tsx` over SVG authored by other workspace users, so it is
  the one entry here with a genuine user-data path.

- **katex** — every mermaid 11.x release asks for `^0.16`, but GHSA-238p-pmpm-9mq7
  is only fixed in `0.18.2`. Overridden to `>=0.18.2 <0.18.11`; drop it with a
  deliberate upgrade to mermaid 12.2 or later, which moves to `^0.18`.
- **minimatch** — the locked eslint and typescript-estree ask for `^10`;
  overridden to `^11.0.10`. Development only. eslint 10.15 and typescript-eslint
  8.73 ask for `^11` themselves, so the override can go with those bumps.

The ProseMirror packages have no overrides. CI's `pnpm dedupe --check` step keeps
them at one copy each. A security bump, including one raised by Dependabot, fails
that step when it leaves behind two versions of a package that could be one: run
`pnpm dedupe` in `web/` and commit the lockfile.

## Superseded notes

Earlier revisions of this file recorded lodash-es and nanoid 4.x as having no
compatible fix, and dompurify as resolved at `^3.4.11`. All three statements are
now out of date: `lodash-es` 4.18.x shipped, a `nanoid@4 -> ^5` override
resolves cleanly, and 3.4.11 is itself vulnerable to GHSA-55q2-fjhq-7xh7 and
GHSA-c2j3-45gr-mqc4.

## Re-check

```sh
make audit.web                        # pnpm audit --prod
cd web && pnpm audit                  # includes devDependencies (vite/vitest)
cd web && pnpm why nanoid lodash-es dompurify
```

`--prod` alone hides the build toolchain. Run the unfiltered audit too — the
vite/vitest cluster only ever showed up there.
