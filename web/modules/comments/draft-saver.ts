import { AsyncRetryer } from "@tanstack/pacer/async-retryer";
import { Debouncer } from "@tanstack/pacer/debouncer";
import type { DraftsInFlight } from "~/modules/review/review-service";
import { type IDisposable, noop } from "~/shared/lib/lifecycle";
import type { Kept } from "~/shared/lib/storage";
import type { api } from "~/shared/server/api";
import type { Draft } from "~/shared/server/wire";
import type { IStore } from "~/shared/state/service";
import type { State } from "~/shared/state/state";

/** The store's fields the saver writes (saving marks) and reads (the drafts as they stand, the repo). */
export type DraftSaverSlice = Pick<State, "drafts" | "saving" | "data">;

const SAVE_PAUSE_MS = 300;
/** A save that failed is tried again this often, until it goes through. */
const RETRY_WAIT_MS = 3000;

type DraftSaves = {
  pauseDebouncer: Debouncer<(d: Draft) => void>;
  retryer: AsyncRetryer<(d: Draft) => Promise<void>>;
  /** The edition most recently handed to `persist`. */
  latest: Draft;
};

/**
 * Saving drafts: each 300ms after its last edit, kept in browser storage until the server has it,
 * and tried again every 3s while saving fails. Owned by the drafts service, which composes them.
 */
export class DraftSaver implements IDisposable {
  private readonly savesById = new Map<string, DraftSaves>();
  /** The save of each draft the server hasn't answered yet. */
  private readonly sendingById = new Map<string, Promise<unknown>>();

  constructor(
    private readonly state: IStore<DraftSaverSlice>,
    private readonly saveDraft: (typeof api)["saveDraft"],
    private readonly inFlight: { unsaved: Set<string>; deleted: Set<string> } & DraftsInFlight,
    private readonly backups: Kept,
  ) {}

  /** The backups left for this review, newest edit or not: the drafts service decides what to keep. */
  readBackups(): { key: string; draft: Draft | null }[] {
    const keys = this.backups.keys().filter((key) => key.startsWith(this.backupPrefix()));
    return keys.map((key) => {
      try {
        return { key, draft: JSON.parse(this.backups.read(key) as string) as Draft };
      } catch {
        return { key, draft: null }; // not a draft: written by another nit, or cut short
      }
    });
  }

  removeBackupKey(key: string) {
    this.backups.keep(key, null);
  }

  dispose() {
    for (const id of [...this.savesById.keys()]) this.stopSaving(id);
  }

  // Every review shares the one server's origin, so a backup names its repository too.
  private backupPrefix() {
    const data = this.state.get().data;
    return `nit.draft.${data?.repo ?? ""}:${data?.branch ?? ""}.`;
  }

  removeBackup(id: string) {
    this.backups.keep(this.backupPrefix() + id, null);
  }

  /** Whether this is still the draft as it stands: an edit made during a save is on its own way. */
  private isLatest(draft: Draft) {
    return this.state.get().drafts.find((d) => d.id === draft.id)?.updatedAt === draft.updatedAt;
  }

  /** Once the save of this draft already sent has its answer, whichever it is. */
  async whenSent(id: string) {
    await this.sendingById.get(id)?.catch(noop);
  }

  private async save(draft: Draft) {
    this.state.set((s) => ({ saving: { ...s.saving, [draft.id]: "saving" } }));
    const sending = this.saveDraft(draft);
    this.sendingById.set(draft.id, sending);
    try {
      await sending;
      // The newer edit has its own, newer backup: that one stays.
      if (this.isLatest(draft)) {
        this.inFlight.unsaved.delete(draft.id);
        this.removeBackup(draft.id);
      }
      this.state.set((s) => {
        const { [draft.id]: _, ...saving } = s.saving;
        return { saving };
      });
    } catch (error) {
      if (this.isLatest(draft)) this.state.set((s) => ({ saving: { ...s.saving, [draft.id]: "error" } }));
      throw error; // to the retryer
    } finally {
      if (this.sendingById.get(draft.id) === sending) this.sendingById.delete(draft.id);
    }
  }

  /**
   * A draft is saved 300ms after its last edit; a save that fails is tried again every 3s until it
   * goes through (the text is in browser storage meanwhile). A newer edit replaces those tries.
   */
  persist(draft: Draft, isNow = false) {
    this.inFlight.unsaved.add(draft.id);
    this.backups.keep(this.backupPrefix() + draft.id, JSON.stringify(draft));
    let saves = this.savesById.get(draft.id);
    if (!saves) {
      // A new save of the draft replaces the last one's tries (AsyncRetryer aborts them itself).
      let created: DraftSaves | undefined;
      const retryer = new AsyncRetryer((d: Draft) => this.save(d), {
        maxAttempts: Number.POSITIVE_INFINITY,
        backoff: "fixed",
        baseWait: RETRY_WAIT_MS,
        throwOnError: false,
      });
      const pauseDebouncer = new Debouncer<(d: Draft) => void>(
        (d) => {
          void retryer.execute(d).then(() => {
            if (created) this.retire(created, d);
          });
        },
        { wait: SAVE_PAUSE_MS },
      );
      created = { pauseDebouncer, retryer, latest: draft };
      saves = created;
      this.savesById.set(draft.id, saves);
    }
    saves.latest = draft;
    saves.retryer.abort(); // the last version's retries stop now; a save already sent still lands
    saves.pauseDebouncer.maybeExecute(draft);
    if (isNow) saves.pauseDebouncer.flush();
  }

  /** Once a save went through and nothing newer waits to be saved, its saves are dropped. */
  private retire(saves: DraftSaves, saved: Draft) {
    if (saves.latest !== saved || saves.pauseDebouncer.store.state.isPending) return;
    if (saves.retryer.store.state.isExecuting) return;
    if (this.savesById.get(saved.id) === saves) this.savesById.delete(saved.id);
  }

  /**
   * Saves the draft now, in place of the save that was waiting. Rejects when the server doesn't
   * take it; the tries every 3s go on then, as after any failed save.
   */
  async saveNow(draft: Draft) {
    this.stopSaving(draft.id);
    try {
      await this.save(draft);
    } catch (error) {
      this.persist(draft);
      throw error;
    }
  }

  /** No more saves of this draft: the one waiting is dropped, and so are its retries. */
  stopSaving(id: string) {
    const saves = this.savesById.get(id);
    saves?.pauseDebouncer.cancel();
    saves?.retryer.abort();
    this.savesById.delete(id);
  }
}
