/**
 * e2e: the page graph. A link made with `[[` shows on the workspace map
 * (`/graph`), and the per-page drawer moves from page to page along the
 * links while staying open, then hands over to the map centred on the page.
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
