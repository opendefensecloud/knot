/**
 * e2e: the page graph. A link made with `[[` shows on the workspace map
 * (`/graph`), and the per-page drawer moves from page to page along the
 * links while staying open, then hands over to the map centred on the page.
 * A link written as a page's address, or as a short link, counts in the graph
 * too, and a bare address shows in the editor as a pill with the page's title
 * that opens the page in the same tab.
 *
 * The branch adds a migration (doc_links), so run it locally against a
 * per-run database (KNOT_E2E_DB, see support/reset.ts), not the shared
 * `knot` one.
 */
import { type Page, expect, test } from "@playwright/test";

import { answerLayoutCard } from "../support/layoutCard";
import { reset } from "../support/reset";

import { seedPages, setupOwner, writeHeaders } from "./tree-helpers";

test.beforeEach(reset);
test.beforeEach(async ({ page }) => answerLayoutCard(page));

/** Whether GET /api/graph lists the link from `source` to `target`. The
 *  index fills in after the page is saved, so callers poll this. */
async function graphHasLink(page: Page, source: string, target: string): Promise<boolean> {
  const res = await page.request.get("/api/graph");
  if (!res.ok()) return false;
  const { links } = (await res.json()) as { links: [string, string][] };
  return links.some(([from, to]) => from === source && to === target);
}

/** Opens a page and waits until its editor is connected. */
async function openPage(page: Page, id: string) {
  await page.goto(`/doc/${id}`);
  await expect(page.getByTestId("doc-page")).toBeVisible();
  await expect(page.getByTestId("status-dot")).toHaveAttribute("data-status", "connected", {
    timeout: 10_000,
  });
}

test("map shows a link made with [[", async ({ page }) => {
  await setupOwner(page);
  const { Alpha, Beta } = await seedPages(page.request, [{ title: "Alpha" }, { title: "Beta" }]);

  await openPage(page, Alpha);
  await expect(page.getByTestId(`doc-row-${Beta}`)).toBeVisible({ timeout: 10_000 });
  const editor = page.locator("[data-testid='editor-host'] .ProseMirror");
  await editor.click();
  await page.keyboard.type("[[bet");
  const popup = page.locator(".knot-page-link-popup");
  await expect(popup.getByTestId("page-link-item").first()).toContainText("Beta");
  await page.keyboard.press("Enter");
  await expect(editor.locator(`a[href="knot://doc/${Beta}"]`)).toHaveText("Beta");

  await expect.poll(() => graphHasLink(page, Alpha, Beta), { timeout: 15_000 }).toBe(true);

  await page.getByTestId("sidebar-graph").click();
  await page.waitForURL(/\/graph$/);
  await page.getByTestId("graph-find").fill("Alpha");
  await page.getByTestId("graph-find-option").filter({ hasText: "Alpha" }).first().click();
  const selection = page.getByTestId("graph-selection");
  await expect(selection.getByTestId("graph-selection-title")).toHaveText("Alpha");
  await expect(selection.getByTestId("graph-links-to")).toContainText("Beta");
});

test("drawer navigates and stays open", async ({ page }) => {
  await setupOwner(page);
  const { Alpha, Beta } = await seedPages(page.request, [{ title: "Alpha" }, { title: "Beta" }]);
  // The link goes in through the Markdown API, which ends in the same
  // reindex as an edit in the editor.
  const res = await page.request.post(`/api/docs/${Alpha}/markdown?mode=replace`, {
    headers: { ...(await writeHeaders(page.request)), "Content-Type": "text/markdown" },
    data: `See [Beta](knot://doc/${Beta})\n`,
  });
  expect(res.status()).toBe(204);
  await expect.poll(() => graphHasLink(page, Alpha, Beta), { timeout: 15_000 }).toBe(true);

  await openPage(page, Beta);
  await page.getByTestId("open-graph").click();
  const drawer = page.getByTestId("graph-drawer");
  await expect(drawer).toBeVisible();
  const linkedFrom = drawer.getByTestId("graph-linked-from");
  await expect(linkedFrom).toContainText("Alpha");

  await linkedFrom.getByRole("link", { name: "Alpha" }).click();
  await page.waitForURL(`**/doc/${Alpha}`);
  await expect(drawer).toBeVisible();
  await expect(drawer.getByTestId("graph-links-to")).toContainText("Beta");

  const openMap = drawer.getByTestId("graph-open-map");
  await expect(openMap).toHaveAttribute("href", `/graph?focus=${Alpha}`);
  await openMap.click();
  // The map reads `?focus=` once and then drops it from the address; the
  // page it names is the one selected.
  await page.waitForURL(/\/graph/);
  await expect(page.getByTestId("graph-selection-title")).toHaveText("Alpha");
});

test("a page address written before page links shows as a titled pill and counts in the graph", async ({
  page,
}) => {
  await setupOwner(page);
  const { Alpha, Beta } = await seedPages(page.request, [{ title: "Alpha" }, { title: "Beta" }]);
  const origin = new URL(page.url()).origin;
  const address = `${origin}/doc/${Beta}`;
  // A bare address, its text the address itself, as a paste made before
  // page links (or an agent) leaves it.
  const res = await page.request.post(`/api/docs/${Alpha}/markdown?mode=replace`, {
    headers: { ...(await writeHeaders(page.request)), "Content-Type": "text/markdown" },
    data: `See [${address}](${address})\n`,
  });
  expect(res.status()).toBe(204);
  await expect.poll(() => graphHasLink(page, Alpha, Beta), { timeout: 15_000 }).toBe(true);

  await openPage(page, Alpha);
  const editor = page.locator("[data-testid='editor-host'] .ProseMirror");
  const title = editor.locator(".knot-page-title");
  // The title comes from the doc list, which loads alongside the page.
  await expect(title).toHaveText("Beta", { timeout: 10_000 });
  // toBeHidden alone passes when nothing matches: the hidden address must
  // be there, and hidden.
  const hiddenAddress = editor.locator(".knot-page-url-hidden");
  await expect(hiddenAddress).toHaveCount(1);
  await expect(hiddenAddress).toBeHidden();

  // Edit mode (the suite's default).
  await title.click();
  await page.waitForURL(`**/doc/${Beta}`);

  // View mode: the editor is not contenteditable, so the browser would
  // follow the link's target="_blank" itself unless the editor cancels it.
  await openPage(page, Alpha);
  const toggle = page.getByTestId("toggle-edit-mode");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  await expect(title).toHaveText("Beta");
  // Playwright registers a popup asynchronously, so wait for one rather
  // than count the context's pages right after the click.
  const newTab = page
    .context()
    .waitForEvent("page", { timeout: 2_000 })
    .catch(() => null);
  await title.click();
  await page.waitForURL(`**/doc/${Beta}`);
  expect(await newTab).toBeNull();
});

test("a short link counts in the graph and stays an ordinary link", async ({ page }) => {
  await setupOwner(page);
  const { Alpha, Beta } = await seedPages(page.request, [{ title: "Alpha" }, { title: "Beta" }]);
  // The stack's KNOT_BASE_URL makes the short link absolute, on the
  // instance's origin, which is where the server reads short codes.
  const shortLinkRes = await page.request.post(`/api/docs/${Beta}/short-link`, {
    headers: await writeHeaders(page.request),
  });
  expect(shortLinkRes.status()).toBe(200);
  const { url } = (await shortLinkRes.json()) as { url: string };

  const res = await page.request.post(`/api/docs/${Alpha}/markdown?mode=replace`, {
    headers: { ...(await writeHeaders(page.request)), "Content-Type": "text/markdown" },
    data: `[${url}](${url})\n`,
  });
  expect(res.status()).toBe(204);
  await expect.poll(() => graphHasLink(page, Alpha, Beta), { timeout: 15_000 }).toBe(true);

  await openPage(page, Alpha);
  const editor = page.locator("[data-testid='editor-host'] .ProseMirror");
  const link = editor.locator(`a[href="${url}"]`);
  await expect(link).toHaveText(url);
  await expect(link.locator(".knot-internal-link")).toHaveCount(0);
});
