import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import { CopyLinkButton } from "./CopyLinkButton";

afterEach(cleanup);

it("Copy link shows only its icon, with the quick hint and its name kept", () => {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <CopyLinkButton docId="doc-1" archived={false} />
    </QueryClientProvider>,
  );
  const btn = screen.getByRole("button", { name: "Copy link" });
  expect(btn).not.toHaveTextContent("Copy link");
  expect(btn).toHaveAttribute("data-tooltip", "Copy a short link to this page");
  expect(btn).not.toHaveAttribute("title");
});
