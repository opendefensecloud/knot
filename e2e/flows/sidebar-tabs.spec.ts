/**
 * e2e: the navigation sidebar's tabs (Pages · Inbox · Tasks).
 *
 * What it pins:
 *
 *  - opening a notification from the Inbox tab opens its page and switches
 *    the sidebar back to Pages, with that page's row in view;
 *  - the open tab survives a reload (localStorage "knot.navTab");
 *  - at the narrowest sidebar the three tab labels stay on one line;
 *  - the rarely used pages sit in the footer;
 *  - the tree's drop area still reaches down to the footer.
 *
 * The tabs are opt-in (classic is the default), so each user first takes
 * the offer on the one-time card.
 */
import { expect, test, type Page } from "@playwright/test";

import { reset } from "../support/reset";

test.beforeAll(reset);

const OWNER = { email: "owner@tabs.test", password: "owner-hunter22", name: "Owner" };
const MARA = { email: "mara@tabs.test", password: "mara-hunter22", name: "Mara Jade" };

async function signIn(page: Page, who: { email: string; password: string }) {
  await page.goto("/login");
  await page.getByTestId("login-email").fill(who.email);
  await page.getByTestId("login-password").fill(who.password);
  await page.getByTestId("login-submit").click();
  await page.waitForURL(/\/(?:doc\/.+)?$/);
}

/** Takes the one-time offer of the new sidebar. */
async function chooseTabs(page: Page) {
  await page.getByTestId("sidebar-layout-try").click();
  await expect(page.getByRole("tablist")).toBeVisible();
}

test("the sidebar's tabs: inbox to page, remembered tab, footer, narrow width", async ({ browser }) => {
  test.setTimeout(120_000);

  const ownerCtx = await browser.newContext();
  const owner = await ownerCtx.newPage();
  await owner.goto("/setup");
  await owner.getByTestId("setup-email").fill(OWNER.email);
  await owner.getByTestId("setup-display-name").fill(OWNER.name);
  await owner.getByTestId("setup-password").fill(OWNER.password);
  await owner.getByTestId("setup-submit").click();
  await owner.waitForURL(/\/(?:doc\/.+)?$/);
  await chooseTabs(owner);

  // The tree's list fills the column down to the footer, so a drop in the
  // blank space below the last row still lands (next to the last row).
  const list = owner.locator("[data-testid='doc-tree'] [role='tabpanel'] > ul");
  const listBox = await list.boundingBox();
  const footerBox = await owner.getByTestId("sidebar-members").locator("xpath=ancestor::div[contains(@class,'sticky')]").boundingBox();
  expect((listBox?.y ?? 0) + (listBox?.height ?? 0)).toBeGreaterThanOrEqual((footerBox?.y ?? 0) - 2);

  // The footer holds the rarely used pages.
  await expect(owner.getByTestId("sidebar-members")).toBeVisible();
  await owner.getByTestId("sidebar-members").click();
  await owner.waitForURL(/\/members$/);
  await owner.getByTestId("invite-email").fill(MARA.email);
  await owner.getByTestId("invite-display-name").fill(MARA.name);
  await owner.getByTestId("invite-role").selectOption("editor");
  await owner.getByTestId("invite-password").fill(MARA.password);
  await owner.getByTestId("invite-submit").click();
  await expect(owner.locator("[data-testid^='member-']")).toHaveCount(2, { timeout: 5_000 });

  // A page with a comment mentioning Mara.
  await owner.goto("/");
  await owner.getByTestId("new-doc").click();
  await owner.getByTestId("new-doc-blank").click();
  await owner.waitForURL(/\/doc\/.+/);
  const docId = owner.url().match(/\/doc\/([^/?#]+)/)?.[1] ?? "";
  await expect(owner.getByTestId("status-dot")).toHaveAttribute("data-status", "connected", { timeout: 30_000 });
  const editor = owner.locator("[data-testid='editor-host'] .ProseMirror");
  await editor.click();
  await owner.keyboard.type("please review this");
  for (let i = 0; i < "this".length; i++) await owner.keyboard.press("Shift+ArrowLeft");
  await owner.getByTestId("add-comment-float").click();
  const input = owner.getByTestId("comment-composer-input-new");
  await input.click();
  await input.pressSequentially("have a look @Mara");
  await owner.getByTestId("mention-item").first().click();
  await owner.getByTestId("comment-composer-submit-new").click();

  // Mara opens it from the Inbox tab.
  const maraCtx = await browser.newContext();
  const mara = await maraCtx.newPage();
  await signIn(mara, MARA);
  await chooseTabs(mara);
  await expect(mara.getByTestId("inbox-badge")).toHaveText("1");
  await mara.getByTestId("sidebar-inbox").click();
  await expect(mara.getByTestId("sidebar-inbox")).toHaveAttribute("aria-selected", "true");
  // Only the open tab's panel shows: the tree is out of sight while Inbox is open.
  await expect(mara.getByTestId("notifications-dropdown")).toBeVisible();
  await expect(mara.getByTestId("doc-tree").locator("[data-testid^='tree-row-']").first()).toBeHidden();
  await mara.getByTestId("notification-row").first().click();
  await mara.waitForURL(new RegExp(`/doc/${docId}`));
  await expect(mara.getByTestId("sidebar-pages")).toHaveAttribute("aria-selected", "true");
  await expect(mara.getByTestId(`tree-row-${docId}`)).toBeVisible();

  // The open tab survives a reload.
  await mara.getByTestId("sidebar-tasks").click();
  await expect(mara.getByTestId("tasks-panel")).toBeVisible();
  await mara.reload();
  await expect(mara.getByTestId("sidebar-tasks")).toHaveAttribute("aria-selected", "true");
  await expect(mara.getByTestId("tasks-panel")).toBeVisible();

  // At the narrowest sidebar the labels stay on one line.
  await mara.evaluate(() => localStorage.setItem("knot.sidebarWidth", "200"));
  await mara.reload();
  for (const id of ["sidebar-pages", "sidebar-inbox", "sidebar-tasks"]) {
    const box = await mara.getByTestId(id).boundingBox();
    expect(box?.height ?? 0).toBeLessThanOrEqual(40);
  }

  await ownerCtx.close();
  await maraCtx.close();
});
