import { useSidebarLayout, type SidebarLayout } from "./useSidebarLayout";

const OPTIONS: { layout: SidebarLayout; label: string; hint: string }[] = [
  { layout: "classic", label: "Classic", hint: "Search, Inbox and every page in a list above the tree." },
  { layout: "tabs", label: "Tabs", hint: "Pages, Inbox and Tasks as tabs, the rarely used pages in a footer." },
];

/**
 * Settings → Appearance → Sidebar. Saved on the account at once, so it
 * follows the person to every device. Choosing here also answers the
 * one-time offer of the new sidebar.
 */
export function SidebarLayoutPicker() {
  const { layout, setLayout } = useSidebarLayout();
  return (
    <fieldset className="m-0 p-0 border-0 min-w-0">
      <legend className="text-sm text-fg p-0 mb-2">Sidebar</legend>
      <div className="grid gap-2 sm:grid-cols-2">
        {OPTIONS.map((o) => (
          <label
            key={o.layout}
            className="relative flex gap-2 items-start rounded border border-border bg-bg px-3 py-2 cursor-pointer hover:bg-muted has-[:checked]:border-accent has-[:focus-visible]:outline has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-accent"
          >
            <input
              type="radio"
              name="sidebar-layout"
              value={o.layout}
              data-testid={`sidebar-layout-${o.layout}`}
              checked={layout === o.layout}
              onChange={() => setLayout(o.layout)}
              className="mt-1 accent-accent"
            />
            <span>
              <span className="block text-sm font-medium text-fg">{o.label}</span>
              <span className="block text-[13px] text-fg-muted">{o.hint}</span>
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
