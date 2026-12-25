import type { FileDiffMetadata } from "@pierre/diffs";
import { disposableTimeout } from "../base/async";
import type { api, IntelStatus } from "./api";
import { createServiceId } from "./instantiation";
import { untilReady } from "./live";
import type { INavigationService } from "./navigationService";
import { currentFileOf } from "./reviewService";
import type { Ask, Peek, Point, State } from "./state";
import type { IStore } from "./store";
import type { Location, Side } from "./types";

/** The store's field this service owns (the peek under the line), and where it reads the cursor. */
export type LookupSlice = Pick<State, "peek" | "browse" | "cursor" | "files" | "current">;

/** The line a lookup starts from: the cursor's in the review's open file, or the line of a file outside the review. */
export function lookupLineOf(s: Pick<State, "browse" | "cursor" | "files" | "current">): Point | null {
  // In a file outside the review the cursor is the browse line, always on the working copy.
  if (s.browse) return { side: "additions", line: s.browse.line };
  return s.cursor && currentFileOf(s) ? s.cursor : null;
}

/** Whether there is a line to look up from: the lookups are off without one (a picture has no lines). */
export const hasLookupLine = (s: Pick<State, "browse" | "cursor" | "files" | "current">) => lookupLineOf(s) !== null;

/** The first line of the first code block in a hover's Markdown: the signature. */
export function signatureOf(markdown: string | null | undefined): string | null {
  const block = markdown?.match(/```[^\n]*\n([^\n]+)/);
  return block ? block[1].trim() : null;
}

/**
 * Go to definition, find references, the type's definition, implementations and callers, from
 * the cursor's line: the answer peeks under the line, or jumps when there is one place to go.
 */
export interface ILookupService {
  /**
   * Looks up from the cursor line. With several words on the line a picker opens first; ⌘-click
   * passes the clicked column instead.
   */
  lookUp(mode: "references" | Ask, by?: { name: string } | { col: number }): Promise<void>;
  closePeek(): void;
}

export const ILookupService = createServiceId<ILookupService>("lookupService");

/** What the service asks of nit's server. */
export type LookupApi = Pick<
  typeof api,
  "identifiers" | "places" | "definition" | "hover" | "references" | "intelStatus"
>;

/** A lookup slower than this shows its loading card; a quick one jumps without flashing it. */
const LOADING_CARD_DELAY_MS = 150;
/** The server routes for the questions only a language server answers. */
const SERVER_ONLY = { type: "type-definition", implementations: "implementations", callers: "callers" } as const;

const pathFor = (file: FileDiffMetadata, side: Side) =>
  side === "deletions" ? (file.prevName ?? file.name) : file.name;

export class LookupService implements ILookupService {
  /** Counts lookups and closes: an answer, a timer or an error from an older lookup is dropped. */
  private _lookupCount = 0;

  constructor(
    private readonly _state: IStore<LookupSlice>,
    private readonly _api: LookupApi,
    private readonly _navigation: Pick<INavigationService, "openLocation">,
  ) {}

  async lookUp(mode: "references" | Ask, by?: { name: string } | { col: number }): Promise<void> {
    const s = this._state.get();
    const file = currentFileOf(s);
    // The lookup actions are off without a line (hasLookupLine).
    const cursor = lookupLineOf(s);
    if (!cursor) return;
    const path = s.browse ? s.browse.path : pathFor(file as FileDiffMetadata, cursor.side);
    const at = { path, side: cursor.side, line: cursor.line };
    const base = { at: cursor, path: at.path };
    const lookupNumber = ++this._lookupCount;
    // Still the latest, and you are still in the file it was asked in: a slow answer takes no one
    // away from where they went meanwhile, and shows no card on another file's line.
    const isCurrent = () => {
      const now = this._state.get();
      return (
        lookupNumber === this._lookupCount &&
        now.browse?.path === s.browse?.path &&
        currentFileOf(now)?.name === file?.name
      );
    };
    const show: IStore<LookupSlice>["set"] = (patch) => void (isCurrent() && this._state.set(patch));

    let target = by;
    // The column of the name, for the questions a language server is asked by position.
    let col: number | null = target && "col" in target ? target.col : null;
    if (!target || ("col" in target && mode === "references") || (mode in SERVER_ONLY && col === null)) {
      if (!target) this._state.set({ peek: { ...base, kind: "pick", mode, identifiers: [], status: "loading" } });
      try {
        const identifiers = await this._api.identifiers(at);
        if (!isCurrent()) return;
        const named = target && "name" in target ? target.name : null;
        const hit =
          named !== null
            ? identifiers.find((i) => i.name === named)
            : col === null
              ? null
              : identifiers.find((i) => col !== null && col >= i.col && col < i.col + i.name.length);
        // The line lists a name at each place it's used; the picker offers each name once.
        const names = identifiers.filter((i, n) => identifiers.findIndex((j) => j.name === i.name) === n);
        const chosen = hit ?? (names.length === 1 ? names[0] : null);
        if (chosen) {
          target = { name: chosen.name };
          col = chosen.col;
        } else if (!names.length)
          return show({
            peek: { ...base, kind: "pick", mode, identifiers: [], status: "error", error: "No symbol on this line." },
          });
        else return show({ peek: { ...base, kind: "pick", mode, identifiers: names, status: "ready" } });
      } catch (error) {
        return show({
          peek: { ...base, kind: "pick", mode, identifiers: [], status: "error", error: String(error) },
        });
      }
    }

    try {
      if (mode !== "references") {
        const name = "name" in target ? target.name : null;
        const empty = { ...base, kind: "definition" as const, what: mode, name, signature: null };
        // Like an editor: one definition in the repo is a jump, not a card. The loading card only
        // shows if the lookup is slow, so a jump doesn't flash one.
        const loadingCard = disposableTimeout(
          () => show({ peek: { ...empty, results: [], source: null, status: "loading" } }),
          LOADING_CARD_DELAY_MS,
        );
        if (mode !== "definition") {
          const r = await this._api.places(SERVER_ONLY[mode], at, col ?? 0).finally(() => loadingCard.dispose());
          const note = r.note ?? (r.loading ? "The language server is still loading the project." : undefined);
          show({ peek: { ...empty, results: r.results, source: r.source, note, status: "ready" } });
        } else {
          const lookupTarget = target;
          const r = await this._api.definition(at, lookupTarget).finally(() => loadingCard.dispose());
          if (!isCurrent()) return;
          const only = r.results.length === 1 ? r.results[0] : null;
          // ⌘-click on the definition itself: jumping to where you are only redraws the pane, so
          // show who uses it instead, as editors do.
          const isHere =
            only && only.path === at.path && only.line === at.line && (only.side ?? "additions") === cursor.side;
          if (isHere && (r.name ?? name)) {
            this._state.set({ peek: null });
            return this.lookUp("references", { name: (r.name ?? name) as string });
          }
          // A place outside the review can't be jumped to: it is shown read-only in the peek. So is
          // a removed declaration whose file the review doesn't show.
          const shown = (path: string) => this._state.get().files.some((f) => (f.prevName ?? f.name) === path);
          if (only && !only.outside && (!only.removed || shown(only.path))) return this._navigation.openLocation(only);
          const peek: Peek = {
            ...empty,
            name: r.name,
            results: r.results,
            source: r.source,
            signature: signatureOf(only?.outside?.hover),
            status: "ready",
          };
          this._state.set({ peek });
          if (r.source !== "lsp")
            void this._askAgainWhenReady(peek, isCurrent, () => this._api.definition(at, lookupTarget));
        }
        // The server's signature for the name heads the peek, as its hover card shows it.
        const shown = this._state.get().peek;
        if (isCurrent() && col !== null && shown?.kind === "definition" && shown.source === "lsp" && !shown.signature) {
          const hover = await this._api.hover(at, col).catch(() => null);
          const signature = signatureOf(hover?.markdown);
          if (signature) show((st) => (st.peek === shown ? { peek: { ...shown, signature } } : {}));
        }
      } else {
        const name = (target as { name: string }).name;
        this._state.set({
          peek: {
            ...base,
            kind: "references",
            name,
            changed: [],
            untouched: [],
            text: [],
            truncated: false,
            status: "loading",
          },
        });
        const r = await this._api.references(name, { ...at, col: col ?? undefined });
        show({ peek: { ...base, kind: "references", ...r, status: "ready" } });
      }
    } catch (error) {
      show((st) =>
        st.peek
          ? { peek: { ...st.peek, status: "error", error: error instanceof Error ? error.message : String(error) } }
          : {},
      );
    }
  }

  closePeek() {
    this._lookupCount++;
    this._state.set({ peek: null });
  }

  /**
   * While a peek shows nit's own answer, or none, because the file's language server was still
   * loading, asks again once it is ready, and replaces the answer in place (it never jumps away).
   */
  private async _askAgainWhenReady(
    peek: Peek,
    isCurrent: () => boolean,
    ask: () => Promise<{ results: Location[]; source: string | null }>,
  ) {
    const isStillShown = () =>
      isCurrent() && (this._state.get().peek === peek || this._state.get().peek?.at === peek.at);
    const status = (path: string): Promise<IntelStatus> => this._api.intelStatus(path);
    if (!(await untilReady(peek.path, status, isStillShown))) return;
    const r = await ask().catch(() => null);
    if (r?.source === "lsp" && isStillShown())
      this._state.set((s) =>
        s.peek?.kind === "definition" ? { peek: { ...s.peek, results: r.results, source: "lsp" } } : {},
      );
  }
}
