import type { FileDiffMetadata } from "@pierre/diffs";
import { Data, Effect, Exit, Fiber, Schedule } from "effect";
import type { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf } from "~/modules/review/review-service";
import { Disposable } from "~/shared/lib/lifecycle";
import { reasonOf } from "~/shared/server/answers";
import type { At, api } from "~/shared/server/api";
import type { IntelStatus } from "~/shared/server/nit";
import type { Side } from "~/shared/server/wire";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import type { Ask, Peek, Point, State } from "~/shared/state/state";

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
  return block?.[1]?.trim() ?? null;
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
const LOADING_CARD_AFTER = "150 millis";
/** The server routes for the questions only a language server answers. */
const SERVER_ONLY = { type: "type-definition", implementations: "implementations", callers: "callers" } as const;

/** nit couldn't answer a lookup's question, in the error's own words. */
class NoAnswer extends Data.TaggedError("NoAnswer")<{ reason: string }> {}

/** Where a lookup was asked from; `isHere` says you are still in that file. */
type From = { cursor: Point; at: At; base: { at: Point; path: string }; isHere: () => boolean };
type DefinitionPeek = Extract<Peek, { kind: "definition" }>;
/** What is asked about: the name on the line, or the column clicked; `col` is where a language server is asked. */
type Target = { by: { name: string } | { col: number }; col: number | null };

/** How long a language server is given to start: asked this often, this many times. */
const SERVER_STARTS = Schedule.spaced("1500 millis").pipe(Schedule.upTo({ times: 29 }));

/**
 * Waits while the language server for `path` starts or loads: true once it is ready, false when
 * there is none for the file, it is off, or it never settles.
 */
export const untilReady = (
  path: string,
  status: (path: string) => Promise<IntelStatus | null>,
  schedule: Schedule.Schedule<unknown> = SERVER_STARTS,
) =>
  Effect.tryPromise(() => status(path)).pipe(
    Effect.orElseSucceed(() => null),
    Effect.map((now) => {
      const server = now?.providers.find((p) => p.id === now.file?.provider && p.source === "lsp");
      if (!server || ["not-installed", "installing", "disabled", "off"].includes(server.state)) return "none";
      return server.state === "ready" ? "ready" : "starting";
    }),
    Effect.repeat({ while: (now) => now === "starting", schedule }),
    Effect.map((now) => now === "ready"),
  );

const pathFor = (file: FileDiffMetadata, side: Side) =>
  side === "deletions" ? (file.prevName ?? file.name) : file.name;

export class LookupService extends Disposable implements ILookupService {
  /** The lookup under way, or its wait for a language server: the next one, or closing the peek, ends it. */
  private looking: Fiber.Fiber<unknown, unknown> | null = null;

  constructor(
    private readonly state: IStore<LookupSlice>,
    private readonly api: LookupApi,
    private readonly navigation: Pick<INavigationService, "openLocation">,
  ) {
    super();
  }

  async lookUp(mode: "references" | Ask, by?: { name: string } | { col: number }): Promise<void> {
    const s = this.state.get();
    const file = currentFileOf(s);
    // The lookup actions are off without a line (hasLookupLine).
    const cursor = lookupLineOf(s);
    if (!cursor) return;
    this.stop();
    const path = s.browse ? s.browse.path : pathFor(file as FileDiffMetadata, cursor.side);
    const from: From = {
      cursor,
      at: { path, side: cursor.side, line: cursor.line },
      base: { at: cursor, path },
      isHere: () => {
        const now = this.state.get();
        return now.browse?.path === s.browse?.path && currentFileOf(now)?.name === file?.name;
      },
    };
    const looking = Effect.runFork(
      this.lookUpEffect(from, mode, by).pipe(
        Effect.catchTag("NoAnswer", (e) =>
          Effect.sync(() => {
            this.sayFailed(from, mode, e.reason);
            return Effect.void;
          }),
        ),
      ),
    );
    this.looking = looking;
    const found = await Effect.runPromise(Fiber.await(looking));
    // Answered; a better answer may come once the file's language server is ready.
    if (this.looking === looking) this.looking = Exit.isSuccess(found) ? Effect.runFork(found.value) : null;
  }

  closePeek() {
    this.stop();
    this.state.set({ peek: null });
  }

  override dispose() {
    this.stop();
    super.dispose();
  }

  /** Ends what is under way: its questions are dropped on the server, and nothing it finds is shown. */
  private stop() {
    this.looking?.interruptUnsafe();
    this.looking = null;
  }

  /**
   * Asks nit's server, for as long as you stay in the file the lookup was asked in: a slow answer,
   * or a failure, takes no one away from where they went meanwhile, and shows no card on another
   * file's line.
   */
  private ask = Effect.fnUntraced(function* <A>(
    { isHere }: From,
    question: (signal: AbortSignal) => Promise<A>,
  ): Effect.fn.Return<A, NoAnswer> {
    const answer = yield* Effect.exit(
      Effect.tryPromise({ try: question, catch: (e) => new NoAnswer({ reason: reasonOf(e) }) }),
    );
    if (!isHere()) return yield* Effect.interrupt;
    return yield* answer;
  });

  /** The whole of a lookup; gives what is left to do once it is answered (`askAgainWhenReady`). */
  private lookUpEffect = Effect.fnUntraced(function* (
    this: LookupService,
    from: From,
    mode: "references" | Ask,
    by?: { name: string } | { col: number },
  ): Effect.fn.Return<Effect.Effect<void>, NoAnswer> {
    const target = yield* this.targetOf(from, mode, by);
    if (!target) return Effect.void;
    if (mode !== "references") return yield* this.define(from, mode, target);
    yield* this.refer(from, target);
    return Effect.void;
  });

  /** What to look up. With several names on the line a picker opens instead, and there is none yet. */
  private targetOf = Effect.fnUntraced(function* (
    this: LookupService,
    from: From,
    mode: "references" | Ask,
    by?: { name: string } | { col: number },
  ): Effect.fn.Return<Target | null, NoAnswer> {
    const col = by && "col" in by ? by.col : null;
    // Known already, unless what is asked goes by the other one of the two.
    if (by && !(col !== null && mode === "references") && !(mode in SERVER_ONLY && col === null)) return { by, col };
    const { at, base } = from;
    const picker = { ...base, kind: "pick" as const, mode, identifiers: [] };
    if (!by) this.state.set({ peek: { ...picker, status: "loading" } });
    const identifiers = yield* this.ask(from, (signal) => this.api.identifiers(at, signal));
    const hit =
      by && "name" in by
        ? identifiers.find((i) => i.name === by.name)
        : col === null
          ? undefined
          : identifiers.find((i) => col >= i.col && col < i.col + i.name.length);
    // The line lists a name at each place it's used; the picker offers each name once.
    const names = identifiers.filter((i, n) => identifiers.findIndex((j) => j.name === i.name) === n);
    const chosen = hit ?? (names.length === 1 ? names[0] : null);
    if (chosen) return { by: { name: chosen.name }, col: chosen.col };
    this.state.set({
      peek: names.length
        ? { ...picker, identifiers: names, status: "ready" }
        : { ...picker, status: "error", error: "No symbol on this line." },
    });
    return null;
  });

  /** Definitions, types, implementations and callers: one definition in the repo is a jump, as in an editor. */
  private define = Effect.fnUntraced(function* (
    this: LookupService,
    from: From,
    mode: Ask,
    { by, col }: Target,
  ): Effect.fn.Return<Effect.Effect<void>, NoAnswer> {
    const { at, base, cursor } = from;
    const name = "name" in by ? by.name : null;
    const empty = { ...base, kind: "definition" as const, what: mode, name, signature: null };
    // Only a lookup that is slow shows its card, so a jump doesn't flash one.
    const orLoading = <A>(question: Effect.Effect<A, NoAnswer>) =>
      Effect.sync(() => {
        if (from.isHere()) this.state.set({ peek: { ...empty, results: [], source: null, status: "loading" } });
      }).pipe(Effect.delay(LOADING_CARD_AFTER), Effect.andThen(Effect.never), Effect.raceFirst(question));
    if (mode !== "definition") {
      const r = yield* orLoading(this.ask(from, (signal) => this.api.places(SERVER_ONLY[mode], at, col ?? 0, signal)));
      const note = r.note ?? (r.loading ? "The language server is still loading the project." : undefined);
      yield* this.show(
        {
          ...empty,
          results: r.results,
          source: r.source,
          ...(note !== undefined ? { note } : {}),
          status: "ready",
        },
        from,
        col,
      );
      return Effect.void;
    }
    const r = yield* orLoading(this.ask(from, (signal) => this.api.definition(at, by, signal)));
    const only = r.results.length === 1 ? r.results[0] : null;
    // ⌘-click on the definition itself: jumping to where you are only redraws the pane, so
    // show who uses it instead, as editors do.
    const isHere = only && only.path === at.path && only.line === at.line && (only.side ?? "additions") === cursor.side;
    const named = r.name ?? name;
    if (isHere && named) {
      yield* this.refer(from, { by: { name: named }, col: null });
      return Effect.void;
    }
    // A place outside the review can't be jumped to: it is shown read-only in the peek. So is
    // a removed declaration whose file the review doesn't show.
    const isShown = (path: string) => this.state.get().files.some((f) => (f.prevName ?? f.name) === path);
    if (only && !only.outside && (!only.removed || isShown(only.path))) {
      this.navigation.openLocation(only);
      return Effect.void;
    }
    const signature = signatureOf(only?.outside?.hover);
    const peek: DefinitionPeek = {
      ...empty,
      name: r.name,
      results: r.results,
      source: r.source,
      signature,
      // Why there are none, when the server can't see the package the name comes from.
      ...(r.note !== undefined ? { note: r.note } : {}),
      status: "ready",
    };
    yield* this.show(peek, from, col);
    return r.source === "lsp" ? Effect.void : this.askAgainWhenReady(peek, from, by);
  });

  /** Shows a definition peek, headed by the server's signature for the name, as its hover card has it. */
  private show = Effect.fnUntraced(function* (
    this: LookupService,
    peek: DefinitionPeek,
    from: From,
    col: number | null,
  ) {
    this.state.set({ peek });
    if (col === null || peek.source !== "lsp" || peek.signature) return;
    const hover = yield* this.ask(from, (signal) => this.api.hover(from.at, col, signal)).pipe(
      Effect.orElseSucceed(() => null),
    );
    const signature = signatureOf(hover?.markdown);
    if (signature) this.state.set((s) => (s.peek === peek ? { peek: { ...peek, signature } } : {}));
  });

  /** Everywhere a name is used. */
  private refer = Effect.fnUntraced(function* (
    this: LookupService,
    from: From,
    { by, col }: Target,
  ): Effect.fn.Return<void, NoAnswer> {
    const { at, base } = from;
    const { name } = by as { name: string };
    const none = { name, changed: [], untouched: [], text: [], truncated: false };
    this.state.set({ peek: { ...base, kind: "references", ...none, status: "loading" } });
    const r = yield* this.ask(from, (signal) =>
      this.api.references(name, { ...at, ...(col !== null ? { col } : {}) }, signal),
    );
    this.state.set({ peek: { ...base, kind: "references", ...r, status: "ready" } });
  });

  /** In the lookup's card, or one of its own: a quick failure comes before any card. */
  private sayFailed({ base }: From, mode: "references" | Ask, error: string) {
    const failed = { status: "error" as const, error };
    this.state.set((s) => ({
      peek:
        s.peek?.at === base.at ? { ...s.peek, ...failed } : { ...base, kind: "pick", mode, identifiers: [], ...failed },
    }));
  }

  /**
   * While a peek shows nit's own answer, or none, because the file's language server was still
   * loading, asks again once it is ready, and replaces the answer in place (it never jumps away).
   * Once the peek has gone there is nothing to ask for.
   */
  private askAgainWhenReady(peek: DefinitionPeek, from: From, by: Target["by"]) {
    const isShown = () => from.isHere() && this.state.get().peek?.at === peek.at;
    const status = async (path: string) => (isShown() ? this.api.intelStatus(path) : null);
    return Effect.gen({ self: this }, function* () {
      if (!(yield* untilReady(peek.path, status))) return;
      const r = yield* this.ask(from, (signal) => this.api.definition(from.at, by, signal));
      if (r.source !== "lsp") return;
      this.state.set((s) =>
        s.peek?.kind === "definition" && s.peek.at === peek.at
          ? { peek: { ...s.peek, results: r.results, source: "lsp" } }
          : {},
      );
    }).pipe(Effect.ignore);
  }
}
