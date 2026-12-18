/**
 * The user's tasks: the query, ticking one off, and the urgency buckets.
 * Shared by the /tasks page and the sidebar's Tasks tab; both read the same
 * query key, so ticking in one shows in the other.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { ApiRequestError } from "../../lib/api";
import { notifyFailure } from "../../lib/limitErrors";
import { tasksApi, type Task } from "../../lib/tasks.api";
import { useUi } from "../../stores/ui";

export type Bucket = "overdue" | "today" | "week" | "later" | "none";

export const BUCKET_LABEL: Record<Bucket, string> = {
  overdue: "Overdue",
  today: "Today",
  week: "This week",
  later: "Later",
  none: "No date",
};

/** Choose the bucket for a task at the moment of render. */
export function bucketFor(t: Task, now: Date): Bucket {
  if (!t.due_at) return "none";
  const due = new Date(t.due_at);
  if (Number.isNaN(due.getTime())) return "none";
  // Compare against the start of the next day so a task due at 23:59
  // today counts as Today and not Overdue.
  const todayStart = new Date(now);
  todayStart.setHours(0, 0, 0, 0);
  const tomorrowStart = new Date(todayStart);
  tomorrowStart.setDate(tomorrowStart.getDate() + 1);
  const weekEnd = new Date(todayStart);
  weekEnd.setDate(weekEnd.getDate() + 7);
  if (due < todayStart) return "overdue";
  if (due < tomorrowStart) return "today";
  if (due < weekEnd) return "week";
  return "later";
}

export function formatDue(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

export function useTaskList(includeCompleted: boolean) {
  return useQuery({
    queryKey: ["tasks", { includeCompleted }],
    queryFn: () => tasksApi.list(includeCompleted),
    refetchOnMount: "always",
    staleTime: 0,
  });
}

/** Ticks a task on or off, optimistically; a refusal puts it back and says why. */
export function useToggleTask(includeCompleted: boolean) {
  const qc = useQueryClient();
  const notify = useUi((s) => s.notify);
  return useMutation({
    // A refusal throws, so `onError` puts the checkbox back.
    mutationFn: async (t: Task) => {
      const result = await tasksApi.setChecked(t.doc_id, t.item_index, !t.checked);
      if ("error" in result) throw new ApiRequestError(result.error);
      return result;
    },
    onMutate: async (t: Task) => {
      const key = ["tasks", { includeCompleted }] as const;
      await qc.cancelQueries({ queryKey: key });
      const prev = qc.getQueryData<ReturnType<typeof tasksApi.list> extends Promise<infer R> ? R : never>(key);
      qc.setQueryData(key, (curr: unknown) => {
        if (!curr || typeof curr !== "object" || !("ok" in curr)) return curr;
        const ok = (curr as { ok: Task[] }).ok;
        return {
          ok: ok.map((x) => (x.id === t.id ? { ...x, checked: !x.checked } : x)),
        };
      });
      return { prev };
    },
    onError: (error, _t, ctx) => {
      if (ctx?.prev) qc.setQueryData(["tasks", { includeCompleted }], ctx.prev);
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      notifyFailure(notify, error instanceof ApiRequestError ? error.apiError : null, "Couldn't update the task.");
    },
  });
}
