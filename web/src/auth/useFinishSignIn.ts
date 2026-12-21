import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useState } from "react";

import { useSession } from "./SessionContext";

type SessionData = ReturnType<typeof useSession>["data"];

/**
 * For a page that signs someone in. Once the server has accepted the sign-in,
 * `finish()` asks for the new session; it returns false if there is none or
 * the check failed. `done` then turns true once the app has that answer, and
 * the page opens the next one.
 *
 * Opening it as soon as the session request is answered is too early: the app
 * hears of the answer a moment later, so RequireAuth would still see nobody
 * signed in and send the user back to the login page.
 */
export function useFinishSignIn(): {
  finish: () => Promise<boolean>;
  done: boolean;
} {
  const qc = useQueryClient();
  const session = useSession();
  // When the cache stored the new session (its clock, not the page's).
  const [since, setSince] = useState<number | null>(null);
  const finish = useCallback(async () => {
    await qc.invalidateQueries({ queryKey: ["session"] });
    // A failed check keeps the last answer, which may be an earlier user's.
    const state = qc.getQueryState<SessionData>(["session"]);
    if (state?.status !== "success" || !state.data || !("ok" in state.data)) return false;
    setSince(state.dataUpdatedAt);
    return true;
  }, [qc]);
  const done =
    since !== null && session.dataUpdatedAt >= since && session.data !== undefined && "ok" in session.data;
  return { finish, done };
}
