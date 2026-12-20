import { request, type BrowserContext } from "@playwright/test";

/** Ends the signed-in user's session on the server only, as an expiry does:
 *  the browser keeps its cookie and is told nothing. */
export async function endSessionOnServer(context: BrowserContext): Promise<void> {
  const other = await request.newContext({
    baseURL: "http://localhost:5173",
    storageState: await context.storageState(),
  });
  const r = await other.post("/auth/logout");
  await other.dispose();
  if (!r.ok()) throw new Error(`logout: ${r.status()}`);
}
