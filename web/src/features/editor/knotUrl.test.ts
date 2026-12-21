import { describe, expect, it } from "vitest";

import { instancePageLink, parseKnotUrl } from "./knotUrl";

const ORIGIN = "http://localhost:3000";
const ID = "0b8f2c1e-7a4d-4e1f-9c3b-5d6e7f8a9b0c";
const ID_UPPER = ID.toUpperCase();

describe("parseKnotUrl", () => {
  it.each([
    `${ORIGIN}/doc/${ID}`,
    `${ORIGIN}/doc/${ID}/permissions`,
    `${ORIGIN}/doc/${ID}?x`,
    `${ORIGIN}/doc/${ID}#h`,
    `${ORIGIN}/doc/${ID.toUpperCase()}`,
  ])("doc URL with trailing parts: %s", (url) => {
    expect(parseKnotUrl(url, ORIGIN)).toEqual({ kind: "doc", id: ID });
  });

  it("short code", () => {
    expect(parseKnotUrl(`${ORIGIN}/aB3cdE2`, ORIGIN)).toEqual({ kind: "short", code: "aB3cdE2" });
  });

  it("/doc/<uuid>/audit is still the page", () => {
    expect(parseKnotUrl(`${ORIGIN}/doc/${ID}/audit`, ORIGIN)).toEqual({ kind: "doc", id: ID });
  });

  it.each([
    // other origins: host, port and scheme each count
    `https://knot.example/doc/${ID}`,
    `http://localhost:3001/doc/${ID}`,
    `https://localhost:3000/doc/${ID}`,
    "https://knot.example/aB3cdE2",
    // non-UUID doc ids
    `${ORIGIN}/doc/not-a-uuid`,
    `${ORIGIN}/doc/${ID}0`,
    `${ORIGIN}/doc/x${ID}`,
    `${ORIGIN}/doc/`,
    `${ORIGIN}/x/doc/${ID}`,
    // non-code paths, and the app's own routes
    `${ORIGIN}/`,
    `${ORIGIN}/tasks`,
    `${ORIGIN}/graph`,
    `${ORIGIN}/archive`,
    `${ORIGIN}/templates`,
    `${ORIGIN}/settings`,
    `${ORIGIN}/p/aB3cdE2`,
    `${ORIGIN}/aB3cdE2/x`,
    `${ORIGIN}/abcdefg`, // no digit
    `${ORIGIN}/aB3cdE0`, // look-alike 0
    `${ORIGIN}/aB3cdE22`, // too long
    // not URLs, and other schemes
    "not a url",
    "",
    `knot://doc/${ID}`,
    `mailto:someone@localhost`,
  ])("rejects %s", (url) => {
    expect(parseKnotUrl(url, ORIGIN)).toBeNull();
  });
});

describe("instancePageLink", () => {
  it("instancePageLink reads same-origin and host-less page addresses", () => {
    expect(instancePageLink(`${ORIGIN}/doc/${ID_UPPER}/permissions?x=1#h`, ORIGIN)).toEqual({
      id: ID,
      path: `/doc/${ID}/permissions?x=1#h`,
    });
    expect(instancePageLink(`/doc/${ID}`, ORIGIN)).toEqual({ id: ID, path: `/doc/${ID}` });
  });

  it.each([
    `https://other.example/doc/${ID}`,
    `//localhost:3000/doc/${ID}`,
    `doc/${ID}`,
    `${ORIGIN}/aB3cdE2`,
    `${ORIGIN}/docs/${ID}`,
    `knot://doc/${ID}`,
    "javascript:alert(1)",
    "",
  ])("instancePageLink rejects everything else: %s", (href) => {
    expect(instancePageLink(href, ORIGIN)).toBeNull();
  });
});
