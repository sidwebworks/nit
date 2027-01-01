import { type ButtonHTMLAttributes, Children, isValidElement, type MouseEvent, type ReactNode, type Ref } from "react";
import { IconContext } from "./icons";
import { keyLabel } from "./keys";
import { Spinner } from "./marks";
import { Tooltip, useHintKey } from "./Tooltip";
import { usePending } from "./use-work";

/**
 * Each tone at rest, and what it does under the pointer. `primary` is the thing to do here: one at
 * a time, green in every theme. `wait` is what is waiting on you, like Refresh once the code changed:
 * amber.
 */
const TONES = {
  secondary: ["bg-surface text-ink shadow-raised", "hover:wash-hover active:wash-pressed"],
  primary: ["bg-go text-on-go focus-visible:outline-offset-1", "hover:bg-go-hover"],
  wait: ["bg-wait text-on-wait focus-visible:outline-offset-1", "hover:bg-wait-hover"],
  ghost: ["text-ink-2", "hover:bg-hover hover:text-ink active:bg-pressed"],
};
/** Off, yet still found by the pointer and the Tab key: the look every disabled button has (base.css). */
export const EXPLAINED_OFF = "cursor-default opacity-45";
const SIZES = { md: "h-7 px-2.5 text-body", sm: "h-6 px-2 text-caption" };
/** The spinner on each tone: its track and its moving part read against the button's own colour. */
const SPIN = {
  secondary: "",
  primary: "border-on-go/30 border-t-on-go",
  wait: "border-on-wait/30 border-t-on-wait",
  ghost: "",
};

/** A button's look on something else: a link that is the thing to do. */
export const buttonLook = (tone: keyof typeof TONES, size: keyof typeof SIZES = "md") =>
  `relative inline-flex shrink-0 items-center gap-1.5 rounded-control font-medium whitespace-nowrap active:scale-97 ${SIZES[size]} ${TONES[tone].join(" ")}`;

/**
 * A text button. `sm` is for bars and cards, where the row is 36px or the button sits in text.
 *
 * Loading: a click whose handler returns a promise shows a spinner until it settles, and takes
 * no second click; `loading` says the same for work the button didn't start. The spinner stands
 * where the button's icon was, or over its label when it has none, so the button keeps its width.
 *
 * `explained`: its tooltip says why it is disabled. A disabled button takes no pointer and no
 * focus, so that reason would never show: an explained one is `aria-disabled` instead. It looks
 * off and does nothing, and hover and Tab still reach it.
 */
export function Button({
  children,
  tone = "secondary",
  size = "md",
  className = "",
  disabled,
  explained = false,
  loading = false,
  onClick,
  ...props
}: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onClick"> & {
  tone?: keyof typeof TONES;
  size?: keyof typeof SIZES;
  explained?: boolean;
  loading?: boolean;
  /** Returning a promise shows the button as loading until it settles. */
  onClick?: (event: MouseEvent<HTMLButtonElement>) => unknown;
  ref?: Ref<HTMLButtonElement> | undefined;
  children: ReactNode;
}) {
  const [pending, click] = usePending(onClick);
  const busy = loading || pending;
  const off = !!disabled && explained;
  const [rest, live] = TONES[tone];
  return (
    <button
      type="button"
      className={`relative inline-flex shrink-0 items-center gap-1.5 rounded-control font-medium whitespace-nowrap ${SIZES[size]} ${rest} ${
        off ? EXPLAINED_OFF : busy ? "cursor-default" : `active:scale-97 ${live}`
      } ${className}`}
      {...props}
      disabled={disabled && !explained}
      aria-disabled={off || undefined}
      aria-busy={busy || undefined}
      onClick={off || busy ? undefined : click}
    >
      {busy ? <BusyLabel spin={SPIN[tone]}>{children}</BusyLabel> : children}
    </button>
  );
}

/** An icon leads the label: the spinner takes its place. Else it sits over the label. */
function BusyLabel({ spin, children }: { spin: string; children: ReactNode }) {
  const parts = Children.toArray(children);
  if (isValidElement(parts[0]) && parts.length > 1)
    return (
      <>
        <Spinner className={spin} />
        {parts.slice(1)}
      </>
    );
  return (
    <>
      <span className="opacity-0">{children}</span>
      <span className="absolute inset-0 flex items-center justify-center">
        <Spinner className={spin} />
      </span>
    </>
  );
}

/**
 * A key beside a button's label, quieter than the label, in the button's own colour: `k` as nit
 * writes one ("Mod+Enter"), or the key an `action` has now, drawn as this platform reads it.
 */
export function ButtonKey({
  tone = "ghost",
  k,
  action,
}: {
  tone?: keyof typeof KEY_TONES;
  k?: string;
  action?: string;
}) {
  const shown = useHintKey({ keys: k, action });
  return shown ? <span className={`font-normal ${KEY_TONES[tone]}`}>{keyLabel(shown)}</span> : null;
}
const KEY_TONES = {
  primary: "text-on-go/80",
  wait: "text-on-wait/70",
  ghost: "text-ink-3",
};

type IconButtonProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onClick"> & {
  label: string;
  /** Returning a promise shows a spinner in the icon's place until it settles (see `Button`). */
  onClick?: (event: MouseEvent<HTMLButtonElement>) => unknown;
  /** Work the button didn't start is under way. */
  loading?: boolean;
  /** The key its tooltip shows: one no action owns, or an action's by id (see `Hint`). */
  keys?: string;
  action?: string;
  /** `danger` turns red under the pointer; `good` and `bad` are green and red at rest, for a yes and a no. */
  tone?: "default" | "danger" | "good" | "bad";
  size?: "md" | "sm";
  side?: "top" | "bottom";
  /** Its label says why it is disabled: it stays in reach of the pointer and Tab (see `Button`). */
  explained?: boolean;
  children: ReactNode;
};

/** What each tone does under the pointer: the yes and the no take a wash of their own colour. */
const HOVER = {
  default: "hover:bg-hover hover:text-ink active:bg-pressed",
  danger: "hover:bg-hover hover:text-red active:bg-pressed",
  good: "hover:bg-green-tint",
  bad: "hover:bg-red-tint",
};

/** An icon alone in a button is 16px (14 in the small button); beside text it is the page's 14. */
const ICON = {
  md: { size: 16 },
  sm: { size: 14 },
};

export function IconButton({
  label,
  keys,
  action,
  tone = "default",
  size = "md",
  side,
  className = "",
  children,
  disabled,
  explained = false,
  loading = false,
  onClick,
  ...props
}: IconButtonProps) {
  const [pending, click] = usePending(onClick);
  const busy = loading || pending;
  const off = !!disabled && explained;
  return (
    <Tooltip label={label} keys={keys} action={action} side={side}>
      <button
        type="button"
        aria-label={label}
        className={`flex shrink-0 items-center justify-center rounded-control ${
          tone === "good" ? "text-green" : tone === "bad" ? "text-red" : "text-ink-2"
        } ${size === "sm" ? "size-6" : "size-7"} ${
          off ? EXPLAINED_OFF : busy ? "cursor-default" : `active:scale-97 ${HOVER[tone]}`
        } ${className}`}
        {...props}
        disabled={disabled && !explained}
        aria-disabled={off || undefined}
        aria-busy={busy || undefined}
        onClick={off || busy ? undefined : click}
      >
        {busy ? <Spinner /> : <IconContext.Provider value={ICON[size]}>{children}</IconContext.Provider>}
      </button>
    </Tooltip>
  );
}
