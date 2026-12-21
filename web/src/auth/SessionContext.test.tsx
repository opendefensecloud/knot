import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import LoginPage from "../features/auth/LoginPage";
import SetupPage from "../features/auth/SetupPage";
import { apiFetch } from "../lib/api";
import { suspectSessionEnded } from "../lib/sessionSignal";

import { RequireAuth } from "./RequireAuth";
import { SessionProvider, useSession } from "./SessionContext";
import { useSignOut } from "./useSignOut";

const LINK = "/doc/0b9f6a4e?thread=7c1d#comment";

function json(status: number, body: unknown) {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}
const signedOut = () =>
  json(401, { error: { code: "auth.session_required", message: "session required", details: {} } });
const signedInAs = (name: string) => () =>
  json(200, {
    user_id: name,
    email: `${name}@example.org`,
    display_name: name,
    workspace_id: "w1",
    role: "editor",
    auth_kind: "local",
  });

/** What the server answers, per path; a test swaps entries to end the session. */
let server: Record<string, () => Response | Promise<Response>>;
let calls: string[];

beforeEach(() => {
  calls = [];
  server = {
    "/auth/session": signedInAs("Ada"),
    "/auth/config": () =>
      json(200, { setup_available: false, oidc_enabled: true, password_login_enabled: true }),
    "/auth/logout": () => {
      server["/auth/session"] = signedOut;
      return new Response(null, { status: 204 });
    },
    "/auth/login": () => new Response(null, { status: 204 }),
    "/auth/setup": () => new Response(null, { status: 204 }),
  };
  vi.stubGlobal("fetch", (path: string) => {
    calls.push(path);
    return Promise.resolve((server[path] ?? signedOut)());
  });
});
afterEach(() => {
  notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  cleanup();
  vi.unstubAllGlobals();
});

function Page() {
  const session = useSession();
  const signOut = useSignOut();
  return (
    <>
      <p>page of {session.data && "ok" in session.data ? session.data.ok.display_name : "nobody"}</p>
      <button type="button" onClick={() => void signOut()}>Sign out</button>
    </>
  );
}

// A data router, as in the app: its navigations update React differently from
// <MemoryRouter>'s.
function renderApp(link: string): QueryClient {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const router = createMemoryRouter(
    [
      { path: "/login", element: <LoginPage /> },
      { path: "/setup", element: <SetupPage /> },
      {
        element: <RequireAuth />,
        children: [
          { path: "/", element: <Page /> },
          { path: "/doc/:id", element: <Page /> },
        ],
      },
    ],
    { initialEntries: [link] },
  );
  render(
    <QueryClientProvider client={qc}>
      <SessionProvider>
        <RouterProvider router={router} />
      </SessionProvider>
    </QueryClientProvider>,
  );
  return qc;
}

async function renderSignedIn(): Promise<QueryClient> {
  const qc = renderApp(LINK);
  await screen.findByText("page of Ada");
  calls = [];
  return qc;
}

const sessionChecks = () => calls.filter((path) => path === "/auth/session").length;

async function signIn() {
  fireEvent.change(await screen.findByTestId("login-email"), { target: { value: "b@example.org" } });
  fireEvent.change(screen.getByTestId("login-password"), { target: { value: "pw" } });
  fireEvent.submit(screen.getByTestId("login-form"));
}

// Nothing on the login page reads the session, so the provider has to
// re-render for it on its own.
it("hands the session to the app after a sign-in that started on the login page", async () => {
  server["/auth/session"] = signedOut;
  renderApp("/login");
  await screen.findByTestId("login-form");
  await waitFor(() => expect(sessionChecks()).toBe(1));

  server["/auth/session"] = signedInAs("Ada");
  await signIn();

  expect(await screen.findByText("page of Ada")).toBeInTheDocument();
});

// React Query tells React about a new session on a timer. On a busy page that
// timer can run before or after the router's own update; the tests set it to
// each extreme.
describe("signing in and out on a busy page", () => {
  it("opens the page even when the new session reaches the app late", async () => {
    server["/auth/session"] = signedOut;
    renderApp("/login");
    await screen.findByTestId("login-form");
    await waitFor(() => expect(sessionChecks()).toBe(1));

    notifyManager.setScheduler((callback) => setTimeout(callback, 10));
    server["/auth/session"] = signedInAs("Ada");
    await signIn();

    expect(await screen.findByText("page of Ada", {}, { timeout: 2000 })).toBeInTheDocument();
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(screen.queryByTestId("login-form")).toBeNull();
  });

  it("says that the sign-in failed when the session can't be checked afterwards", async () => {
    await renderSignedIn();
    // The session check fails from now on (a proxy's 502), so the cache keeps
    // the user who signed out.
    server["/auth/logout"] = () => {
      server["/auth/session"] = () => json(502, {});
      return new Response(null, { status: 204 });
    };
    fireEvent.click(screen.getByText("Sign out"));
    await screen.findByTestId("login-form");

    await signIn();

    expect(await screen.findByTestId("login-error")).toHaveTextContent("Login failed.");
    expect(screen.getByTestId("login-submit")).toBeEnabled();
  });

  it("says that the sign-in failed when the server keeps no session", async () => {
    server["/auth/session"] = signedOut;
    renderApp("/login");
    await screen.findByTestId("login-form");

    await signIn();

    expect(await screen.findByTestId("login-error")).toHaveTextContent("Login failed.");
    expect(screen.getByTestId("login-submit")).toBeEnabled();
  });

  it("forgets the user after signing out, even if a check from before arrives late", async () => {
    const qc = await renderSignedIn();
    // A check the server answers while the user is still signed in, but which
    // only reaches the browser once the login page is open.
    let release = () => {};
    server["/auth/session"] = () =>
      new Promise<Response>((resolve) => {
        const answer = signedInAs("Ada")();
        release = () => resolve(answer);
      });
    act(() => suspectSessionEnded());
    await waitFor(() => expect(sessionChecks()).toBe(1));

    fireEvent.click(screen.getByText("Sign out"));
    await screen.findByTestId("login-form");
    await waitFor(() => expect(sessionChecks()).toBe(2));
    act(() => release());

    await waitFor(() => expect(qc.getQueryData(["session"])).toMatchObject({ error: { status: 401 } }));
  });

  it("opens the page even if the clock steps back during the sign-in", async () => {
    server["/auth/session"] = signedOut;
    renderApp("/login");
    await screen.findByTestId("login-form");
    await waitFor(() => expect(sessionChecks()).toBe(1));

    const realNow = Date.now.bind(Date);
    const clock = vi.spyOn(Date, "now");
    server["/auth/login"] = () => {
      clock.mockImplementation(() => realNow() - 5000);
      return new Response(null, { status: 204 });
    };
    server["/auth/session"] = signedInAs("Ada");
    try {
      await signIn();
      expect(await screen.findByText("page of Ada")).toBeInTheDocument();
    } finally {
      clock.mockRestore();
    }
  });

  it("opens the app after the first-run setup, even when the session reaches the app late", async () => {
    server["/auth/session"] = signedOut;
    renderApp("/setup");
    const form = await screen.findByTestId("setup-form");
    await waitFor(() => expect(sessionChecks()).toBe(1));

    notifyManager.setScheduler((callback) => setTimeout(callback, 10));
    server["/auth/session"] = signedInAs("Ada");
    for (const input of Array.from(form.querySelectorAll("input"))) {
      fireEvent.change(input, { target: { value: input.type === "email" ? "ada@example.org" : "long-enough-1" } });
    }
    fireEvent.submit(form);

    expect(await screen.findByText("page of Ada", {}, { timeout: 2000 })).toBeInTheDocument();
    await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
    expect(screen.queryByTestId("login-form")).toBeNull();
  });

  it("says nothing about an ended session after signing out, even when the answer comes early", async () => {
    await renderSignedIn();
    notifyManager.setScheduler((callback) => void Promise.resolve().then(callback));
    fireEvent.click(screen.getByText("Sign out"));

    await screen.findByTestId("login-form");
    await waitFor(() => expect(sessionChecks()).toBe(1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(screen.queryByTestId("login-session-ended")).toBeNull();
  });
});

describe("a session that ends while the app is open", () => {
  it("leads to the login page, which says so and returns to the page afterwards", async () => {
    await renderSignedIn();
    server["/auth/session"] = signedOut;
    await act(() => apiFetch("/api/notifications"));

    expect(await screen.findByTestId("login-session-ended")).toBeInTheDocument();
    expect((await screen.findByTestId("login-sso")).getAttribute("href")).toBe(
      `/auth/oidc/login?return_to=${encodeURIComponent(LINK)}`,
    );
  });

  it("is noticed when the server refuses a collab socket", async () => {
    await renderSignedIn();
    server["/auth/session"] = signedOut;
    act(() => suspectSessionEnded());

    expect(await screen.findByTestId("login-session-ended")).toBeInTheDocument();
  });

  // A request that left with the cookie a password change just replaced.
  it("keeps the user signed in when the session is still good", async () => {
    await renderSignedIn();
    await act(() => apiFetch("/api/notifications"));

    await waitFor(() => expect(sessionChecks()).toBe(1));
    expect(screen.getByText("page of Ada")).toBeInTheDocument();
  });

  it.each([502, 408])("keeps the user signed in when the check itself fails (%i)", async (status) => {
    const qc = await renderSignedIn();
    server["/auth/session"] = () => json(status, {});
    await act(() => apiFetch("/api/notifications"));

    await waitFor(() => expect(qc.getQueryState(["session"])?.status).toBe("error"));
    expect(screen.getByText("page of Ada")).toBeInTheDocument();
  });

  it("doesn't check the session over a wrong password", async () => {
    await renderSignedIn();
    server["/auth/password"] = () =>
      json(401, { error: { code: "auth.invalid_credentials", message: "", details: {} } });
    await act(() => apiFetch("/auth/password", { method: "POST", body: {} }));

    expect(sessionChecks()).toBe(0);
  });

  it("says nothing about an ended session to someone who was never signed in", async () => {
    server["/auth/session"] = signedOut;
    renderApp(LINK);
    await screen.findByTestId("login-form");
    expect(screen.queryByTestId("login-session-ended")).toBeNull();
  });

  it("drops the previous user's cached data at the next sign-in", async () => {
    const qc = await renderSignedIn();
    qc.setQueryData(["docs"], { ok: ["Ada's page"] });
    server["/auth/session"] = signedOut;
    await act(() => apiFetch("/api/notifications"));
    await screen.findByTestId("login-session-ended");

    server["/auth/session"] = signedInAs("Ben");
    await signIn();

    await screen.findByText("page of Ben");
    expect(qc.getQueryData(["docs"])).toBeUndefined();
  });

  it("is still noticed after signing out and in again", async () => {
    const qc = await renderSignedIn();
    qc.setQueryData(["docs"], { ok: ["Ada's page"] });
    fireEvent.click(screen.getByText("Sign out"));
    await waitFor(() => expect(sessionChecks()).toBe(1));
    expect(screen.queryByTestId("login-session-ended")).toBeNull();
    expect(qc.getQueryData(["docs"])).toBeUndefined();

    server["/auth/session"] = signedInAs("Ben");
    await signIn();
    await screen.findByText("page of Ben");

    server["/auth/session"] = signedOut;
    await act(() => apiFetch("/api/notifications"));
    expect(await screen.findByTestId("login-session-ended")).toBeInTheDocument();
  });
});
