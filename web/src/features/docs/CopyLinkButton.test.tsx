import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { shortLinksApi } from "../../lib/shortLinks.api";
import { useUi } from "../../stores/ui";

import { CopyLinkButton } from "./CopyLinkButton";

const LINK = { code: "k3x9Fa7", url: "https://knot.example/k3x9Fa7" };
const writeText = vi.fn<(s: string) => Promise<void>>();
const notFound = {
  error: { code: "short_link.none", message: "", details: {}, status: 404 },
};

beforeEach(() => {
  writeText.mockReset().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("CopyLinkButton", () => {
  it("copies the short link of a live page", async () => {
    const getOrCreate = vi.spyOn(shortLinksApi, "getOrCreate").mockResolvedValue({ ok: LINK });
    const notify = vi.fn();
    useUi.setState({ notify });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(LINK.url));
    expect(getOrCreate).toHaveBeenCalledWith("d1");
    expect(notify).toHaveBeenCalledWith("info", "Copied!");
  });

  it("copies the existing short link of an archived page", async () => {
    const get = vi.spyOn(shortLinksApi, "get").mockResolvedValue({ ok: LINK });
    const getOrCreate = vi.spyOn(shortLinksApi, "getOrCreate");
    render(<CopyLinkButton docId="d1" archived />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(LINK.url));
    expect(get).toHaveBeenCalledWith("d1");
    expect(getOrCreate).not.toHaveBeenCalled();
  });

  it("copies the long link of an archived page without one", async () => {
    vi.spyOn(shortLinksApi, "get").mockResolvedValue(notFound);
    render(<CopyLinkButton docId="d1" archived />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(`${window.location.origin}/doc/d1`));
  });

  it("hands the clipboard its write inside the click, before the link arrives", async () => {
    // WebKit refuses a clipboard write that starts after an await, so the
    // write must be requested in the click itself, with the text to follow.
    let release: (v: { ok: typeof LINK }) => void = () => {};
    vi.spyOn(shortLinksApi, "getOrCreate").mockReturnValue(
      new Promise((r) => {
        release = r;
      }),
    );
    const write = vi.fn<(items: unknown[]) => Promise<void>>().mockResolvedValue(undefined);
    class FakeItem {
      constructor(public items: Record<string, Promise<Blob>>) {}
    }
    vi.stubGlobal("ClipboardItem", FakeItem);
    Object.defineProperty(navigator, "clipboard", { value: { writeText, write }, configurable: true });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    expect(write).toHaveBeenCalledTimes(1);
    release({ ok: LINK });
    const item = write.mock.calls[0]![0][0] as FakeItem;
    expect(await (await item.items["text/plain"]!).text()).toBe(LINK.url);
    vi.unstubAllGlobals();
  });

  it("shows the rate-limit text when getting the link is refused", async () => {
    vi.spyOn(shortLinksApi, "getOrCreate").mockResolvedValue({
      error: { code: "rate.limited", message: "too many requests", details: { retry_after_secs: 8 }, status: 429 },
    });
    const notify = vi.fn();
    useUi.setState({ notify });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() =>
      expect(notify).toHaveBeenCalledExactlyOnceWith("warn", "You're doing that too fast. Try again in 8 s.", {
        key: "limit",
      }),
    );
    expect(writeText).not.toHaveBeenCalled();
  });

  it("says it couldn't get a link for any other failure", async () => {
    vi.spyOn(shortLinksApi, "getOrCreate").mockResolvedValue({
      error: { code: "internal", message: "", details: {}, status: 500 },
    });
    const notify = vi.fn();
    useUi.setState({ notify });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() =>
      expect(notify).toHaveBeenCalledExactlyOnceWith("error", "Couldn't get a link for this page."),
    );
  });

  it("a proxy page answering 200 copies nothing and says so", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(
      () => Promise.resolve(new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } })),
    );
    const notify = vi.fn();
    useUi.setState({ notify });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() => expect(notify).toHaveBeenCalled());
    expect(notify).toHaveBeenCalledExactlyOnceWith("error", "Couldn't get a link for this page.");
    expect(writeText).not.toHaveBeenCalled();
  });

  it("offline copies nothing and says so", async () => {
    vi.spyOn(globalThis, "fetch").mockRejectedValue(new TypeError("Failed to fetch"));
    const notify = vi.fn();
    useUi.setState({ notify });
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    await waitFor(() => expect(notify).toHaveBeenCalled());
    expect(notify).toHaveBeenCalledExactlyOnceWith("error", "Couldn't get a link for this page.");
    expect(writeText).not.toHaveBeenCalled();
  });

  it("falls back to showing the link when the clipboard refuses", async () => {
    vi.spyOn(shortLinksApi, "getOrCreate").mockResolvedValue({ ok: LINK });
    writeText.mockRejectedValue(new Error("denied"));
    render(<CopyLinkButton docId="d1" archived={false} />);
    fireEvent.click(screen.getByTestId("copy-link"));
    const field = await screen.findByTestId("copy-link-fallback");
    expect((field as HTMLInputElement).value).toBe(LINK.url);
  });
});
