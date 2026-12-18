import "./styles/global.css";

import { QueryClientProvider } from "@tanstack/react-query";
import React from "react";
import ReactDOM from "react-dom/client";
import { RouterProvider } from "react-router-dom";

import { SessionProvider } from "./auth/SessionContext";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { TooltipLayer } from "./components/ui/Tooltip";
import { queryClient } from "./lib/queryClient";
import { router } from "./routes";
import { watchSkinEnvironment } from "./stores/skinWatcher";
import { readInitialSidebarWidth, stampSidebarWidth, stampSkin, useUi } from "./stores/ui";

// Stamp data-skin + data-theme before first paint so a dark-skin user
// never sees the light palette flash in before React hydrates. The stamp
// is the skin the store resolved on load, not just the one picked by hand,
// so a sun-mode user opening a laptop after dark gets the dark skin at
// first paint.
stampSkin(useUi.getState().skin);

// Stamped before first paint, like the theme above, so a wide-mode user
// never sees the narrow column flash in before React hydrates.
let initialDocWidth = "fixed";
try {
  if (localStorage.getItem("knot.docWidth") === "wide") initialDocWidth = "wide";
} catch { /* storage unavailable */ }
document.documentElement.setAttribute("data-doc-width", initialDocWidth);

// And the sidebar width, so a user who dragged the sidebar wider never sees
// it open at the default 260px first. AppShell keeps it current from here.
stampSidebarWidth(readInitialSidebarWidth());

// Runs for the whole app lifetime, including the login, setup and share pages.
watchSkinEnvironment();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <SessionProvider>
          <RouterProvider router={router} />
          <TooltipLayer />
        </SessionProvider>
      </QueryClientProvider>
    </ErrorBoundary>
  </React.StrictMode>,
);
