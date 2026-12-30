import { useEffect } from "react";
import { onDom } from "~/shared/lib/event";
import { DisposableStore } from "~/shared/lib/lifecycle";
import { rootIn, watchRows } from "./code-view";

/**
 * The buttons that open a diff's collapsed lines, named and in the tab order. Pierre draws each as
 * `role="button"` with an icon alone, out of the tab order, and opens it on a click only. Painted
 * on as it draws them anew, as line-marks.ts paints rows; Enter and Space click it.
 */

/** Its "expand all" is never shown (display: none). */
const BUTTONS = "[data-expand-button]:not([data-expand-all-button])";

/**
 * Pierre's "up" opens the top of the collapsed lines, under the change above, and "down" their
 * bottom; one that opens them all is "both". While the rest of the file is still coming, the last
 * separator has no count ("More unchanged context may be available").
 */
function labelOf(button: HTMLElement) {
  const said = button.closest("[data-separator-wrapper]")?.querySelector("[data-unmodified-lines]")?.textContent ?? "";
  const lines = /^\d/.test(said) ? `the ${said}` : "the unmodified lines";
  if (button.hasAttribute("data-expand-up")) return `Show more lines below the change above, of ${lines}`;
  if (button.hasAttribute("data-expand-down")) return `Show more lines above the change below, of ${lines}`;
  return `Show ${lines}`;
}

function paint(roots: readonly ShadowRoot[]) {
  for (const root of roots)
    for (const button of root.querySelectorAll<HTMLElement>(BUTTONS)) {
      const label = labelOf(button);
      if (button.getAttribute("aria-label") !== label) button.setAttribute("aria-label", label);
      if (button.tabIndex !== 0) button.tabIndex = 0;
    }
}

export function useExpanders(scroller: HTMLElement | null) {
  useEffect(() => {
    if (!scroller) return;
    // The button a key pressed. Pierre draws its separator anew, and the focus goes to the same
    // button in it, so Enter again opens more. Drawn out of view (the lines opened under the
    // change above push it down), it leaves the keys to the code.
    let pressed: { button: HTMLElement; again: string } | null = null;
    const store = new DisposableStore();
    store.add(
      watchRows(rootIn(scroller), (roots) => {
        paint(roots);
        if (!pressed || pressed.button.isConnected) return;
        const { again } = pressed;
        pressed = null;
        if (document.activeElement !== document.body) return;
        const button = roots
          .flatMap((root) => [...root.querySelectorAll<HTMLElement>(again)])
          .find((b) => b.checkVisibility());
        button?.focus({ preventScroll: true });
      }),
    );
    // On the pane: the shadow root comes later than it does. A key from in it says where by its path.
    store.add(
      onDom(scroller, "keydown", (e) => {
        const button = e.composedPath()[0];
        if (e.key !== "Enter" && e.key !== " ") return;
        if (!(button instanceof HTMLElement) || !button.matches(BUTTONS)) return;
        e.preventDefault();
        const index = button.closest("[data-separator]")?.getAttribute("data-expand-index");
        const way = ["data-expand-up", "data-expand-down", "data-expand-both"].find((a) => button.hasAttribute(a));
        pressed = { button, again: `[data-separator][data-expand-index="${index}"] [${way}]` };
        button.click();
      }),
    );
    return () => store.dispose();
  }, [scroller]);
}
