import { beforeEach, describe, expect, it, vi } from "vitest";

import { shortLinksApi } from "./shortLinks.api";

const PAGE_ID = "0b8f2c1e-7a4d-4e1f-9c3b-5d6e7f8a9b0c";

/** Answers every call with a fresh Response: a body can be read only once. */
function stubFetch(body: string | null, status = 200, contentType = "application/json") {
  return vi.spyOn(globalThis, "fetch").mockImplementation(
    () => Promise.resolve(new Response(body, { status, headers: { "Content-Type": contentType } })),
  );
}

beforeEach(() => {
  vi.restoreAllMocks();
});

const invalidResponse = {
  error: expect.objectContaining({ code: "invalid_response", status: 502 }) as unknown,
};

describe("shortLinksApi.resolve", () => {
  it("answers the page a valid body names", async () => {
    const spy = stubFetch(JSON.stringify({ doc_id: PAGE_ID }));
    expect(await shortLinksApi.resolve("aB3cdE2")).toEqual({ ok: { doc_id: PAGE_ID } });
    expect(spy.mock.calls[0]![0]).toBe("/api/short-links/aB3cdE2");
  });

  it.each([
    ["an html page", "<html>Sign in</html>", "text/html"],
    ["an empty object", "{}", "application/json"],
    ["null", "null", "application/json"],
    ["an array", "[]", "application/json"],
    ["the string undefined", '{"doc_id":"undefined"}', "application/json"],
    ["a number", '{"doc_id":42}', "application/json"],
    ["an empty body", "", "application/json"],
  ])("turns a body that names no page (%s) into a non-404 error", async (_name, body, type) => {
    stubFetch(body, 200, type);
    expect(await shortLinksApi.resolve("aB3cdE2")).toEqual(invalidResponse);
  });

  it("passes a 404 through", async () => {
    stubFetch('{"error":{"code":"short_link.not_found","message":"","details":{}}}', 404);
    expect(await shortLinksApi.resolve("aB3cdE2")).toEqual({
      error: expect.objectContaining({ status: 404, code: "short_link.not_found" }) as unknown,
    });
  });
});

describe.each(["get", "getOrCreate"] as const)("shortLinksApi.%s", (name) => {
  it("answers a valid link", async () => {
    const link = { code: "aB3cdE2", url: "https://knot.example/aB3cdE2" };
    const spy = stubFetch(JSON.stringify(link));
    expect(await shortLinksApi[name]("d1")).toEqual({ ok: link });
    expect(spy.mock.calls[0]![0]).toBe("/api/docs/d1/short-link");
    // get must stay a read: a POST would create a link on every look-up.
    expect(spy.mock.calls[0]![1]?.method).toBe(name === "getOrCreate" ? "POST" : "GET");
  });

  it("accepts a relative url", async () => {
    const link = { code: "aB3cdE2", url: "/aB3cdE2" };
    stubFetch(JSON.stringify(link));
    expect(await shortLinksApi[name]("d1")).toEqual({ ok: link });
  });

  it.each([
    ["no url", '{"code":"aB3cdE2"}', "application/json"],
    ["an empty url and no code", '{"url":""}', "application/json"],
    ["an html page", "<html>Sign in</html>", "text/html"],
  ])("turns a body with %s into a non-404 error", async (_label, body, type) => {
    stubFetch(body, 200, type);
    expect(await shortLinksApi[name]("d1")).toEqual(invalidResponse);
  });
});

describe("shortLinksApi when the network fails", () => {
  it("never throws", async () => {
    vi.spyOn(globalThis, "fetch").mockRejectedValue(new TypeError("Failed to fetch"));
    const networkError = {
      error: expect.objectContaining({ code: "network", status: 0 }) as unknown,
    };
    expect(await shortLinksApi.resolve("aB3cdE2")).toEqual(networkError);
    expect(await shortLinksApi.get("d1")).toEqual(networkError);
    expect(await shortLinksApi.getOrCreate("d1")).toEqual(networkError);
  });
});
