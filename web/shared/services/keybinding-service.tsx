import type { ReactNode } from "react";
import { BindingProvider } from "~/ui/Tooltip";
import { Emitter, type Event } from "../lib/event";
import { Disposable } from "../lib/lifecycle";
import { reasonOf } from "../server/answers";
import type { api } from "../server/api";
import type { ConfigSetting } from "../server/nit";
import { createServiceId, useEvent, useService } from "../state/service";

/** Your own keys for actions, by action id, in nit's notation ("Mod+j", "C", "g d"). */
export type CustomKeys = Readonly<Record<string, readonly string[]>>;
/** An action as the keyboard knows it: its id and its own keys. */
export type KeyedAction = { id: string; keys: string[] };

/** An action's keys: yours if you set them, else its own. */
export const keysWith = (action: { id: string; keys: string[] }, custom: CustomKeys): readonly string[] =>
  custom[action.id] ?? action.keys;

/**
 * Your keys for actions, kept in config.toml's [keys] table (one `keys.<action id>` entry each),
 * what the server says is wrong with any, and whether the shortcuts sheet is open.
 */
export interface IKeybindingService {
  readonly onDidChange: Event<void>;
  readonly customKeys: CustomKeys;
  /** The config's problem with each binding, by action id. */
  readonly bindingErrors: Readonly<Record<string, string>>;
  readonly isSheetOpen: boolean;
  /** Reads your keys from the config, and moves any kept in browser storage before it there, once. */
  loadBindings(): Promise<void>;
  /** An action's keys: yours if you set them, else its own. */
  getKeys(action: { id: string; keys: string[] }): readonly string[];
  /**
   * Sets an action's keys, or with null puts its own back. The screen changes at once; config.toml's
   * answer then stands, and a refusal puts the keys before it back with the reason beside them.
   */
  setKeys(id: string, keys: readonly string[] | null): Promise<void>;
  /** The keys of the action with this id: yours if you set them, else its own; none for an id no action has. */
  keysOf(id: string): readonly string[];
  openShortcutsSheet(isOpen?: boolean): void;
}

export const IKeybindingService = createServiceId<IKeybindingService>("keybindingService");

/** What the service asks of nit's server. */
export type KeybindingApi = Pick<typeof api, "configListing" | "setConfig">;
const CONFIG_PREFIX = "keys.";

/** What a binding needs from its config entry. */
type BindingEntry = Pick<ConfigSetting, "value" | "from" | "error">;

/** An entry's keys, unless it has a problem: a bad binding is shown, not used. */
const isUsable = (e: BindingEntry) => !e.error && Array.isArray(e.value) && e.value.every((k) => typeof k === "string");

export class KeybindingService extends Disposable implements IKeybindingService {
  private readonly didChange = this.register(new Emitter<void>());
  readonly onDidChange = this.didChange.event;

  private keysByAction: CustomKeys = {};
  private errorByAction: Readonly<Record<string, string>> = {};
  private sheetOpen = false;

  constructor(
    private readonly api: KeybindingApi,
    private readonly actions: { readonly actions: readonly KeyedAction[] },
  ) {
    super();
  }

  get customKeys() {
    return this.keysByAction;
  }

  get bindingErrors() {
    return this.errorByAction;
  }

  get isSheetOpen() {
    return this.sheetOpen;
  }

  async loadBindings() {
    const { entries, problems } = await this.api.configListing();
    for (const e of entries) if (e.key.startsWith(CONFIG_PREFIX)) this.take(e.key.slice(CONFIG_PREFIX.length), e);
    // A binding nit refused (no such action, a key it doesn't know) is listed apart, with the reason.
    for (const p of problems)
      if (p.key.startsWith(CONFIG_PREFIX))
        this.take(
          p.key.slice(CONFIG_PREFIX.length),
          null,
          p.line ? `config.toml line ${p.line}: ${p.message}` : p.message,
        );
    this.didChange.fire();
  }

  getKeys(action: { id: string; keys: string[] }) {
    return keysWith(action, this.keysByAction);
  }

  async setKeys(id: string, keys: readonly string[] | null) {
    await this.saveKeys(id, keys);
  }

  /** Sets the keys and says how nit answered: saved, refused (with its reason), or not reached. */
  private async saveKeys(id: string, keys: readonly string[] | null) {
    const before = this.keysByAction[id];
    const { [id]: _, ...rest } = this.keysByAction;
    this.keysByAction = keys ? { ...rest, [id]: keys } : rest;
    this.didChange.fire();
    try {
      this.take(id, await this.api.setConfig(CONFIG_PREFIX + id, keys));
    } catch (error) {
      // The server names the key first ("keys.x: there's no action…"); the sheet already shows which.
      const reason = reasonOf(error).replace(`${CONFIG_PREFIX}${id}: `, "");
      this.take(id, before ? { value: before, from: "user" } : null, reason);
    }
    this.didChange.fire();
  }

  keysOf(id: string) {
    const action = this.actions.actions.find((a) => a.id === id);
    return action ? this.getKeys(action) : [];
  }

  openShortcutsSheet(isOpen = !this.sheetOpen) {
    this.sheetOpen = isOpen;
    this.didChange.fire();
  }

  /** What the config says of one binding: its keys if usable, its problem if any. */
  private take(id: string, entry: BindingEntry | null, error?: string) {
    const { [id]: _, ...rest } = this.keysByAction;
    this.keysByAction =
      entry && entry.from !== "default" && isUsable(entry) ? { ...rest, [id]: entry.value as string[] } : rest;
    const { [id]: __, ...others } = this.errorByAction;
    const reason = error ?? entry?.error;
    this.errorByAction = reason ? { ...others, [id]: reason } : others;
  }
}

/** Your keys, re-read when they change. */
export function useCustomKeys() {
  const keybindings = useService(IKeybindingService);
  return useEvent(keybindings.onDidChange, () => keybindings.customKeys);
}

/** The config's problem with each binding, by action id. */
export function useKeyErrors() {
  const keybindings = useService(IKeybindingService);
  return useEvent(keybindings.onDidChange, () => keybindings.bindingErrors);
}

export function useShortcutsSheetOpen() {
  const keybindings = useService(IKeybindingService);
  return useEvent(keybindings.onDidChange, () => keybindings.isSheetOpen);
}

/** Gives every key hint (ui/Kbd, ui/Tooltip) the key you bound, re-drawn when your keys change. */
export function KeybindingsProvider({ children }: { children: ReactNode }) {
  const keybindings = useService(IKeybindingService);
  const customKeys = useCustomKeys();
  return (
    <BindingProvider keysOf={(id) => keybindings.keysOf(id)} keys={customKeys}>
      {children}
    </BindingProvider>
  );
}
