import { Plus, Search } from "lucide-react";

import { IconButton } from "../../components/ui/IconButton";
import { useUi } from "../../stores/ui";

/**
 * The sidebar's top row: knot's mark, then Search (the ⌘K palette) and, for
 * people who can create pages, New page (the New document picker: blank or
 * from a template). Everything else moved to the tabs below and the footer,
 * so the tree starts high.
 */
export function WorkspaceHeader({ onNewDoc }: { onNewDoc?: () => void }) {
  const openPalette = useUi((s) => s.openPalette);
  return (
    <div className="flex items-center gap-2 px-3 pt-3 pb-2">
      <div
        aria-hidden
        className="h-6 w-6 rounded-md bg-fg text-bg flex items-center justify-center text-[12px] font-bold shrink-0"
      >
        K
      </div>
      <span className="text-[14px] font-semibold text-fg">knot</span>
      <div className="ml-auto flex items-center gap-0.5">
        <IconButton data-testid="sidebar-search" label="Search (⌘K)" size="sm" onClick={openPalette}>
          <Search size={15} aria-hidden />
        </IconButton>
        {onNewDoc && (
          <IconButton data-testid="new-doc" label="New page" size="sm" onClick={onNewDoc}>
            <Plus size={15} aria-hidden />
          </IconButton>
        )}
      </div>
    </div>
  );
}
