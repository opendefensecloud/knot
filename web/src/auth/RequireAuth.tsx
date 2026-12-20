import { useState } from "react";
import { Navigate, Outlet, useLocation } from "react-router-dom";

import { useSession } from "./SessionContext";

export function RequireAuth() {
  const q = useSession();
  const loc = useLocation();
  const signedIn = Boolean(q.data && "ok" in q.data);
  // Tells a session that ended under an open page from a first visit.
  const [wasSignedIn, setWasSignedIn] = useState(signedIn);
  if (signedIn && !wasSignedIn) setWasSignedIn(true);
  if (q.isLoading) return <div style={{ padding: 24 }}>Loading…</div>;
  if (!signedIn) {
    // The whole link, so `?thread=` / `?suggestion=` survive the sign-in.
    const from = loc.pathname + loc.search + loc.hash;
    return <Navigate to="/login" replace state={{ from, sessionEnded: wasSignedIn }} />;
  }
  return <Outlet />;
}
