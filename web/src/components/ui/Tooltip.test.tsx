/**
 * The app-wide tooltip: any element with `data-tooltip` gets a quick hint on
 * hover or keyboard focus. The browser's own `title` hint waits about a
 * second and restarts whenever the pointer moves.
 */

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { IconButton } from "./IconButton";
import { TooltipLayer } from "./Tooltip";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function setup() {
  render(
    <>
      <TooltipLayer />
      <button type="button" data-tooltip="Copy a short link">A</button>
      <button type="button" data-tooltip="History">B</button>
    </>,
  );
  return { a: screen.getByText("A"), b: screen.getByText("B") };
}

const hover = (el: Element) => fireEvent.pointerOver(el, { pointerType: "mouse" });
const tip = () => screen.queryByRole("tooltip", { hidden: true });

describe("tooltip layer", () => {
  it("shows the hint a quarter second after the pointer arrives, not a second", () => {
    const { a } = setup();
    hover(a);
    act(() => { vi.advanceTimersByTime(100); });
    expect(tip()).toBeNull();
    act(() => { vi.advanceTimersByTime(200); });
    expect(tip()).toHaveTextContent("Copy a short link");
  });

  it("hides the hint when the pointer leaves", () => {
    const { a } = setup();
    hover(a);
    act(() => { vi.advanceTimersByTime(300); });
    fireEvent.pointerOut(a, { pointerType: "mouse", relatedTarget: document.body });
    expect(tip()).toBeNull();
  });

  it("moving on to the next button while a hint shows swaps it at once", () => {
    const { a, b } = setup();
    hover(a);
    act(() => { vi.advanceTimersByTime(300); });
    fireEvent.pointerOut(a, { pointerType: "mouse", relatedTarget: b });
    hover(b);
    expect(tip()).toHaveTextContent("History");
  });

  it("shows the hint on keyboard focus and hides it on a click", () => {
    const { a } = setup();
    fireEvent.keyDown(document.body, { key: "Tab" });
    fireEvent.focusIn(a);
    act(() => { vi.advanceTimersByTime(300); });
    expect(tip()).toHaveTextContent("Copy a short link");
    fireEvent.pointerDown(a, { pointerType: "mouse" });
    expect(tip()).toBeNull();
  });

  it("shows nothing for a touch", () => {
    const { a } = setup();
    fireEvent.pointerOver(a, { pointerType: "touch" });
    act(() => { vi.advanceTimersByTime(1000); });
    expect(tip()).toBeNull();
  });
});

describe("tooltip layer, edge cases", () => {
  it("moving onto the icon inside the button doesn't restart the wait", () => {
    render(
      <>
        <TooltipLayer />
        <button type="button" data-tooltip="History">
          <svg data-testid="icon" />
        </button>
      </>,
    );
    const btn = screen.getByRole("button");
    hover(btn);
    act(() => { vi.advanceTimersByTime(150); });
    fireEvent.pointerOut(btn, { pointerType: "mouse", relatedTarget: screen.getByTestId("icon") });
    hover(screen.getByTestId("icon"));
    act(() => { vi.advanceTimersByTime(150); });
    expect(tip()).toHaveTextContent("History");
  });

  it("after its element leaves the page, the next hint waits again", () => {
    function Page({ first }: { first: boolean }) {
      return (
        <>
          <TooltipLayer />
          {first && <button type="button" data-tooltip="Gone">A</button>}
          <button type="button" data-tooltip="Next">B</button>
        </>
      );
    }
    const { rerender } = render(<Page first />);
    hover(screen.getByText("A"));
    act(() => { vi.advanceTimersByTime(300); });
    rerender(<Page first={false} />);
    act(() => { vi.advanceTimersByTime(1000); });
    expect(tip()).toBeNull();
    hover(screen.getByText("B"));
    expect(tip()).toBeNull();
    act(() => { vi.advanceTimersByTime(300); });
    expect(tip()).toHaveTextContent("Next");
  });

  it("a hint whose label empties and returns shows again without leaving", async () => {
    function Page({ label }: { label?: string }) {
      return (
        <>
          <TooltipLayer />
          <button type="button" data-tooltip={label}>A</button>
        </>
      );
    }
    const { rerender } = render(<Page label="Why" />);
    const a = screen.getByText("A");
    hover(a);
    act(() => { vi.advanceTimersByTime(300); });
    rerender(<Page />);
    // The label watch reports in a microtask.
    await act(async () => {});
    expect(tip()).toBeNull();
    rerender(<Page label="Why now" />);
    hover(a);
    act(() => { vi.advanceTimersByTime(300); });
    expect(tip()).toHaveTextContent("Why now");
  });

  it("only a scroll that moves the element hides its hint", () => {
    render(
      <>
        <TooltipLayer />
        <div data-testid="pane"><p>other</p></div>
        <button type="button" data-tooltip="Stay">A</button>
      </>,
    );
    hover(screen.getByText("A"));
    act(() => { vi.advanceTimersByTime(300); });
    fireEvent.scroll(screen.getByTestId("pane"));
    expect(tip()).toHaveTextContent("Stay");
    fireEvent.scroll(document);
    expect(tip()).toBeNull();
  });
});

describe("IconButton", () => {
  it("uses the quick hint instead of the browser's slow one", () => {
    render(<IconButton label="History">H</IconButton>);
    const btn = screen.getByRole("button", { name: "History" });
    expect(btn).toHaveAttribute("data-tooltip", "History");
    expect(btn).not.toHaveAttribute("title");
  });
});
