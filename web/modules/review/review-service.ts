import { type FileDiffMetadata, hydratePartialDiff, parseDiffFromFile } from "@pierre/diffs";
import type { QueryClient, QueryKey } from "@tanstack/react-query";
import type { IGitHubService } from "~/modules/pull-request/github-service";
import { settledWithin, whenPainted } from "~/shared/lib/async";
import { Disposable } from "~/shared/lib/lifecycle";
import { basename, counted } from "~/shared/lib/words";
import { type LoadEvent, stepped } from "~/shared/lib/work";
import { reasonOf } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import {
  askForCommits,
  commitsQuery,
  fileQuery,
  intelStatusQuery,
  mergeQuery,
  symbolsQuery,
  tokenDiffQuery,
} from "~/shared/server/query";
import type { Revert, Stale } from "~/shared/server/types";
import type { Draft, Side } from "~/shared/server/wire";
import type { INotificationService } from "~/shared/services/notification-service";
import { hiddenChangeKindsOf, type IPreferencesService } from "~/shared/services/preferences-service";
import type { PlaceInReview } from "~/shared/state/address";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import type { Point, State } from "~/shared/state/state";
import {
  changeStartsOf,
  HIGHLIGHT_AT_ONCE,
  inTreeOrder,
  linesUp,
  type Row,
  revertAt,
  rowIndexOf,
  rows,
  rowsBetween,
} from "./lines";
import { afterLoad, mergedDrafts, mergedViewed } from "./live";
import { countsOf, fileAt, fileIndexOf, PatchParts } from "./patch-files";
import { ratingOf } from "./rated";
import { fileOrderOf, isFileSetAside, neighboursOf, ringFrom } from "./viewed-service";

/** The store's fields the review owns (what was loaded, which file, the cursor in it), and what it reads. */
export type ReviewSlice = Pick<
  State,
  | "data"
  | "loading"
  | "error"
  | "files"
  | "current"
  | "rev"
  | "cursor"
  | "quietCursor"
  | "anchor"
  | "editing"
  | "focused"
  | "fullFiles"
  | "drafts"
  | "viewed"
  | "changedSinceViewed"
  | "categories"
  | "asks"
  | "stale"
  | "browse"
  | "peek"
  | "overlay"
  | "focusMode"
  | "searchOpen"
  | "page"
  | "view"
  | "suggesting"
  | "prefs"
  | "sinceViewed"
>;

export type LoadOptions = { quiet?: boolean; at?: PlaceInReview | null; beside?: Promise<unknown> };
export type LineRange = { side: Side; start: number; end: number };
type FileContents = { old: string | null; new: string | null };

/** The file the review has open. */
export const currentFileOf = (s: Pick<State, "files" | "current">) => s.files[s.current];

/**
 * The change under the cursor, as its revert. None off a change, and none while the file shows
 * only what changed since you viewed it: its old side is then that, not the base.
 */
export function revertHere(s: Pick<State, "files" | "current" | "cursor" | "sinceViewed">) {
  const file = currentFileOf(s);
  if (!file || !s.cursor || s.sinceViewed === file.name) return null;
  const change = revertAt(file, s.cursor);
  return change && { path: file.name, change };
}

/**
 * The review: loading it (and again when the code or what the diff leaves out changes), its files
 * and their full text, which file is open, and the cursor in it.
 */
export interface IReviewService {
  /**
   * Loads (or reloads) the review. The first load reports its steps for the loader, and runs once.
   * A reload the reviewer didn't ask for is `quiet`: if it fails, the review is marked out of date
   * instead of saying so. `at` is the place to open first, and `beside` what the first draw is
   * better with if it comes in time.
   */
  loadReview(options?: LoadOptions): Promise<void>;
  /** Both sides of a file's text at this version of the review. */
  getFileContents(file: FileDiffMetadata): Promise<FileContents>;
  /**
   * Swaps a parsed patch for one that also carries both files' full text, so unchanged lines can expand.
   * `isWhole`: every line is wanted. A file with hidden changes between its hunks then comes with
   * them; left at its hunks otherwise, as its two sides don't line up there.
   */
  hydrateFile(index: number, isWhole?: boolean): Promise<void>;
  /** The file at `index` and those j, k and v open from it, made ready before they are drawn. */
  prepareFilesAround(index: number): void;
  /** What a file is drawn with, asked for as the pointer reaches its row. */
  prepareFile(path: string): void;
  /** Shows the whole file, or folds unchanged lines back. Returns once the file has its full text. */
  showWholeFile(path: string, isWhole: boolean): Promise<void>;
  /** Opens a file; a promise when its part of a big patch is still on its way, for once it is open. */
  openFile(index: number): void | Promise<void>;
  moveCursor(delta: number, extend?: boolean): void;
  /** The line `delta` rows of code from `from`, in the open file: the diff, or a file outside the review. */
  cursorFrom(from: Point | null, delta: number): Point | null;
  /** Puts the cursor on `point`, undrawn if it was: a page key takes it along with the code. */
  putCursor(point: Point): void;
  /**
   * The next or previous change: in the file, then the first (or last) change of the next (or
   * previous) file with one, in the file list's order, round the review's ends.
   */
  jumpToChange(direction: 1 | -1): void;
  /** The lines Pierre says are selected. */
  setSelection(start: Point, end: Point): void;
  /** The commented range: one side, lines start..end. Mixed-side ranges keep the additions side. */
  getSelection(s?: ReviewSlice): LineRange | null;
  /**
   * Brings the review up to the code: new commits, a rewrite or a moved base reopen it on the
   * server (HEAD and the merge base read again, a pull request's checkout updated); edited files
   * only need the diff read again. Drafts and viewed marks are kept either way. Asked for with
   * nothing out of date and nothing changed, it says the review is up to date. One you didn't ask
   * for is `quiet`: it says nothing, and if it fails the review is marked out of date.
   */
  refreshFromCode(options?: { quiet?: boolean }): Promise<void>;
  /** Puts the base's lines back in the working tree for the change under the cursor; the toast undoes it. */
  revertChange(): Promise<void>;
}

export const IReviewService = createServiceId<IReviewService>("reviewService");

/** What the review asks of nit's server. */
export type ReviewApi = Pick<typeof api, "review" | "reviewParts" | "refresh" | "revertChange">;

/**
 * How long a draw of the review waits for what isn't in the review's own answer. All of it takes
 * nit a tenth of a second; GitHub may take longer than anyone should look at an empty window.
 */
const DRAWN_WHOLE_MS = 400;

/**
 * How long it waits for the rating. One worked out before is there at once. A new one takes every
 * file of the repository read, seconds in a large one, and moves nothing when it comes in later.
 */
const RATED_MS = 100;

/**
 * How long the file on screen stays for the one just opened, while its text, its symbols and what
 * changed inside its lines come in: drawn without them, its lines would change a frame or two later.
 * Longer than nit takes, and shorter than anyone waits for.
 */
const OPENED_WHOLE_MS = 120;

/** Whether a line of the new side is folded away with the file at its changes. */
export const isFoldedAway = (file: FileDiffMetadata, { side, line }: { side: Side; line: number }) =>
  side === "additions" && !rows(file).some((r) => r.side === side && r.line === line);

/** Whether a draft is on a line the file at its changes doesn't show. */
function hidesDraft(file: FileDiffMetadata, drafts: readonly Draft[]) {
  const here = drafts.filter((d) => d.path === file.name && !d.replyTo && d.start > 0);
  if (!here.length) return false;
  const visible = new Set(rows(file).map((r) => `${r.side}:${r.line}`));
  return here.some((d) => !visible.has(`${d.side}:${d.end}`));
}

/** Drafts whose saving or deleting is still on its way: a reload in flight must not undo them. */
export type DraftsInFlight = { unsaved: ReadonlySet<string>; deleted: ReadonlySet<string> };

/** A question whose answer is only waited for. */
type DrawnWith = { queryKey: QueryKey; run: () => Promise<unknown> };

/** Whether you are still where you were: the same file, with the same page over it or none. */
const isSamePlace = (a: ReviewSlice, b: ReviewSlice) =>
  currentFileOf(a)?.name === currentFileOf(b)?.name && a.browse === b.browse && a.view === b.view && a.page === b.page;

const isSamePoint = (a: Point | null, b: Point | null) => a?.side === b?.side && a?.line === b?.line;
/** The out-of-date mark a quiet reload that failed leaves: nothing known moved, the review just wasn't read. */
const UNREAD: Stale = { commits: 0, forcePushed: false, baseMoved: false, files: false, agent: [], seen: 0 };

export class ReviewService extends Disposable implements IReviewService {
  /** The first load while it is under way: anything else asking for the review then waits on it. */
  private firstLoad: Promise<void> | null = null;
  /** The latest reload asked for: an older one that answers later is dropped. */
  private loadCount = 0;
  /** The review's files and their parts of the patch, as far as they've come. */
  private parts: PatchParts | null = null;
  /** The latest file asked for: one still waited on when another is opened doesn't open after it. */
  private openCount = 0;
  /** For a file shown whole with its hidden changes: the same file at its hunks, to fold back to. */
  private readonly atItsHunks = new WeakMap<FileDiffMetadata, FileDiffMetadata>();
  /** A file filled in with both sides' text: the same file at its hunks, which takes far less. */
  private readonly partialOf = new WeakMap<FileDiffMetadata, FileDiffMetadata>();
  /** Where files were filled in: those away from you are put back at their hunks. */
  private readonly filledAt = new Set<number>();

  constructor(
    private readonly state: IStore<ReviewSlice>,
    private readonly api: ReviewApi,
    private readonly queryClient: QueryClient,
    private readonly notifications: INotificationService,
    preferences: IPreferencesService,
    private readonly draftsInFlight: DraftsInFlight,
    private readonly gitHub: Pick<IGitHubService, "loadPullRequest">,
  ) {
    super();
    // What the diff leaves out changed: read the review again.
    this.register(preferences.onDidChangeHiddenChanges(() => void this.loadReview()));
  }

  loadReview(options: LoadOptions = {}): Promise<void> {
    if (this.state.get().data !== null) return this.load(options);
    this.firstLoad ??= this.load(options).finally(() => {
      this.firstLoad = null;
    });
    return this.firstLoad;
  }

  getFileContents(file: FileDiffMetadata) {
    return this.queryClient.query({
      ...fileQuery(this.state.get().rev, file.name, file.prevName),
      staleTime: "static",
    });
  }

  async hydrateFile(index: number, isWhole = false) {
    const file = this.state.get().files[index];
    // Not before its part of the patch is in: the copy would keep the header alone.
    if (!file?.isPartial || this.parts?.lacking([file]).length) return;
    try {
      const full = this.hydrated(file, await this.getFileContents(file), isWhole);
      if (!full || this.state.get().files[index] !== file) return;
      // Its visit may have ended while the text was read: kept here, the next move folds it back.
      this.filledAt.add(index);
      this.state.set((s) => ({ files: s.files.map((f, i) => (i === index ? full : f)) }));
    } catch {
      // The patch alone still renders; only context expansion is lost.
    }
  }

  /** The parsed patch of a file with both sides' full text; null when its two sides wouldn't line up. */
  private hydrated(file: FileDiffMetadata, contents: FileContents, isWhole: boolean): FileDiffMetadata | null {
    const newFile = { name: file.name, contents: contents.new ?? "" };
    const oldFile = contents.old === null ? null : { name: file.prevName ?? file.name, contents: contents.old };
    const full = hydratePartialDiff("clone", file, { oldFile, newFile });
    if (linesUp(full)) {
      this.partialOf.set(full, file);
      return full;
    }
    if (!isWhole || !oldFile) return null;
    const whole = { ...parseDiffFromFile(oldFile, newFile), cacheKey: `${file.cacheKey}:whole` };
    this.atItsHunks.set(whole, file);
    this.partialOf.set(whole, file);
    return whole;
  }

  /**
   * The files with the one at `index` whole, when its text is in already: it is then drawn once.
   * Not a big one, which would be plain text until a worker highlights it: at its hunks it isn't,
   * unless it `opensWhole`.
   */
  private withText(
    index: number,
    { files, rev }: Pick<State, "files" | "rev"> = this.state.get(),
    parts = this.parts,
    opensWhole = false,
  ): FileDiffMetadata[] {
    const file = files[index];
    if (!file?.isPartial || parts?.lacking([file]).length) return files;
    const contents = this.queryClient.getQueryData(fileQuery(rev, file.name, file.prevName).queryKey);
    try {
      const isBig = (contents?.old?.length ?? 0) + (contents?.new?.length ?? 0) > HIGHLIGHT_AT_ONCE;
      const full = contents && (opensWhole || !isBig) && this.hydrated(file, contents, opensWhole);
      return full ? files.map((f, i) => (i === index ? full : f)) : files;
    } catch {
      return files; // the patch alone still renders
    }
  }

  prepareFilesAround(index: number) {
    const around = [index, ...neighboursOf(index, this.state.get())];
    this.foldBackAllBut(around);
    for (const i of around) {
      this.filledAt.add(i);
      const s = this.state.get();
      const file = s.files[i];
      void this.hydrateFile(i, !!file && i === index && s.fullFiles.has(file.name));
      if (file) this.prepareFile(file.name);
    }
  }

  /**
   * Puts the files filled in for a visit back at their hunks once you are elsewhere: only the
   * files around you keep both sides' text, and the parts they came from. The whole-file
   * preference survives in fullFiles. A review of 13,000 files read through would otherwise hold
   * every one, with its patch text.
   */
  private foldBackAllBut(around: readonly number[]) {
    const s = this.state.get();
    let files: FileDiffMetadata[] | null = null;
    for (const i of this.filledAt) {
      if (around.includes(i)) continue;
      const file = s.files[i];
      const partial = file && (this.partialOf.get(file) ?? file);
      this.filledAt.delete(i);
      if (!partial) continue;
      if (partial !== file) {
        files ??= [...s.files];
        files[i] = partial;
      }
      this.parts?.forget(partial);
    }
    if (files) this.state.set({ files });
  }

  prepareFile(path: string) {
    const s = this.state.get();
    const file = fileAt(s.files, path);
    if (!file) return;
    void Promise.allSettled(this.drawnWith(s.rev, file).map((q) => q.run()));
  }

  async showWholeFile(path: string, isWhole: boolean) {
    const index = fileIndexOf(this.state.get().files, path);
    if (index === -1) return;
    if (isWhole) await this.hydrateFile(index, true);
    this.state.set((s) => {
      const fullFiles = new Set(s.fullFiles);
      if (isWhole) fullFiles.add(path);
      else fullFiles.delete(path);
      // Folded back, what is hidden is hidden again.
      const files = isWhole ? s.files : s.files.map((f) => (f.name === path ? (this.atItsHunks.get(f) ?? f) : f));
      return { fullFiles, files };
    });
    // Folding back can hide the cursor's line.
    if (!isWhole && this.isCursorLost()) this.resetCursor();
  }

  openFile(index: number): void | Promise<void> {
    const opening = ++this.openCount;
    const asked = this.state.get();
    const path = asked.files[index]?.name;
    const coming = this.comingFor(index);
    if (!coming.length) {
      this.openAt(index);
      return this.bringOpenFile();
    }
    return settledWithin(coming, OPENED_WHOLE_MS).then(() => {
      const now = this.state.get();
      if (opening !== this.openCount || !isSamePlace(asked, now)) return; // you went somewhere else meanwhile
      this.openAt(fileIndexOf(now.files, path));
      return this.bringOpenFile();
    });
  }

  /** What the file at `index` is drawn with and isn't in yet, asked for now. The open file waits for nothing. */
  private comingFor(index: number): Promise<unknown>[] {
    const s = this.state.get();
    const file = s.files[index];
    if (!file || index === s.current) return [];
    const isIn = (q: DrawnWith) => (this.queryClient.getQueryState(q.queryKey)?.status ?? "pending") !== "pending";
    const answers = this.drawnWith(s.rev, file).filter((q) => !isIn(q));
    const lines = this.parts?.lacking([file]).length ? [this.fill(this.parts, [file, s.files[index + 1]])] : [];
    return [...lines, ...answers.map((q) => q.run())];
  }

  /**
   * The open file's part of a big patch, and the next one's, when they aren't in yet: the pane
   * says it is loading, and the file is drawn once they are. Undefined when there is nothing to
   * wait for.
   */
  private bringOpenFile(): void | Promise<void> {
    const s = this.state.get();
    const parts = this.parts;
    const path = currentFileOf(s)?.name;
    const around = [s.files[s.current], s.files[s.current + 1]];
    if (!parts?.lacking(around).length) return;
    return this.fill(parts, around).then(() => {
      const now = this.state.get();
      if (currentFileOf(now)?.name !== path) return; // another file was opened meanwhile
      this.prepareFilesAround(now.current);
      this.unfoldForDrafts(now.current);
    });
  }

  private openAt(index: number) {
    const s = this.state.get();
    if (index < 0 || index >= s.files.length) return;
    const file = s.files[index];
    if (!file) return;
    if (s.view !== "review") this.state.set({ view: "review" }); // what an AI pass changed covered it
    if (s.overlay === "files") this.state.set({ overlay: null }); // picked: the code it covered is what you want now
    if (s.page !== "files") this.state.set({ page: "files" }); // so did these
    if (index === s.current) {
      if (s.browse) this.state.set({ browse: null, peek: null }); // back to the review's copy of the file
      this.unfoldForDrafts(index);
      return;
    }
    const files = this.withText(index, s, this.parts, s.fullFiles.has(file.name));
    this.state.set({ files, current: index, focused: null, browse: null, peek: null });
    this.resetCursor();
    this.prepareFilesAround(index);
    this.unfoldForDrafts(index);
  }

  moveCursor(delta: number, extend = false) {
    const { browse, cursor } = this.state.get();
    const next = this.cursorFrom(browse ? { side: "additions", line: browse.line } : cursor, delta);
    if (!next) return;
    if (browse) return this.state.set({ browse: { ...browse, line: next.line } });
    this.state.set((s) => ({ cursor: next, anchor: extend ? (s.anchor ?? s.cursor) : null, focused: null }));
  }

  cursorFrom(from: Point | null, delta: number): Point | null {
    const browse = this.state.get().browse;
    if (browse)
      return { side: "additions", line: Math.min(Math.max(1, (from?.line ?? 1) + delta), Math.max(1, browse.lines)) };
    const r = this.fileRows();
    if (!r.length) return null;
    const i = Math.min(r.length - 1, Math.max(0, rowIndexOf(r, from) + delta));
    const row = r[i];
    return row ? { side: row.side, line: row.line } : null;
  }

  putCursor(point: Point) {
    const browse = this.state.get().browse;
    if (browse) return this.state.set({ browse: { ...browse, line: point.line } });
    this.state.set((s) => ({
      cursor: point,
      anchor: null,
      focused: null,
      ...(s.cursor === s.quietCursor ? { quietCursor: point } : {}),
    }));
  }

  jumpToChange(direction: 1 | -1) {
    const r = this.fileRows();
    const at = rowIndexOf(r, this.state.get().cursor);
    const starts = changeStartsOf(r);
    const here = direction > 0 ? starts.find((i) => i > at) : starts.findLast((i) => i < at);
    if (here !== undefined) {
      const row = r[here];
      if (row) return this.putOnRow(row);
    }
    const index = this.fileWithChange(direction);
    if (index === undefined) return;
    const file = this.state.get().files[index];
    if (!file) return;
    const path = file.name;
    // Its first change going on, its last going back.
    const land = () => {
      if (currentFileOf(this.state.get())?.name !== path) return; // another file was opened meanwhile
      const r = this.fileRows();
      const at = direction > 0 ? changeStartsOf(r)[0] : changeStartsOf(r).at(-1);
      const row = at === undefined ? undefined : r[at];
      if (row) this.putOnRow(row);
    };
    const opening = this.openFile(index);
    if (opening) void opening.then(land);
    else land();
  }

  /**
   * The next (or previous) file with a change after the open one, in the file list's order and
   * among the files it shows, round the ends; the open file itself last of all.
   */
  private fileWithChange(direction: 1 | -1) {
    const s = this.state.get();
    const ring = ringFrom(fileOrderOf(s), s.current, direction);
    // By its line counts, known before its part of a big patch is in (its rows would read empty).
    const hasChange = (i: number) => {
      const file = s.files[i];
      if (!file) return false;
      const counts = countsOf(file);
      if (counts) return counts.add + counts.del > 0;
      return rows(file, s.fullFiles.has(file.name)).some((x) => x.changeStart);
    };
    return [
      ...ring.filter((i) => {
        const file = s.files[i];
        return !!file && !isFileSetAside(file.name, s);
      }),
      s.current,
    ].find(hasChange);
  }

  private putOnRow(row: Row) {
    this.state.set({ cursor: { side: row.side, line: row.line }, anchor: null, focused: null });
  }

  setSelection(start: Point, end: Point) {
    // Pierre reports the selection back when nit moves the cursor itself; that echo isn't a user
    // action and must not clear the focused comment.
    const s = this.state.get();
    const isSingle = start.side === end.side && start.line === end.line;
    const echo = isSamePoint(s.cursor, end) && (isSingle ? s.anchor === null : isSamePoint(s.anchor, start));
    if (echo && s.cursor !== s.quietCursor) return;
    this.state.set({ anchor: isSingle ? null : start, cursor: { ...end }, focused: null });
  }

  getSelection(s: ReviewSlice = this.state.get()): LineRange | null {
    if (!s.cursor) return null;
    if (!s.anchor) return { side: s.cursor.side, start: s.cursor.line, end: s.cursor.line };
    const file = currentFileOf(s);
    if (!file) return null;
    // New-side line numbers already describe the range, even across folded sections.
    if (s.anchor.side === "additions" && s.cursor.side === "additions") {
      const start = Math.min(s.anchor.line, s.cursor.line);
      return { side: "additions", start, end: Math.max(s.anchor.line, s.cursor.line) };
    }
    // A separator can expose either endpoint without switching the file to whole-file mode.
    const picked =
      rowsBetween(file, s.fullFiles.has(file.name), s.anchor, s.cursor, "both") ??
      rowsBetween(file, true, s.anchor, s.cursor, "both");
    if (!picked) return null;
    const side: Side = picked.some((x) => x.side === "additions") ? "additions" : "deletions";
    const lines = picked.filter((x) => x.side === side).map((x) => x.line);
    const first = lines[0];
    const last = lines.at(-1);
    if (first === undefined || last === undefined) return null;
    return { side, start: first, end: last };
  }

  async refreshFromCode({ quiet = false }: { quiet?: boolean } = {}) {
    const change = this.state.get().stale;
    const rev = this.state.get().rev;
    try {
      const moved = change && (change.commits || change.forcePushed || change.baseMoved);
      const refreshed = moved ? await this.api.refresh() : null;
      await this.loadReview({ quiet });
      if (this.state.get().error) return; // the reload said why, and the review is still out of date
      this.state.set({ stale: null });
      // GitHub's comments sit on lines of the code: read them again, placed on the code now.
      void this.gitHub.loadPullRequest();
      // The checkout has changes or commits of yours, so nit left it behind the pull request.
      if (refreshed?.behind) this.notifications.error(refreshed.behind);
      // Asked for with nothing to show for it: the diff on screen is the code's already.
      else if (!quiet && !change && this.state.get().rev === rev) this.notifications.notify("Already up to date");
    } catch (error) {
      if (quiet) return this.state.set((s) => ({ stale: s.stale ?? UNREAD }));
      this.notifications.error("nit couldn't refresh the review", { why: reasonOf(error) });
    }
  }

  async revertChange() {
    const here = revertHere(this.state.get());
    if (!here) return;
    const { path, change } = here;
    const name = basename(path);
    const write = async (r: Revert) => {
      await this.api.revertChange(path, r);
      await this.loadReview();
    };
    try {
      await write(change);
      this.notifications.info(`Change reverted in ${name}`, () =>
        write({ start: change.start, expect: change.put, put: change.expect }).catch((error) =>
          this.notifications.error("Couldn't put the change back", { why: reasonOf(error) }),
        ),
      );
    } catch (error) {
      this.notifications.error("Couldn't revert the change", { why: reasonOf(error) });
    }
  }

  /** A step of the first load, as the server (or the page itself) reports it. */
  private reportLoadStep(event: LoadEvent) {
    this.state.set((s) => ({ loading: stepped(s.loading, event) }));
  }

  /** What a file is drawn with, each asked for once at this version of the review. */
  private drawnWith(rev: string, file: FileDiffMetadata): DrawnWith[] {
    const fileOptions = fileQuery(rev, file.name, file.prevName);
    const symbolsOptions = symbolsQuery(rev, file.name, file.prevName, true);
    const tokenOptions = this.state.get().prefs.inlineChanges === "syntax" ? tokenDiffQuery(rev, file.name) : null;
    return [
      { queryKey: fileOptions.queryKey, run: () => this.queryClient.query(fileOptions) },
      { queryKey: symbolsOptions.queryKey, run: () => this.queryClient.query(symbolsOptions) },
      ...(tokenOptions ? [{ queryKey: tokenOptions.queryKey, run: () => this.queryClient.query(tokenOptions) }] : []),
    ];
  }

  private async load({ quiet = false, at = null, beside }: LoadOptions) {
    const loadNumber = ++this.loadCount;
    try {
      const requestedAt = Date.now();
      const { viewed: viewedAtRequest, stale: staleAtRequest } = this.state.get();
      const isFirst = this.state.get().data === null;
      const hidden = hiddenChangeKindsOf(this.state.get().prefs);
      const data = isFirst
        ? await this.api.review(hidden, undefined, (event) => this.reportLoadStep(event))
        : await this.api.review(hidden, this.parts ? this.state.get().data?.rev : undefined);
      if (loadNumber !== this.loadCount) return;
      // Coming back to the tab reloads; an unchanged patch keeps the hydrated files and outlines.
      const isSamePatch = data.rev === this.state.get().data?.rev && this.parts !== null;
      // Keys that change with the patch let the highlight pool reuse work when you switch back.
      const parts = isSamePatch && this.parts ? this.parts : new PatchParts(data.files, data.rev, data.patch);
      if (!isSamePatch) this.filledAt.clear();
      if (data.patch !== null && !parts.complete && !parts.addWhole(data.patch))
        throw new Error("nit couldn't read the review's patch.");
      // In tree order, so next/previous file walks the sidebar top to bottom.
      const files = isSamePatch ? this.state.get().files : inTreeOrder(parts.files);
      if (isFirst) {
        // Laying out the files is the page's own last step; it is said before it starts, and
        // painted, because it takes the main thread with it.
        this.reportLoadStep({ start: `Laying out ${counted(files.length, "file")}` });
        await whenPainted();
      }
      let before = currentFileOf(this.state.get())?.name;
      // On first load, the first file the list shows: not a lockfile it sets aside.
      const loaded = { ...this.state.get(), categories: data.categories, viewed: new Set(data.viewed) };
      const isShown = (f: FileDiffMetadata) => !isFileSetAside(f.name, loaded);
      const wanted = fileIndexOf(files, before ?? at?.path);
      let current = Math.max(0, wanted !== -1 || before ? wanted : files.findIndex(isShown));
      // The file shown first, and the next, before the rest of a big patch.
      await this.fill(parts, [files[current], files[current + 1]], false);
      // Drawn whole: the review as it was, or the loading frame, stays up for the moment that takes.
      const openingFile = files[current];
      if (!isSamePatch && openingFile) {
        const merge = mergeQuery(data.rev);
        const commits = commitsQuery(data.rev);
        await settledWithin(
          [
            ...[
              ...this.drawnWith(data.rev, openingFile),
              { queryKey: merge.queryKey, run: () => this.queryClient.query(merge) },
              { queryKey: commits.queryKey, run: () => this.queryClient.query(commits) },
            ].map((q) => q.run()),
            settledWithin([this.queryClient.query(ratingOf(data.rev, data.drafts))], RATED_MS),
            this.queryClient.query(intelStatusQuery(openingFile.name)),
            ...(this.state.get().page === "commits" ? [askForCommits(this.queryClient, data.rev)] : []),
            ...(beside ? [beside] : []),
          ],
          DRAWN_WHOLE_MS,
        );
      }
      if (loadNumber !== this.loadCount) return;
      this.parts = parts;
      // Another file may have been opened while this one's part was on its way: it stays open.
      const opened = currentFileOf(this.state.get())?.name;
      const isOpen = opened === before ? -1 : fileIndexOf(files, opened);
      if (isOpen !== -1) [current, before] = [isOpen, opened];
      const { unsaved, deleted } = this.draftsInFlight;
      this.state.set((s) => {
        const drafts = mergedDrafts(data.drafts, s.drafts, {
          unsaved,
          deleted,
          requestedAt,
          editing: s.editing,
          suggesting: s.suggesting?.draftId ?? null,
        });
        const { viewed, changedSinceViewed } = mergedViewed(data, viewedAtRequest, s.viewed);
        // Opened whole for what is on a folded line, it is so from its first draw.
        const file = files[current];
        const opensWhole =
          !!file &&
          !parts.lacking([file]).length &&
          (s.fullFiles.has(file.name) ||
            (isFirst && at?.path === file.name && (at.isWhole || (at.line > 0 && isFoldedAway(file, at)))) ||
            hidesDraft(file, drafts));
        const drawn = this.withText(current, { files, rev: data.rev }, parts, opensWhole);
        const openedFile = drawn[current];
        return {
          // Not sent again when the page has it.
          data: data.same && s.data ? { ...data, files: s.data.files, patch: s.data.patch } : data,
          files: drawn,
          // Nothing to read: the page offers the ways on, with its bars.
          focusMode: s.focusMode && files.length > 0,
          fullFiles:
            opensWhole && openedFile && !openedFile.isPartial
              ? new Set([...s.fullFiles, openedFile.name])
              : s.fullFiles,
          current,
          drafts,
          viewed,
          changedSinceViewed,
          categories: data.categories,
          asks: data.asks,
          rev: data.rev, // a new diff: cached file data is read afresh
          error: null,
          stale: s.stale === UNREAD ? null : afterLoad(s.stale, staleAtRequest, data.seen),
        };
      });
      const s = this.state.get();
      const file = currentFileOf(s);
      // A whole-file view needs the full text before its lines exist to keep the cursor on.
      if (file && s.fullFiles.has(file.name)) await this.hydrateFile(s.current, true);
      if (currentFileOf(this.state.get())?.name !== before) this.resetCursor();
      else if (this.isCursorLost()) this.putCursorNearby();
      this.prepareFilesAround(this.state.get().current);
      this.unfoldForDrafts(this.state.get().current);
      void this.bringOpenFile();
    } catch (error) {
      if (loadNumber !== this.loadCount) return;
      const message = reasonOf(error);
      this.state.set({ error: { cause: error } });
      if (this.state.get().data === null) return; // the page shows the error in the review's place
      // Once the review shows, the page has no place for the error: it is said, or marked if no one asked.
      if (quiet) this.state.set((s) => ({ stale: s.stale ?? UNREAD }));
      else this.notifications.error(`Couldn't reload the review: ${message}`);
    }
  }

  /**
   * Asks for these files' parts of a big patch, if they aren't in. With `redraw`, a file drawn
   * before its part came is drawn again.
   */
  private async fill(parts: PatchParts, files: (FileDiffMetadata | undefined)[], redraw = true) {
    const at = parts.lacking(files);
    if (!at.length) return;
    try {
      const texts = await this.api.reviewParts(parts.rev, at);
      at.forEach((i, k) => {
        const text = texts[k];
        if (text) parts.add(i, text);
      });
    } catch {
      // The patch was read again since (or nit went away): reloading brings the new one.
      if (this.parts === parts) void this.loadReview({ quiet: true });
    }
    if (redraw) this.redraw(parts);
  }

  /** Files drawn before their part of the patch came, drawn again now that it has. */
  private redraw(parts: PatchParts) {
    if (this.parts !== parts) return;
    const arrived = parts.arrived();
    if (!arrived.size) return;
    const current = currentFileOf(this.state.get());
    const isCurrent = !!current && arrived.has(current);
    this.state.set((s) => ({ files: s.files.map((f) => arrived.get(f) ?? f) }));
    // The open file had no lines to put the cursor on until now.
    if (isCurrent && (this.isCursorLost() || !this.state.get().cursor)) this.resetCursor();
  }

  private fileRows(s: ReviewSlice = this.state.get()): readonly Row[] {
    const file = currentFileOf(s);
    return file ? rows(file, s.fullFiles.has(file.name)) : [];
  }

  /**
   * The cursor is on a line the file no longer shows. No cursor at all isn't lost: a file with no
   * lines (a picture) has none, and a reload must not close a comment being written there.
   */
  private isCursorLost() {
    const cursor = this.state.get().cursor;
    return cursor !== null && rowIndexOf(this.fileRows(), cursor) === -1;
  }

  private resetCursor() {
    const r = this.fileRows();
    const first = r.find((x) => x.changeStart) ?? r[0];
    const cursor = first ? { side: first.side, line: first.line } : null;
    this.state.set({ cursor, quietCursor: cursor, anchor: null, editing: null });
  }

  /**
   * The cursor's line is gone from the open file: it waits, undrawn, on the nearest one. Nothing
   * else changes, since you may be reading or writing somewhere else in the file.
   */
  private putCursorNearby() {
    const cursor = this.state.get().cursor;
    if (!cursor) return;
    const all = this.fileRows();
    const sameSide = all.filter((x) => x.side === cursor.side);
    const near = (sameSide.length ? sameSide : all).reduce<Row | null>(
      (best, x) => (best && Math.abs(best.line - cursor.line) <= Math.abs(x.line - cursor.line) ? best : x),
      null,
    );
    const at = near && { side: near.side, line: near.line };
    this.state.set({ cursor: at, quietCursor: at, anchor: null });
  }

  /** Drafts are never hidden: a file with one on a folded line opens whole. */
  private unfoldForDrafts(index: number) {
    const s = this.state.get();
    const file = s.files[index];
    // Before its part of a big patch is in, every line of it would read as folded away.
    if (!file || s.fullFiles.has(file.name) || this.parts?.lacking([file]).length) return;
    if (hidesDraft(file, s.drafts)) void this.showWholeFile(file.name, true);
  }
}
