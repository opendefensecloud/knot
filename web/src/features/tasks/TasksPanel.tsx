/**
 * The sidebar's Tasks tab: the user's open tasks, most urgent first, to
 * tick off or open. Opening one switches the sidebar back to Pages, so the
 * tree shows where you landed. "All tasks" goes to the full page.
 */
import { Calendar, Square } from "lucide-react";
import { Link } from "react-router-dom";

import type { Task } from "../../lib/tasks.api";
import { useUi } from "../../stores/ui";
import { bucketFor, formatDue, useTaskList, useToggleTask, type Bucket } from "./useTasks";

/** How many tasks the tab lists before "All tasks". */
const TASKS_PANEL_LIMIT = 15;
const ORDER: Bucket[] = ["overdue", "today", "week", "later", "none"];

export function TasksPanel() {
  const list = useTaskList(false);
  const toggle = useToggleTask(false);
  const setNavTab = useUi((s) => s.setNavTab);

  const loaded = list.data && "ok" in list.data ? list.data.ok : null;
  const now = new Date();
  const open = (loaded ?? [])
    .filter((t) => !t.checked)
    .map((t) => ({ t, b: bucketFor(t, now) }))
    .sort((x, y) => ORDER.indexOf(x.b) - ORDER.indexOf(y.b))
    .slice(0, TASKS_PANEL_LIMIT);

  return (
    <div data-testid="tasks-panel" className="py-1">
      {list.isLoading && <p className="px-4 py-2 text-[12px] text-fg-muted m-0">Loading…</p>}
      {list.data && "error" in list.data && (
        <p className="px-4 py-2 text-[12px] text-destructive m-0">Couldn't load your tasks.</p>
      )}
      {loaded && open.length === 0 && <p className="px-4 py-2 text-[12px] text-fg-muted m-0">No open tasks.</p>}
      <ul className="m-0 p-0 list-none">
        {open.map(({ t, b }) => (
          <TaskRow key={t.id} task={t} bucket={b} onToggle={() => toggle.mutate(t)} onOpen={() => setNavTab("pages")} />
        ))}
      </ul>
      <Link
        to="/tasks"
        className="inline-block mx-2 mt-1 px-2 py-1.5 rounded text-[12px] text-fg-muted hover:text-fg hover:bg-muted transition-colors ease-swift duration-150"
      >
        All tasks
      </Link>
    </div>
  );
}

function TaskRow({ task: t, bucket, onToggle, onOpen }: { task: Task; bucket: Bucket; onToggle: () => void; onOpen: () => void }) {
  const text = t.text || "(no text)";
  return (
    <li data-testid="task-row" className="mx-2 px-2 py-1.5 rounded flex items-start gap-2 hover:bg-muted transition-colors ease-swift duration-150">
      <button
        type="button"
        role="checkbox"
        aria-checked={t.checked}
        aria-label={text}
        data-testid="task-checkbox"
        onClick={onToggle}
        className="mt-0.5 shrink-0 text-fg-muted hover:text-fg rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
      >
        <Square size={15} aria-hidden />
      </button>
      <div className="min-w-0 flex-1">
        <Link to={`/doc/${t.doc_id}`} onClick={onOpen} className="block text-[13px] text-fg hover:underline">
          {text}
        </Link>
        <span className="flex items-center gap-1.5 text-[12px] text-fg-muted min-w-0">
          <span className="truncate">{t.doc_title}</span>
          {t.due_at && (
            <span
              data-testid="task-due"
              className={`shrink-0 inline-flex items-center gap-1 px-1 rounded ${
                bucket === "overdue"
                  ? "bg-destructive/15 text-destructive"
                  : bucket === "today"
                    ? "bg-amber-500/15 text-amber-600"
                    : "bg-muted text-fg-muted"
              }`}
            >
              <Calendar size={10} aria-hidden />
              {formatDue(t.due_at)}
            </span>
          )}
        </span>
      </div>
    </li>
  );
}
