import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { createContext, useContext, useEffect, type ReactNode } from "react";

import { type ApiError, unwrapResult } from "../lib/api";
import { onSessionSuspected } from "../lib/sessionSignal";

import { authApi, type Session } from "./session.api";

type SessionQuery = UseQueryResult<{ ok: Session } | { error: ApiError }, Error>;

const Ctx = createContext<SessionQuery | null>(null);

export function SessionProvider({ children }: { children: ReactNode }) {
  const q = useQuery({
    queryKey: ["session"],
    queryFn: async () => {
      const r = await authApi.session();
      // Only a 401 says there is no session. Any other failure (a proxy's
      // 502 during a deploy) is thrown, which keeps the session known so far.
      if ("error" in r && r.error.status !== 401) unwrapResult(r);
      return r;
    },
    retry: false,
    // By default a component re-renders only for the fields it has read, and
    // this one reads `refetch` alone: the rest is read through the context.
    notifyOnChangeProps: "all",
  });
  const { refetch } = q;
  // A session that ended shows as a 401 somewhere else first; ask about the
  // session itself, and RequireAuth acts on the answer. One check at a time.
  useEffect(() => onSessionSuspected(() => void refetch({ cancelRefetch: false })), [refetch]);
  return <Ctx.Provider value={q}>{children}</Ctx.Provider>;
}

export function useSession(): SessionQuery {
  const q = useContext(Ctx);
  if (!q) throw new Error("useSession must be used inside SessionProvider");
  return q;
}
