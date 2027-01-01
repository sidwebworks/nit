import { useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { Button } from "~/ui/Button";
import { useWork } from "~/ui/use-work";
import { FIELD } from "./fields";

/** A value that belongs in another field: says so, with a button that saves it there. */
function ElsewhereNote({
  says,
  action,
  move,
  isMoving,
  onMove,
}: {
  says: string;
  action: string;
  move: (value: string) => Promise<unknown>;
  isMoving: boolean;
  onMove: (move: (value: string) => Promise<unknown>) => void;
}) {
  return (
    <output className="flex min-h-7 items-center gap-2 rounded-control bg-accent-tint py-1 pr-1 pl-2.5 text-caption text-ink-2">
      <span className="min-w-0 flex-1 text-pretty">{says}</span>
      <Button tone="secondary" size="sm" loading={isMoving} onClick={() => onMove(move)}>
        {action}
      </Button>
    </output>
  );
}

/**
 * A secret kept in your keychain and never shown again. A green dot says one is saved; Enter
 * saves what's typed, Remove deletes it.
 */
export function SecretField({
  saved,
  store,
  label,
  placeholder,
  elsewhere,
  canRemove = true,
}: {
  saved: boolean;
  /** Saves (or with null removes) the value; resolves to whether one is saved now. */
  store: (value: string | null) => Promise<boolean>;
  label: string;
  placeholder: string;
  /** It can be taken out here; not what something else can't do without. */
  canRemove?: boolean;
  /**
   * A value that belongs in another field says so, with a button
   * that saves it there. Nothing moves until it is pressed.
   */
  elsewhere?: (value: string) => { says: string; action: string; move: (value: string) => Promise<unknown> } | null;
}) {
  const [text, setText] = useState("");
  const saving = useWork();
  const error = saving.error ? reasonOf(saving.error) || "Couldn't save the key." : null;
  const note = text.trim() ? (elsewhere?.(text) ?? null) : null;
  // Saved or removed shows in the field itself: its dot and its placeholder.
  const start = (store: () => Promise<unknown>) =>
    saving.start(async () => {
      await store();
      setText("");
    });
  const save = (key: string | null) => start(() => store(key));
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="flex min-w-0 items-center gap-1.5">
        <div className="relative min-w-0 flex-1">
          <input
            type="password"
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              saving.clear();
            }}
            onKeyDown={(e) => e.key === "Enter" && text.trim() && save(text.trim())}
            placeholder={saved ? "Saved" : placeholder}
            spellCheck={false}
            autoComplete="off"
            aria-label={saved ? `${label}, saved: type a new one to replace it` : label}
            aria-invalid={!!error}
            className={`${FIELD} w-full font-mono text-caption placeholder:font-sans placeholder:text-body ${saved ? "pl-6" : ""}`}
          />
          {saved && !text ? (
            <span aria-hidden className="absolute top-1/2 left-2.5 size-1.5 -translate-y-1/2 rounded-full bg-green" />
          ) : null}
        </div>
        {text.trim() ? (
          <Button tone="secondary" loading={saving.isSlow} onClick={() => save(text.trim())}>
            Save
          </Button>
        ) : saved && canRemove ? (
          <Button tone="ghost" loading={saving.isSlow} onClick={() => save(null)}>
            Remove
          </Button>
        ) : null}
      </div>
      {note ? (
        <ElsewhereNote {...note} isMoving={saving.isSlow} onMove={(move) => start(() => move(text.trim()))} />
      ) : null}
      {error ? (
        <p role="alert" className="truncate text-caption text-red" title={error}>
          {error}
        </p>
      ) : null}
    </div>
  );
}
