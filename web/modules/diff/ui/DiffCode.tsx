import type {
  CodeViewDiffItem,
  DiffLineAnnotation,
  DiffTokenEventBaseProps,
  FileDiffEditCompleteEvent,
  FileDiffMetadata,
  SelectedLineRange,
  TokenEventBase,
} from "@pierre/diffs";
import { CodeView, type CodeViewHandle, useStableCallback } from "@pierre/diffs/react";
import { useQuery } from "@tanstack/react-query";
import { type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { coReviewNotesFor } from "~/modules/ai/co-review";
import { AskAnnotation, AskChip } from "~/modules/ai/ui/Ask";
import { CoReviewNoteRow } from "~/modules/ai/ui/CoReviewCard";
import { IDraftsService } from "~/modules/comments/drafts-service";
import { ISuggestionService } from "~/modules/comments/suggestion-service";
import { DraftAnnotation } from "~/modules/comments/ui/Composer";
import { ThreadAnnotation } from "~/modules/comments/ui/Threads";
import { HIGHLIGHTER } from "~/modules/highlight/ui/CodeBlock";
import { pickedIndexes, pickedRuns } from "~/modules/people/line-authors";
import { CheckAnnotationRow } from "~/modules/pull-request/ui/PullRequest";
import { otherThanPullRequest } from "~/modules/review/base";
import { lineDiffOf, rowIndexOf, rows, rowsBetween, rowText } from "~/modules/review/lines";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { notesOf } from "~/modules/security/security-service";
import { SecurityNote } from "~/modules/security/ui/SecurityNote";
import { IHoverService } from "~/modules/symbols/hover-service";
import { ILookupService } from "~/modules/symbols/lookup-service";
import { useOutline } from "~/modules/symbols/outline-model";
import { openPackage } from "~/modules/symbols/packages";
import { ITokenLinkService, isLinkModifier } from "~/modules/symbols/token-link-service";
import { PeekAnnotation } from "~/modules/symbols/ui/Peek";
import { onDom } from "~/shared/lib/event";
import { basename } from "~/shared/lib/words";
import type { SecurityFinding } from "~/shared/server/answers";
import type { At } from "~/shared/server/api";
import { fileQuery } from "~/shared/server/query";
import type { LineAuthors } from "~/shared/server/repo";
import type { AskThread, Draft, Side } from "~/shared/server/wire";
import { useTheme } from "~/shared/services/theme-service";
import { useService, useServices } from "~/shared/state/service";
import { getState, type Point, readyGitHub, type State, setState, useStore } from "~/shared/state/state";
import { Button, ButtonKey } from "~/ui/Button";
import { opensMenu, RightClick, selectionOf } from "~/ui/Menu";
import { MessageSlot } from "~/ui/Message";
import { Spinner } from "~/ui/marks";
import {
  CODE_SCROLL,
  createCounter,
  DIFF_CSS,
  findRow,
  followScroll,
  lineOf,
  restCursor,
  revealIn,
  SPLIT_MIN,
  setSplitFits,
  useCodeMetrics,
  usePagedCode,
} from "../code-view";
import { useExpanders } from "../expanders";
import { useLineMarks } from "../line-marks";
import { BlameCard } from "./BlameCard";
import { draggedRange, lineMenu, selectionEnd } from "./line-menu";
import { Minimap } from "./Minimap";
import { useIsColoured } from "./pool";
import { StickyScope } from "./StickyScope";

type Meta =
  | { id: string }
  | { peek: true }
  | { thread: string }
  | { suggesting: true }
  | { asking: true }
  | { ask: string }
  | { ci: string }
  | { security: number }
  | { note: number };

// CodeView only updates a controlled item when its version changes.
/**
 * Each item a new version, page-wide: Pierre compares an item's version with the last it drew, which
 * can be from before this pane last mounted, so a counter per mount would repeat one.
 */
const nextDiffVersion = createCounter();

/** Under the lines being edited into a suggestion: what's happening and how to finish. */
function SuggestingBar() {
  const suggestions = useService(ISuggestionService);
  const sg = useStore((s) => s.suggesting);
  if (!sg) return null;
  return (
    <MessageSlot>
      <div className="flex min-h-9 flex-wrap items-center gap-x-3 gap-y-1 border-y border-accent bg-canvas py-1.5 pr-2 pl-3 text-body">
        <span className="text-ink">
          Suggesting a change to {sg.start === sg.end ? `line ${sg.start}` : `lines ${sg.start}–${sg.end}`}
        </span>
        <span className="text-ink-3">Edit the code above</span>
        <span className="ml-auto flex items-center gap-2">
          <Button tone="ghost" size="sm" onClick={() => suggestions.finishSuggestion(false)}>
            Cancel <ButtonKey k="Esc" />
          </Button>
          <Button tone="primary" size="sm" onClick={() => suggestions.finishSuggestion(true)}>
            Done <ButtonKey tone="primary" k="Mod+Enter" />
          </Button>
        </span>
      </div>
    </MessageSlot>
  );
}

/** Whether an element is at least `min` px wide, following it as the window or its panels resize. */
function usePaneWide(el: HTMLElement | null, min: number, onChange: (wide: boolean) => void) {
  const [wide, setWide] = useState(true);
  useEffect(() => {
    if (!el) return;
    const watch = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const fits = entry.contentRect.width >= min;
      setWide(fits);
      onChange(fits);
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [el, min, onChange]);
  return wide;
}

/** Where the code scrolls, for what follows it, and whether it has room for two columns. */
export function useCodeScroller() {
  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  const containerRef = useStableCallback((node: HTMLElement | null) => {
    node?.setAttribute("data-diff-scroll", "");
    setScroller(node);
  });
  // The keys that switch to split view ask whether it fits (doesSplitFit), so the store hears it too.
  const twoColumns = usePaneWide(scroller, SPLIT_MIN, setSplitFits);
  // Toggle split is off while there is no room for it; without a diff on screen it is the choice's.
  useEffect(() => () => setSplitFits(true), []);
  useEffect(() => {
    if (!scroller) return;
    const following = followScroll(scroller);
    return () => following.dispose();
  }, [scroller]);
  return { scroller, containerRef, twoColumns };
}

/** Where a token in the review's diff is: the old path for a removed line. */
function tokenAt(side: Side, line: number): At | null {
  const f = currentFileOf(getState());
  return f ? { path: side === "deletions" ? (f.prevName ?? f.name) : f.name, side, line } : null;
}

const isOnNumber = (e: Event) =>
  e.composedPath().some((n) => n instanceof Element && n.matches("[data-column-number]"));

/** What says something about the cursor's line would be gone before the click on it lands. */
const isAboutCursor = (e: Event) => e.target instanceof Element && e.target.closest("[data-about-cursor]") !== null;

/** The cursor stays where it is, undrawn, and its range is let go. */
const quietCursor = () =>
  setState((s) => (s.cursor && s.cursor !== s.quietCursor ? { quietCursor: s.cursor, anchor: null } : {}));

const toPoint = (side: SelectedLineRange["side"], line: number) => ({ side: side ?? ("additions" as const), line });

/**
 * Text dragged across lines selects those lines as it goes, so the rows light up under the drag.
 * Where it began is read once: the diff reuses a row scrolled away for another line, and the
 * browser's selection then begins in that one. A drag starts from nothing selected (the press
 * clears the selection), so the start is kept until the selection is gone.
 */
export function useDragSelection() {
  const review = useService(IReviewService);
  useEffect(() => {
    let began: Point | null = null;
    const follow = () => {
      for (const host of document.querySelectorAll("diffs-container")) {
        const inside = host.shadowRoot?.firstElementChild;
        const text = inside ? selectionOf(inside) : null;
        if (!text || text.isCollapsed) continue;
        const range = draggedRange(text);
        if (!range) return;
        if (!began) began = range[0];
        return review.setSelection(began, range[1]);
      }
      began = null;
    };
    document.addEventListener("selectionchange", follow);
    return () => document.removeEventListener("selectionchange", follow);
  }, [review]);
}

/**
 * The diff draws only the rows near the screen, and the browser copies only what is drawn: a
 * selection that runs past them is copied from the diff's own lines, whole, in the order shown.
 * Its ends are the lines the drag selected as it went (`follow`): the browser lets go of where it
 * began once that row is scrolled away.
 */
export function useCopyPastScreen() {
  useEffect(() => {
    const copy = (e: ClipboardEvent) => {
      for (const host of document.querySelectorAll("diffs-container")) {
        const inside = host.shadowRoot?.firstElementChild;
        const end = selectionEnd(inside ? selectionOf(inside) : null);
        if (!end) continue;
        const s = getState();
        const file = currentFileOf(s);
        const { anchor, cursor } = s;
        // Not the drag the lines were selected by: the browser's copy.
        if (!file || !anchor || cursor?.side !== end.side || cursor.line !== end.line) return;
        const column = s.style === "split" ? end.column : "both";
        const picked = rowsBetween(file, s.fullFiles.has(file.name), anchor, cursor, column);
        if (!picked || picked.every((r) => findRow(r.side, r.line))) return;
        e.preventDefault();
        e.clipboardData?.setData("text/plain", picked.map((r) => rowText(file, r)).join("\n"));
        return;
      }
    };
    document.addEventListener("copy", copy);
    return () => document.removeEventListener("copy", copy);
  }, []);
}

/**
 * A click anywhere quiets the cursor line, and one on code moves it there, still undrawn: c and
 * the lookups act on the line you clicked last. A right click, and the click that picks a menu's row
 * or closes it, keep the lines selected; a line number's own click says what is selected
 * (onLineSelected), and quieting the line under it would lose that click.
 */
export function useQuietingClicks() {
  useEffect(() => {
    const quieting = onDom(document, "pointerdown", (e) => {
      if (isOnNumber(e) || isAboutCursor(e) || opensMenu(e) || document.querySelector("[role=menu]")) return;
      const at = lineOf(e);
      if (at) restCursor(at);
      else quietCursor();
    });
    // Control-click on a Mac opens the menu, but Pierre takes it as a click that selects the line.
    const menuing = onDom(document, "pointerdown", (e) => opensMenu(e) && isOnNumber(e) && e.stopPropagation(), true);
    return () => {
      quieting.dispose();
      menuing.dispose();
    };
  }, []);
}

/** The lines on screen each picked person wrote, for the minimap. Only the new side since you viewed. */
function usePickedRuns(authors: LineAuthors | undefined, diff: FileDiffMetadata, isSince: boolean) {
  const picked = useStore((s) => s.picked);
  return useMemo(() => {
    if (!authors || !picked.length) return undefined;
    const shown = isSince ? rows(diff).filter((r) => r.side === "additions") : rows(diff);
    return pickedRuns(authors, shown, pickedIndexes(authors, picked));
  }, [authors, picked, diff, isSince]);
}

/**
 * The cursor is brought into view when it moves, or when its line comes in. A reload that brings
 * the same file anew leaves you where you are: CodeView keeps the lines on screen in place.
 */
function useRevealedCursor(codeView: RefObject<CodeViewHandle<Meta, undefined> | null>, file: FileDiffMetadata) {
  const cursor = useStore((s) => s.cursor);
  const revealed = useRef<{ path: string; cursor: Point; isIn: boolean } | null>(null);
  useLayoutEffect(() => {
    if (!cursor) return;
    const last = revealed.current;
    const s = getState();
    const isIn = rowIndexOf(rows(file, s.fullFiles.has(file.name)), cursor) !== -1;
    revealed.current = { path: file.name, cursor, isIn };
    const stays = last?.path === file.name && last.isIn && (last.cursor === cursor || cursor === s.quietCursor);
    // Before the paint, so the file is never seen at another place first; and once React is done with
    // this draw, because CodeView draws the comments of the lines it scrolls to through React.
    if (!stays) queueMicrotask(() => revealIn(codeView.current, file.name, cursor.line, cursor.side));
  }, [cursor, file, codeView]);
  usePagedCode(codeView, file?.name);
}

/** The old path for a removed line, which is where the threads and conversations of one are kept. */
const pathOn = (file: FileDiffMetadata, side: Side) =>
  side === "deletions" ? (file.prevName ?? file.name) : file.name;

/** The conversation with AI that is open in full, if any, and the others of this file folded under their lines. */
function askNotes(file: FileDiffMetadata, asking: State["asking"], asks: AskThread[]): DiffLineAnnotation<Meta>[] {
  const isOpen = (t: AskThread) => asking?.side === t.side && asking.start === t.start && asking.end === t.end;
  // An outdated one's lines are gone; it stays in the AI panel.
  const folded = asks.filter((t) => !t.outdated && t.path === pathOn(file, t.side) && !isOpen(t));
  return [
    ...(asking && asking.path === pathOn(file, asking.side)
      ? [{ side: asking.side, lineNumber: asking.end, metadata: { asking: true as const } }]
      : []),
    ...folded.map((t) => ({ side: t.side, lineNumber: t.end, metadata: { ask: t.id } })),
  ];
}

type Threads = Extract<NonNullable<State["github"]>, { status: "ready" }>["threads"];

/**
 * GitHub's threads of this file. File-level and outdated ones sit above the first change, and so
 * does one on a removed line when the review has `otherBase` than the pull request: the line is
 * numbered in the pull request's own.
 */
function threadNotes(file: FileDiffMetadata, threads: Threads, otherBase: boolean): DiffLineAnnotation<Meta>[] {
  return threads
    .filter((t) => t.path === file.name)
    .map((t) => {
      const isOnLine = t.subject === "line" && !t.outdated && (t.side === "additions" || !otherBase);
      const line = isOnLine ? t.line : null;
      return { side: line === null ? "additions" : t.side, lineNumber: line ?? 0, metadata: { thread: t.id } };
    });
}

/** The change being suggested, when it is of this file: its lines are being edited in the diff. */
const useSuggestingHere = (file: FileDiffMetadata) =>
  useStore((s) => (s.suggesting?.path === file.name ? s.suggesting : null));

type DraftKey = { id: string; side: Side; end: number };

/**
 * This file's drafts, as the keys its annotations sit at: a new list only when one is added,
 * moved or removed, not when one is typed into. The last answer is kept so an unchanged list is
 * the same object, and the store doesn't draw the diff again.
 */
function useDraftsHere(path: string): readonly DraftKey[] {
  const last = useRef<{ path: string; source: readonly Draft[] | null; drafts: readonly DraftKey[] }>({
    path: "",
    source: null,
    drafts: [],
  });
  return useStore((s) => {
    const prev = last.current;
    if (prev.path === path && prev.source === s.drafts) return prev.drafts;
    let same = prev.path === path;
    let count = 0;
    if (same) {
      for (const d of s.drafts) {
        if (d.path !== path || d.replyTo) continue;
        const kept = prev.drafts[count++];
        if (!kept || kept.id !== d.id || kept.side !== d.side || kept.end !== d.end) {
          same = false;
          break;
        }
      }
      if (same && count !== prev.drafts.length) same = false;
    }
    if (same) {
      last.current = { path, source: s.drafts, drafts: prev.drafts };
      return prev.drafts;
    }
    const drafts: DraftKey[] = [];
    for (const d of s.drafts) if (d.path === path && !d.replyTo) drafts.push({ id: d.id, side: d.side, end: d.end });
    last.current = { path, source: s.drafts, drafts };
    return drafts;
  });
}

/** Lines the scanner found something on in `path`, worked out once per findings list and path. */
const securityEndsCache = new WeakMap<readonly SecurityFinding[], Map<string, string>>();

function securityEndsOf(scan: State["security"], path: string): string {
  if (!scan) return "";
  let byPath = securityEndsCache.get(scan.findings);
  if (!byPath) {
    byPath = new Map();
    securityEndsCache.set(scan.findings, byPath);
  }
  const kept = byPath.get(path);
  if (kept !== undefined) return kept;
  const ends = [...notesOf(scan.findings, path).keys()].join(",");
  byPath.set(path, ends);
  return ends;
}

/** Everything written on this file's lines: your drafts, GitHub's threads, AI's notes, what CI said, the open peek. */
function useAnnotations(file: FileDiffMetadata) {
  // The keys of this file's notes (where each sits), not the drafts themselves: typing in one
  // replaces the list, and the whole diff would redraw per keystroke.
  const draftsHere = useDraftsHere(file.name);
  const suggesting = useSuggestingHere(file);
  const peekAt = useStore((s) => s.peek?.at);
  const asking = useStore((s) => s.asking);
  const asks = useStore((s) => s.asks);
  const threads = useStore((s) => readyGitHub(s)?.threads ?? null);
  const otherBase = useStore(otherThanPullRequest);
  const checkNotes = useStore((s) => readyGitHub(s)?.annotations ?? null);
  // The lines a scanner found something on in this file: a key, so a scan of other files redraws nothing.
  const securityEnds = useStore((s) => securityEndsOf(s.security, file.name));
  // What the last co-review said about this file short of a comment, on the lines it was about.
  const report = useStore((s) => s.data?.coreview ?? null);
  const notes = useMemo(() => {
    if (!report) return [];
    const lines = new Set(rows(file).flatMap((r) => (r.side === "additions" ? [r.line] : [])));
    return coReviewNotesFor(report, file.name, (line) => lines.has(line));
  }, [file, report]);

  const annotations = useMemo<DiffLineAnnotation<Meta>[]>(() => {
    const note = <M extends Meta>(side: Side, lineNumber: number, metadata: M) => ({
      side,
      lineNumber,
      metadata,
    });
    // Replies render inside their thread, not on their own.
    const drafts = draftsHere.filter((d) => d.id !== suggesting?.draftId);
    return [
      ...drafts.map(({ id, side, end }) => note(side, end, { id })),
      ...(suggesting ? [note("additions", suggesting.end, { suggesting: true })] : []),
      ...askNotes(file, asking, asks),
      ...threadNotes(file, threads ?? [], !!otherBase),
      // What CI said about lines of this file (on the PR's head commit, so the new side).
      ...(checkNotes ?? []).filter((a) => a.path === file.name).map((a) => note("additions", a.end, { ci: a.id })),
      ...notes.map((n, i) => note("additions", n.line, { note: i })),
      // What the scanners found in this file as it stands, so on the new side.
      ...(securityEnds
        ? securityEnds.split(",").map((end) => note("additions", Number(end), { security: Number(end) }))
        : []),
      ...(peekAt ? [note(peekAt.side, peekAt.line, { peek: true })] : []),
    ];
  }, [draftsHere, file, peekAt, threads, otherBase, checkNotes, suggesting, asking, asks, notes, securityEnds]);

  const render = ({ metadata: m }: DiffLineAnnotation<Meta>) => {
    if ("asking" in m) return <AskAnnotation />;
    if ("ask" in m) return <AskChip id={m.ask} />;
    if ("suggesting" in m) return <SuggestingBar />;
    if ("peek" in m)
      return (
        <MessageSlot>
          <PeekAnnotation />
        </MessageSlot>
      );
    if ("ci" in m) return <CheckAnnotationRow id={m.ci} />;
    if ("security" in m) return <SecurityNote path={file.name} end={m.security} />;
    if ("note" in m) {
      const note = notes[m.note];
      return note ? <CoReviewNoteRow note={note} /> : null;
    }
    if ("thread" in m) return <ThreadAnnotation id={m.thread} />;
    return <DraftAnnotation id={m.id} />;
  };
  return { annotations, render };
}

/** The lines under the cursor and its range; none while it is quiet, or while a suggestion's editor owns the selection. */
function useSelectedLines(file: FileDiffMetadata) {
  const cursor = useStore((s) => s.cursor);
  const anchor = useStore((s) => s.anchor);
  const isQuiet = useStore((s) => s.cursor === s.quietCursor);
  const isSuggesting = !!useSuggestingHere(file);
  return useMemo<SelectedLineRange | null>(() => {
    if (!cursor || isQuiet || isSuggesting) return null;
    const from = anchor ?? cursor;
    return { start: from.line, side: from.side, end: cursor.line, endSide: cursor.side };
  }, [cursor, anchor, isQuiet, isSuggesting]);
}

/** How Pierre draws the diff, and what it does with a click on a line, its number or a name in it. */
function useDiffOptions({ full, twoColumns }: { full: boolean; twoColumns: boolean }) {
  const review = useService(IReviewService);
  const draftsService = useService(IDraftsService);
  const lookups = useService(ILookupService);
  const hover = useService(IHoverService);
  const tokenLinks = useService(ITokenLinkService);
  const { darkThemeName: dark, lightThemeName: light, resolvedColorScheme } = useTheme();
  const metrics = useCodeMetrics();
  const prefs = useStore((s) => s.prefs);
  // Focus mode reads one column: unified, whatever you chose for the review.
  const diffStyle = useStore((s) => (twoColumns && !s.focusMode ? s.style : ("unified" as const)));
  // Kept the same from draw to draw: CodeView takes new options for a new look, and goes over its lines again.
  const onLineSelected = useStableCallback((range: SelectedLineRange | null) => {
    if (range) review.setSelection(toPoint(range.side, range.start), toPoint(range.endSide ?? range.side, range.end));
    else quietCursor();
  });
  const onGutterUtilityClick = useStableCallback((range: SelectedLineRange) => {
    review.setSelection(toPoint(range.side, range.start), toPoint(range.endSide ?? range.side, range.end));
    draftsService.startComment();
  });
  const onTokenEnter = useStableCallback((t: TokenEventBase | DiffTokenEventBaseProps, e: PointerEvent) => {
    if (!("side" in t)) return;
    const at = tokenAt(t.side, t.lineNumber);
    if (at) tokenLinks.enterToken(t.tokenElement, e, at, t.lineCharStart);
  });
  const onTokenLeave = useStableCallback((t: TokenEventBase | DiffTokenEventBaseProps) =>
    tokenLinks.leaveToken(t.tokenElement),
  );
  const onTokenClick = useStableCallback(async (t: TokenEventBase | DiffTokenEventBaseProps, e: MouseEvent) => {
    if (!("side" in t) || !isLinkModifier(e)) return;
    e.preventDefault();
    const at = tokenAt(t.side, t.lineNumber);
    if (!at || openPackage(hover, t.tokenElement, at.path, t.lineCharStart)) return;
    if (!(await tokenLinks.isIdentifierAt(at, t.lineCharStart))) return;
    setState({ cursor: { side: t.side, line: t.lineNumber }, anchor: null });
    void lookups.lookUp("definition", { col: t.lineCharStart });
  });
  const { indicators, inlineChanges, wrap } = prefs;
  return useMemo(
    () => ({
      theme: { dark, light },
      themeType: resolvedColorScheme,
      diffStyle,
      itemMetrics: metrics,
      preferredHighlighter: HIGHLIGHTER,
      expandUnchanged: full,
      diffIndicators: indicators,
      lineDiffType: lineDiffOf(inlineChanges),
      overflow: wrap ? ("wrap" as const) : ("scroll" as const),
      hunkSeparators: "line-info-basic" as const,
      disableFileHeader: true,
      enableGutterUtility: true,
      enableLineSelection: true,
      controlledSelection: true,
      lineHoverHighlight: "number" as const,
      unsafeCSS: DIFF_CSS,
      onLineSelected,
      onGutterUtilityClick,
      onTokenEnter,
      onTokenLeave,
      onTokenClick,
    }),
    [
      dark,
      light,
      resolvedColorScheme,
      diffStyle,
      metrics,
      full,
      indicators,
      inlineChanges,
      wrap,
      onLineSelected,
      onGutterUtilityClick,
      onTokenEnter,
      onTokenLeave,
      onTokenClick,
    ],
  );
}

/**
 * The lines of a file's change, with everything written on them. `diff` is what is drawn: the
 * file's own change, or only what changed since you viewed it (`isSince`). `full`: the file's whole
 * text is here, so unchanged lines can be opened.
 */
export function DiffCode({
  file,
  diff,
  isSince,
  isComing,
  full,
  pane: { scroller, containerRef, twoColumns },
}: {
  file: FileDiffMetadata;
  diff: FileDiffMetadata;
  isSince: boolean;
  /** Its lines are still on their way. */
  isComing: boolean;
  full: boolean;
  pane: ReturnType<typeof useCodeScroller>;
}) {
  const suggestions = useService(ISuggestionService);
  const navigation = useService(INavigationService);
  const services = useServices();
  const codeView = useRef<CodeViewHandle<Meta, undefined>>(null);
  const options = useDiffOptions({ full, twoColumns });
  const isColoured = useIsColoured(diff);
  const selected = useSelectedLines(file);
  const suggesting = useSuggestingHere(file);
  const { annotations: all, render } = useAnnotations(file);
  useRevealedCursor(codeView, file);
  usePagedCode(codeView, file.name);
  const authors = useLineMarks(file, scroller, isSince);
  useExpanders(scroller);
  const people = usePickedRuns(authors, diff, isSince);
  const sinceOn = useStore((s) => s.sinceViewed === file.name);
  const hasMinimap = useStore((s) => s.prefs.minimap);
  const isSticky = useStore((s) => s.prefs.stickyScroll);
  const outline = useOutline(file.name, file.prevName);
  const rev = useStore((s) => s.rev);
  const { data: text } = useQuery({ ...fileQuery(rev, file.name, file.prevName), enabled: isSticky });

  // A comment on the whole file is above its first line, which isn't drawn from further down.
  const goneTo = useStore((s) => s.shown);
  useEffect(() => {
    const draft = goneTo && getState().drafts.find((d) => d.id === goneTo.id);
    if (draft && draft.start === 0 && draft.path === file.name) scroller?.scrollTo({ top: 0 });
  }, [goneTo, file.name, scroller]);

  // Stable for CodeView, as Pierre asks of every callback it's handed.
  const renderAnnotation = useStableCallback(
    (annotation: DiffLineAnnotation<Meta> | { lineNumber: number }, _source: unknown, item: { type: string }) =>
      item.type === "diff" ? render(annotation as DiffLineAnnotation<Meta>) : null,
  );
  // Always reject: the review's diff never changes; completeSuggestion keeps the edited lines.
  const onItemEditComplete = useStableCallback((event: unknown) => {
    void suggestions.completeSuggestion(event as FileDiffEditCompleteEvent<unknown, undefined>);
    return "reject" as const;
  });

  // Since you viewed, the old side is your viewed copy, not the base: only new-side notes fit.
  const annotations = useMemo(() => (isSince ? all.filter((a) => a.side === "additions") : all), [all, isSince]);
  const isEditing = !!suggesting && !suggesting.ending;
  const items = useMemo<CodeViewDiffItem<Meta>[]>(
    () => [{ id: file.name, type: "diff", version: nextDiffVersion(), fileDiff: diff, annotations, edit: isEditing }],
    [file, diff, annotations, isEditing],
  );

  return (
    <RightClick
      resolve={(target) => lineMenu(target, services)}
      className={`relative h-full ${hasMinimap ? "pr-3.5" : ""}`}
    >
      {isSticky ? (
        <StickyScope
          // Measured afresh in each layout: the new side starts elsewhere in one column than in two.
          key={options.diffStyle}
          scroller={scroller}
          path={file.name}
          symbols={sinceOn ? null : outline?.new}
          source={text?.new}
          onJump={(sym) => void navigation.revealSymbol(sym, "additions")}
        />
      ) : null}
      {hasMinimap ? (
        <Minimap
          view={codeView}
          scroller={scroller}
          file={diff}
          notes={annotations}
          {...(people !== undefined ? { people } : {})}
        />
      ) : null}
      <BlameCard scroller={scroller} authors={authors} />
      <CodeView<Meta, undefined>
        ref={codeView}
        // Unseen, not hidden: what is written in it keeps the focus it was given.
        className={isColoured ? CODE_SCROLL : `${CODE_SCROLL} opacity-0`}
        containerRef={containerRef}
        items={items}
        options={options}
        renderAnnotation={renderAnnotation}
        selectedLines={selected ? { id: file.name, range: selected } : null}
        onItemEditComplete={onItemEditComplete}
      />
      {isComing ? (
        <output className="coming absolute inset-x-0 top-0 flex items-center gap-2 px-4 py-3 text-body text-ink-3">
          <Spinner />
          Loading {basename(file.name)}
        </output>
      ) : null}
    </RightClick>
  );
}
