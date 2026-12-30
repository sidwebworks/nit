import { Dialog } from "@base-ui/react/dialog";
import { useHotkeyRecorder } from "@tanstack/react-hotkeys";
import { type KeyboardEvent, useState } from "react";
import { type Action, useActions } from "~/shared/services/action-registry";
import {
  type CustomKeys,
  IKeybindingService,
  keysWith,
  useCustomKeys,
  useKeyErrors,
  useShortcutsSheetOpen,
} from "~/shared/services/keybinding-service";
import { useService } from "~/shared/state/service";
import { IconButton } from "~/ui/Button";
import { EmptyList } from "~/ui/EmptyState";
import { Field } from "~/ui/Field";
import { useFocusBefore } from "~/ui/focus";
import { Search, Undo, Xmark } from "~/ui/icons";
import { fromHotkey, keyLabel, mac } from "~/ui/keys";
import { Kbd } from "~/ui/Tooltip";
import { MODIFIERS, type Modifier } from "../key-places";
import { KeyMap, type Use } from "./KeyMap";
import { ALWAYS } from "./keyboard";

/** Keys nit keeps for itself outside the action list. */
const RESERVED: Record<string, string> = { Escape: "Esc", "?": "the palette" };

/** Which action (or nit itself) already uses a key, if one does. */
function takenBy(key: string, id: string, custom: CustomKeys, actions: readonly Action[]) {
  if (ALWAYS.has(key)) return "a key that works everywhere";
  if (RESERVED[key]) return RESERVED[key];
  return actions.find((a) => a.id !== id && keysWith(a, custom).includes(key))?.label ?? null;
}

/**
 * One action's keys. A click records a new key: Esc cancels, and a key another action uses is
 * refused, saying which. The keys that work everywhere (⌘K, ⌘⇧F…) can't be changed.
 */
function Binding({
  action,
  isLit,
  onPoint,
}: {
  action: Action;
  isLit: boolean;
  onPoint: (keys: readonly string[]) => void;
}) {
  const keybindings = useService(IKeybindingService);
  const actions = useActions();
  const custom = useCustomKeys();
  const keys = keysWith(action, custom);
  const fixed = action.keys.some((k) => ALWAYS.has(k));
  const saved = useKeyErrors()[action.id];
  const changed = !!custom[action.id] || !!saved;
  const [refused, setError] = useState<string | null>(null);
  // The recorder's refusal first; else what config.toml says is wrong with this binding.
  const error = refused ?? saved ?? null;
  const recorder = useHotkeyRecorder({
    validate: (h) => {
      const by = takenBy(fromHotkey(h), action.id, custom, actions);
      return by ? `${keyLabel(fromHotkey(h))} is ${by}` : true;
    },
    onReject: (r) => setError(r.message ?? "That key can't be a shortcut"),
    onRecord: (h) => {
      void keybindings.setKeys(action.id, [fromHotkey(h)]);
      setError(null);
    },
    onCancel: () => setError(null),
  });
  return (
    <div
      data-recording={recorder.isRecording || undefined}
      data-lit={isLit || undefined}
      onPointerEnter={() => onPoint(keys)}
      onPointerLeave={() => onPoint([])}
      className="group/row -mx-2 flex min-h-7 break-inside-avoid items-center gap-2 rounded-control pr-1 pl-2 hover:bg-hover data-lit:bg-selected"
    >
      <span className="min-w-0 flex-1 truncate text-body text-ink-2">{action.label}</span>
      {error ? (
        <span title={error} className="max-w-[45%] truncate text-caption text-red">
          {error}
        </span>
      ) : null}
      {changed ? (
        <IconButton label="Put the original key back" onClick={() => keybindings.setKeys(action.id, null)}>
          <Undo />
        </IconButton>
      ) : null}
      <KeyButton label={action.label} keys={keys} isFixed={fixed} recorder={recorder} />
    </div>
  );
}

const RECORDING = "inset-ring inset-ring-accent";
const CHANGEABLE = "hover:bg-hover focus-visible:inset-ring focus-visible:inset-ring-accent";

/** The keys of an action: a click records another, and a second click gives that up. */
function KeyButton({
  label,
  keys,
  isFixed,
  recorder,
}: {
  label: string;
  keys: readonly string[];
  isFixed: boolean;
  recorder: ReturnType<typeof useHotkeyRecorder>;
}) {
  return (
    <button
      type="button"
      // Not `disabled`: a disabled button takes no pointer, so its title would never show.
      aria-disabled={isFixed || undefined}
      onClick={(e) => {
        if (isFixed) return;
        if (recorder.isRecording) return recorder.cancelRecording();
        // The recorder skips keys typed into a field: take focus from the filter first.
        e.currentTarget.focus();
        recorder.startRecording();
      }}
      title={isFixed ? "This key is fixed: it has to work everywhere, so it can't be changed" : undefined}
      aria-label={`${label}: ${keys.map(keyLabel).join(" or ") || "no key"}. ${
        isFixed ? "This key can't be changed" : "Change the key"
      }`}
      className={`flex h-6 min-w-16 shrink-0 items-center justify-end gap-1 rounded-chip px-1 outline-none ${
        recorder.isRecording ? RECORDING : isFixed ? "cursor-default opacity-45" : CHANGEABLE
      }`}
    >
      {recorder.isRecording ? (
        <span className="px-1 text-caption text-accent-ink">Press keys…</span>
      ) : keys.length ? (
        keys.map((k) => <Kbd key={k} k={k} />)
      ) : (
        <span className="px-1 text-caption text-ink-3 opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100">
          Add a key
        </span>
      )}
    </button>
  );
}

/** What nit's own keys do, which are no action's. */
const OWN: Use[] = [
  { id: "nit-search", label: "Search files and commands", key: "Mod+k" },
  { id: "nit-commands", label: "List every command", key: "?" },
];

/** The modifiers down in a key event, as nit names them. */
function heldIn(e: KeyboardEvent): Modifier[] {
  const down = { Control: mac && e.ctrlKey, Alt: e.altKey, Mod: mac ? e.metaKey : e.ctrlKey, Shift: e.shiftKey };
  return MODIFIERS.filter((m) => down[m]);
}

const GROUPS = ["Review", "Navigate", "View", "Merge conflicts", "Plugins"] as const;

const COLUMNS = "columns-2 gap-10 max-md:columns-1";

/**
 * The keyboard with what each key does, over every shortcut by group, each changeable where it
 * stands: the cheat sheet and the place to rebind (⌘/, or "Keyboard shortcuts" in the palette).
 */
export function ShortcutsSheet() {
  const open = useShortcutsSheetOpen();
  return open ? <ShortcutsWindow /> : null;
}

/** The sheet while it is open: drawn anew each time, so it starts unfiltered. */
function ShortcutsWindow() {
  const keybindings = useService(IKeybindingService);
  const before = useFocusBefore();
  const actions = useActions();
  const [filter, setFilter] = useState("");
  const errors = useKeyErrors();
  const custom = useCustomKeys();
  const [held, setHeld] = useState<Modifier[]>([]);
  const [clicked, setClicked] = useState<Modifier[]>([]);
  const [prefix, setPrefix] = useState("");
  // Pointing at a key lights its rows, and at a row its keys.
  const [pointed, setPointed] = useState<readonly Use[]>([]);
  const [lit, setLit] = useState<readonly string[]>([]);
  // A binding for an id no action has (renamed, or mistyped in config.toml) has no row of its own.
  const stray = Object.entries(errors).filter(([id]) => !actions.some((a) => a.id === id));
  const q = filter.trim().toLowerCase();
  const shown = actions.filter(
    (a) =>
      !q ||
      a.label.toLowerCase().includes(q) ||
      keysWith(a, custom).some((k) => k.toLowerCase() === q || keyLabel(k).toLowerCase() === q),
  );
  const keyless = shown.filter((a) => !keysWith(a, custom).length);
  const row = (a: Action) => (
    <Binding key={a.id} action={a} isLit={pointed.some((u) => u.id === a.id)} onPoint={setLit} />
  );
  const uses: Use[] = [
    ...actions.flatMap((a) =>
      keysWith(a, custom).map((key) => ({ id: a.id, label: a.label, key, merging: a.group === "Merge conflicts" })),
    ),
    ...OWN,
  ];
  const firstPointed = pointed[0];
  return (
    <Dialog.Root
      open
      onOpenChange={(o) => {
        // Esc while recording cancels the recording, not the sheet.
        if (!o && document.querySelector("[data-recording]")) return;
        keybindings.openShortcutsSheet(o);
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="veil fixed inset-0 z-50" />
        <Dialog.Popup
          data-modal
          finalFocus={() => before ?? false}
          onKeyDown={(e) => setHeld(heldIn(e))}
          onKeyUp={(e) => setHeld(heldIn(e))}
          onBlur={() => setHeld([])}
          className="fixed top-[6vh] inset-x-0 mx-auto z-50 flex max-h-[88vh] w-[min(840px,calc(100vw-32px))] flex-col overflow-hidden rounded-window bg-overlay shadow-modal outline-none pop"
        >
          <header className="flex shrink-0 items-center gap-2 px-4 pt-3 pb-2">
            <Dialog.Title className="shrink-0 text-title font-medium text-ink">Keyboard shortcuts</Dialog.Title>
            <Field
              icon={<Search />}
              className="ml-2 min-w-0 flex-1"
              // Typing narrows the list as soon as the sheet is open.
              autoFocus
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder="Filter by name or key"
              aria-label="Filter shortcuts"
              spellCheck={false}
            />
            <Dialog.Close
              render={
                <IconButton label="Close" keys="Esc">
                  <Xmark />
                </IconButton>
              }
            />
          </header>
          {/* The board keeps its place over the list, which scrolls; a window too narrow for it has the list. */}
          <div className="shrink-0 px-4 pt-1 shadow-hairline-b max-md:hidden">
            <KeyMap
              uses={uses}
              held={held.length ? held : clicked}
              prefix={held.length ? "" : prefix}
              lit={lit}
              onHold={(m) => {
                setPrefix("");
                setClicked((was) => (was.includes(m) ? was.filter((x) => x !== m) : [...was, m]));
              }}
              onPrefix={(next) => {
                setClicked([]);
                setPrefix(next);
              }}
              onPoint={setPointed}
              onPick={(key) => setFilter((was) => (was === keyLabel(key) ? "" : keyLabel(key)))}
            />
            <p className="flex h-9 min-w-0 items-center gap-2 text-caption text-ink-3">
              {firstPointed ? (
                <>
                  <Kbd k={firstPointed.key} />
                  <span className="truncate">
                    {pointed.map((u, i) => (
                      <span key={u.id}>
                        {i ? " · " : ""}
                        {u.merging ? "In a merge: " : ""}
                        <span className="text-ink">{u.label}</span>
                      </span>
                    ))}
                  </span>
                </>
              ) : (
                `Hold ${keyLabel("Shift+F1").replace(/\+?F1$/, "")} or ${keyLabel("Mod+F1").replace(/\+?F1$/, "")} to see what they add`
              )}
            </p>
          </div>
          <div className="min-h-0 flex-1 scrolls px-4 pb-4">
            {GROUPS.map((g) => {
              const rows = shown.filter((a) => a.group === g && !keyless.includes(a));
              return rows.length ? (
                <section key={g} className="pt-3">
                  <h3 className="pb-1 text-caption font-medium text-ink-3">{g}</h3>
                  <div className={COLUMNS}>{rows.map(row)}</div>
                </section>
              ) : null;
            })}
            {keyless.length ? (
              <section className="pt-3">
                <h3 className="pb-1 text-caption font-medium text-ink-3">No key yet</h3>
                <div className={COLUMNS}>{keyless.map(row)}</div>
              </section>
            ) : null}
            {shown.length ? null : <EmptyList title="No shortcut matches" />}
            {stray.map(([id, why]) => (
              <p key={id} className="pt-3 text-caption text-red">
                <code>keys.{id}</code>: {why}
              </p>
            ))}
            <p className="pt-4 text-caption text-ink-3">
              Also: <Kbd k="Esc" /> closes what's open, <Kbd k="?" /> lists every command.
            </p>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
