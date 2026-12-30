import { Tooltip as BaseTooltip } from "@base-ui/react/tooltip";
import { createContext, type ReactElement, type ReactNode, use } from "react";
import { keyLabel } from "./keys";

/**
 * Base UI tooltip with nit's look. The app-wide <Tooltip.Provider> sets the delay; once one
 * tooltip is open, its neighbours don't wait. It has no fade: the delay is wait enough.
 */
export function Tooltip({
  label,
  keys,
  action,
  side = "bottom",
  children,
}: Hint & {
  label: string;
  side?: "top" | "bottom" | "right" | undefined;
  children: ReactElement<Record<string, unknown>>;
}) {
  const shown = useHintKey({ keys, action });
  return (
    // Esc isn't a hint's to take: it goes on to what is open under it (a panel, the composer).
    <BaseTooltip.Root
      onOpenChange={(open, change) => {
        if (!open && change.reason === "escape-key") change.allowPropagation();
      }}
    >
      <BaseTooltip.Trigger render={children} />
      <BaseTooltip.Portal>
        <BaseTooltip.Positioner side={side} sideOffset={6} collisionPadding={8} className="z-50">
          {/* One line for a name; a sentence wraps at a readable width instead of crossing the window. */}
          <BaseTooltip.Popup className="flex min-h-6 max-w-[min(320px,calc(100vw-16px))] items-center gap-1.5 rounded-chip bg-tooltip px-2 py-1 text-caption font-medium text-pretty text-tooltip-fg shadow-pop">
            <span className="min-w-0">{label}</span>
            {shown ? <span className="shrink-0 self-start text-tooltip-fg/60">{keyLabel(shown)}</span> : null}
          </BaseTooltip.Popup>
        </BaseTooltip.Positioner>
      </BaseTooltip.Portal>
    </BaseTooltip.Root>
  );
}

export const TooltipProvider = ({ children }: { children: ReactNode }) => (
  <BaseTooltip.Provider delay={250} closeDelay={0} timeout={400}>
    {children}
  </BaseTooltip.Provider>
);

/**
 * A key, with an edge round it: a sequence ("g d") is a key for each step, with "then" between. `quiet` draws the
 * label alone, for a hint in a row. `k` is a key as written; `action` names an action, and the key it has now shows.
 */
export function Kbd({
  k,
  action,
  quiet = false,
}: {
  k?: string | undefined;
  action?: string | undefined;
  quiet?: boolean;
}) {
  const shown = useHintKey({ keys: k, action });
  if (!shown) return null;
  const label = keyLabel(shown);
  const cap = `inline-flex h-4.5 min-w-4.5 items-center justify-center rounded-chip px-1 font-sans text-micro font-medium ${
    quiet ? "text-ink-3" : "text-ink-2 shadow-key"
  }`;
  const steps = label.split(" ");
  if (quiet || steps.length === 1)
    return (
      <kbd data-key="" className={cap}>
        {label}
      </kbd>
    );
  // A sequence reads "g then d", so it never looks like two keys pressed together.
  return (
    <kbd data-key="" className="inline-flex items-center gap-1">
      {steps.map((step, i) => (
        <span key={`${i}:${step}`} className="contents">
          {i ? <span className="text-micro text-ink-3"> then </span> : null}
          <kbd data-key="" className={cap}>
            {step}
          </kbd>
        </span>
      ))}
    </kbd>
  );
}

/**
 * A hint's key: `keys` for a key no action owns (Esc, Enter in a box), as written; `action` for an
 * action's, by its id, so the hint shows the key you bound to it, or none if you unbound it.
 */
export type Hint = { keys?: string | undefined; action?: string | undefined };

/** An action's keys now. The keybinding service answers (shared/services/keybinding-service.tsx). */
type KeysOf = (action: string) => readonly string[];

/**
 * The answer, and the keys it answers for: new keys are a new value, so every hint draws again. A page
 * without the service, or a test, shows no key for an action.
 */
const BindingContext = createContext<{ keysOf: KeysOf; keys: unknown }>({ keysOf: () => [], keys: null });

export function BindingProvider({ keysOf, keys, children }: { keysOf: KeysOf; keys: unknown; children: ReactNode }) {
  return <BindingContext value={{ keysOf, keys }}>{children}</BindingContext>;
}

/** The key a hint shows. */
export function useHintKey({ keys, action }: Hint): string | undefined {
  const { keysOf } = use(BindingContext);
  return keys ?? (action ? keysOf(action)[0] : undefined);
}
