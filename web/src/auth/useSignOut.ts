import { useCallback } from "react";
import { useNavigate } from "react-router-dom";

import type { ApiResult } from "../lib/api";

import { authApi } from "./session.api";

/** Signs out on the server, then opens the login page, which clears what is
 *  left of the user in the query cache. On an error the user is still signed
 *  in. */
export function useSignOut(): () => Promise<ApiResult<void>> {
  const nav = useNavigate();
  return useCallback(async () => {
    const r = await authApi.logout();
    if ("error" in r) return r;
    await nav("/login", { replace: true, state: { signedOut: true } });
    return r;
  }, [nav]);
}
