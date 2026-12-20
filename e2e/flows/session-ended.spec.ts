import { expect, test } from "@playwright/test";

import { reset } from "../support/reset";
import { endSessionOnServer } from "../support/session";

test.beforeEach(() => { reset(); });

// Issue #134: the app went on as if signed in, and accepted edits that were
// never saved.
test("a session that ends under an open page leads to the login page and back", async ({ page, context }) => {
  await page.goto("/setup");
  await page.getByTestId("setup-email").fill("o@e.com");
  await page.getByTestId("setup-display-name").fill("O");
  await page.getByTestId("setup-password").fill("owner-hunter22");
  await page.getByTestId("setup-submit").click();
  await page.getByTestId("new-doc").click();
  await page.getByTestId("new-doc-blank").click();
  await page.waitForURL(/\/doc\/.+/);
  const docUrl = page.url();
  await expect(page.getByTestId("status-dot")).toHaveAttribute("data-status", "connected", { timeout: 10_000 });
  const editor = page.locator("[data-testid='editor-host'] .ProseMirror");
  await editor.click();
  await page.keyboard.type("Written while signed in.");
  await page.waitForTimeout(300);

  await endSessionOnServer(context);
  // Any request will do; the notification poll would be next within 30s.
  await page.getByTestId("open-comments").click();

  await expect(page.getByTestId("login-session-ended")).toBeVisible();
  await expect(editor).toHaveCount(0);

  await page.getByTestId("login-email").fill("o@e.com");
  await page.getByTestId("login-password").fill("owner-hunter22");
  await page.getByTestId("login-submit").click();
  await expect(page).toHaveURL(docUrl);
  await expect(editor).toContainText("Written while signed in.");
});
