import { autoUpdate, computePosition, flip, offset, shift } from "@floating-ui/dom";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

/** How long the pointer rests on an element before its hint shows, in ms. */
export const TOOLTIP_DELAY_MS = 250;
/** After a hint hides, the next one shows at once for this long, in ms. */
const WARM_MS = 400;
/** How often a shown hint checks that its element is still on the page, in ms. */
const PRESENCE_CHECK_MS = 200;

type Tip = { anchor: HTMLElement; text: string };

const anchorOf = (target: EventTarget | null): HTMLElement | null =>
  target instanceof Element ? (target.closest<HTMLElement>("[data-tooltip]") ?? null) : null;

/**
 * The app's one tooltip. Any element with a non-empty `data-tooltip` gets a
 * hint a quarter second after a mouse or pen rests on it, or when the
 * keyboard moves focus onto it. It replaces the `title` attribute, whose
 * browser hint waits about a second and restarts whenever the pointer
 * moves. Moving on to the next element while a hint shows swaps it at once,
 * so a toolbar reads quickly.
 *
 * Mounted once at the root. `data-tooltip` is only the visible hint, for
 * the pointer: an element still needs its own accessible name
 * (`aria-label`), and a hint that adds information (an exact time, why a
 * button is disabled) also needs `aria-description` or `sr-only` text.
 */
export function TooltipLayer() {
  const [tip, setTip] = useState<Tip | null>(null);
  const tipRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let pending: HTMLElement | null = null;
    let current: HTMLElement | null = null;
    let warmUntil = 0;
    let keyboard = false;
    // While a hint shows: its element's label, and whether it is still on
    // the page (a re-render can drop it without any pointer event).
    let labelWatch: MutationObserver | null = null;
    let presenceCheck: number | undefined;

    const stopWatching = () => {
      labelWatch?.disconnect();
      labelWatch = null;
      window.clearInterval(presenceCheck);
    };
    const hide = (warm: boolean) => {
      clearTimeout(timer);
      pending = null;
      stopWatching();
      warmUntil = current && warm ? Date.now() + WARM_MS : 0;
      current = null;
      setTip(null);
    };
    const show = (anchor: HTMLElement) => {
      pending = null;
      const text = anchor.dataset.tooltip?.trim();
      if (!text || !anchor.isConnected) return;
      stopWatching();
      current = anchor;
      setTip({ anchor, text });
      labelWatch = new MutationObserver(() => {
        const next = anchor.dataset.tooltip?.trim();
        if (!next) hide(false);
        else setTip({ anchor, text: next });
      });
      labelWatch.observe(anchor, { attributes: true, attributeFilter: ["data-tooltip"] });
      presenceCheck = window.setInterval(() => {
        if (!anchor.isConnected) hide(false);
      }, PRESENCE_CHECK_MS);
    };
    const schedule = (anchor: HTMLElement) => {
      // The pointer crossing the element's own icon or text fires again for
      // the same element; that must neither restart the wait nor re-show.
      if (anchor === current || anchor === pending) return;
      clearTimeout(timer);
      if (current || Date.now() < warmUntil) {
        show(anchor);
        return;
      }
      pending = anchor;
      timer = setTimeout(() => show(anchor), TOOLTIP_DELAY_MS);
    };

    const onOver = (e: PointerEvent) => {
      if (e.pointerType === "touch") return;
      const anchor = anchorOf(e.target);
      if (anchor) schedule(anchor);
    };
    const onOut = (e: PointerEvent) => {
      const from = anchorOf(e.target);
      if (!from || anchorOf(e.relatedTarget) === from) return;
      if (from === current || from === pending) hide(true);
    };
    const onFocusIn = (e: FocusEvent) => {
      if (!keyboard) return;
      const anchor = anchorOf(e.target);
      if (anchor) schedule(anchor);
    };
    const onFocusOut = (e: FocusEvent) => {
      const from = anchorOf(e.target);
      if (from && (from === current || from === pending)) hide(true);
    };
    const onDown = () => {
      keyboard = false;
      hide(false);
    };
    const onKey = (e: KeyboardEvent) => {
      keyboard = true;
      if (e.key === "Escape") hide(false);
    };
    // Only a scroll that moves the element: remote edits and other panes
    // scroll too, and the hint follows its element anyway.
    const onScroll = (e: Event) => {
      const anchor = current ?? pending;
      if (anchor && e.target instanceof Node && e.target.contains(anchor)) hide(false);
    };

    document.addEventListener("pointerover", onOver);
    document.addEventListener("pointerout", onOut);
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", onFocusOut);
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("scroll", onScroll, true);
    return () => {
      clearTimeout(timer);
      stopWatching();
      document.removeEventListener("pointerover", onOver);
      document.removeEventListener("pointerout", onOut);
      document.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("focusout", onFocusOut);
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("scroll", onScroll, true);
    };
  }, []);

  useLayoutEffect(() => {
    const el = tipRef.current;
    if (!tip || !el) return;
    return autoUpdate(tip.anchor, el, () => {
      void computePosition(tip.anchor, el, {
        placement: "bottom",
        strategy: "fixed",
        middleware: [offset(6), flip(), shift({ padding: 8 })],
      }).then(({ x, y }) => {
        el.style.left = `${x}px`;
        el.style.top = `${y}px`;
      });
    });
  }, [tip]);

  // Visual only (aria-hidden): screen readers get the same text from the
  // element itself, see the doc comment above.
  if (!tip) return null;
  return createPortal(
    <div
      ref={tipRef}
      role="tooltip"
      aria-hidden
      className="pointer-events-none fixed left-0 top-0 z-[60] max-w-xs rounded bg-fg px-2 py-1 text-[12px] leading-snug text-bg shadow-md"
    >
      {tip.text}
    </div>,
    document.body,
  );
}
