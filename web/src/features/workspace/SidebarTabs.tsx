import { Bell, CheckSquare, Files } from "lucide-react";
import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";

import { useUi, type NavTab } from "../../stores/ui";
import { InboxPanel } from "../notifications/InboxPanel";
import { formatBadge, useUnreadCount } from "../notifications/useNotifications";
import { TasksPanel } from "../tasks/TasksPanel";

const TABS: { tab: NavTab; label: string; testId: string; icon: ReactNode }[] = [
  { tab: "pages", label: "Pages", testId: "sidebar-pages", icon: <Files size={14} aria-hidden /> },
  { tab: "inbox", label: "Inbox", testId: "sidebar-inbox", icon: <Bell size={14} aria-hidden /> },
  { tab: "tasks", label: "Tasks", testId: "sidebar-tasks", icon: <CheckSquare size={14} aria-hidden /> },
];

/**
 * Pages · Inbox · Tasks. The Pages panel (`pages`: favorites and the tree)
 * stays mounted while another tab shows, so the tree keeps its expanded rows
 * and drag state; Inbox and Tasks load only while open. (The scroll position
 * needs no keeping: the tabs scroll with the tree, so switching tabs happens
 * with the sidebar scrolled up to them anyway.)
 *
 * A WAI-ARIA tablist with automatic activation: the arrow keys, Home and
 * End move between tabs and select them.
 */
export function SidebarTabs({ pages }: { pages: ReactNode }) {
  const active = useUi((s) => s.navTab);
  const setNavTab = useUi((s) => s.setNavTab);
  const unread = useUnreadCount();
  const badge = unread.data ? formatBadge(unread.data.count, unread.data.capped) : "";
  const id = useId();
  const tabRefs = useRef<Partial<Record<NavTab, HTMLButtonElement | null>>>({});

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    const i = TABS.findIndex((t) => t.tab === active);
    let next: number;
    if (e.key === "ArrowRight") next = (i + 1) % TABS.length;
    else if (e.key === "ArrowLeft") next = (i - 1 + TABS.length) % TABS.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = TABS.length - 1;
    else return;
    e.preventDefault();
    const tab = TABS[next]!.tab;
    setNavTab(tab);
    tabRefs.current[tab]?.focus();
  }

  return (
    <>
      <div
        role="tablist"
        aria-label="Sidebar"
        onKeyDown={onKeyDown}
        className="flex mx-3 mb-1 border-b border-border"
      >
        {TABS.map(({ tab, label, testId, icon }) => {
          const selected = tab === active;
          const name = tab === "inbox" && badge !== "" ? `${label}, ${badge} unread` : label;
          return (
            <button
              key={tab}
              ref={(el) => {
                tabRefs.current[tab] = el;
              }}
              type="button"
              role="tab"
              id={`${id}-${tab}-tab`}
              aria-controls={`${id}-${tab}-panel`}
              aria-selected={selected}
              aria-label={name}
              tabIndex={selected ? 0 : -1}
              data-testid={testId}
              onClick={() => setNavTab(tab)}
              className={`flex-1 min-w-0 inline-flex items-center justify-center gap-1.5 h-9 -mb-px border-b-2 text-[13px] whitespace-nowrap transition-colors ease-swift duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent rounded-t ${
                selected ? "border-accent text-fg font-semibold" : "border-transparent text-fg-muted hover:text-fg"
              }`}
            >
              {icon}
              <span className="truncate">{label}</span>
              {tab === "inbox" && badge !== "" && (
                <span
                  data-testid="inbox-badge"
                  aria-hidden
                  className="min-w-[16px] h-4 px-1 rounded-full bg-accent text-accent-fg text-[10px] font-semibold leading-4 text-center"
                >
                  {badge}
                </span>
              )}
            </button>
          );
        })}
      </div>
      <div
        role="tabpanel"
        id={`${id}-pages-panel`}
        aria-labelledby={`${id}-pages-tab`}
        hidden={active !== "pages"}
        // A display class would override `hidden` (author CSS beats the UA
        // stylesheet's [hidden] rule), so it is set only while shown.
        className={active === "pages" ? "flex flex-col flex-1" : undefined}
      >
        {pages}
      </div>
      {active === "inbox" && (
        <div role="tabpanel" id={`${id}-inbox-panel`} aria-labelledby={`${id}-inbox-tab`}>
          <InboxPanel />
        </div>
      )}
      {active === "tasks" && (
        <div role="tabpanel" id={`${id}-tasks-panel`} aria-labelledby={`${id}-tasks-tab`}>
          <TasksPanel />
        </div>
      )}
    </>
  );
}
