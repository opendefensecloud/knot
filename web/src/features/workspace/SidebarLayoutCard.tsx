import { useId } from "react";

import { useSession } from "../../auth/SessionContext";
import { Button } from "../../components/ui/Button";
import { useViewport } from "../../hooks/useViewport";
import { useUi } from "../../stores/ui";
import { useWhatsNew, useWhatsNewCardVisible } from "../about/useWhatsNew";

import { useSidebarLayout } from "./useSidebarLayout";

/**
 * Offers the new sidebar once, to everyone who has not chosen a layout yet.
 * It goes only by an answer, both stored on the account: "Try it" switches
 * to the tabs, "No thanks" keeps the classic sidebar. No close button, so
 * "closed" never has to mean either.
 *
 * Same corner and look as the What's New card, and it waits while that one
 * shows (on release day both are due), then follows without a reload.
 */
export function SidebarLayoutCard() {
  const session = useSession();
  const { chosen, setLayout } = useSidebarLayout();
  // Settled before showing, so the card does not flash in and then make way
  // for What's New on a slow connection.
  const whatsNewSettled = useWhatsNew().isFetched;
  const whatsNewShows = useWhatsNewCardVisible();
  const mobile = useViewport() === "mobile";
  const sidebarOpen = useUi((s) => s.sidebarOpen);
  const titleId = useId();

  const user = session.data && "ok" in session.data ? session.data.ok : null;
  if (!user || chosen || user.auth_kind === "bot") return null;
  if (!whatsNewSettled || whatsNewShows) return null;
  // On a phone the open menu drawer has the whole screen; the card waits.
  if (mobile && sidebarOpen) return null;

  return (
    <section
      aria-labelledby={titleId}
      data-testid="sidebar-layout-card"
      // Placed like the What's New card: see there.
      className={`fixed z-10 rounded-md border border-border bg-surface shadow-lg p-4 text-fg ${
        mobile
          ? "top-14 inset-x-3"
          : "bottom-4 left-[calc(var(--knot-sidebar-w)_+_1rem)] w-[min(18rem,calc(100vw_-_var(--knot-sidebar-w)_-_2rem))]"
      }`}
      style={{ animation: "slideIn 200ms ease-out" }}
    >
      <h2 id={titleId} className="text-sm font-semibold m-0">
        A new sidebar
      </h2>
      <p className="text-[13px] text-fg-muted m-0 mt-0.5">
        Pages, Inbox and Tasks as tabs, the rarely used pages in a footer. You can switch back any time in Settings.
      </p>
      <div className="mt-3 flex flex-wrap gap-2">
        <Button variant="primary" size="sm" data-testid="sidebar-layout-try" onClick={() => setLayout("tabs")}>
          Try it
        </Button>
        <Button size="sm" data-testid="sidebar-layout-no" onClick={() => setLayout("classic")}>
          No thanks
        </Button>
      </div>
    </section>
  );
}
