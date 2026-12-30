import { Data } from "effect";
import { nanoid } from "nanoid";
import { isCommentPosting } from "~/modules/pull-request/review-post-machine";
import { diffLineAt } from "~/modules/review/lines";
import { uncovering } from "~/modules/review/navigation-service";
import { fileIndexOf } from "~/modules/review/patch-files";
import { currentFileOf, type DraftsInFlight, type IReviewService } from "~/modules/review/review-service";
import { Disposable, type IDisposable } from "~/shared/lib/lifecycle";
import type { Kept } from "~/shared/lib/storage";
import { basename, counted, roundFrom } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { DismissReason, Draft } from "~/shared/server/wire";
import type { INotificationService } from "~/shared/services/notification-service";
import { createServiceId, type IStore } from "~/shared/state/service";
import { type State, threadOf } from "~/shared/state/state";
import { DraftSaver } from "./draft-saver";
import { hasContent, isGoneTo, isYours, orderDrafts, orderFindings } from "./drafts";

/** The store's fields this service owns (drafts, the one being edited, saving marks), and what it reads. */
export type DraftsSlice = Pick<
  State,
  | "drafts"
  | "answering"
  | "editing"
  | "suggesting"
  | "focused"
  | "shown"
  | "post"
  | "saving"
  | "cursor"
  | "anchor"
  | "peek"
  | "fullFiles"
  | "files"
  | "current"
  | "settingsOpen"
  | "beside"
  | "page"
  | "narrow"
  | "data"
  | "github"
>;

/**
 * Your comments before they're posted. Each is saved a moment after its last edit, kept in
 * browser storage until the server has it, and restored from there after a crash.
 */
export interface IDraftsService {
  /** Opens the composer at once on the selected lines; their text is filled in when the file arrives. */
  startComment(): void;
  /** A comment on the whole file rather than on lines (line 0, shown above the first change). */
  startFileComment(): void;
  /** Starts (or reopens) a reply on an existing thread. It posts with the review. */
  startReply(threadId: string): void;
  /** Changes its words. A finding of the co-review's whose words you change is yours from then on. */
  updateDraft(id: string, patch: Partial<Pick<Draft, "body" | "suggestion">>): void;
  /** Drafts added outside the page (an agent's comments), which the server has saved. */
  addArrived(drafts: Draft[]): void;
  /** Your answer to your coding agent under a comment it replied to: the comment is its again. Throws when nit didn't take it. */
  answerAgent(id: string, body: string): Promise<void>;
  /** Replaces a draft wholesale and saves it now (accepting Claude's proposal). */
  replaceDraft(next: Draft): void;
  editDraft(id: string): void;
  /** You went elsewhere with this comment open: one with nothing in it goes, and a finding you didn't change stays AI's. */
  letGo(id: string): void;
  /**
   * Closes the composer. A draft left empty goes, and a finding left in its own words stays one,
   * unless it was closed to `keep` what it says as your comment.
   */
  finishEditing(keep?: boolean): void;
  /** Closes the composer and drops what is in it: the comment, or your changes to a finding. */
  discardEditing(id: string): void;
  removeDraft(id: string, offerUndo?: boolean): void;
  /**
   * Dismisses a finding the co-review proposed. It is kept, folded where it was, like a resolved
   * thread: there to read again and to bring back, never posted.
   */
  dismissFinding(id: string): void;
  /** Says why a finding was dismissed, or takes that back with null: co-review learns from it. */
  sayWhyDismissed(id: string, reason: DismissReason | null): void;
  restoreFinding(id: string): void;
  /** The next or previous finding that waits for your answer, what matters most first. */
  focusAdjacentFinding(direction: 1 | -1): void;
  applySuggestion(id: string): Promise<void>;
  /** Opens a draft's file and puts the cursor and focus on it. */
  focusDraft(id: string): void;
  /** The next or previous draft in review order. */
  focusAdjacentDraft(direction: 1 | -1): void;
  /**
   * Says which comments are still being written, now and as that changes: open in a composer, or
   * closed with their last words not saved yet. Your coding agent isn't handed those.
   */
  tellWriting(say: (ids: string[]) => void): IDisposable;
  /** Offline backups left by a crash or a stopped server get restored on load. */
  restoreBackups(): void;
  /**
   * The ids of the comments a review posts: yours on screen, with something in them. Each one
   * the server doesn't have as it stands is saved first, so what posts is what you see, and
   * nothing the server still holds from before (a comment whose delete didn't reach it) goes
   * with it. Rejects when one can't be saved.
   */
  readyToPost(only?: string[]): Promise<string[]>;
}

export const IDraftsService = createServiceId<IDraftsService>("draftsService");

/** The comments on screen couldn't be saved (`readyToPost`), so nothing was done with them. */
export class NotSaved extends Data.TaggedError("NotSaved") {}

/** What the service asks of nit's server. */
export type DraftsApi = Pick<typeof api, "saveDraft" | "deleteDraft" | "applySuggestion" | "answerAgent">;
const sameWords = (a: Draft, b: Draft) => a.body === b.body && a.suggestion === b.suggestion;

export class DraftsService extends Disposable implements IDraftsService {
  private readonly _saver: DraftSaver;
  /** The comment whose composer is open, as last seen. */
  private _open: string | null = null;
  /** The findings you are changing, as the co-review wrote them, to put back if you change your mind. */
  private readonly _changedFindings = new Map<string, Draft>();

  /** `inFlight` is shared with the review: a reload in flight must not undo a save or a delete. */
  constructor(
    private readonly _state: IStore<DraftsSlice>,
    private readonly _api: DraftsApi,
    private readonly _review: Pick<IReviewService, "getSelection" | "getFileContents" | "loadReview" | "openFile">,
    private readonly _notifications: INotificationService,
    private readonly _inFlight: { unsaved: Set<string>; deleted: Set<string> } & DraftsInFlight,
    backups: Kept,
  ) {
    super();
    this._saver = this._register(new DraftSaver(_state, _api.saveDraft, _inFlight, backups));
    // A composer is closed by whatever moves you (another file, a jump): what it was on is let go
    // of here, so none of them leaves an empty comment behind.
    this._register(
      _state.onDidChange(() => {
        const { editing } = _state.get();
        if (editing === this._open) return;
        const left = this._open;
        this._open = editing;
        if (left) this.letGo(left);
      }),
    );
  }

  letGo(id: string) {
    const s = this._state.get();
    const draft = this._find(id);
    // Its lines are being edited: the comment opens again after.
    if (!draft || s.editing === id || s.suggesting?.draftId === id) return;
    const finding = this._changedFindings.get(id);
    if (finding && (!hasContent(draft) || sameWords(draft, finding))) this._putBack(finding);
    else if (!hasContent(draft) && !draft.proposal) this.removeDraft(id, false);
  }

  tellWriting(say: (ids: string[]) => void) {
    let said = "";
    const tell = () => {
      const { drafts, editing, suggesting } = this._state.get();
      const ids = drafts
        .map((d) => d.id)
        .filter((id) => id === editing || id === suggesting?.draftId || this._inFlight.unsaved.has(id));
      if (ids.join() === said) return;
      said = ids.join();
      say(ids);
    };
    tell();
    return this._state.onDidChange(tell);
  }

  startFileComment() {
    const s = this._state.get();
    const file = currentFileOf(s);
    if (!file) return;
    const existing = s.drafts.find((d) => d.path === file.name && d.start === 0);
    if (existing) return this._state.set({ editing: existing.id, focused: existing.id });
    const draft = this._newDraft({ path: file.name, side: "additions", start: 0, end: 0 });
    this._state.set((st) => ({ drafts: [...st.drafts, draft], editing: draft.id, focused: draft.id }));
  }

  startComment() {
    const s = this._state.get();
    const file = currentFileOf(s);
    const selection = this._review.getSelection();
    if (!file || !selection) return;
    // A separator expands only in the diff viewer. Keep the line visible when the draft redraws it.
    if (
      !file.isPartial &&
      !s.fullFiles.has(file.name) &&
      !diffLineAt(file, { side: selection.side, line: selection.end })
    )
      this._state.set({ fullFiles: new Set([...s.fullFiles, file.name]) });
    const existing = s.drafts.find(
      (d) =>
        d.path === file.name && d.side === selection.side && d.start === selection.start && d.end === selection.end,
    );
    if (existing) return this._state.set({ editing: existing.id, focused: existing.id });
    const draft = this._newDraft({ path: file.name, ...selection });
    if (!file.isPartial) {
      const lines = selection.side === "additions" ? file.additionLines : file.deletionLines;
      draft.anchor = lines.slice(selection.start - 1, selection.end).map((line) => line.replace(/\n$/, ""));
    }
    this._state.set((st) => ({ drafts: [...st.drafts, draft], editing: draft.id, focused: draft.id, anchor: null }));
    if (!file.isPartial) return;
    this._review.getFileContents(file).then(
      (text) => {
        const source = (selection.side === "additions" ? text.new : text.old) ?? "";
        const anchor: string[] = [];
        let from = 0;
        for (let line = 1; line <= selection.end; line++) {
          const next = source.indexOf("\n", from);
          if (line >= selection.start) anchor.push(source.slice(from, next === -1 ? undefined : next));
          if (next === -1) break;
          from = next + 1;
        }
        this._state.set((st) => ({ drafts: st.drafts.map((d) => (d.id === draft.id ? { ...d, anchor } : d)) }));
        const filled = this._find(draft.id);
        if (filled && hasContent(filled)) this._saver.persist(filled);
      },
      () => this._notifications.error("Couldn't read the file. The comment is saved without its line text."),
    );
  }

  startReply(threadId: string) {
    const s = this._state.get();
    const thread = threadOf(s, threadId);
    if (!thread) return;
    const existing = s.drafts.find((d) => d.replyTo === threadId);
    if (existing) return this._state.set({ editing: existing.id, focused: existing.id });
    const draft: Draft = {
      ...this._newDraft({
        path: thread.path,
        side: thread.side,
        start: thread.startLine ?? thread.line ?? 0,
        end: thread.line ?? 0,
      }),
      replyTo: threadId,
    };
    this._state.set((st) => ({ drafts: [...st.drafts, draft], editing: draft.id, focused: draft.id }));
  }

  updateDraft(id: string, patch: Partial<Pick<Draft, "body" | "suggestion">>) {
    const current = this._find(id);
    if (!current) return;
    const next = { ...current, ...patch, updatedAt: Date.now() };
    if (current.proposal && !sameWords(next, current)) {
      this._changedFindings.set(id, current);
      next.proposal = null;
    }
    this._state.set((s) => ({ drafts: s.drafts.map((d) => (d.id === id ? next : d)) }));
    if (hasContent(next)) this._saver.persist(next);
  }

  addArrived(drafts: Draft[]) {
    const byId = new Map(drafts.map((d) => [d.id, d]));
    const here = new Set(this._state.get().drafts.map((d) => d.id));
    const arrived = drafts.filter((d) => !here.has(d.id));
    // A comment here that was answered: only its thread is taken, so words you are typing stay.
    this._state.set((s) => ({
      drafts: [
        ...s.drafts.map((d) => {
          const now = byId.get(d.id);
          return now ? { ...d, replies: now.replies } : d;
        }),
        ...arrived,
      ],
    }));
    if (!arrived.length) return;
    this._notifications.info(`${counted(arrived.length, "comment")} from your agent`);
  }

  async answerAgent(id: string, body: string) {
    const words = body.trim();
    if (!words) return;
    // One that fails throws: the composer keeps your words and says why, in place.
    const saved = await this._api.answerAgent(id, words);
    this._state.set((s) => ({
      answering: s.answering === id ? null : s.answering,
      drafts: s.drafts.map((d) => (d.id === id ? { ...d, replies: saved.replies } : d)),
    }));
  }

  replaceDraft(next: Draft) {
    // One copy, with its new time, on screen and to the server: the save knows the draft on
    // screen for the latest by that time, and only then counts it as saved.
    const replaced = { ...next, updatedAt: Date.now() };
    this._state.set((s) => ({ drafts: s.drafts.map((d) => (d.id === replaced.id ? replaced : d)) }));
    this._saver.persist(replaced, true);
  }

  editDraft(id: string) {
    if (this._find(id) && !this._isGoing(id)) this._state.set({ editing: id, focused: id });
  }

  /** It is on its way to GitHub, and says so: changed or deleted now, it would go up as it was and stay here to go up again. */
  private _isGoing(id: string) {
    const s = this._state.get();
    const draft = this._find(id);
    const isGoing = isCommentPosting(s, id) || (s.post.sending === "review" && !!draft && isYours(draft));
    if (isGoing) this._notifications.notify("This comment is posting.");
    return isGoing;
  }

  finishEditing(keep = false) {
    const s = this._state.get();
    const draft = s.drafts.find((d) => d.id === s.editing);
    this._open = null; // closed here, on purpose
    this._state.set({ editing: null });
    if (!draft) return;
    const finding = this._changedFindings.get(draft.id);
    if (finding && (!hasContent(draft) || (!keep && sameWords(draft, finding)))) this._putBack(finding);
    else if (!hasContent(draft)) this.removeDraft(draft.id, false);
    else if (keep) {
      this._changedFindings.delete(draft.id);
      if (draft.proposal) this.replaceDraft({ ...draft, proposal: null });
    }
  }

  discardEditing(id: string) {
    const draft = this._find(id);
    const finding = this._changedFindings.get(id);
    this._open = null;
    this._state.set({ editing: null });
    if (finding) this._putBack(finding);
    else if (draft && !draft.proposal) this.removeDraft(id, hasContent(draft));
  }

  /** The co-review's finding again, in its own words, on the lines it is on now. */
  private _putBack({ id, body, suggestion, proposal }: Draft) {
    this._changedFindings.delete(id);
    const draft = this._find(id);
    if (draft) this.replaceDraft({ ...draft, body, suggestion, proposal });
  }

  dismissFinding(id: string) {
    const draft = this._find(id);
    if (!draft?.proposal || draft.proposal.dismissed) return;
    // The next one that waits takes the focus, so going through them never stalls on a fold.
    const waiting = orderFindings(this._state.get());
    const next = waiting[(waiting.findIndex((d) => d.id === id) + 1) % waiting.length];
    this.replaceDraft({ ...draft, proposal: { ...draft.proposal, dismissed: true } });
    if (next && next.id !== id) this.focusDraft(next.id);
    else this._state.set({ focused: null });
    this._notifications.info("Finding dismissed", () => this.restoreFinding(id));
  }

  sayWhyDismissed(id: string, reason: DismissReason | null) {
    const draft = this._find(id);
    if (!draft?.proposal?.dismissed) return;
    const { reason: _, ...proposal } = draft.proposal;
    this.replaceDraft({ ...draft, proposal: reason ? { ...proposal, reason } : proposal });
  }

  restoreFinding(id: string) {
    const draft = this._find(id);
    if (!draft?.proposal?.dismissed) return;
    // Waiting again, it was dismissed for no reason.
    const { reason: _, ...proposal } = draft.proposal;
    this.replaceDraft({ ...draft, proposal: { ...proposal, dismissed: false } });
    this._show(draft);
  }

  focusAdjacentFinding(direction: 1 | -1) {
    const s = this._state.get();
    const waiting = orderFindings(s);
    if (!waiting.length) return;
    const at = waiting.findIndex((d) => d.id === s.focused);
    // From anywhere else, forward starts at the first and back at the last.
    const next = waiting[roundFrom(waiting.length, at, direction)];
    this.focusDraft(next.id);
  }

  removeDraft(id: string, offerUndo = true) {
    const draft = this._find(id);
    if (!draft || this._isGoing(id)) return;
    // A finding of the co-review's is dismissed, not deleted; one already dismissed stays as it is.
    if (draft.proposal) return this.dismissFinding(id);
    // Deleted, the server forgets the finding it was: there is nothing to put back.
    this._changedFindings.delete(id);
    this._saver.stopSaving(id);
    this._inFlight.unsaved.delete(id);
    this._state.set((s) => ({
      drafts: s.drafts.filter((d) => d.id !== id),
      focused: null,
      editing: s.editing === id ? null : s.editing,
    }));
    this._inFlight.deleted.add(id);
    // After a save already sent, which would otherwise land after the delete and bring it back.
    void this._saver.whenSent(id).then(() => {
      if (!this._inFlight.deleted.has(id)) return; // undone meanwhile
      return this._api.deleteDraft(id).then(
        () => this._inFlight.deleted.delete(id),
        // Still hidden here (and never posted: a review names the comments it posts).
        () => this._notifications.error("nit didn't answer, so the comment isn't deleted there. Is nit still running?"),
      );
    });
    this._saver.removeBackup(id);
    if (offerUndo && hasContent(draft))
      this._notifications.info("Comment deleted", () => {
        this._inFlight.deleted.delete(id);
        this._state.set((s) => ({ drafts: [...s.drafts, draft] }));
        this._show(draft);
        this._saver.persist(draft, true);
      });
  }

  async applySuggestion(id: string) {
    const draft = this._find(id);
    if (!draft?.suggestion) return;
    this._saver.stopSaving(id);
    try {
      await this._api.saveDraft(draft);
      await this._api.applySuggestion(id);
      // Applied, the server deletes it: here too, or a reload brings it back as a comment.
      this._inFlight.unsaved.delete(id);
      this._saver.removeBackup(id);
      this._state.set((s) => ({
        drafts: s.drafts.filter((d) => d.id !== id),
        focused: s.focused === id ? null : s.focused,
        editing: s.editing === id ? null : s.editing,
      }));
      this._notifications.info(`Suggestion applied to ${basename(draft.path)}`);
      await this._review.loadReview();
    } catch (error) {
      this._notifications.error("Couldn't apply the suggestion", { why: reasonOf(error) });
    }
  }

  focusDraft(id: string) {
    const draft = this._find(id);
    if (draft) this._show(draft);
  }

  focusAdjacentDraft(direction: 1 | -1) {
    const s = this._state.get();
    const ordered = orderDrafts(s).filter(isGoneTo);
    if (!ordered.length) return;
    const at = ordered.findIndex((d) => d.id === s.focused);
    // From anywhere else, forward starts at the first and back at the last; at the ends, it goes round.
    this._show(ordered[roundFrom(ordered.length, at, direction)]);
  }

  /** Brings a comment up in its file, from wherever you are: another file, the search, a file outside the review. */
  private _show(draft: Draft) {
    const index = fileIndexOf(this._state.get().files, draft.path);
    if (index === -1) return this._notifications.error(`${draft.path} isn't in this review any more.`);
    this._state.set((s) => uncovering(s));
    const focus = () =>
      this._state.set((s) => ({
        focused: draft.id,
        shown: { id: draft.id },
        cursor: draft.start === 0 ? s.cursor : { side: draft.side, line: draft.end },
        anchor: null,
        editing: null,
        peek: null,
      }));
    const opening = this._review.openFile(index);
    // Not if you opened another file meanwhile.
    if (opening) void opening.then(() => currentFileOf(this._state.get())?.name === draft.path && focus());
    else focus();
  }

  restoreBackups() {
    for (const { key, draft: backup } of this._saver.readBackups()) {
      // Each on its own: one unreadable backup doesn't cost the others.
      if (!backup) continue;
      const have = this._find(backup.id);
      // The server's copy is as new: the backup has nothing to add.
      if (have && have.updatedAt >= backup.updatedAt) {
        this._saver.removeBackupKey(key);
        continue;
      }
      // The newer text goes on screen too, not only to the server.
      this._state.set((s) => ({
        drafts: have ? s.drafts.map((d) => (d.id === backup.id ? backup : d)) : [...s.drafts, backup],
      }));
      this._saver.persist(backup, true);
    }
  }

  async readyToPost(only?: string[]) {
    const posting = this._state.get().drafts.filter((d) => isYours(d) && (!only || only.includes(d.id)));
    await Promise.all(posting.filter((d) => this._inFlight.unsaved.has(d.id)).map((d) => this._saver.saveNow(d)));
    return posting.map((d) => d.id);
  }

  private _newDraft(at: Pick<Draft, "path" | "side" | "start" | "end">): Draft {
    const now = Date.now();
    return {
      id: nanoid(),
      ...at,
      body: "",
      suggestion: null,
      anchor: [],
      replyTo: null,
      proposal: null,
      replies: [],
      createdAt: now,
      updatedAt: now,
    };
  }

  private _find(id: string) {
    return this._state.get().drafts.find((d) => d.id === id);
  }
}
