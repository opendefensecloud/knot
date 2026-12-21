import { useId, useMemo, useState, type KeyboardEvent } from "react";

import { pageLinkCandidates } from "../editor/pageLinkCandidates";
import type { Graph } from "./buildGraph";
import { copy } from "./copy";

/** A combobox over the graph's page titles, ranked as the `[[` picker ranks
 *  them. Same ARIA pattern as the member picker. */
export function PageFinder({ graph, onPick }: { graph: Graph; onPick: (id: string) => void }) {
  const listboxId = useId();
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [highlightIndex, setHighlightIndex] = useState(0);

  const pages = useMemo(
    () => graph.nodes.map((node) => ({ id: node.id, title: node.title, parent_id: node.parentId })),
    [graph],
  );
  const candidates = useMemo(() => pageLinkCandidates(pages, query, null), [pages, query]);
  const activeIndex = Math.max(0, Math.min(highlightIndex, candidates.length - 1));
  const listShown = open && candidates.length > 0;

  const pick = (id: string) => {
    onPick(id);
    setQuery("");
    setHighlightIndex(0);
    setOpen(false);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      const step = event.key === "ArrowDown" ? 1 : -1;
      setHighlightIndex(Math.max(0, Math.min(activeIndex + step, candidates.length - 1)));
    } else if (event.key === "Enter") {
      const highlighted = candidates[activeIndex];
      if (listShown && highlighted) {
        event.preventDefault();
        pick(highlighted.id);
      }
    } else if (event.key === "Escape" && open) {
      event.preventDefault();
      setOpen(false);
    }
  };

  return (
    <div className="relative min-w-[12rem] flex-1">
      <input
        type="text"
        role="combobox"
        data-testid="graph-find"
        aria-label={copy.find}
        aria-autocomplete="list"
        aria-expanded={listShown}
        aria-controls={listShown ? listboxId : undefined}
        aria-activedescendant={listShown ? `${listboxId}-${activeIndex}` : undefined}
        placeholder={copy.findPlaceholder}
        autoComplete="off"
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
          setHighlightIndex(0);
          setOpen(true);
        }}
        onFocus={() => setOpen(true)}
        onClick={() => setOpen(true)}
        onBlur={() => {
          setOpen(false);
          setQuery("");
        }}
        onKeyDown={onKeyDown}
        className="h-8 w-full rounded border border-border bg-bg px-2 text-sm text-fg placeholder:text-fg-muted focus:outline-none focus:ring-2 focus:ring-accent"
      />
      {open && (
        <div className="absolute left-0 right-0 top-full z-20 mt-1 max-h-60 overflow-y-auto rounded-md border border-border bg-surface shadow-lg">
          {listShown ? (
            <ul id={listboxId} role="listbox" aria-label={copy.find} className="m-0 list-none p-0">
              {candidates.map((candidate, index) => (
                <li
                  key={candidate.id}
                  id={`${listboxId}-${index}`}
                  role="option"
                  data-testid="graph-find-option"
                  aria-selected={index === activeIndex}
                  // mousedown, not click: the input's blur would close the list first.
                  onMouseDown={(event) => {
                    event.preventDefault();
                    pick(candidate.id);
                  }}
                  onMouseMove={() => setHighlightIndex(index)}
                  className={`cursor-pointer px-3 py-1.5 text-sm text-fg ${index === activeIndex ? "bg-muted" : ""}`}
                >
                  <span className="font-medium">{candidate.title}</span>
                  {candidate.path.length > 0 && (
                    <span className="ml-2 text-[12px] text-fg-muted">{candidate.path.join(" / ")}</span>
                  )}
                </li>
              ))}
            </ul>
          ) : (
            <p role="status" className="m-0 px-3 py-2 text-[13px] text-fg-muted">
              {copy.findNoMatch}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
