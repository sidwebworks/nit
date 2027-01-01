import { Dialog } from "@base-ui/react/dialog";
import { type ReactNode, useRef } from "react";
import { IconButton } from "./Button";
import { Xmark } from "./icons";

/**
 * A pane over the page, in from the right edge: a problem report, the release notes. It is one of
 * the page's own panes, with their colour and their 36px bars: its name and Close at the top, then
 * a `SidePanelBody` that scrolls, and `SidePanelActions` for what to do with it.
 *
 * It comes in and leaves quickly, and both are plain state, so a click or a key made
 * while it moves is taken. It was a swipe sheet whose travel took half a second each way and
 * couldn't be interrupted: a click meanwhile was lost, and told to close while still coming in
 * it stayed over the page, unseen, taking every click after.
 */
export function SidePanel({
  open,
  onOpenChange,
  title,
  about,
  width,
  staysOpen = false,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  /** What it is for, in a few words beside its name. */
  about?: string;
  /** Its width at the widest, as a class (`w-[460px]`): a narrow window keeps 40px of the page. */
  width: string;
  /** A click outside doesn't close it: what it waits for is done in another window. */
  staysOpen?: boolean;
  /** What marks itself `data-first-focus` takes the focus: a field you came to type in. */
  children: ReactNode;
}) {
  const popup = useRef<HTMLDivElement>(null);
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange} disablePointerDismissal={staysOpen}>
      <Dialog.Portal>
        {/* Its own even over another dialog (a drawer in Settings): Base UI draws none for one inside
            another, and closes on a click outside only on this. */}
        <Dialog.Backdrop forceRender className="veil fixed inset-0 z-50 [--veil-in:220ms] [--veil-out:160ms]" />
        {/* Else the panel itself takes the focus: on its Close button, a hint would open over it. */}
        <Dialog.Popup
          data-modal
          ref={popup}
          initialFocus={() => popup.current?.querySelector<HTMLElement>("[data-first-focus]") ?? popup.current}
          className={`fixed inset-y-0 right-0 z-50 box-border flex ${width} max-w-[calc(100vw-40px)] flex-col overflow-hidden bg-canvas shadow-modal outline-none sheet`}
        >
          <header className="relative z-20 flex h-9 shrink-0 items-center gap-2 pr-1.5 pl-3 shadow-hairline-b">
            <Dialog.Title className="shrink-0 text-body font-medium text-ink">{title}</Dialog.Title>
            {about ? (
              <Dialog.Description className="min-w-0 truncate text-caption text-ink-3" title={about}>
                {about}
              </Dialog.Description>
            ) : null}
            <IconButton size="sm" label="Close" keys="Esc" className="ml-auto" onClick={() => onOpenChange(false)}>
              <Xmark />
            </IconButton>
          </header>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** The part of a panel that scrolls, between a header and a footer that stay. */
export const SidePanelBody = ({ className = "", children }: { className?: string; children: ReactNode }) => (
  <div className="min-h-0 flex-1 scrolls">
    <div className={`box-border w-full min-w-0 ${className}`}>{children}</div>
  </div>
);

/** A panel's buttons, small ones, at its foot however far it scrolls: the thing to do comes last. */
export const SidePanelActions = ({ children }: { children: ReactNode }) => (
  <footer className="flex h-9 shrink-0 items-center justify-end gap-1.5 px-1.5 shadow-hairline-t">{children}</footer>
);
