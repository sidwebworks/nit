import { Debouncer } from "@tanstack/pacer/debouncer";
import type { QueryClient } from "@tanstack/react-query";
import { disposablePacer } from "../lib/async";
import { Emitter, type Event } from "../lib/event";
import { Disposable } from "../lib/lifecycle";
import { reasonOf } from "../server/answers";
import { aiRunsQuery, configQuery, repoAiQuery } from "../server/query";
import { DEFAULT_PREFS, type Prefs } from "../server/wire";
import type { IStore } from "../state/service";
import { createServiceId } from "../state/service";
import type { State } from "../state/state";
import type { INotificationService } from "./notification-service";

/** The store's fields this service owns. */
export type PreferencesSlice = Pick<State, "prefs">;

/** Your preferences as the page starts: the saved ones the server put in the boot script. */
export const initialPreferences = (): Prefs => ({
  ...DEFAULT_PREFS,
  ...globalThis.nitPrefs,
});

/** What the diff leaves out, as the server names it (Settings → Diff → Hide). */
export const hiddenChangeKindsOf = (prefs: Prefs) =>
  [
    prefs.hideWhitespace && "space",
    prefs.hideLayout && "layout",
    prefs.hideTrailingCommas && "commas",
    prefs.hideImportOrder && "imports",
  ].filter((kind): kind is string => !!kind);

/**
 * Your preferences (the settings screen), saved for every review. A change shows on the page at
 * once and is saved, each preference on its own (a number after a pause); a save nit refuses puts that one
 * back and says why in a toast, with Try again.
 */
export interface IPreferencesService {
  /** What the diff leaves out changed: the review must be read again. */
  readonly onDidChangeHiddenChanges: Event<void>;
  updatePreferences(patch: Partial<Prefs>): void;
  /**
   * Preferences saved in another tab or another repo's nit, as they stand now. An edit made here
   * that's still being saved wins: it's the newer one, and its own echo arrives right after.
   */
  applySharedPreferences(prefs: Prefs): void;
}

export const IPreferencesService = createServiceId<IPreferencesService>("preferencesService");

/** A stepper held down sends one save, not twenty. */
const SAVE_PAUSE_MS = 300;

export class PreferencesService extends Disposable implements IPreferencesService {
  private readonly hiddenChanges = this.register(new Emitter<void>());
  readonly onDidChangeHiddenChanges = this.hiddenChanges.event;

  /** The last value nit took, per preference: what a refusal puts back. */
  private readonly savedValueByKey: Partial<Prefs> = {};
  /**
   * The pause before each preference is saved. Pacer's plain Debouncer, with the save outside it:
   * an AsyncDebouncer clears the waiting call when an older save is answered, so an edit made
   * just before that answer was lost.
   */
  private readonly saveDebouncersByKey: Partial<Record<keyof Prefs, Debouncer<() => void>>> = {};
  /** Saves sent or waiting, per preference: while any are, a shared echo doesn't overwrite the page. */
  private readonly pendingSavesByKey = new Map<keyof Prefs, number>();

  constructor(
    private readonly state: IStore<PreferencesSlice>,
    private readonly savePreferences: (patch: Partial<Prefs>) => Promise<unknown>,
    private readonly notifications: INotificationService,
    private readonly queryClient: Pick<QueryClient, "invalidateQueries">,
  ) {
    super();
  }

  updatePreferences(patch: Partial<Prefs>) {
    const prefs = this.state.get().prefs;
    for (const key of Object.keys(patch) as (keyof Prefs)[]) {
      if (!(key in this.savedValueByKey)) Object.assign(this.savedValueByKey, { [key]: prefs[key] });
      const debouncer = this.saveDebouncerFor(key);
      if (!debouncer.store.state.isPending) this.countPendingSave(key, 1); // one per save, not per call
      debouncer.maybeExecute();
    }
    this.showPreferences(patch);
    // What is picked is saved at once, so a reload right after keeps it; only a number is held down
    // on its stepper. Picked again while that save is on its way, it waits too: two saves side by
    // side could land in either order.
    for (const key of Object.keys(patch) as (keyof Prefs)[])
      if (typeof patch[key] !== "number" && this.pendingSavesByKey.get(key) === 1) this.saveDebouncerFor(key).flush();
  }

  private saveDebouncerFor(key: keyof Prefs) {
    this.saveDebouncersByKey[key] ??= this.register(
      disposablePacer(new Debouncer<() => void>(() => void this.save(key), { wait: SAVE_PAUSE_MS })),
    );
    return this.saveDebouncersByKey[key];
  }

  applySharedPreferences(shared: Prefs) {
    const current = this.state.get().prefs;
    const prefs = { ...shared };
    for (const key of Object.keys(prefs) as (keyof Prefs)[])
      if (this.pendingSavesByKey.has(key)) Object.assign(prefs, { [key]: current[key] });
      else if (key in this.savedValueByKey) Object.assign(this.savedValueByKey, { [key]: shared[key] });
    if (JSON.stringify(prefs) === JSON.stringify(current)) return;
    const isHiddenChanged = hiddenChangeKindsOf(prefs).join() !== hiddenChangeKindsOf(current).join();
    this.state.set({ prefs });
    void this.queryClient.invalidateQueries({ queryKey: configQuery.queryKey });
    void this.queryClient.invalidateQueries({ queryKey: aiRunsQuery.queryKey });
    void this.queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
    if (isHiddenChanged) this.hiddenChanges.fire();
  }

  /** Sends the preference as it stands now; a refusal puts back only what was refused. */
  private async save(key: keyof Prefs) {
    const sent = this.state.get().prefs[key];
    try {
      await this.savePreferences({ [key]: sent });
      Object.assign(this.savedValueByKey, { [key]: sent });
      void this.queryClient.invalidateQueries({ queryKey: configQuery.queryKey }); // Settings reads the file again
      void this.queryClient.invalidateQueries({ queryKey: aiRunsQuery.queryKey }); // the server decides what runs AI
      void this.queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
    } catch (error) {
      const reason = reasonOf(error, "nit didn't take this value.");
      // A newer edit of the same preference is on its own way: leave it.
      if (this.state.get().prefs[key] === sent) this.showPreferences({ [key]: this.savedValueByKey[key] });
      this.notifications.error("Couldn't save that setting", {
        why: reason,
        again: () => this.updatePreferences({ [key]: sent }),
      });
    } finally {
      this.countPendingSave(key, -1);
    }
  }

  /** The value on the page, and the review read again when it changes what the diff leaves out. */
  private showPreferences(patch: Partial<Prefs>) {
    const before = hiddenChangeKindsOf(this.state.get().prefs).join();
    this.state.set((s) => ({ prefs: { ...s.prefs, ...patch } }));
    if (hiddenChangeKindsOf(this.state.get().prefs).join() !== before) this.hiddenChanges.fire();
  }

  private countPendingSave(key: keyof Prefs, by: number) {
    const count = (this.pendingSavesByKey.get(key) ?? 0) + by;
    if (count > 0) this.pendingSavesByKey.set(key, count);
    else this.pendingSavesByKey.delete(key);
  }
}
