import { useMutation, useQueryClient } from "@tanstack/react-query";

import { useSession } from "../../auth/SessionContext";
import type { Session } from "../../auth/session.api";
import { apiFetch, ApiRequestError, type ApiError } from "../../lib/api";
import { useUi } from "../../stores/ui";

export type SidebarLayout = "classic" | "tabs";

type SessionData = { ok: Session } | { error: ApiError };

const SESSION_KEY = ["session"];

export const sidebarLayoutApi = {
  set(layout: SidebarLayout) {
    return apiFetch<void>("/api/me/sidebar-layout", { method: "PUT", body: { layout } });
  },
};

/**
 * The sidebar layout on the person's account. Only an explicit "tabs" shows
 * the new sidebar; anything else (not chosen, loading, failed) is classic, so
 * nobody gets the new one by surprise. `chosen` is false only while the
 * account says "not chosen yet", which is when the one-time offer shows.
 *
 * `setLayout` switches at once and saves; a refused save puts the old layout
 * back and says so.
 */
export function useSidebarLayout(): {
  layout: SidebarLayout;
  chosen: boolean;
  setLayout: (layout: SidebarLayout) => void;
} {
  const session = useSession();
  const qc = useQueryClient();
  const notify = useUi((s) => s.notify);
  const stored = session.data && "ok" in session.data ? session.data.ok.sidebar_layout : undefined;

  const { mutate } = useMutation({
    // One save after the other: two quick switches must reach the server in
    // the order they were made, or the account could keep the first.
    scope: { id: "sidebar-layout" },
    mutationFn: async (layout: SidebarLayout) => {
      const r = await sidebarLayoutApi.set(layout);
      if ("error" in r) throw new ApiRequestError(r.error);
    },
    onMutate: async (layout: SidebarLayout) => {
      await qc.cancelQueries({ queryKey: SESSION_KEY });
      const prev = qc.getQueryData<SessionData>(SESSION_KEY);
      qc.setQueryData<SessionData>(SESSION_KEY, (curr) =>
        curr && "ok" in curr ? { ok: { ...curr.ok, sidebar_layout: layout } } : curr,
      );
      return { prev };
    },
    onError: (_e, _layout, ctx) => {
      if (ctx?.prev) qc.setQueryData(SESSION_KEY, ctx.prev);
      void qc.invalidateQueries({ queryKey: SESSION_KEY });
      notify("error", "Couldn't change the sidebar.");
    },
    // Once the last pending switch is saved, take the account's word for it;
    // a session refetch that raced a save may have written the old value back.
    onSettled: () => {
      if (qc.isMutating({ predicate: (m) => m.options.scope?.id === "sidebar-layout" }) <= 1) {
        void qc.invalidateQueries({ queryKey: SESSION_KEY });
      }
    },
  });

  return { layout: stored === "tabs" ? "tabs" : "classic", chosen: stored !== null, setLayout: mutate };
}
