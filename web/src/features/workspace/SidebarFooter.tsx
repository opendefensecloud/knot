import { Archive, LayoutTemplate, Settings, Users, Waypoints } from "lucide-react";
import type { ReactNode } from "react";
import { Link } from "react-router-dom";

import { useSession } from "../../auth/SessionContext";
import { useWhatsNew } from "../about/useWhatsNew";

const ICON_LINK =
  "inline-flex items-center justify-center h-7 w-7 rounded text-fg-muted hover:text-fg hover:bg-muted transition-colors ease-swift duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent";

function IconLink({ to, label, testId, children }: { to: string; label: string; testId: string; children: ReactNode }) {
  return (
    <Link to={to} data-testid={testId} aria-label={label} title={label} className={ICON_LINK}>
      {children}
    </Link>
  );
}

/**
 * The sidebar's foot: who you are, the running version (links to About),
 * and the pages people open rarely: Templates, Graph, Archive (owners and editors;
 * viewers never see archived pages), Members, Settings. Sticky, so a tree
 * taller than the window doesn't carry it off the bottom.
 */
export function SidebarFooter() {
  const session = useSession();
  const user = session.data && "ok" in session.data ? session.data.ok : null;
  const canSeeArchive = user?.role === "owner" || user?.role === "editor";
  const whatsNew = useWhatsNew();
  const version = whatsNew.data && "ok" in whatsNew.data ? whatsNew.data.ok.version : null;
  const initial = (user?.display_name ?? "?").slice(0, 1).toUpperCase();

  return (
    <div className="sticky bottom-0 mt-auto bg-bg border-t border-border px-2 py-2 flex flex-wrap items-center gap-x-1.5 gap-y-1">
      <div className="flex min-w-0 flex-1 basis-24 items-center gap-1.5">
        <div
          aria-hidden
          className="h-7 w-7 rounded-full bg-accent text-accent-fg flex items-center justify-center text-[12px] font-semibold shrink-0"
        >
          {initial}
        </div>
        <div className="min-w-0 flex-1 leading-tight">
          <div className="text-[13px] font-semibold text-fg truncate" title={user?.email ?? undefined}>
            {user?.display_name ?? ""}
          </div>
          {version !== null && (
            <Link
              to="/about"
              data-testid="sidebar-version"
              className="text-[11px] text-fg-muted hover:text-fg hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent rounded"
            >
              knot {version}
            </Link>
          )}
        </div>
      </div>
      {/* Five 28px targets are 140px: more than the 200px sidebar minimum
          leaves beside the name, so there the nav drops to its own row. */}
      <nav aria-label="Workspace" className="ml-auto flex shrink-0 items-center">
        <IconLink to="/templates" label="Templates" testId="sidebar-templates">
          <LayoutTemplate size={15} aria-hidden />
        </IconLink>
        <IconLink to="/graph" label="Graph" testId="sidebar-graph">
          <Waypoints size={15} aria-hidden />
        </IconLink>
        {canSeeArchive && (
          <IconLink to="/archive" label="Archive" testId="sidebar-archive">
            <Archive size={15} aria-hidden />
          </IconLink>
        )}
        <IconLink to="/members" label="Members" testId="sidebar-members">
          <Users size={15} aria-hidden />
        </IconLink>
        <IconLink to="/settings" label="Settings" testId="sidebar-settings">
          <Settings size={15} aria-hidden />
        </IconLink>
      </nav>
    </div>
  );
}
