/** The keyboard as the shortcuts sheet draws it: where each key is, and where a shortcut lands on it. */

/** A key you hold, in the order nit's layers name them. */
export const MODIFIERS = ["Control", "Alt", "Mod", "Shift"] as const;
export type Modifier = (typeof MODIFIERS)[number];

/** A place on the board: the browser's `code` for it, what a US keyboard prints there, and its width in quarter keys. */
export type Cap = { code: string; us: string; shifted?: string; span: number };

const caps = (first: Cap[], codes: [code: string, us: string, shifted?: string][], last: Cap[]): Cap[] => [
  ...first,
  ...codes.map(([code, us, shifted]) => ({
    code,
    us,
    ...(shifted !== undefined ? { shifted } : {}),
    span: 4,
  })),
  ...last,
];
const letters = (row: string) => [...row].map((l): [string, string] => [`Key${l.toUpperCase()}`, l]);
const digits = [..."1234567890"].map((d, i): [string, string, string] => [`Digit${d}`, d, "!@#$%^&*()".charAt(i)]);

/** Every row is 60 quarters wide. */
export const ROWS: Cap[][] = [
  caps(
    [],
    [["Backquote", "`", "~"], ...digits, ["Minus", "-", "_"], ["Equal", "=", "+"]],
    [{ code: "Backspace", us: "Backspace", span: 8 }],
  ),
  caps(
    [{ code: "Tab", us: "Tab", span: 6 }],
    [...letters("qwertyuiop"), ["BracketLeft", "[", "{"], ["BracketRight", "]", "}"]],
    [{ code: "Backslash", us: "\\", shifted: "|", span: 6 }],
  ),
  caps(
    [{ code: "CapsLock", us: "", span: 7 }],
    [...letters("asdfghjkl"), ["Semicolon", ";", ":"], ["Quote", "'", '"']],
    [{ code: "Enter", us: "Enter", span: 9 }],
  ),
  caps(
    [{ code: "ShiftLeft", us: "Shift", span: 9 }],
    [...letters("zxcvbnm"), ["Comma", ",", "<"], ["Period", ".", ">"], ["Slash", "/", "?"]],
    [{ code: "ShiftRight", us: "Shift", span: 11 }],
  ),
];

/** What the keys print on this keyboard, where the browser knows it: `KeyY` is "z" on a German one. */
export type Layout = ReadonlyMap<string, string>;

export type Place = { code: string; layer: string };

/** The layer you are on with these held, after `prefix` when a sequence has begun ("g "). */
export const layerOf = (held: readonly Modifier[], prefix = "") =>
  prefix + MODIFIERS.filter((m) => held.includes(m)).join("+");

/** Where a shortcut as nit writes it ("c", "C", "Mod+Shift+f", "g d") is; null for a key the board has no place for. */
export function placeOf(key: string, layout: Layout, board: Cap[]): Place | null {
  const space = key.indexOf(" ");
  const prefix = space < 0 ? "" : key.slice(0, space + 1);
  const parts = key.slice(prefix.length).split("+");
  const name = parts.pop() ?? "";
  const held = parts as Modifier[];
  const printed = (c: Cap) => layout.get(c.code) ?? c.us;
  if (/^[A-Z]$/.test(name)) {
    const cap = board.find((c) => printed(c) === name.toLowerCase());
    return cap ? { code: cap.code, layer: layerOf([...held, "Shift"], prefix) } : null;
  }
  const cap = board.find((c) => printed(c) === name);
  if (cap) return { code: cap.code, layer: layerOf(held, prefix) };
  // A sign typed with ⇧: "?" is on the key that prints "/".
  const under = board.find((c) => c.shifted === name && printed(c) === c.us);
  return under ? { code: under.code, layer: layerOf([...held, "Shift"], prefix) } : null;
}
