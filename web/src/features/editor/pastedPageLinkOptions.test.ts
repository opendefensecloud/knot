import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";

import { shortLinksApi } from "../../lib/shortLinks.api";
import { createPastedPageLinksOptions } from "./pastedPageLinkOptions";

const PAGE_A = "11111111-1111-4111-8111-111111111111";
const TEMPLATE_T = "22222222-2222-4222-8222-222222222222";
const ARCHIVED_R = "33333333-3333-4333-8333-333333333333";
const UNKNOWN = "44444444-4444-4444-8444-444444444444";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("createPastedPageLinksOptions", () => {
  it("origin is the one given", () => {
    const options = createPastedPageLinksOptions(new QueryClient(), "https://knot.example");
    expect(options.origin).toBe("https://knot.example");
  });

  it("getPageTitle finds a page in the doc list, the templates and the archive", () => {
    const queryClient = new QueryClient();
    queryClient.setQueryData(["docs"], { ok: [{ id: PAGE_A, title: "Roadmap" }] });
    queryClient.setQueryData(["templates"], { ok: [{ id: TEMPLATE_T, title: "Weekly" }] });
    queryClient.setQueryData(["archive"], { ok: [{ id: ARCHIVED_R, title: "Old plan" }] });
    const options = createPastedPageLinksOptions(queryClient, "https://knot.example");
    expect(options.getPageTitle(PAGE_A)).toBe("Roadmap");
    expect(options.getPageTitle(TEMPLATE_T)).toBe("Weekly");
    expect(options.getPageTitle(ARCHIVED_R)).toBe("Old plan");
    expect(options.getPageTitle(UNKNOWN)).toBeNull();
  });

  it("getPageTitle is null with nothing cached or a failed list", () => {
    const queryClient = new QueryClient();
    const options = createPastedPageLinksOptions(queryClient, "https://knot.example");
    expect(options.getPageTitle(PAGE_A)).toBeNull();
    queryClient.setQueryData(["docs"], { error: { code: "internal", message: "", details: {}, status: 500 } });
    expect(options.getPageTitle(PAGE_A)).toBeNull();
  });

  it("getPageTitle reads the cache when called, not when created", () => {
    const queryClient = new QueryClient();
    const options = createPastedPageLinksOptions(queryClient, "https://knot.example");
    queryClient.setQueryData(["docs"], { ok: [{ id: PAGE_A, title: "Roadmap" }] });
    expect(options.getPageTitle(PAGE_A)).toBe("Roadmap");
  });

  it("resolveShortCode answers the page id", async () => {
    const resolveSpy = vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({ ok: { doc_id: PAGE_A } });
    const options = createPastedPageLinksOptions(new QueryClient(), "https://knot.example");
    expect(await options.resolveShortCode?.("aB3cdE2")).toBe(PAGE_A);
    expect(resolveSpy).toHaveBeenCalledWith("aB3cdE2");
  });

  it("resolveShortCode answers null for a refusal or a thrown error", async () => {
    const resolveSpy = vi.spyOn(shortLinksApi, "resolve").mockResolvedValue({
      error: { code: "short_link.not_found", message: "", details: {}, status: 404 },
    });
    const options = createPastedPageLinksOptions(new QueryClient(), "https://knot.example");
    expect(await options.resolveShortCode?.("aB3cdE2")).toBeNull();
    resolveSpy.mockRejectedValue(new Error("offline"));
    expect(await options.resolveShortCode?.("aB3cdE2")).toBeNull();
  });

  it("resolveShortCode answers null when a proxy page answers 200", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response("<html>sign in</html>", { status: 200, headers: { "content-type": "text/html" } }),
    );
    const options = createPastedPageLinksOptions(new QueryClient(), "https://knot.example");
    expect(await options.resolveShortCode?.("aB3cdE2")).toBeNull();
    // The null comes from validating the proxy's answer, not from a path
    // that never asked the server.
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(fetchSpy.mock.calls[0]![0]).toBe("/api/short-links/aB3cdE2");
  });
});
