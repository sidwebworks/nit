import type { FileDiffMetadata } from "@pierre/diffs";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type ListRange, Virtuoso, type VirtuosoHandle } from "react-virtuoso";
import { FileCoReview, useFileCoReview } from "~/modules/ai/ui/FileCoReview";
import { changedLines } from "~/modules/review/lines";
import { enclosingSymbolsOf, INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf } from "~/modules/review/review-service";
import { scheduleAtNextFrame } from "~/shared/lib/async";
import { counted } from "~/shared/lib/words";
import type { ImpactSymbol } from "~/shared/server/code";
import type { Side } from "~/shared/server/wire";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { IconButton } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import { Field } from "~/ui/Field";
import { fuzzyMatch, paintMatches } from "~/ui/fuzzy-match";
import { ArrowRight, Copy, Funnel, List, Search } from "~/ui/icons";
import { type MenuItem, RightClick } from "~/ui/Menu";
import { useHeld } from "~/ui/marks";
import { TextSegmented } from "~/ui/Segmented";
import { ILookupService } from "../lookup-service";
import { buildOutline, type Entry, jumpTarget, type Outline, useImpact, useOutline } from "../outline-model";

/**
 * One letter per kind, on a chip of its colour as editors draw symbol icons: legible on the panel
 * in every theme (the colours are the theme service's --symbol-* picks), the name still the focus.
 */
const KIND: Record<string, { letter: string; color: string }> = {
  function: { letter: "ƒ", color: "var(--symbol-function)" },
  method: { letter: "m", color: "var(--symbol-function)" },
  class: { letter: "C", color: "var(--symbol-class)" },
  interface: { letter: "I", color: "var(--symbol-type)" },
  type: { letter: "T", color: "var(--symbol-type)" },
  module: { letter: "M", color: "var(--ink-2)" },
  constant: { letter: "c", color: "var(--symbol-variable)" },
  macro: { letter: "#", color: "var(--ink-2)" },
  enum: { letter: "E", color: "var(--symbol-class)" },
  variable: { letter: "v", color: "var(--symbol-variable)" },
  field: { letter: "f", color: "var(--ink-2)" },
  table: { letter: "T", color: "var(--symbol-class)" },
  view: { letter: "V", color: "var(--symbol-class)" },
  policy: { letter: "P", color: "var(--symbol-type)" },
  trigger: { letter: "!", color: "var(--symbol-function)" },
  index: { letter: "i", color: "var(--ink-2)" },
  rule: { letter: ".", color: "var(--symbol-class)" },
  keyframes: { letter: "K", color: "var(--symbol-function)" },
  suite: { letter: "D", color: "var(--symbol-type)" },
  test: { letter: "t", color: "var(--symbol-variable)" },
};
const kindOf = (k: string) => KIND[k] ?? { letter: k.slice(0, 1), color: "var(--ink-2)" };

/** Right-click on a symbol: go to it, find its references, copy its name. */
function symbolMenu(target: Element, lookups: ILookupService, clipboard: IClipboardService): MenuItem[] | null {
  const row = target.closest<HTMLElement>("[data-symbol]");
  const name = row?.dataset["symbol"];
  if (!row || !name) return null;
  const go = () => row.click();
  return [
    { label: "Go to", icon: <ArrowRight />, run: go },
    {
      label: (
        <>
          Find references to <code className="font-mono text-caption text-ink">{name}</code>
        </>
      ),
      icon: <List />,
      action: "references",
      run: () => {
        go();
        void lookups.lookUp("references", { name });
      },
    },
    null,
    { label: "Copy name", icon: <Copy />, run: () => clipboard.copy(name, "the name") },
  ];
}

type Item = { entry: Entry; side: Side; removed?: boolean } | { heading: string };
/** Drawn at once, before the list has measured what fits: more than a panel's worth. */
const FIRST_ROWS = 50;
const ListPad = () => <div className="h-1" />;

/** How long the last file's outline stays while the next one's is read, before the wait is said. */
const HELD_MS = 200;

/** The outline to show: the file's symbols with what the change did to each, or, for a file opened
 * outside the review, its symbols alone. */
function outlineOf(file: FileDiffMetadata | undefined, outline: Outline | undefined) {
  if (!outline) return null;
  if (!file) return buildOutline(outline.new ?? [], null, [], []);
  const { added, removed: gone } = changedLines(file);
  return buildOutline(outline.new ?? [], file.type === "new" ? [] : outline.old, added, gone);
}

/** The symbol the cursor is in, as the file has it now: on a removed line, the one of that name it became. */
function symbolAt(outline: Outline | undefined, { side, line }: { side: Side; line: number }) {
  if (side === "additions") return enclosingSymbolsOf(outline?.new, line).at(-1);
  const was = enclosingSymbolsOf(outline?.old, line).at(-1);
  const away = (s: { line: number }) => Math.abs(s.line - line);
  return outline?.new?.filter((s) => s.name === was?.name).sort((a, b) => away(a) - away(b))[0];
}

/** What the button that keeps only the changed symbols says: how many there are, or why it does nothing. */
function changedLabel(view: ReturnType<typeof outlineOf>) {
  if (!view) return "Only changed symbols";
  const { changedCount: changed, all } = view;
  if (!changed) return "No symbols changed in this file";
  if (changed === all.length) return "Every symbol in this file changed";
  return `Only changed symbols: ${changed} of ${all.length}`;
}

/**
 * The outline of the file you are on, or of the one open outside the review. Changing files, the
 * last one's stays a moment (`isHeld`), so the panel doesn't blink.
 */
function useShownOutline() {
  const browse = useStore((s) => s.browse);
  // A file opened outside the review has symbols but no changes.
  const openFile = useStore((s) => (s.browse ? undefined : currentFileOf(s)));
  const openPath = browse?.path ?? openFile?.name;
  // A file opened outside the review has no diff to match, so no old side.
  const read = useOutline(openPath, openFile?.prevName, !browse);
  const loaded = read ? { path: openPath, file: openFile, outline: read } : null;
  const held = useHeld(loaded, HELD_MS);
  const isHeld = held !== loaded;
  const { path, file, outline } = held ?? { path: openPath, file: openFile, outline: undefined };
  const reviewCursor = useStore((s) => s.cursor);
  const cursor = browse?.line ? { side: "additions" as const, line: browse.line } : reviewCursor;
  return { path, file, outline, isHeld, here: isHeld || !cursor ? undefined : symbolAt(outline, cursor) };
}

type View = ReturnType<typeof outlineOf>;

/**
 * The rows of an outline: its symbols (`onlyChanged`: the changed ones), then the removed. A filter
 * flattens the tree and ranks by fzf; the matched letters are painted, not wrapped.
 */
function rowsOf(view: View, onlyChanged: boolean, filter: string) {
  const shown = view ? (onlyChanged ? view.all.filter((e) => e.status) : view.all) : [];
  const found = filter ? fuzzyMatch(shown, filter, (e) => e.name) : null;
  const gone = filter ? fuzzyMatch(view?.removed ?? [], filter, (e) => e.name) : null;
  const rows = found ? found.map((r) => ({ ...r.item, depth: 0 })) : shown;
  const removed = gone ? gone.map((r) => r.item) : (view?.removed ?? []);
  const items: Item[] = [
    ...rows.map((entry) => ({ entry, side: "additions" as const })),
    ...(removed.length ? [{ heading: "Removed" }] : []),
    ...removed.map((s) => ({ entry: { ...s, depth: 0, status: null }, side: "deletions" as const, removed: true })),
  ];
  const marks = new Map([...(found ?? []), ...(gone ?? [])].map((r) => [`${r.item.line}:${r.item.name}`, r.positions]));
  return { rows, items, marks };
}

const isSame = (a: { line: number; name: string } | undefined, b: Entry) =>
  a === b || (a?.line === b.line && a.name === b.name);

/** Beside the code: the symbols of the file, and what the last co-review said of it once there is one. */
export function OutlinePanel() {
  // Once the change has a co-review, what it said of the file you are on has a tab beside the outline.
  const reviewed = useStore((s) => !!s.data?.coreview && !s.browse);
  const coReview = useFileCoReview(useStore((s) => (s.browse ? undefined : currentFileOf(s)?.name)));
  const [tab, setTab] = useState<"outline" | "coreview">("outline");
  // Kept while you read the other tab. A review reads its changes first; a file with none (or one
  // opened outside the review) lists all.
  const [changedFirst, setChangedFirst] = useState(true);
  const [filter, setFilter] = useState("");
  return (
    <section aria-label="Outline" className="flex min-h-0 flex-1 flex-col">
      {reviewed ? (
        <div className="shrink-0 px-2 pt-2">
          <TextSegmented
            label="What is shown of this file"
            value={tab}
            onChange={setTab}
            options={[
              { value: "outline", label: "Symbols" },
              {
                value: "coreview",
                label: (
                  <>
                    Co-review
                    {coReview?.waiting.length ? (
                      <span className="ml-1 text-ink-3 tabular-nums">{coReview.waiting.length}</span>
                    ) : null}
                  </>
                ),
              },
            ]}
          />
        </div>
      ) : null}
      {!reviewed || tab === "outline" ? (
        <Symbols filter={filter} onFilter={setFilter} changedFirst={changedFirst} onChangedFirst={setChangedFirst} />
      ) : coReview ? (
        <FileCoReview said={coReview} />
      ) : (
        <EmptyLine className="flex-1 px-3">The co-review said nothing about this file.</EmptyLine>
      )}
    </section>
  );
}

function Symbols({
  filter,
  onFilter,
  changedFirst,
  onChangedFirst,
}: {
  filter: string;
  onFilter: (filter: string) => void;
  changedFirst: boolean;
  onChangedFirst: (isOn: boolean) => void;
}) {
  const lookups = useService(ILookupService);
  const clipboard = useService(IClipboardService);
  const { path, file, outline, isHeld, here } = useShownOutline();
  // Named here for the compiler, which would work it out again with `here`, on each cursor move.
  const view = useMemo(() => outlineOf(file, outline), [file, outline]);
  const onlyChanged = changedFirst && !!view?.changedCount;
  // Read, and there is nothing in it to list or filter.
  const isEmpty = !!outline && !view?.all.length && !view?.removed.length;
  const wanted = filter.trim();
  const { rows, items, marks } = useMemo(() => rowsOf(view, onlyChanged, wanted), [view, onlyChanged, wanted]);
  return (
    <>
      <div className={`flex shrink-0 items-center gap-1 px-2 pt-2 pb-1.5 ${isEmpty ? "hidden" : ""}`}>
        <SymbolFilter value={filter} onChange={onFilter} first={rows[0]} onlyChanged={onlyChanged} />
        <OnlyChanged view={view} isOn={changedFirst} onChange={onChangedFirst} />
      </div>
      <RightClick
        resolve={(target) => symbolMenu(target, lookups, clipboard)}
        className={`flex min-h-0 flex-1 flex-col ${isHeld ? "pointer-events-none" : ""}`}
      >
        <div className="relative shrink-0 px-1.5 empty:hidden">
          <NoSymbols
            outline={outline}
            isEmpty={isEmpty}
            hasRows={rows.length > 0}
            filter={filter.trim()}
            onlyChanged={onlyChanged}
          />
        </div>
        <SymbolList
          path={path}
          items={items}
          marks={marks}
          here={here}
          hereIndex={here ? rows.findIndex((e) => isSame(here, e)) : -1}
          onlyChanged={onlyChanged}
          impactOf={file?.name}
        />
      </RightClick>
    </>
  );
}

/** Enter goes to the first symbol it finds. */
function SymbolFilter({
  value,
  onChange,
  first,
  onlyChanged,
}: {
  value: string;
  onChange: (filter: string) => void;
  first: Entry | undefined;
  onlyChanged: boolean;
}) {
  const navigation = useService(INavigationService);
  return (
    <Field
      className="min-w-0 flex-1"
      icon={<Search />}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && first) {
          const target = jumpTarget(first, "additions", onlyChanged);
          void navigation.revealSymbol(first, target.side, target.line);
        } else if (e.key === "Escape" && value) onChange("");
        else if (e.key === "Escape") e.currentTarget.blur();
        else return;
        e.preventDefault();
        e.stopPropagation();
      }}
      placeholder="Filter symbols"
      aria-label="Filter symbols"
      spellCheck={false}
    />
  );
}

function OnlyChanged({ view, isOn, onChange }: { view: View; isOn: boolean; onChange: (isOn: boolean) => void }) {
  const isChoice = !!view && view.changedCount > 0 && view.changedCount < view.all.length;
  return (
    <IconButton
      size="sm"
      label={changedLabel(view)}
      // Off where it would change nothing, and says so: none of the symbols changed, or all did.
      disabled={!!view && !isChoice}
      explained
      aria-pressed={isOn && (!view || isChoice)}
      className="aria-pressed:text-accent-ink"
      onClick={() => onChange(!isOn)}
    >
      <Funnel />
    </IconButton>
  );
}

/** Why the list has no rows, or that they are on their way. */
function NoSymbols({
  outline,
  isEmpty,
  hasRows,
  filter,
  onlyChanged,
}: {
  outline: Outline | undefined;
  isEmpty: boolean;
  hasRows: boolean;
  filter: string;
  onlyChanged: boolean;
}) {
  if (!outline)
    return (
      // Over the list, not in it: the symbols then come in where they stay.
      <div className="coming absolute inset-x-1.5 top-0">
        <EmptyLine>Reading symbols…</EmptyLine>
      </div>
    );
  if (isEmpty)
    return (
      <EmptyLine>{outline.new || outline.old ? "No symbols in this file." : "No outline for this file."}</EmptyLine>
    );
  if (hasRows) return null;
  if (filter) return <EmptyLine>No symbol matches “{filter}”.</EmptyLine>;
  return onlyChanged ? <EmptyLine>No symbols changed in this file.</EmptyLine> : null;
}

/** One virtualized list: a file can have thousands of symbols, and only the visible rows are drawn. */
function SymbolList({
  path,
  items,
  marks,
  here,
  hereIndex,
  onlyChanged,
  impactOf,
}: {
  path: string | undefined;
  items: Item[];
  marks: ReturnType<typeof rowsOf>["marks"];
  /** The symbol the cursor is in, and its row, or -1. */
  here: { line: number; name: string } | undefined;
  hereIndex: number;
  onlyChanged: boolean;
  impactOf: string | undefined;
}) {
  // What outside this change still uses each declaration the change touches.
  const impact = useImpact(impactOf);
  const scroller = useRef<HTMLElement | null>(null);
  const list = useRef<VirtuosoHandle>(null);
  const visible = useRef<ListRange>({ startIndex: 0, endIndex: 0 });
  // Matched letters are painted with CSS highlights; rows mount as they scroll in, so repaint then too.
  const paint = () => paintMatches("nit-outline", scroller.current, marks);
  useEffect(() => paintMatches("nit-outline", scroller.current, marks), [marks]);
  useEffect(() => () => void CSS.highlights?.delete("nit-outline"), []);
  // Another file's symbols: from the one the cursor is in, or the top, before they are painted.
  // biome-ignore lint/correctness/useExhaustiveDependencies: where the list opens, once for each file
  useLayoutEffect(() => {
    list.current?.scrollToIndex(hereIndex >= 0 ? { index: hereIndex, align: "center" } : 0);
  }, [path]);
  // Follow the cursor: the symbol it's in stays in view as you move through the code.
  useEffect(() => {
    if (hereIndex < 0) return;
    // A frame later: when the outline has just arrived, the list takes its new rows first.
    const scrolling = scheduleAtNextFrame(() => {
      const { startIndex, endIndex } = visible.current;
      if (hereIndex < startIndex || hereIndex > endIndex)
        list.current?.scrollToIndex({ index: hereIndex, align: "center" });
    });
    return () => scrolling.dispose();
  }, [hereIndex]);
  return (
    <Virtuoso
      // One list for every file, kept when it has no rows: mounted anew, it draws nothing on its first frame.
      initialTopMostItemIndex={hereIndex >= 0 ? { index: hereIndex, align: "center" } : 0}
      initialItemCount={Math.min(items.length, FIRST_ROWS)}
      ref={list}
      // Its rows take the keyboard, not the list around them.
      tabIndex={-1}
      className="min-h-0 flex-1 scrolls"
      scrollerRef={(el) => {
        scroller.current = el instanceof HTMLElement ? el : null;
      }}
      data={items}
      computeItemKey={(_, item) =>
        "heading" in item ? `h:${item.heading}` : `${item.side}:${item.entry.line}:${item.entry.name}`
      }
      increaseViewportBy={280}
      rangeChanged={(r) => {
        visible.current = r;
      }}
      itemsRendered={paint}
      components={{ Header: ListPad, Footer: ListPad }}
      itemContent={(_, item) =>
        "heading" in item ? (
          <div className="px-3 pt-3 pb-1 text-caption font-medium text-ink-3">{item.heading}</div>
        ) : (
          <SymbolRow
            entry={item.entry}
            active={!item.removed && isSame(here, item.entry)}
            removed={item.removed}
            side={item.side}
            changedView={!item.removed && onlyChanged}
            impact={impact?.get(item.entry.name)}
          />
        )
      }
    />
  );
}

/** Where a declaration is still used that this change doesn't touch, in words. */
function usedBy(used: ImpactSymbol, removed: boolean) {
  const lines = `${counted(used.uses, "line")}`;
  const files = `${counted(used.files, "file")}`;
  const how = used.ambiguous ? " (by name)" : used.byString ? " (where SQL or a string names it)" : "";
  return `${removed ? "still used" : "used"} on ${lines} in ${files} this change doesn't touch${how}`;
}

function SymbolRow({
  entry,
  active = false,
  removed = false,
  side,
  changedView = false,
  impact,
}: {
  entry: Entry;
  active?: boolean | undefined;
  removed?: boolean | undefined;
  side: Side;
  changedView?: boolean | undefined;
  impact?: ImpactSymbol | undefined;
}) {
  const navigation = useService(INavigationService);
  const k = kindOf(entry.kind);
  // Only for the row the count is about: a removed declaration's uses are what it breaks.
  const used = impact && impact.removed === removed ? impact : undefined;
  return (
    <button
      type="button"
      onClick={() => {
        const target = jumpTarget(entry, side, changedView);
        void navigation.revealSymbol(entry, target.side, target.line);
      }}
      data-symbol={entry.name}
      aria-current={active || undefined}
      title={`${entry.kind} ${entry.name}, lines ${entry.line}–${entry.endLine}${used ? `, ${usedBy(used, removed)}` : ""}`}
      className="relative flex h-6 w-full min-w-0 items-center gap-1.5 pr-3 text-left hover:bg-hover aria-current:bg-open-row"
      style={{ paddingLeft: 12 + Math.min(entry.depth, 6) * 12 }}
    >
      {/* The change bar an editor draws beside its lines. */}
      {entry.status ? (
        <span
          className={`absolute inset-y-0 left-0 w-0.5 ${entry.status === "added" ? "bg-green" : "bg-orange"}`}
          title={entry.status === "added" ? "Added in this diff" : "Changed in this diff"}
        />
      ) : null}
      {/* A removed symbol keeps its kind's letter and colour: its struck-through name says the rest. */}
      <span
        aria-hidden
        className="flex size-4 shrink-0 items-center justify-center font-mono text-caption font-medium"
        style={{ color: k.color }}
      >
        {k.letter}
      </span>
      <span
        className={`min-w-0 flex-1 truncate text-body ${removed ? "text-ink-3 line-through decoration-red/60" : active ? "text-ink" : "text-ink-2"}`}
      >
        <span data-hl={`${entry.line}:${entry.name}`}>{entry.name}</span>
        {entry.renamedFrom ? <RenamedFrom name={entry.renamedFrom} /> : null}
      </span>
      {used ? <Uses n={used.uses} removed={removed} /> : null}
    </button>
  );
}

const RenamedFrom = ({ name }: { name: string }) => (
  <span className="ml-1.5 text-caption text-ink-3" title={`Renamed from ${name}`}>
    <span aria-hidden>← </span>
    <span className="sr-only">renamed from </span>
    {name}
  </span>
);

/** How many lines outside this change still use it. */
const Uses = ({ n, removed }: { n: number; removed: boolean }) => (
  <span className={`shrink-0 font-mono text-micro leading-none tabular-nums ${removed ? "text-orange" : "text-ink-3"}`}>
    <span aria-hidden>↗</span>
    {n}
    <span className="sr-only"> uses outside this change</span>
  </span>
);
