import type { FileDiffMetadata } from "@pierre/diffs";
import { disposableTimeout, RunOnceScheduler } from "~/shared/lib/async";
import { onDom } from "~/shared/lib/event";
import { Disposable, MutableDisposable } from "~/shared/lib/lifecycle";
import { reasonOf } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { Symbol as Sym } from "~/shared/server/code";
import type { Side } from "~/shared/server/wire";
import type { INotificationService } from "~/shared/services/notification-service";
import { type PagePanel, panelOfPage, placeOfPanel, readAddress, writeAddress } from "~/shared/state/address";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import { type State, settingsDrawerOf, settingsPageOf, settingsWord } from "~/shared/state/state";
import { fileAt, fileIndexOf } from "./patch-files";
import { currentFileOf, type IReviewService, isFoldedAway } from "./review-service";

/** The store's fields this service owns (the peek, a file opened outside the review, search), and what it reads. */
export type NavigationSlice = Pick<
  State,
  | "browse"
  | "peek"
  | "cursor"
  | "quietCursor"
  | "anchor"
  | "focused"
  | "files"
  | "current"
  | "fullFiles"
  | "searchOpen"
  | "search"
  | "palette"
  | "overlay"
  | "settingsOpen"
  | "settingsPage"
  | "settingsDrawer"
  | "beside"
  | "page"
  | "narrow"
  | "sidebar"
  | "focusMode"
>;

/** A screen or a panel over the review that is a place of its own: in the address, and in history. */
type Panel = "settings" | PagePanel;
type Panels = Pick<NavigationSlice, "settingsOpen" | "settingsPage" | "settingsDrawer" | "page">;

/** The one shown, the topmost when several are open. */
const panelOf = (s: Panels): Panel | null => (s.settingsOpen ? "settings" : panelOfPage(s.page));

/** The panel and, in Settings, its page, as one word: a change of it is a move to another place. */
const panelKey = (s: Panels) => {
  const panel = panelOf(s);
  return panel === "settings" ? `settings/${settingsWord(s.settingsPage, s.settingsDrawer)}` : panel;
};

/** The store with exactly `panel` open, at `page` when it is Settings. */
const withPanel = (panel: string | null, page: string | null) => ({
  settingsOpen: panel === "settings",
  ...placeOfPanel(panel),
  ...(panel === "settings" && page
    ? { settingsPage: settingsPageOf(page), settingsDrawer: settingsDrawerOf(page) }
    : {}),
});

/** Nothing in place of the code, or over it. The panes beside it stay. */
export const NO_PANEL = { settingsOpen: false, page: "files" } as const;
/** In a narrow window the panes are over the code too: a jump closes them. */
export const uncovering = (s: { narrow?: boolean }) => (s.narrow ? { ...NO_PANEL, beside: null } : NO_PANEL);

/** A file outside the review open at `line`, with nothing of the last one's still picked. */
const browsing = (path: string, line: number) => ({
  browse: { path, line, lines: 0 },
  peek: null,
  anchor: null,
  focused: null,
});

/** What a history entry remembers: how deep it is, and for one a panel made, where the panel opened from. */
type Entry = { depth?: number; under?: number; from?: string };

/** Symbols that contain a line, outermost first. */
export function enclosingSymbolsOf(symbols: Sym[] | null | undefined, line: number) {
  return (symbols ?? [])
    .filter((s) => s.line <= line && line <= s.endLine)
    .sort((a, b) => a.line - b.line || b.endLine - a.endLine);
}

/**
 * Where you are, and getting elsewhere: the URL says where you are (a reload or a shared link
 * opens there), browser history is the back stack (⌘[), and a jump to a line or a place outside
 * the review leaves an entry to come back to. Settings and its pages, the review sheet, the pull
 * request and the AI panel are places too: opening one adds an entry, so Back
 * closes it and Forward opens it again. Lookups (the peek) are the lookup service's.
 */
export interface INavigationService {
  /** Puts you where the URL says: on load, and on Back/Forward. */
  applyUrl(): Promise<void>;
  /** ⌘[ is the browser's Back, so both survive a reload; it never leaves nit. */
  goBack(): void;
  /** Whether there is somewhere to go back to: a jump made in nit, or a file opened outside the review. */
  readonly canGoBack: boolean;
  /** Opens the file you're on, at your line, in your editor (the editor command in settings). */
  openInEditor(): Promise<void>;
  /** The search screen is a place too: Back from a result you opened returns to it. */
  openSearch(): void;
  closeSearch(): void;
  /** Goes to a file of the review; Back returns to where you were. */
  goToFile(index: number): void;
  /** Opens a file by its path: its diff when the review has it, else the file as it is, from the top. */
  openPath(path: string): void;
  /** Goes to a line on either side of a file in the review (a removed line is on the old side). */
  goToLine(index: number, side: Side, line: number): Promise<void>;
  /** Moves to a location: in the review's diff when the file is part of it, else read-only. */
  openLocation(location: { path: string; line: number; side?: Side }): void;
  /** Outline click: go to the symbol in the code, unfolding the file if it's outside the changes. */
  revealSymbol(symbol: Sym, side: Side, changedLine?: number): Promise<void>;
}

export const INavigationService = createServiceId<INavigationService>("navigationService");

/** What the service asks of nit's server. */
export type NavigationApi = Pick<typeof api, "openInEditor">;

/** The browser's address and history, so a test can give its own. */
export type NavigationEnvironment = {
  location: Pick<globalThis.Location, "pathname" | "search" | "href">;
  history: Pick<History, "state" | "replaceState" | "pushState" | "back" | "go">;
  /** Where Back and Forward are heard (the window). */
  target: EventTarget;
};

export const browserNavigationEnvironment = (): NavigationEnvironment => ({
  location,
  history,
  target: window,
});

/** Cursor moves are written to the URL together, so j/k stays cheap. */
const URL_WRITE_DELAY_MS = 120;
/** The longest a closed panel's way back takes. */
const RETURN_WITHIN_MS = 1000;

export class NavigationService extends Disposable implements INavigationService {
  private isApplyingUrl = false;
  /** The latest file or line gone to: one still unfolding its file gives way to a later one. */
  private jumpCount = 0;
  /** The URL has been read once: until then the store isn't where you are, and nothing is written. */
  private isReady = false;
  private panelKey: string | null;
  /** A panel was opened or closed while the review was still loading: that is where you want to be. */
  private isPanelPicked = false;
  /** A closed panel is on its way back to the entry it opened from, at this depth. */
  private returningTo: number | null = null;
  private readonly returnExpected = this.register(new MutableDisposable());
  private readonly urlWriteScheduler = this.register(new RunOnceScheduler(() => this.writeUrl(), URL_WRITE_DELAY_MS));

  constructor(
    private readonly state: IStore<NavigationSlice>,
    private readonly review: Pick<IReviewService, "openFile" | "showWholeFile">,
    private readonly api: NavigationApi,
    private readonly notifications: INotificationService,
    private readonly environment: NavigationEnvironment,
  ) {
    super();
    this.panelKey = panelKey(state.get());
    // The first change in a while schedules the write; the ones after it ride along.
    this.register(
      state.onDidChange(() => {
        this.panelMoved();
        if (!this.urlWriteScheduler.isScheduled) this.urlWriteScheduler.schedule();
      }),
    );
    this.register(onDom(environment.target, "popstate", () => this.historyMoved()));
  }

  applyUrl() {
    return this.applyAddress(false);
  }

  /**
   * Back or Forward. The way back a closed panel asked for is only its entry leaving: what is on
   * screen is right already, and a jump made as it closed (a comment picked in it) is a place of
   * its own, over the one the panel opened from.
   */
  private historyMoved() {
    this.returnExpected.clear();
    const returned = this.returningTo !== null && this.historyDepth() === this.returningTo;
    this.returningTo = null;
    if (!returned) return void this.applyAddress(true);
    this.urlWriteScheduler.cancel();
    const { history, location } = this.environment;
    const place = this.placeUrl();
    if (place !== `${location.pathname}${location.search}`)
      history.pushState({ depth: this.historyDepth() + 1 } satisfies Entry, "", place);
  }

  /** `isFromHistory`: Back or Forward, where an entry with no panel closes the one that is open. */
  private async applyAddress(isFromHistory: boolean) {
    const address = readAddress(this.environment.location.search);
    const { line, open, file } = address;
    const isPicked = this.isPanelPicked && !isFromHistory;
    this.isPanelPicked = false;
    const { settingsPage, settingsDrawer } = this.state.get();
    const [panel, page] = isPicked
      ? [panelOf(this.state.get()), settingsWord(settingsPage, settingsDrawer)]
      : [address.panel, address.page];
    this.isApplyingUrl = true;
    try {
      if (panel || isFromHistory) this.state.set(withPanel(panel, page));
      if (address.search) this.state.set({ searchOpen: true, search: address.search });
      else if (this.state.get().searchOpen && !isFromHistory) this.state.set({ searchOpen: false });
      if (open) {
        this.state.set(browsing(open, line || 1));
        return;
      }
      const index = file ? fileIndexOf(this.state.get().files, file) : -1;
      // A link to a file this change no longer has: that file as it is, never another in its place.
      if (file && index === -1 && !isFromHistory) return void this.state.set(browsing(file, line || 1));
      if (index === -1) return void (this.state.get().browse && this.state.set({ browse: null, peek: null }));
      // Whole before it opens, so it is drawn once.
      if (address.isWhole) await this.review.showWholeFile(file as string, true);
      if (!line) await this.review.openFile(index);
      else await this.jumpToLine(index, address.side, line, false);
    } finally {
      // Opening the file underneath goes to the code, and you are on a page over it.
      if (panel && panel !== panelOf(this.state.get())) this.state.set(withPanel(panel, page));
      this.isApplyingUrl = false;
      this.isReady = true;
      this.panelKey = panelKey(this.state.get());
    }
  }

  /**
   * A panel opened, closed, or gave way to another (or Settings to another page). Opening adds a
   * history entry over the one you were on. Closing goes back to that one, when nothing moved
   * underneath meanwhile; else it only takes the panel out of the address.
   */
  private panelMoved() {
    const next = panelKey(this.state.get());
    if (next === this.panelKey) return;
    const previous = this.panelKey;
    this.panelKey = next;
    if (!this.isReady && !this.isApplyingUrl) this.isPanelPicked = true;
    if (this.isApplyingUrl || !this.isReady) return;
    this.urlWriteScheduler.cancel();
    const { history } = this.environment;
    const entry = (history.state ?? {}) as Entry;
    const depth = entry.depth ?? 0;
    const place = this.placeUrl(false);
    if (next) {
      const from = previous && entry.from !== undefined ? entry.from : place;
      const under = previous && entry.under !== undefined ? entry.under : depth;
      if (!previous) history.replaceState(history.state, "", place);
      history.pushState({ depth: depth + 1, under, from } satisfies Entry, "", this.placeUrl());
    } else if (entry.under !== undefined && depth > entry.under && entry.from === place) {
      this.returningTo = entry.under;
      // The browser may drop it (another page is loading): the next Back is then yours.
      this.returnExpected.value = disposableTimeout(() => {
        this.returningTo = null;
      }, RETURN_WITHIN_MS);
      history.go(entry.under - depth);
    } else {
      history.replaceState({ depth } satisfies Entry, "", place);
    }
  }

  get canGoBack() {
    return this.historyDepth() > 0 || this.state.get().browse !== null;
  }

  goBack() {
    if (this.historyDepth() > 0) this.environment.history.back();
    else if (this.state.get().browse) this.state.set({ browse: null, peek: null });
  }

  async openInEditor() {
    const s = this.state.get();
    const file = currentFileOf(s);
    // A removed line isn't in your copy of the file: open it at the top.
    const at = s.browse
      ? { path: s.browse.path, line: s.browse.line }
      : file
        ? { path: file.name, line: s.cursor?.side === "additions" ? s.cursor.line : 1 }
        : null;
    if (!at) return;
    try {
      await this.api.openInEditor(at.path, at.line);
    } catch (error) {
      this.notifications.error("Couldn't open your editor", { why: reasonOf(error) });
    }
  }

  openSearch() {
    const s = this.state.get();
    // In the left pane, so that is shown: over the code in a narrow window.
    this.state.set({
      searchOpen: true,
      palette: null,
      focusMode: false,
      ...(s.narrow ? { overlay: "files" as const } : { sidebar: true }),
    });
  }

  closeSearch() {
    this.state.set({ searchOpen: false });
  }

  goToLine(index: number, side: Side, line: number) {
    return this.jumpToLine(index, side, line);
  }

  openLocation(location: { path: string; line: number; side?: Side }) {
    // A declaration the change removed is on the old side of its file, under its base name.
    if (location.side === "deletions") {
      const index = this.state.get().files.findIndex((f) => (f.prevName ?? f.name) === location.path);
      if (index !== -1) void this.jumpToLine(index, "deletions", location.line);
      return;
    }
    const index = fileIndexOf(this.state.get().files, location.path);
    if (index !== -1) return void this.jumpToLine(index, "additions", location.line);
    this.pushHistoryEntry();
    this.state.set(browsing(location.path, location.line));
  }

  async revealSymbol(symbol: Sym, side: Side, changedLine?: number) {
    const line = changedLine ?? symbol.nameLine;
    if (this.state.get().overlay === "outline") this.state.set({ overlay: null });
    const { browse, current, files } = this.state.get();
    if (browse) return this.state.set({ ...uncovering(this.state.get()), browse: { ...browse, line } });
    if (files[current]) await this.jumpToLine(current, side, line);
  }

  goToFile(index: number) {
    if (index < 0) return;
    this.jumpCount++;
    this.pushHistoryEntry();
    void this.review.openFile(index);
  }

  openPath(path: string) {
    const index = fileIndexOf(this.state.get().files, path);
    if (index === -1) this.openLocation({ path, line: 1 });
    else this.goToFile(index);
  }

  /**
   * Puts the cursor on a line of a file in this review, showing the whole file if the line is
   * folded away. That comes first: the file opens and the cursor lands in one step, so its top is
   * never on screen on the way to the line.
   */
  private async jumpToLine(index: number, side: Side, line: number, isRecorded = true) {
    const path = this.state.get().files[index]?.name;
    if (path === undefined) return;
    const jump = ++this.jumpCount;
    const isFolded = (file: FileDiffMetadata) =>
      !this.state.get().fullFiles.has(path) && isFoldedAway(file, { side, line });
    const file = this.state.get().files[index];
    if (!file) return;
    // Not one whose part of a big patch is still to come: that can't unfold before it opens.
    if (file.hunks.length && isFolded(file)) await this.review.showWholeFile(path, true);
    const at = fileIndexOf(this.state.get().files, path);
    if (jump !== this.jumpCount || at === -1) return; // you went somewhere else, or the file is gone
    if (isRecorded) this.pushHistoryEntry();
    const opening = this.review.openFile(at); // also leaves a file opened outside the review
    if (opening) {
      await opening;
      const { files, current } = this.state.get();
      if (jump !== this.jumpCount || files[current]?.name !== path) return; // somewhere else meanwhile
      const opened = fileAt(this.state.get().files, path);
      if (opened && isFolded(opened)) await this.review.showWholeFile(path, true);
    }
    this.state.set({ cursor: { side, line }, anchor: null, peek: null, focused: null });
  }

  private historyDepth() {
    return (this.environment.history.state as { depth?: number } | null)?.depth ?? 0;
  }

  /** Before a jump: the current entry keeps where you were, and a new entry takes the jump. */
  private pushHistoryEntry() {
    // A jump closes what is over the review: a panel, or a narrow window's file list or outline. A
    // panel closing now is on its way back to where it opened, and the entry is made there
    // (`historyMoved`): one made here would be gone back from.
    this.state.set({ ...uncovering(this.state.get()), overlay: null });
    if (this.returningTo !== null) return;
    this.writeUrl();
    this.environment.history.pushState({ depth: this.historyDepth() + 1 }, "", this.environment.location.href);
  }

  /** Rewrites the current history entry with where you are. */
  private writeUrl() {
    this.urlWriteScheduler.cancel();
    // Before the address is read, writing it would lose the place it names.
    if (!this.isReady || this.isApplyingUrl || this.returningTo !== null) return;
    // With no file there is no place to write, only a panel to put in the address or take out.
    const s = this.state.get();
    const hasPanel = panelOf(s) !== null || readAddress(this.environment.location.search).panel !== null;
    if (!s.files.length && !hasPanel) return;
    const url = this.placeUrl();
    const { pathname, search } = this.environment.location;
    if (url !== `${pathname}${search}`) this.environment.history.replaceState(this.environment.history.state, "", url);
  }

  private placeUrl(isWithPanel = true) {
    const s = this.state.get();
    const file = currentFileOf(s);
    // A cursor that isn't drawn is no place to come back to.
    const cursor = s.browse ? null : s.cursor === s.quietCursor ? null : s.cursor;
    const panel = isWithPanel ? panelOf(s) : null;
    const { pathname, search } = this.environment.location;
    return `${pathname}${writeAddress(search, {
      file: file && !s.browse ? file.name : null,
      open: s.browse?.path ?? null,
      line: s.browse?.line ?? cursor?.line ?? 0,
      side: cursor?.side ?? "additions",
      isWhole: !!file && s.fullFiles.has(file.name),
      search: s.searchOpen ? s.search : null,
      panel,
      page: panel === "settings" ? settingsWord(s.settingsPage, s.settingsDrawer) : null,
    })}`;
  }
}
