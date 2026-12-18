import type { BrowserContext, Page } from "@playwright/test";

/**
 * Answers the one-time "A new sidebar" card with "No thanks" whenever it is
 * in the way of an action. Every new user gets it, fixed over the content
 * column (on a phone, across the top), and specs written for the classic
 * sidebar would otherwise click into it. "No thanks" keeps the classic
 * sidebar those specs expect.
 */
export async function answerLayoutCard(page: Page): Promise<void> {
  const card = page.getByTestId("sidebar-layout-card");
  await page.addLocatorHandler(card, async () => {
    // Dispatched, not clicked: an open dialog (New document, say) can lie
    // over the card, and a pointer click would land on the dialog.
    await page.getByTestId("sidebar-layout-no").dispatchEvent("click");
    await card.waitFor({ state: "detached" });
  });
}

/** The same for every page of `ctx`, including ones opened later. */
export function answerLayoutCardIn(ctx: BrowserContext): void {
  ctx.on("page", (p) => void answerLayoutCard(p));
  for (const p of ctx.pages()) void answerLayoutCard(p);
}
