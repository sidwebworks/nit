import { Select as BaseSelect } from "@base-ui/react/select";
import type { ReactNode } from "react";
import { Check, NavArrowDown } from "./icons";
import { MENU_ITEM, POPUP } from "./Menu";

export type Option = { value: string; label: string; icon?: ReactNode };

/** A dropdown, drawn as a field like every other control in a row. `bare` leaves the field to a group it sits in. */
export function Select<T extends string>({
  value,
  options,
  onChange,
  label,
  width = "",
  prefix,
  bare = false,
}: {
  value: T;
  options: readonly Option[];
  onChange: (v: T) => void;
  label: string;
  width?: string;
  /** A word before the value, where no row names the dropdown. */
  prefix?: string;
  bare?: boolean;
}) {
  const picked = options.find((o) => o.value === value);
  const shown = picked?.label ?? value;
  return (
    <BaseSelect.Root items={options} value={value} onValueChange={(v) => v && onChange(v as T)}>
      <BaseSelect.Trigger
        aria-label={label}
        className={`flex h-7 ${width} min-w-0 items-center gap-1.5 rounded-control pr-2 pl-2.5 text-left text-body text-ink data-popup-open:bg-selected hover:bg-hover ${
          bare ? "" : "bg-field inset-ring inset-ring-line"
        }`}
      >
        {prefix ? <span className="shrink-0 text-ink-3">{prefix}</span> : null}
        {picked?.icon}
        <BaseSelect.Value className="min-w-0 flex-1 truncate">{() => shown}</BaseSelect.Value>
        <BaseSelect.Icon className="shrink-0 text-ink-3">
          <NavArrowDown width={14} height={14} />
        </BaseSelect.Icon>
      </BaseSelect.Trigger>
      <BaseSelect.Portal>
        <BaseSelect.Positioner
          align="end"
          sideOffset={4}
          collisionPadding={8}
          className="z-[60] outline-none"
          alignItemWithTrigger={false}
        >
          <BaseSelect.Popup
            className={`[view-transition-name:nit-select] max-h-[min(340px,var(--available-height))] min-w-[max(140px,var(--anchor-width))] overflow-y-auto overscroll-y-none p-1 ${POPUP}`}
          >
            <BaseSelect.List>
              {options.map((o) => (
                <BaseSelect.Item key={o.value} value={o.value} className={`${MENU_ITEM} data-selected:text-ink`}>
                  {o.icon}
                  <BaseSelect.ItemText className="min-w-0 flex-1 truncate">{o.label}</BaseSelect.ItemText>
                  <BaseSelect.ItemIndicator className="shrink-0 text-ink-2">
                    <Check width={14} height={14} weight="bold" />
                  </BaseSelect.ItemIndicator>
                </BaseSelect.Item>
              ))}
            </BaseSelect.List>
          </BaseSelect.Popup>
        </BaseSelect.Positioner>
      </BaseSelect.Portal>
    </BaseSelect.Root>
  );
}
