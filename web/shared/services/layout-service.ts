import { Debouncer } from "@tanstack/pacer/debouncer";
import type { QueryClient } from "@tanstack/react-query";
import { disposablePacer } from "../lib/async";
import { onDom } from "../lib/event";
import { Disposable } from "../lib/lifecycle";
import { configQuery } from "../server/query";
import type { IStore } from "../state/service";
import { createServiceId } from "../state/service";
import type { State, Style, Widths } from "../state/state";

/** The store's fields this service owns: the panels, their widths, and the diff's style. */
export type LayoutSlice = Pick<
  State,
  "style" | "imageDiff" | "sidebar" | "outlineOpen" | "narrow" | "overlay" | "focusMode" | "widths" | "peekHeight"
>;
/** What is saved in nit's database, so every review and reload keeps it. */
export type SavedLayout = Widths & {
  style: Style;
  imageDiff: boolean;
  sidebar: boolean;
  outlineOpen: boolean;
  peekHeight: number;
};
type Panel = "files" | "outline";

export const DEFAULT_WIDTHS: Widths = { files: 272, outline: 320 };
/** The peek's height until you drag its edge. */
export const DEFAULT_PEEK_HEIGHT = 320;
export const MIN_PEEK_HEIGHT = 160;
/** What a drag changes many times a second: saved once it stops, not on every step. */
const DRAGGED = new Set<string>([...Object.keys(DEFAULT_WIDTHS), "peekHeight"]);
/** Below this window width the file tree and the outline open over the code instead of beside it. */
export const NARROW_WINDOW_QUERY = "(max-width: 1099px)";
export const MIN_PANEL_WIDTH_PX = 240;
const MAX_PANEL_WIDTH_PX = 640;
/** The diff between the panels never drops below this. */
const MIN_CODE_WIDTH_PX = 480;
/** Over the code in a narrow window, a panel leaves this much of the code to click away on. */
const OVERLAY_MARGIN_PX = 48;
/** A resize drags through hundreds of widths: the last one, this long after the drag stops, is saved. */
const SAVE_PAUSE_MS = 400;

/** The layout as the page starts: the saved one the server put in the boot script. */
export function initialLayout(): LayoutSlice {
  const saved = globalThis.nitLayout ?? {};
  return {
    style: saved.style ?? "split",
    imageDiff: saved.imageDiff ?? false,
    sidebar: saved.sidebar ?? true,
    outlineOpen: saved.outlineOpen ?? true,
    narrow: matchMedia(NARROW_WINDOW_QUERY).matches,
    overlay: null,
    focusMode: false,
    widths: { files: saved.files ?? DEFAULT_WIDTHS.files, outline: saved.outline ?? DEFAULT_WIDTHS.outline },
    peekHeight: saved.peekHeight ?? DEFAULT_PEEK_HEIGHT,
  };
}

/** Whether the file tree is on screen: beside the code, or over it in a narrow window. Never in focus mode. */
export const isFilesPanelShown = (s: LayoutSlice) => !s.focusMode && (s.narrow ? s.overlay === "files" : s.sidebar);
/** Whether the outline is on screen: beside the code, or over it in a narrow window. Never in focus mode. */
export const isOutlinePanelShown = (s: LayoutSlice) =>
  !s.focusMode && (s.narrow ? s.overlay === "outline" : s.outlineOpen);

/** The file tree, the outline and the diff's style: shown on the page at once, and saved. */
export interface ILayoutService {
  /** Shows or hides a panel (toggles it without `show`). A narrow window opens it over the code, unsaved. */
  showPanel(panel: Panel, show?: boolean): void;
  /** Whether a panel is there beside the code when a review opens; one on screen follows. For Settings. */
  keepPanel(panel: Panel, keep: boolean): void;
  /** The peek's height, kept for every review and reload. */
  setPeekHeight(heightPx: number): void;
  /** A panel can grow until the diff between them would drop below 480px. */
  getMaxPanelWidth(panel: Panel): number;
  setPanelWidth(panel: Panel, widthPx: number): void;
  /** Also leaves a picture's pixel diff for before and after in that style. */
  setDiffStyle(style: Style): void;
  toggleDiffStyle(): void;
  /** A changed picture's pixel diff, or its before and after (toggles it without `on`). */
  showImageDiff(on?: boolean): void;
  /**
   * Focus mode, on or off (toggles it without `on`). The panels come back as they were: it hides
   * them without changing whether they are open.
   */
  setFocusMode(on?: boolean): void;
}

export const ILayoutService = createServiceId<ILayoutService>("layoutService");

/** What the service needs from the window, so a test can give its own. */
export type LayoutEnvironment = {
  /** Fires when the window crosses the narrow width. */
  narrowQuery: EventTarget & { matches: boolean };
  getWindowWidth(): number;
};

export const browserLayoutEnvironment = (): LayoutEnvironment => ({
  narrowQuery: matchMedia(NARROW_WINDOW_QUERY),
  getWindowWidth: () => window.innerWidth,
});

const toSavedLayout = (s: LayoutSlice): SavedLayout => ({
  ...s.widths,
  style: s.style,
  imageDiff: s.imageDiff,
  sidebar: s.sidebar,
  outlineOpen: s.outlineOpen,
  peekHeight: s.peekHeight,
});

export class LayoutService extends Disposable implements ILayoutService {
  private shownLayout: SavedLayout;
  /**
   * What changed here since the last save: only that is sent, so a width another tab saved
   * meanwhile stays (the server keeps the fields a save leaves out).
   */
  private unsaved: Partial<SavedLayout> = {};
  private readonly saveDebouncer = this.register(
    disposablePacer(
      new Debouncer(
        () => {
          const patch = this.unsaved;
          this.unsaved = {};
          this.saveLayout(patch).then(
            () => void this.queryClient.invalidateQueries({ queryKey: configQuery.queryKey }),
            // Kept: the next change saves it again.
            () => {
              this.unsaved = { ...patch, ...this.unsaved };
            },
          );
        },
        { wait: SAVE_PAUSE_MS },
      ),
    ),
  );

  constructor(
    private readonly state: IStore<LayoutSlice>,
    private readonly saveLayout: (layout: Partial<SavedLayout>) => Promise<unknown>,
    private readonly queryClient: Pick<QueryClient, "invalidateQueries">,
    private readonly environment: LayoutEnvironment,
  ) {
    super();
    this.shownLayout = toSavedLayout(state.get());
    // Crossing the width closes an open overlay; the saved layout is untouched, so widening brings it back.
    this.register(
      onDom(environment.narrowQuery, "change", (event) =>
        state.set({ narrow: (event as MediaQueryListEvent).matches, overlay: null }),
      ),
    );
    // Any change to the layout saves it, whichever action made it.
    this.register(state.onDidChange(() => this.saveIfChanged()));
  }

  showPanel(panel: Panel, show = !(panel === "files" ? isFilesPanelShown : isOutlinePanelShown)(this.state.get())) {
    // Asking for a panel leaves focus mode: it has none.
    if (show && this.state.get().focusMode) this.state.set({ focusMode: false });
    if (this.state.get().narrow) return this.state.set({ overlay: show ? panel : null });
    this.state.set(panel === "files" ? { sidebar: show } : { outlineOpen: show });
  }

  keepPanel(panel: Panel, keep: boolean) {
    this.state.set(panel === "files" ? { sidebar: keep } : { outlineOpen: keep });
  }

  setFocusMode(on = !this.state.get().focusMode) {
    this.state.set({ focusMode: on, overlay: null });
  }

  getMaxPanelWidth(panel: Panel) {
    const s = this.state.get();
    const windowWidth = this.environment.getWindowWidth();
    if (s.narrow) return Math.max(MIN_PANEL_WIDTH_PX, Math.min(MAX_PANEL_WIDTH_PX, windowWidth - OVERLAY_MARGIN_PX));
    const other = panel === "files" ? (s.outlineOpen ? s.widths.outline : 0) : s.sidebar ? s.widths.files : 0;
    return Math.max(MIN_PANEL_WIDTH_PX, Math.min(MAX_PANEL_WIDTH_PX, windowWidth - other - MIN_CODE_WIDTH_PX));
  }

  setPanelWidth(panel: Panel, widthPx: number) {
    this.state.set((s) => ({ widths: { ...s.widths, [panel]: Math.round(widthPx) } }));
  }

  setPeekHeight(heightPx: number) {
    this.state.set({ peekHeight: Math.round(heightPx) });
  }

  setDiffStyle(style: Style) {
    this.state.set({ style, imageDiff: false });
  }

  toggleDiffStyle() {
    this.setDiffStyle(this.state.get().style === "split" ? "unified" : "split");
  }

  showImageDiff(on = !this.state.get().imageDiff) {
    this.state.set({ imageDiff: on });
  }

  private saveIfChanged() {
    const layout = toSavedLayout(this.state.get());
    const changed = Object.entries(layout).filter(
      ([key, value]) => this.shownLayout[key as keyof SavedLayout] !== value,
    );
    if (!changed.length) return;
    this.shownLayout = layout;
    this.unsaved = { ...this.unsaved, ...Object.fromEntries(changed) };
    this.saveDebouncer.maybeExecute();
    // A drag is under way only for a size. A choice is saved at once: a reload right after keeps it.
    if (changed.some(([key]) => !DRAGGED.has(key))) this.saveDebouncer.flush();
  }
}
