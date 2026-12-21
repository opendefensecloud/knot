import { apiFetch, type ApiResult } from "../../lib/api";
import { GraphLinks, parse } from "../../lib/validators";

export const graphApi = {
  async links(): Promise<ApiResult<GraphLinks>> {
    const r = await apiFetch<unknown>("/api/graph");
    if ("error" in r) return r;
    return { ok: parse(GraphLinks, r.ok) };
  },
};
