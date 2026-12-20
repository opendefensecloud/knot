/**
 * e2e: the sidebar layout is a personal choice stored on the account.
 *
 * What it pins:
 *
 *  - a new user gets the classic sidebar and the one-time card;
 *  - "Try it" switches to the tabs at once, and the choice survives a reload
 *    and follows the user to another browser, where the card stays away;
 *  - Settings → Appearance → Sidebar switches back to classic.
 *
 * e2e builds are "dev" builds, so no What's New card is in the way.
 */
import { expect, test } from "@playwright/test";

import { reset } from "../support/reset";

test.beforeAll(reset);

const OWNER = { email: "owner@layout.test", password: "owner-hunter22", name: "Owner" };

test("a new user tries the new sidebar, keeps it everywhere, and can switch back", async ({ browser }) => {
  test.setTimeout(90_000);

  const firstCtx = await browser.newContext();
  const first = await firstCtx.newPage();
  await first.goto("/setup");
  await first.getByTestId("setup-email").fill(OWNER.email);
  await first.getByTestId("setup-display-name").fill(OWNER.name);
  await first.getByTestId("setup-password").fill(OWNER.password);
  await first.getByTestId("setup-submit").click();
  await first.waitForURL(/\/(?:doc\/.+)?$/);

  // Classic by default, with the offer.
  await expect(first.getByTestId("sidebar-version")).toBeVisible();
  await expect(first.getByRole("tablist")).toHaveCount(0);
  const card = first.getByTestId("sidebar-layout-card");
  await expect(card).toBeVisible();
  await expect(card).toContainText("A new sidebar");

  await first.getByTestId("sidebar-layout-try").click();
  await expect(first.getByRole("tablist")).toBeVisible();
  await expect(card).toHaveCount(0);

  await first.reload();
  await expect(first.getByRole("tablist")).toBeVisible();
  await expect(first.getByTestId("sidebar-layout-card")).toHaveCount(0);

  // Another browser: the choice is on the account, not in this one.
  const secondCtx = await browser.newContext();
  const second = await secondCtx.newPage();
  await second.goto("/login");
  await second.getByTestId("login-email").fill(OWNER.email);
  await second.getByTestId("login-password").fill(OWNER.password);
  await second.getByTestId("login-submit").click();
  await second.waitForURL(/\/(?:doc\/.+)?$/);
  await expect(second.getByRole("tablist")).toBeVisible();
  await expect(second.getByTestId("sidebar-layout-card")).toHaveCount(0);

  // And back to classic from Settings.
  await second.goto("/settings");
  // A click, not check(): the radio follows the account a moment later.
  await second.getByTestId("sidebar-layout-classic").click();
  await expect(second.getByTestId("sidebar-layout-classic")).toBeChecked();
  await expect(second.getByRole("tablist")).toHaveCount(0);
  await expect(second.getByTestId("sidebar-version")).toBeVisible();
  await second.reload();
  await expect(second.getByTestId("sidebar-version")).toBeVisible();

  await firstCtx.close();
  await secondCtx.close();
});
