import type { MouseEvent } from "react";

import type { Graph, GraphNode } from "./buildGraph";
import { linkLists } from "./buildGraph";
import { copy } from "./copy";

/** A plain left click opens the page client-side; a modified click (new
 *  tab, new window, download) is left to the browser, which the real
 *  `href` serves. */
export function isPlainPrimaryClick(event: MouseEvent): boolean {
  return event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey;
}

export function PageAnchor({
  node,
  onOpen,
  className,
  testId,
}: {
  node: Pick<GraphNode, "id" | "title">;
  onOpen: (id: string) => void;
  className?: string;
  testId?: string;
}) {
  return (
    <a
      href={`/doc/${node.id}`}
      data-testid={testId}
      className={className}
      onClick={(event) => {
        if (!isPlainPrimaryClick(event)) return;
        event.preventDefault();
        onOpen(node.id);
      }}
    >
      {node.title.trim() === "" ? copy.untitled : node.title}
    </a>
  );
}

const LINK_CLASS =
  "text-accent hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent rounded";

function LinkList({
  heading,
  nodes,
  onOpen,
  testId,
}: {
  heading: string;
  nodes: GraphNode[];
  onOpen: (id: string) => void;
  testId: string;
}) {
  return (
    <section data-testid={testId} className="mt-2">
      <h3 className="m-0 text-[11px] font-semibold uppercase tracking-wide text-fg-muted">{heading}</h3>
      {nodes.length === 0 ? (
        <p className="m-0 text-[13px] text-fg-muted">{copy.none}</p>
      ) : (
        <ul className="m-0 list-none p-0 text-[13px]">
          {nodes.map((node) => (
            <li key={node.id} className="truncate">
              <PageAnchor node={node} onOpen={onOpen} className={LINK_CLASS} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** The pages one page links to and is linked from, as real links. */
export function LinkLists({
  graph,
  id,
  onOpen,
}: {
  graph: Graph;
  id: string;
  onOpen: (id: string) => void;
}) {
  const { linksTo, linkedFrom } = linkLists(graph, id);
  return (
    <>
      <LinkList heading={copy.linksTo} nodes={linksTo} onOpen={onOpen} testId="graph-links-to" />
      <LinkList heading={copy.linkedFrom} nodes={linkedFrom} onOpen={onOpen} testId="graph-linked-from" />
    </>
  );
}
