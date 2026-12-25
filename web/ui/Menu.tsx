import { ContextMenu } from "@base-ui/react/context-menu";
import { type ReactNode, useState } from "react";
import { NavArrowRight } from "./icons";
import { Kbd } from "./Kbd";

/** What every floating list is drawn on: a context menu, a dropdown, a select's options. */
export const POPUP = "pop rounded-card bg-overlay shadow-pop outline-none";
/** A row in one. Base UI marks the row the pointer or the arrow keys are on. */
export const MENU_ITEM =
  "flex h-7 cursor-default items-center gap-2.5 rounded-chip px-2 text-body text-ink-2 outline-none select-none data-highlighted:bg-selected data-highlighted:text-ink";

/**
 * One menu row; `null` is a separator. A row with `items` opens them as a level of its own. `keys`
 * is written as an action's default key: the row shows the key you bound instead.
 */
export type MenuItem =
  | { label: ReactNode; icon?: ReactNode; keys?: string; run: () => void; danger?: boolean }
  | { label: ReactNode; icon?: ReactNode; items: MenuItem[] }
  | null;

/** The icon before a row's words. */
export const MENU_ICON = "flex size-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-3.5";

function Rows({ items }: { items: MenuItem[] }) {
  return items.map((it, i) =>
    it === null ? (
      // biome-ignore lint/suspicious/noArrayIndexKey: separators have no identity of their own
      <ContextMenu.Separator key={`sep${i}`} className="mx-1 my-1 h-px bg-line" />
    ) : "items" in it ? (
      // biome-ignore lint/suspicious/noArrayIndexKey: rows of one fixed menu
      <ContextMenu.SubmenuRoot key={i}>
        <ContextMenu.SubmenuTrigger className={`${MENU_ITEM} data-popup-open:bg-selected data-popup-open:text-ink`}>
          <span className={MENU_ICON}>{it.icon}</span>
          <span className="min-w-0 flex-1 truncate">{it.label}</span>
          <NavArrowRight className="size-3 text-ink-3" />
        </ContextMenu.SubmenuTrigger>
        <ContextMenu.Portal>
          <ContextMenu.Positioner className="z-50 outline-none" sideOffset={2} alignOffset={-4}>
            <ContextMenu.Popup className={`${POPUP} min-w-[180px] p-1`}>
              <Rows items={it.items} />
            </ContextMenu.Popup>
          </ContextMenu.Positioner>
        </ContextMenu.Portal>
      </ContextMenu.SubmenuRoot>
    ) : (
      <ContextMenu.Item
        // biome-ignore lint/suspicious/noArrayIndexKey: rows of one fixed menu
        key={i}
        onClick={it.run}
        className={`${MENU_ITEM} ${it.danger ? "text-red-ink data-highlighted:text-red-ink" : ""}`}
      >
        <span className={MENU_ICON}>{it.icon}</span>
        <span className="min-w-0 flex-1 truncate">{it.label}</span>
        {it.keys ? <Kbd k={it.keys} quiet bound /> : null}
      </ContextMenu.Item>
    ),
  );
}

/** The rows with no separator first, last or after another: a group left empty leaves no line. */
export function tidy(items: MenuItem[]): MenuItem[] {
  return items.filter((it, i) => it !== null || (i > 0 && items[i - 1] !== null && items.slice(i).some(Boolean)));
}

/** Whether a press opens a right-click menu (on a Mac, with Control held too). */
export const opensMenu = (e: PointerEvent) => e.button === 2 || (e.button === 0 && e.ctrlKey);

/** The text selection, including inside a shadow root (the diff draws in one). */
export function selectionOf(target: Element) {
  const root = target.getRootNode() as ShadowRoot & { getSelection?: () => Selection | null };
  return root.getSelection?.() ?? document.getSelection();
}

/**
 * A right-click menu over an area. `resolve` gets the element actually clicked (the diff and
 * the tree draw in shadow roots, so it's the event's real target, not the host) and returns the
 * rows, or null to leave the browser's own menu (text boxes, the suggestion editor, cards).
 * Shift-right-click always leaves it: Inspect, spelling and extensions stay one press away.
 */
export function RightClick({
  resolve,
  children,
  className,
}: {
  resolve: (target: Element) => MenuItem[] | null;
  children: ReactNode;
  className?: string;
}) {
  const [items, setItems] = useState<MenuItem[]>([]);
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger
        className={className}
        onContextMenu={(e) => {
          if (e.shiftKey) return e.preventBaseUIHandler();
          const target = e.nativeEvent.composedPath()[0];
          const next = target instanceof Element ? resolve(target) : null;
          if (!next?.length) return e.preventBaseUIHandler();
          setItems(tidy(next));
        }}
      >
        {children}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="z-50 outline-none">
          <ContextMenu.Popup className={`${POPUP} min-w-[220px] p-1`}>
            <Rows items={items} />
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}
