/**
 * e2e: pasting a knot short link (what "Copy link" puts on the clipboard)
 * into a page inserts a page link: `knot://doc/<id>` with the page's title
 * as its text, which the page graph then counts.
 *
 * The branch adds a migration (doc_links), so run it locally against a
 * per-run database (KNOT_E2E_DB, see support/reset.ts), not the shared
 * `knot` one.
 */
import { type Page, expect, test } from "@playwright/test";

import { answerLayoutCard } from "../support/layoutCard";
import { reset } from "../support/reset";

import { seedPages, setupOwner } from "./tree-helpers";

test.beforeEach(reset);
test.beforeEach(async ({ page }) => answerLayoutCard(page));

const ORIGIN = "http://localhost:5173";
const SHORT_LINK = /^http:\/\/localhost:5173\/[2-9a-kmnp-zA-HJ-NP-Z]{7}$/;

async function copyLink(page: Page): Promise<string> {
  await page.getByTestId("copy-link").click();
  await expect(page.getByTestId("toast-info")).toContainText("Copied!");
  return page.evaluate(() => navigator.clipboard.readText());
}

test("pasting a short link to a page inserts a page link", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: ORIGIN });
  await setupOwner(page);
  const { Alpha, Beta } = await seedPages(page.request, [{ title: "Alpha" }, { title: "Beta" }]);

  await page.goto(`/doc/${Beta}`);
  await expect(page.getByTestId("doc-page")).toBeVisible();
  const shortLink = await copyLink(page);
  expect(shortLink).toMatch(SHORT_LINK);

  await page.goto(`/doc/${Alpha}`);
  await expect(page.getByTestId("status-dot")).toHaveAttribute("data-status", "connected", {
    timeout: 10_000,
  });
  // The paste only converts links to pages the client knows it can read.
  await expect(page.getByTestId(`doc-row-${Beta}`)).toBeVisible({ timeout: 10_000 });
  const editor = page.locator("[data-testid='editor-host'] .ProseMirror");
  await editor.click();
  await page.evaluate((text: string) => {
    const dt = new DataTransfer();
    dt.setData("text/plain", text);
    const pm = document.querySelector("[data-testid='editor-host'] .ProseMirror")!;
    pm.dispatchEvent(
      new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt }),
    );
  }, shortLink);

  await expect(editor.locator(`a[href="knot://doc/${Beta}"]`)).toHaveText("Beta", {
    timeout: 10_000,
  });

  await expect
    .poll(
      async () => {
        const res = await page.request.get("/api/graph");
        if (!res.ok()) return false;
        const { links } = (await res.json()) as { links: [string, string][] };
        return links.some(([from, to]) => from === Alpha && to === Beta);
      },
      { timeout: 15_000 },
    )
    .toBe(true);
});
