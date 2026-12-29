import { type RefObject, useEffect, useState } from "react";
import { retryEachFrame } from "~/shared/lib/async";
import { onDom } from "~/shared/lib/event";
import { DisposableStore, type IDisposable } from "~/shared/lib/lifecycle";

/** The keys that walk the focus from one control to the next. Any other key is a shortcut or typing. */
const WALKS = /^(Tab|Arrow|Home$|End$|Page)/;

/**
 * Shows the focus ring (`focus-visible`, `styles/base.css`) only on what the keyboard brought the
 * focus to. A browser alone rings what you last clicked as soon as you press any key, and here
 * most keys are shortcuts; a closed dialog hands the focus back to what you clicked, too.
 */
export function followFocus(): IDisposable {
  const root = document.documentElement;
  const listening = new DisposableStore();
  const clicked = new WeakSet<EventTarget>();
  let by: "nothing" | "pointer" | "walk" | "shortcut" = "nothing";
  const onKey = (e: KeyboardEvent) => {
    by = WALKS.test(e.key) ? "walk" : "shortcut";
  };
  const onPointer = () => {
    by = "pointer";
    root.removeAttribute("data-keys");
  };
  const onFocus = ({ target }: FocusEvent) => {
    if (!target) return;
    if (by === "pointer") clicked.add(target);
    else if (by === "walk") clicked.delete(target);
    root.toggleAttribute("data-keys", (by === "walk" || by === "shortcut") && !clicked.has(target));
  };
  listening.add(onDom(window, "keydown", onKey, { capture: true }));
  listening.add(onDom(window, "pointerdown", onPointer, { capture: true }));
  listening.add(onDom(window, "focusin", onFocus, { capture: true }));
  return listening;
}

/**
 * Marks the page while the keyboard is what moves through it, until the pointer is used again:
 * what a key does then shows at once (`styles/motion.css`). A list walked with a held key would
 * trail behind it otherwise, and a panel opened by its key would keep you waiting.
 */
export function followHand(): IDisposable {
  const root = document.documentElement;
  const listening = new DisposableStore();
  const mark = (byKeys: boolean) => () => {
    if (root.hasAttribute("data-by-keys") !== byKeys) root.toggleAttribute("data-by-keys", byKeys);
  };
  listening.add(onDom(window, "keydown", mark(true), { capture: true }));
  for (const type of ["pointermove", "pointerdown"] as const)
    listening.add(onDom(window, type, mark(false), { capture: true, passive: true }));
  return listening;
}

/**
 * What had the focus as a dialog first drew: where focus goes back when it is dismissed. Read
 * while it renders, before an `autoFocus` field in it takes the focus (Base UI reads it after
 * that, finds its own field, and gives the focus to nothing). Null when the page had it.
 */
export function useFocusBefore() {
  const [before] = useState(() => {
    const el = document.activeElement;
    return el instanceof HTMLElement && el !== document.body ? el : null;
  });
  return before;
}

/** Pierre mounts what it draws a frame or two late: focusing it is tried this many frames. */
const FOCUS_TRIES = 20;

/**
 * Focuses `ref` once it is drawn, trying each frame until focus lands or the tries run out; `then`
 * runs on it once that is settled (a caret put at the end, a row scrolled into view).
 */
export function useFocusOnceDrawn<T extends HTMLElement>(ref: RefObject<T | null>, then?: (el: T) => void) {
  // `then` is read when focus lands, not a reason to start again.
  // biome-ignore lint/correctness/useExhaustiveDependencies: see above
  useEffect(() => {
    let tries = 0;
    const focusing = retryEachFrame(() => {
      const el = ref.current;
      if (!el) return tries++ >= FOCUS_TRIES;
      el.focus({ preventScroll: true });
      const isDone = document.activeElement === el || tries >= FOCUS_TRIES;
      tries += 1;
      if (isDone) then?.(el);
      return isDone;
    }, FOCUS_TRIES);
    return () => focusing.dispose();
  }, [ref]);
}
