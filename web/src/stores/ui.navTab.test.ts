/** The navigation sidebar remembers which tab (Pages, Inbox, Tasks) was open, per browser. */
import { beforeEach, describe, expect, it } from "vitest";

import { readInitialNavTab, useUi } from "./ui";

beforeEach(() => localStorage.clear());

describe("navigation sidebar tab", () => {
  it("starts on Pages when nothing is stored", () => {
    expect(readInitialNavTab()).toBe("pages");
  });

  it("restores the stored tab", () => {
    localStorage.setItem("knot.navTab", "tasks");
    expect(readInitialNavTab()).toBe("tasks");
  });

  it("falls back to Pages for an unknown value", () => {
    localStorage.setItem("knot.navTab", "bogus");
    expect(readInitialNavTab()).toBe("pages");
  });

  it("persists a tab change", () => {
    useUi.getState().setNavTab("inbox");
    expect(useUi.getState().navTab).toBe("inbox");
    expect(localStorage.getItem("knot.navTab")).toBe("inbox");
  });
});
