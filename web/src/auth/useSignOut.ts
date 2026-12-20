import { useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import { useNavigate } from "react-router-dom";

import type { ApiResult } from "../lib/api";

import { authApi } from "./session.api";

/** Signs out on the server, then here: the login page, with nothing of the
 *  user left in the query cache. On an error the user is still signed in. */
export function useSignOut(): () => Promise<ApiResult<void>> {
  const qc = useQueryClient();
  const nav = useNavigate();
  return useCallback(async () => {
    const r = await authApi.logout();
    if ("error" in r) return r;
    await nav("/login", { replace: true });
    // The session query is asked again, not removed: SessionProvider stays
    // mounted on it, and a removed query no longer hears `invalidateQueries`.
    qc.removeQueries({ predicate: (query) => query.queryKey[0] !== "session" });
    await qc.invalidateQueries({ queryKey: ["session"] });
    return r;
  }, [qc, nav]);
}
