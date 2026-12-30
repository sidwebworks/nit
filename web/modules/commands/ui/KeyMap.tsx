import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { FIXED } from "~/shared/server/query";
import { keyLabel, mac } from "~/ui/keys";
import { type Cap, type Layout, layerOf, type Modifier, placeOf, ROWS } from "../key-places";

/** What a key does, and whether only while merging. */
export type Use = { id: string; label: string; key: string; merging?: boolean };

const space = (span: number): Cap => ({ code: "Space", us: "Space", span });
const arrows: Cap[] = [
  { code: "ArrowUp", us: "ArrowUp", span: 4 },
  { code: "ArrowDown", us: "ArrowDown", span: 4 },
];
const hold = (code: string, us: Modifier, span = 5): Cap => ({ code, us, span });
const BOTTOM: Cap[] = mac
  ? [
      hold("ControlLeft", "Control"),
      hold("AltLeft", "Alt"),
      hold("MetaLeft", "Mod"),
      space(27),
      hold("MetaRight", "Mod"),
      hold("AltRight", "Alt"),
      ...arrows,
    ]
  : [
      hold("ControlLeft", "Mod", 7),
      hold("AltLeft", "Alt", 6),
      space(27),
      hold("AltRight", "Alt", 6),
      hold("ControlRight", "Mod", 6),
      ...arrows,
    ];
const BOARD = [...ROWS, BOTTOM];
const CAPS = BOARD.flat();
const isModifier = (us: string): us is Modifier => us === "Control" || us === "Alt" || us === "Mod" || us === "Shift";
/** A modifier alone, as it is printed: ⌘, or Ctrl. */
const modifierLabel = (m: Modifier) => keyLabel(`${m}+F1`).replace(/\+?F1$/, "");

type KeyboardApi = { getLayoutMap(): Promise<Layout> };
const US: Layout = new Map();
/** What this keyboard prints, in the browsers that say; a US one in the others. */
function useLayout() {
  const read = async () => {
    const keyboard = (navigator as Navigator & { keyboard?: KeyboardApi }).keyboard;
    return keyboard ? await keyboard.getLayoutMap().catch(() => US) : US;
  };
  return useQuery({ queryKey: ["keyboard-layout"], queryFn: read, ...FIXED }).data ?? US;
}

/**
 * The keyboard with what each key does in nit: keys that do something stand out, and holding or
 * clicking ⇧, ⌘ or g shows what they lead to. Pointing at a key names it, and a click finds it in
 * the list under the board. The list has every one of these too, so the board takes no Tab stops.
 */
export function KeyMap({
  uses,
  held,
  prefix,
  lit,
  onHold,
  onPrefix,
  onPoint,
  onPick,
}: {
  uses: readonly Use[];
  held: readonly Modifier[];
  prefix: string;
  /** The keys to light: those of the shortcut pointed at in the list. */
  lit: readonly string[];
  onHold: (m: Modifier) => void;
  onPrefix: (prefix: string) => void;
  onPoint: (uses: readonly Use[]) => void;
  onPick: (key: string) => void;
}) {
  const layout = useLayout();
  const layer = layerOf(held, prefix);
  const here = new Map<string, Use[]>();
  const starts = new Set<string>();
  for (const use of uses) {
    const place = placeOf(use.key, layout, CAPS);
    if (place?.layer === layer) here.set(place.code, [...(here.get(place.code) ?? []), use]);
    if (use.key.includes(" ")) {
      const [first] = use.key.split(" ");
      if (first !== undefined) starts.add(first);
    }
  }
  const places = lit.flatMap((key) => placeOf(key, layout, CAPS) ?? []);
  const isLit = (cap: Cap) => places.some((p) => p.code === cap.code || (isModifier(cap.us) && holds(p.layer, cap.us)));

  const keyOf = (cap: Cap): ReactNode => {
    if (isModifier(cap.us)) {
      const m = cap.us;
      return (
        <button
          type="button"
          tabIndex={-1}
          aria-pressed={held.includes(m)}
          aria-label={`Show what ${modifierLabel(m)} does`}
          data-lit={isLit(cap) || undefined}
          onClick={() => onHold(m)}
          className={`${CAP} ${BOUND} text-ink-2 aria-pressed:bg-accent-solid aria-pressed:text-on-accent`}
        >
          {modifierLabel(m)}
        </button>
      );
    }
    const printed = layout.get(cap.code) ?? cap.us;
    const label = printed && keyLabel(printed);
    if (starts.has(printed) && (layer === "" || prefix === `${printed} `))
      return (
        <button
          type="button"
          tabIndex={-1}
          aria-pressed={prefix !== ""}
          aria-label={`Show what comes after ${label}`}
          data-lit={places.some((p) => p.layer.startsWith(`${printed} `)) || undefined}
          onClick={() => onPrefix(prefix ? "" : `${printed} `)}
          className={`${CAP} ${BOUND} text-ink aria-pressed:bg-accent-solid aria-pressed:text-on-accent`}
        >
          {label}…
        </button>
      );
    const does = here.get(cap.code);
    const first = does?.[0];
    if (!does || !first)
      return (
        <span
          aria-hidden
          data-lit={isLit(cap) || undefined}
          className={`${CAP} text-ink-3 inset-ring inset-ring-line-soft`}
        >
          {label}
        </span>
      );
    return (
      <button
        type="button"
        tabIndex={-1}
        aria-label={`${keyLabel(first.key)}: ${does.map((u) => u.label).join(", ")}`}
        data-lit={isLit(cap) || undefined}
        onPointerEnter={() => onPoint(does)}
        onPointerLeave={() => onPoint([])}
        onClick={() => onPick(first.key)}
        className={`${CAP} ${BOUND} text-ink`}
      >
        {label}
      </button>
    );
  };
  return (
    <fieldset aria-label="Keyboard" className="flex min-w-0 flex-col gap-1 select-none">
      {BOARD.map((row) => {
        const first = row[0];
        if (!first) return null;
        return (
          <div key={first.code} className="-mx-0.5 grid grid-cols-[repeat(60,minmax(0,1fr))]">
            {row.map((cap) => (
              <span key={cap.code} className="flex px-0.5" style={{ gridColumn: `span ${cap.span}` }}>
                {keyOf(cap)}
              </span>
            ))}
          </div>
        );
      })}
    </fieldset>
  );
}

const CAP =
  "flex h-9 min-w-0 flex-1 items-center justify-center rounded-control text-caption data-lit:bg-accent-solid data-lit:text-on-accent";
const BOUND = "bg-selected font-medium shadow-key hover:bg-accent-solid hover:text-on-accent";
const holds = (layer: string, m: Modifier) => layer.split(" ").pop()?.split("+").includes(m) ?? false;
