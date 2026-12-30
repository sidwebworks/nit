import { Tabs as Base } from "@base-ui/react/tabs";
import type { ReactNode } from "react";
import { count } from "~/shared/lib/words";
import { IconContext } from "./icons";
import { Tooltip } from "./Tooltip";

/**
 * The places of a window, in its title bar: names as tall as the bar, the one you are at
 * underlined. Nothing vertical, so nothing has to line up with the panes below. Nothing slides: a
 * place is gone to many times an hour, mostly by its key.
 * Where the bar is narrow the names go and the icons stay, with a tooltip. Arrow keys move
 * between them. For what one pane shows use PaneHeader; for a filter of one list, TextSegmented.
 */
export function Tabs<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  /** `total`: how many things the place holds. */
  options: { value: T; label: string; icon: ReactNode; total?: number }[];
  onChange: (v: T) => void;
  label: string;
}) {
  return (
    <Base.Root value={value} onValueChange={(v) => onChange(v as T)} className="shrink-0">
      <Base.List aria-label={label} className="flex items-center">
        {options.map((o) => (
          <Base.Tab
            key={o.value}
            value={o.value}
            title={o.label}
            className="group/tab relative flex h-9 items-center px-3 text-body data-active:after:absolute data-active:after:inset-x-3 data-active:after:-bottom-px data-active:after:h-0.5 data-active:after:bg-ink"
          >
            <span className="flex items-center gap-1.5 text-ink-2 group-hover/tab:text-ink group-data-active/tab:text-ink">
              <IconContext.Provider value={{ size: 14 }}>{o.icon}</IconContext.Provider>
              <span className="@max-3xl/title:sr-only">{o.label}</span>
              {o.total ? (
                <span className="text-caption font-normal text-ink-3 tabular-nums">{count(o.total)}</span>
              ) : null}
            </span>
          </Base.Tab>
        ))}
      </Base.List>
    </Base.Root>
  );
}

/**
 * The head of a side pane: the name of what it shows, and at the end an icon for each thing it
 * can show. The icons never move, whichever is open, so a pane is switched without looking.
 */
export function PaneHeader<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  /** `count`: how many there are, beside the name when it is open and the icon when it isn't. */
  options: { value: T; label: string; icon: ReactNode; count?: number; action?: string }[];
  onChange: (v: T) => void;
  label: string;
}) {
  const open = options.find((o) => o.value === value) ?? options[0];
  if (!open) return null;
  return (
    <div className="relative z-10 flex h-9 shrink-0 items-center gap-1.5 pr-1.5 pl-3 shadow-hairline-b">
      <h2 className="truncate text-body font-medium text-ink">{open.label}</h2>
      {open.count ? <span className="text-caption text-ink-3 tabular-nums">{count(open.count)}</span> : null}
      <Base.Root value={value} onValueChange={(v) => onChange(v as T)} className="ml-auto shrink-0">
        <Base.List aria-label={label} className="flex items-center gap-0.5">
          {options.map((o) => (
            <Tooltip key={o.value} label={o.label} action={o.action}>
              <Base.Tab
                value={o.value}
                aria-label={o.count ? `${o.label} ${o.count}` : o.label}
                className="flex h-6 min-w-7 items-center justify-center gap-1 rounded-control px-1.5 text-ink-3 hover:text-ink data-active:text-accent-ink"
              >
                <IconContext.Provider value={{ size: 16 }}>{o.icon}</IconContext.Provider>
                {o.count && o.value !== value ? (
                  <span className="text-micro font-medium tabular-nums">{count(o.count)}</span>
                ) : null}
              </Base.Tab>
            </Tooltip>
          ))}
        </Base.List>
      </Base.Root>
    </div>
  );
}
