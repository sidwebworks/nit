import type { FileDiffMetadata } from "@pierre/diffs";
import { counted } from "~/shared/lib/words";
import type { INotificationService } from "~/shared/services/notification-service";
import { hiddenChangeKindsOf } from "~/shared/services/preferences-service";
import { atSettings } from "~/shared/sheets";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import { fileIndexOf } from "./patch-files";
import type { IReviewService } from "./review-service";

/** The store's fields this service owns (viewed marks), and what it reads to order and set files aside. */
export type ViewedSlice = Pick<
  State,
  | "viewed"
  | "changedSinceViewed"
  | "sinceViewed"
  | "files"
  | "current"
  | "categories"
  | "prefs"
  | "data"
  | "rev"
  | "settingsOpen"
  | "settingsPage"
>;

/** Whether the file list sets this file aside (Hide generated / tests / docs / viewed). */
export function isFileSetAside(name: string, s: Pick<State, "categories" | "prefs" | "viewed">) {
  return isKindSetAside(name, s) || (s.prefs.hideViewed && s.viewed.has(name));
}

/** Set aside for what it is (generated, tests, docs, formatting only), not for being viewed. */
function isKindSetAside(name: string, s: Pick<State, "categories" | "prefs">) {
  const category = s.categories[name];
  return (
    (category === "generated" && s.prefs.hideGenerated) ||
    (category === "test" && s.prefs.hideTests) ||
    (category === "docs" && s.prefs.hideDocs) ||
    (category === "formatting" && hiddenChangeKindsOf(s.prefs).length > 0)
  );
}

/**
 * Whether j (`1`) or k (`-1`) stops at a file. j goes on to what the list shows. k goes back to
 * a viewed file too, hidden or not: hiding viewed files keeps the list short, and doesn't stop you
 * looking at one again. Neither stops at what is set aside for its kind.
 */
function stopsAt(name: string, direction: 1 | -1, s: Pick<State, "categories" | "prefs" | "viewed">) {
  return direction === 1 ? !isFileSetAside(name, s) : !isKindSetAside(name, s);
}

/**
 * What the file list shows of the files, and what it sets aside. The viewed counts are of every
 * file in the change, shown or set aside, so the progress, the Hide menu and the "changed" chip
 * count the same files.
 */
export type Listed = {
  /** The names it shows, in the files' order. */
  shown: string[];
  /** How many it sets aside. */
  hidden: number;
  /** The files marked viewed. */
  viewed: number;
  /** The files that changed since you viewed them: how many, and the first's index. */
  changed: number;
  firstChanged: number;
};

type ListedFrom = Pick<State, "files" | "categories" | "prefs" | "viewed" | "changedSinceViewed">;
/** The last answer for a list of files, held as long as the list is. */
const listedFor = new WeakMap<ListedFrom["files"], { from: ListedFrom; out: Listed }>();

/**
 * [`Listed`], worked out again only when what decides it changes: the store's selectors run on
 * every change of state (each cursor move), and a big review has 100,000 files. The same answer
 * is the same object, so a selector that returns a part of it changes nothing.
 */
export function listedOf(s: ListedFrom): Listed {
  const listed = listedFor.get(s.files);
  const from = listed?.from;
  if (
    listed &&
    from?.categories === s.categories &&
    from.prefs === s.prefs &&
    from.viewed === s.viewed &&
    from.changedSinceViewed === s.changedSinceViewed
  )
    return listed.out;
  const out: Listed = { shown: [], hidden: 0, viewed: 0, changed: 0, firstChanged: -1 };
  s.files.forEach((f, i) => {
    if (s.viewed.has(f.name)) out.viewed++;
    if (s.changedSinceViewed.has(f.name)) {
      out.changed++;
      if (out.firstChanged === -1) out.firstChanged = i;
    }
    if (isFileSetAside(f.name, s)) out.hidden++;
    else out.shown.push(f.name);
  });
  // The last answer's parts that didn't change keep their identity.
  if (listed && sameNames(listed.out.shown, out.shown)) out.shown = listed.out.shown;
  listedFor.set(s.files, {
    from: {
      files: s.files,
      categories: s.categories,
      prefs: s.prefs,
      viewed: s.viewed,
      changedSinceViewed: s.changedSinceViewed,
    },
    out,
  });
  return out;
}

const sameNames = (a: string[], b: string[]) => a.length === b.length && a.every((n, i) => n === b[i]);

/**
 * Whether j (`1`) or k (`-1`) has another file to open: they go round the list in its order (the
 * reading order when it is on), so only a file alone where they stop has nowhere to go.
 */
export function hasAdjacentFile(
  s: Pick<State, "files" | "current" | "categories" | "prefs" | "viewed" | "data">,
  direction: 1 | -1,
) {
  return fileOrderOf(s).some((i) => {
    if (i === s.current) return false;
    const file = s.files[i];
    return !!file && stopsAt(file.name, direction, s);
  });
}

type Guide = NonNullable<State["data"]>["guide"] | null | undefined;
/** The last order for a list of files, with the guide it followed. */
const orderFor = new WeakMap<State["files"], { guide: Guide; out: readonly number[] }>();

/**
 * The file list as `files` indices, in the order it shows them: Claude's guide when it's on.
 * Selectors and key checks ask on every change of state, so the same files and guide give the
 * same list, not a new one.
 */
export function fileOrderOf(s: Pick<State, "files" | "prefs" | "data">): readonly number[] {
  const guide = s.prefs.guided ? s.data?.guide : null;
  const kept = orderFor.get(s.files);
  if (kept && kept.guide === guide) return kept.out;
  const out = guide
    ? guide.flatMap((chapter) =>
        chapter.files.flatMap((name) => {
          const index = fileIndexOf(s.files, name);
          return index === -1 ? [] : [index];
        }),
      )
    : s.files.map((_, i) => i);
  orderFor.set(s.files, { guide, out });
  return out;
}

/** The file order without the files the list sets aside: what the rail draws, and j goes through. */
export function shownOrderOf(s: Pick<State, "files" | "prefs" | "data" | "categories" | "viewed">): number[] {
  return fileOrderOf(s).filter((i) => {
    const file = s.files[i];
    return !!file && !isFileSetAside(file.name, s);
  });
}

/**
 * Every other file of `order`, nearest first going `direction` from `index`, round the list's ends:
 * what j, k, the next unviewed and the next changed go through, and what is prepared for them.
 * From a file not in the order, forward starts at the first and back at the last.
 */
export function ringFrom(order: readonly number[], index: number, direction: 1 | -1): number[] {
  const at = order.indexOf(index);
  const ring = [...order.slice(at + 1), ...order.slice(0, Math.max(at, 0))];
  return direction === 1 ? ring : ring.reverse();
}

/** The files j, k and v open from the one at `index`: the next, the previous and the next unviewed. */
export function neighboursOf(
  index: number,
  s: Pick<State, "files" | "prefs" | "data" | "categories" | "viewed">,
): number[] {
  const order = fileOrderOf(s);
  if (!order.includes(index)) return [];
  const shown = new Set(shownOrderOf(s));
  const isShown = (i: number) => shown.has(i);
  // The files j, k and the next unviewed would open: the same rings the keys go round.
  const ahead = ringFrom(order, index, 1);
  const unviewed = ahead.find((i) => {
    const file = s.files[i];
    return isShown(i) && !!file && !s.viewed.has(file.name);
  });
  const back = ringFrom(order, index, -1).find((i) => {
    const file = s.files[i];
    return !!file && stopsAt(file.name, -1, s);
  });
  const found = [ahead.find(isShown), back, unviewed].filter((i) => i !== undefined);
  return [...new Set(found)];
}

/** Which files you've viewed, and moving through the ones the list shows. */
export interface IViewedService {
  /** Marks several files viewed or not at once (a folder from the tree's menu). */
  markViewed(paths: string[], isViewed: boolean): void;
  /** Marks the open file viewed or not; marked, the next unviewed file opens (unless `advance` is false). */
  toggleCurrentFileViewed(advance?: boolean): void;
  /** Marks every file the list shows viewed. */
  markShownViewed(): void;
  /** Takes every viewed mark off, with Undo. */
  clearViewed(): void;
  /**
   * j / k: the next file the list shows, or the one before this, viewed or not (`stopsAt`); past
   * the list's end it goes round to its start, and back.
   */
  openAdjacentFile(direction: 1 | -1): void;
  /** The next file the list shows that isn't viewed, after the open one, wrapping around. */
  openNextUnviewed(): void;
  /**
   * The next file that changed since you viewed it, after the open one, wrapping around. When the
   * open one is the only one, it shows what changed there since you viewed it.
   */
  openNextChanged(): void;
  /** Marks made in another page of the review or on GitHub, or put back after a save that failed. */
  applyMarks(paths: string[], isViewed: boolean): void;
  /** GitHub refused your marks: they stay in nit, and why is said. */
  sayRefused(reason: string): void;
}

export const IViewedService = createServiceId<IViewedService>("viewedService");

const SAVE_FAILED = "Couldn't save viewed state. Is nit still running?";

export class ViewedService implements IViewedService {
  constructor(
    private readonly state: IStore<ViewedSlice>,
    private readonly saveViewed: (paths: string[], isViewed: boolean, rev: string) => Promise<unknown>,
    private readonly notifications: INotificationService,
    private readonly review: Pick<IReviewService, "openFile">,
  ) {}

  applyMarks(paths: string[], isViewed: boolean) {
    const s = this.state.get();
    const viewed = new Set(s.viewed);
    const changedSinceViewed = new Set(s.changedSinceViewed);
    for (const path of paths) {
      if (isViewed) viewed.add(path);
      else viewed.delete(path);
      if (isViewed) changedSinceViewed.delete(path);
    }
    this.state.set({ viewed, changedSinceViewed, sinceViewed: null });
  }

  sayRefused(reason: string) {
    this.notifications.notify(`GitHub didn't take your viewed files: ${reason}`, {
      label: "Settings",
      run: () => this.state.set(atSettings("connections")),
    });
  }

  markViewed(paths: string[], isViewed: boolean) {
    if (!paths.length) return;
    this.applyMarks(paths, isViewed);
    this.saveViewed(paths, isViewed, this.state.get().rev).catch((e: unknown) => {
      // nit is away (fetch's own failure), or it refused: a file changed since the page read it.
      // Nothing was saved, so the marks go back to what they were.
      this.notifications.error(e instanceof TypeError || !(e instanceof Error) ? SAVE_FAILED : e.message);
      this.applyMarks(paths, !isViewed);
    });
  }

  toggleCurrentFileViewed(advance = true) {
    const s = this.state.get();
    const file: FileDiffMetadata | undefined = s.files[s.current];
    if (!file) return;
    const isViewed = !s.viewed.has(file.name);
    this.markViewed([file.name], isViewed);
    if (isViewed && advance) this.openNextUnviewed();
  }

  markShownViewed() {
    const s = this.state.get();
    const paths = listedOf(s).shown.filter((n) => !s.viewed.has(n));
    if (!paths.length) return this.notifications.notify("Every file the list shows is viewed already.");
    this.markViewed(paths, true);
    this.notifications.info(`Marked ${counted(paths.length, "file")} viewed`, () => this.markViewed(paths, false));
  }

  clearViewed() {
    const s = this.state.get();
    const paths = s.files.map((f) => f.name).filter((n) => s.viewed.has(n));
    if (!paths.length) return this.notifications.notify("No file is marked viewed.");
    this.markViewed(paths, false);
    this.notifications.info(`Took the viewed mark off ${counted(paths.length, "file")}`, () =>
      this.markViewed(paths, true),
    );
  }

  openAdjacentFile(direction: 1 | -1) {
    const s = this.state.get();
    const pick = ringFrom(fileOrderOf(s), s.current, direction).find((i) => {
      const file = s.files[i];
      return !!file && stopsAt(file.name, direction, s);
    });
    if (pick !== undefined) this.review.openFile(pick);
  }

  openNextUnviewed() {
    const s = this.state.get();
    this.openNext((name) => !s.viewed.has(name) && !isFileSetAside(name, s), "Every file the list shows is viewed.");
  }

  openNextChanged() {
    const s = this.state.get();
    const isChanged = (name: string) => s.changedSinceViewed.has(name);
    const file = s.files[s.current];
    if (file && isChanged(file.name) && this.nextAfterOpen(isChanged) === undefined)
      return this.state.set({ sinceViewed: file.name });
    this.openNext(isChanged, "No file changed since you viewed it.");
  }

  /** The first file after the open one, in the list's order and wrapping around, that `is`. */
  private openNext(is: (name: string) => boolean, none: string) {
    const pick = this.nextAfterOpen(is);
    if (pick === undefined) return this.notifications.notify(none);
    this.review.openFile(pick);
  }

  private nextAfterOpen(is: (name: string) => boolean) {
    const s = this.state.get();
    return ringFrom(fileOrderOf(s), s.current, 1).find((i) => {
      const file = s.files[i];
      return !!file && is(file.name);
    });
  }
}
