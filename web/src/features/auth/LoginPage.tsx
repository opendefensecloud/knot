import { useQuery, useQueryClient } from "@tanstack/react-query";
import React, { useEffect, useState } from "react";
import { Navigate, useLocation } from "react-router-dom";

import { authApi } from "../../auth/session.api";
import { useFinishSignIn } from "../../auth/useFinishSignIn";
import { limitErrorText } from "../../lib/limitErrors";

export default function LoginPage() {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const loc = useLocation();
  const qc = useQueryClient();
  const { finish, done } = useFinishSignIn();

  const state = loc.state as { from?: string; sessionEnded?: boolean; signedOut?: boolean } | null;
  const from = state?.from ?? "/";
  // The SSO round-trip leaves the SPA, so the target travels to the server,
  // which checks it and redirects there after the callback.
  const ssoHref = from === "/"
    ? "/auth/oidc/login"
    : `/auth/oidc/login?return_to=${encodeURIComponent(from)}`;

  const cfgQuery = useQuery({ queryKey: ["auth-config"], queryFn: () => authApi.config() });
  const config = cfgQuery.data && "ok" in cfgQuery.data ? cfgQuery.data.ok : undefined;
  const oidc = config?.oidc_enabled ?? false;
  const setupAvailable = config?.setup_available ?? false;
  const passwordLogin = config?.password_login_enabled ?? true;

  // After "Sign out": the session is asked again only now that this page is
  // shown. Asked earlier, the answer could reach the page being left, which
  // would take it for a session that ended.
  const signedOut = state?.signedOut ?? false;
  useEffect(() => {
    if (!signedOut) return;
    // The session query stays: SessionProvider is subscribed to it, and a
    // removed query no longer hears `invalidateQueries`.
    qc.removeQueries({ predicate: (query) => query.queryKey[0] !== "session" });
    // Not `cancelRefetch: false`: a check that started before the sign-out
    // could still answer with the user who just left.
    void qc.invalidateQueries({ queryKey: ["session"] });
  }, [signedOut, qc]);

  async function onSubmit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const r = await authApi.login(email, password);
    if ("error" in r) {
      setBusy(false);
      setError(
        limitErrorText(r.error)
          ?? (r.error.code === "auth.invalid_credentials" ? "Invalid email or password." : "Login failed."),
      );
      return;
    }
    // Whatever the last user's pages left in the cache (a session that ended
    // clears nothing): this may be someone else.
    qc.removeQueries({ type: "inactive" });
    if (!(await finish())) {
      setBusy(false);
      setError("Login failed.");
    }
  }

  if (done) return <Navigate to={from} replace />;

  return (
    <main className="min-h-dvh flex items-center justify-center px-4 bg-bg">
      <div className="w-full max-w-sm bg-surface border border-border rounded-lg shadow-sm p-6">
        <h1 className="text-xl font-semibold text-fg mb-1">Sign in to knot</h1>
        {state?.sessionEnded ? (
          <p data-testid="login-session-ended" role="status" className="text-sm text-fg mb-6">
            Your session has ended. Sign in again to continue.
          </p>
        ) : (
          <p className="text-sm text-fg-muted mb-6">Welcome back</p>
        )}

        {oidc && (
          <div className="mb-4">
            <a
              data-testid="login-sso"
              href={ssoHref}
              className="flex items-center justify-center h-9 w-full rounded bg-accent text-accent-fg text-sm font-medium hover:opacity-90 transition-opacity"
            >
              Continue with SSO
            </a>
            {passwordLogin && (
              <div className="flex items-center gap-3 my-4" aria-hidden>
                <span className="flex-1 border-t border-border" />
                <span className="text-[12px] text-fg-muted">or</span>
                <span className="flex-1 border-t border-border" />
              </div>
            )}
          </div>
        )}

        {passwordLogin && (
          <form data-testid="login-form" onSubmit={(e) => { void onSubmit(e); }} className="space-y-4">
            <label className="block">
              <span className="block text-[13px] font-medium text-fg mb-1">Email</span>
              <input
                data-testid="login-email"
                type="email"
                autoComplete="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                required
                className="h-9 w-full px-3 rounded border border-border bg-bg text-fg placeholder:text-fg-muted focus:outline-none focus:ring-2 focus:ring-accent text-sm"
              />
            </label>
            <label className="block">
              <span className="block text-[13px] font-medium text-fg mb-1">Password</span>
              <input
                data-testid="login-password"
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                required
                className="h-9 w-full px-3 rounded border border-border bg-bg text-fg placeholder:text-fg-muted focus:outline-none focus:ring-2 focus:ring-accent text-sm"
              />
            </label>
            {error && (
              <p data-testid="login-error" role="alert" className="text-destructive text-[13px]">
                {error}
              </p>
            )}
            <button
              data-testid="login-submit"
              type="submit"
              disabled={busy}
              className={
                oidc
                  ? "w-full h-9 rounded border border-border bg-bg text-fg text-sm font-medium hover:bg-muted transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
                  : "w-full h-9 rounded bg-accent text-accent-fg text-sm font-medium hover:opacity-90 transition-opacity disabled:opacity-50 disabled:cursor-not-allowed"
              }
            >
              {busy ? "Signing in…" : "Sign in"}
            </button>
          </form>
        )}

        {setupAvailable && (
          <div className="mt-6 pt-4 border-t border-border text-center">
            <a
              data-testid="login-setup"
              href="/setup"
              className="block text-[13px] text-fg-muted hover:text-fg transition-colors"
            >
              First-run setup
            </a>
          </div>
        )}
      </div>
    </main>
  );
}
