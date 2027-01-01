import type { ReactNode } from "react";

/**
 * A card at the foot of the window that stays for as long as what it says is so: nit isn't
 * answering, or the code changed under the review. It looks like a toast, but the toasts come in
 * above it, so none of them can hide it. The live region is there before its words are, or they
 * would not be read out. `over` the dialogs, or under them for what is the review's alone.
 */
export const StandingPlace = ({ over = false, children }: { over?: boolean; children: ReactNode }) => (
  <output className={`standing ${over ? "z-60" : "z-30"}`}>{children}</output>
);

/** Its mark, what is so, a second fact under that, and what to do at its end. */
export const StandingCard = ({
  mark,
  title,
  about,
  action,
}: {
  mark: ReactNode;
  title: ReactNode;
  about?: ReactNode;
  action?: ReactNode;
}) => (
  <div className="standing-card flex min-h-13 items-center gap-2.5 rounded-card bg-overlay py-2 pr-2.5 pl-3 text-body text-ink shadow-pop">
    <span className="flex size-4 shrink-0 items-center justify-center">{mark}</span>
    <span className="min-w-0 flex-1">
      <span className="block truncate font-medium">{title}</span>
      {about ? <span className="block text-caption text-ink-2">{about}</span> : null}
    </span>
    {action ? <span className="flex shrink-0 items-center gap-1">{action}</span> : null}
  </div>
);
