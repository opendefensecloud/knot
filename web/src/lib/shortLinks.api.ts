import * as v from "valibot";

import { apiFetch, NETWORK_ERROR, type ApiError, type ApiResult } from "./api";
import { ShortLink, ShortLinkTarget } from "./validators";

export type { ShortLink };

/** What a 200 that isn't knot's answer becomes (a proxy or sign-in page, an
 *  empty body, the wrong JSON). Not a 404, so a caller never reads it as a
 *  dead link. */
export const INVALID_RESPONSE_ERROR: ApiError = {
  code: "invalid_response",
  message: "Unexpected response from the server",
  details: {},
  status: 502,
};

/** Fetches `path` and checks an `ok` body against `schema`. Never throws: a
 *  rejected `fetch` is the `network` error, a body of the wrong shape is
 *  `invalid_response`, and a server error passes through unchanged. */
async function fetchChecked<TSchema extends v.GenericSchema>(
  path: string,
  schema: TSchema,
  opts?: { method: "POST" },
): Promise<ApiResult<v.InferOutput<TSchema>>> {
  let answer: ApiResult<unknown>;
  try {
    answer = await apiFetch<unknown>(path, opts);
  } catch {
    return { error: { ...NETWORK_ERROR } };
  }
  if ("error" in answer) return answer;
  const checked = v.safeParse(schema, answer.ok);
  if (!checked.success) return { error: { ...INVALID_RESPONSE_ERROR } };
  return { ok: checked.output };
}

export const shortLinksApi = {
  /** The page's short link, created on first use. Live pages only. */
  async getOrCreate(docId: string): Promise<ApiResult<ShortLink>> {
    return fetchChecked(`/api/docs/${encodeURIComponent(docId)}/short-link`, ShortLink, {
      method: "POST",
    });
  },
  /** The page's short link if it has one (404 `short_link.none` otherwise). */
  async get(docId: string): Promise<ApiResult<ShortLink>> {
    return fetchChecked(`/api/docs/${encodeURIComponent(docId)}/short-link`, ShortLink);
  },
  /** The page a code names, when the caller may read it. */
  async resolve(code: string): Promise<ApiResult<ShortLinkTarget>> {
    return fetchChecked(`/api/short-links/${encodeURIComponent(code)}`, ShortLinkTarget);
  },
};
