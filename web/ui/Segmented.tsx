import { Toggle } from "@base-ui/react/toggle";
import { ToggleGroup } from "@base-ui/react/toggle-group";
import type { ReactNode } from "react";
import { Tooltip } from "./Tooltip";

/** A single-choice icon switch (Base UI ToggleGroup): arrow keys move between options. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
  size = "md",
}: {
  value: T;
  options: { value: T; label: string; icon: ReactNode; action?: string }[];
  onChange: (v: T) => void;
  label: string;
  /** `sm` for a 36px strip. */
  size?: "md" | "sm";
}) {
  return (
    <ToggleGroup
      aria-label={label}
      value={[value]}
      onValueChange={(v) => {
        if (v[0]) onChange(v[0] as T);
      }}
      className="flex items-center gap-0.5"
    >
      {options.map((o) => (
        <Tooltip key={o.value} label={o.label} action={o.action}>
          <Toggle
            value={o.value}
            aria-label={o.label}
            className={`flex ${size === "sm" ? "size-6" : "size-7"} items-center justify-center rounded-control text-ink-3 hover:text-ink data-pressed:bg-selected data-pressed:text-ink`}
          >
            {o.icon}
          </Toggle>
        </Tooltip>
      ))}
    </ToggleGroup>
  );
}

/** A text switch for filters ("All / Changed"), same Base UI ToggleGroup underneath. */
export function TextSegmented<T extends string>({
  value,
  options,
  onChange,
  label,
  none,
  className = "",
}: {
  value: T;
  /** A disabled option shows, faded, and can't be picked: say why beside the control. */
  options: { value: T; label: ReactNode; disabled?: boolean }[];
  onChange: (v: T) => void;
  label: string;
  /** The value, in no option, that pressing the pressed option again goes back to. Without it one stays pressed. */
  none?: T;
  className?: string;
}) {
  return (
    <ToggleGroup
      aria-label={label}
      value={[value]}
      onValueChange={(v) => {
        const next = (v[0] as T | undefined) ?? none;
        if (next) onChange(next);
      }}
      className={`flex items-center gap-0.5 ${className}`}
    >
      {options.map((o) => (
        <Toggle
          key={o.value}
          value={o.value}
          disabled={o.disabled}
          className="h-6 rounded-chip px-2 text-caption font-medium text-ink-3 enabled:hover:text-ink disabled:opacity-45 data-pressed:bg-selected data-pressed:text-ink"
        >
          {o.label}
        </Toggle>
      ))}
    </ToggleGroup>
  );
}
