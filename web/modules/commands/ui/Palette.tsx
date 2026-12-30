import { Dialog } from "@base-ui/react/dialog";
import { memo, type ReactNode, type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { baseLabel } from "~/modules/review/base";
import { IBaseService } from "~/modules/review/base-service";
import { basename, roundFrom } from "~/shared/lib/words";
import { useEvent, useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { EmptyList } from "~/ui/EmptyState";
import { useFocusBefore } from "~/ui/focus";
import { paintMatches } from "~/ui/fuzzy-match";
import { Code, CodeBracketsSquare, GitCompare, KeyCommand, NumberedListLeft, Page, Search } from "~/ui/icons";
import { Spinner } from "~/ui/marks";
import { Kbd } from "~/ui/Tooltip";
import { findItems, type Item, type Mode, type Opened, parse, remember, usePaletteSources } from "./palette-items";

/** Where a line of code is, from its hint: "path:line". */
function placeOf(it: Item) {
  const hint = it.hint ?? "";
  const cut = hint.lastIndexOf(":");
  return { path: hint.slice(0, cut), line: hint.slice(cut + 1) };
}

const isSameFile = (a: Item, b: Item | undefined) =>
  !!b?.code && a.group === b.group && placeOf(a).path === placeOf(b).path;

/** The file the lines under it are in, said once for all of them. */
function FileName({ path }: { path: string }) {
  const name = basename(path);
  return (
    <div className="flex h-7 items-center gap-1.5 px-2.5 text-caption">
      <span className="shrink-0 font-medium text-ink-2">{name}</span>
      <span className="min-w-0 truncate text-ink-3">{path.slice(0, -name.length - 1)}</span>
    </div>
  );
}

/**
 * One row of the list. An arrow key or the pointer changes two of what can be 500, so a row is
 * drawn again only when something about it changed.
 */
const PaletteRow = memo(function PaletteRow({
  it,
  index,
  isActive,
  isAsking,
  onPoint,
  onRun,
}: {
  it: Item;
  index: number;
  isActive: boolean;
  /** It shows its question (`Item.confirm`) in place of its name. */
  isAsking: boolean;
  onPoint: (index: number) => void;
  onRun: (it: Item) => void;
}) {
  return (
    // biome-ignore lint/a11y/useKeyWithClickEvents: the combobox input owns the keyboard (arrows + Enter)
    <div
      id={`palette-${index}`}
      role="option"
      tabIndex={-1}
      aria-selected={isActive}
      onMouseMove={isActive ? undefined : () => onPoint(index)}
      onClick={() => onRun(it)}
      className={`group flex cursor-default items-center gap-2 px-3 aria-selected:bg-open-row ${it.code ? "h-6" : "h-7"}`}
    >
      {it.code ? (
        <span className="w-9 shrink-0 text-right font-mono text-caption text-ink-3 tabular-nums">
          {placeOf(it).line}
        </span>
      ) : (
        <span className="flex size-4 shrink-0 items-center justify-center text-ink-3 group-aria-selected:text-ink">
          {it.icon}
        </span>
      )}
      {isAsking ? (
        <span className="shrink-0 truncate font-medium text-red-ink">{it.confirm}</span>
      ) : it.code ? (
        <span className="min-w-0 flex-1 truncate font-mono text-caption text-ink-2 group-aria-selected:text-ink">
          <span data-hl={`${it.id}|l`}>{it.label}</span>
        </span>
      ) : (
        <span className="shrink-0 truncate text-ink-2 group-aria-selected:text-ink">
          <span data-hl={`${it.id}|l`}>{it.label}</span>
        </span>
      )}
      {it.hint && !it.code ? (
        <span className="min-w-0 truncate text-caption text-ink-3">
          <span data-hl={`${it.id}|h`}>{it.hint}</span>
        </span>
      ) : null}
      <span className="ml-auto flex shrink-0 items-center gap-1">
        {it.meta}
        {it.keys?.map((k) => (
          <Kbd key={k} k={k} quiet />
        ))}
      </span>
    </div>
  );
});

export function Palette() {
  const mode = useStore((s) => s.palette);
  if (!mode) return null;
  return <PaletteWindow mode={mode} />;
}

/**
 * What the search row says once a prefix (or ⌘P) narrows the palette: the mode's name in a chip,
 * its icon in place of the magnifier, and what to type. The prefix lights up in the footer too.
 */
const MODES: Partial<Record<Mode, { name: string; icon: ReactNode; placeholder: string; prefix?: string }>> = {
  files: { name: "Files", icon: <Page />, placeholder: "Go to file… (name:120 for a line)" },
  commands: { name: "Commands", icon: <KeyCommand />, placeholder: "Run a command…", prefix: ">" },
  symbols: { name: "Symbols", icon: <CodeBracketsSquare />, placeholder: "A name in this file…", prefix: "@" },
  repo: { name: "Definitions", icon: <Code />, placeholder: "A name's exact spelling…", prefix: "#" },
  line: { name: "Go to line", icon: <NumberedListLeft />, placeholder: "A line number…", prefix: ":" },
  bases: { name: "Base", icon: <GitCompare />, placeholder: "A branch or commit…" },
};
/** The groups plain typing lists under their names, after what matched by name. */
const HEADED = new Set(["Repository", "Definitions", "In the code", "Removed by this change", "Search"]);
/** A group's name without what it says of where it looked: "In the code · main, as on disk". */
const groupName = (group: string) => group.split(" · ")[0] ?? group;

/** `hold` keeps the list's height through the change it is called before, while answers are on their way. */
function useHeldHeight(list: RefObject<HTMLElement | null>, isComing: boolean) {
  const settled = useRef(0);
  // As tall as it was until this text's answers are in: it would shrink to the first few rows and
  // grow again a moment later.
  useLayoutEffect(() => {
    list.current?.style.setProperty("min-height", isComing ? `${settled.current}px` : "");
  }, [isComing, list]);
  return () => {
    if (!isComing) settled.current = list.current?.offsetHeight ?? 0;
  };
}

/** Rows that aren't worth a place under Recent: they are of one file, line or search. */
const isPassing = (id: string) => /^(sym|line|def|code|base):/.test(id) || id === "search-repo";

const DIALOG_NAMES: Partial<Record<Mode, string>> = { files: "Go to file", bases: "Change base" };

function PaletteWindow({ mode: opened }: { mode: Opened }) {
  const [query, setQuery] = useState(opened === "symbols" ? "@" : opened === "line" ? ":" : "");
  const { mode, needle } = parse(query, opened);
  const [active, setActive] = useState(0);
  // The row asking its question (`Item.confirm`); moving off it or typing takes the question back.
  const [asking, setAsking] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  // A base picked here is being changed to: no second pick is offered until the page leaves.
  const baseService = useService(IBaseService);
  const changingTo = useEvent(baseService.onDidChangeChanging, () =>
    opened === "bases" ? baseService.changingTo : null,
  );

  const { sources, isComing, isLooking, basesError } = usePaletteSources(query, opened);
  const listRef = useRef<HTMLDivElement>(null);
  const result = useMemo(() => findItems(query, sources, false), [query, sources]);
  const items = result.list;
  useLayoutEffect(() => paintMatches("nit-palette", listRef.current, result.marks), [result]);
  useEffect(() => () => void CSS.highlights?.delete("nit-palette"), []);
  const hold = useHeldHeight(listRef, isComing);

  // Dismissed (Esc, a click outside), the focus goes back where it was; a row that ran leaves it
  // where its command puts it.
  const before = useFocusBefore();
  const dismissed = useRef(false);
  const close = () => setState({ palette: null });
  const run = (it: Item | undefined) => {
    if (!it || changingTo) return;
    if (it.confirm && asking !== it.id) return setAsking(it.id);
    if (!it.keepsOpen) close();
    const id = it.remember ?? it.id;
    if (!isPassing(id)) remember(sources.kept, id);
    it.run();
  };
  // Enter goes by the text in the box, not a list drawn for earlier text or from an older answer:
  // the row you're on if this text still finds it, else what it finds first.
  const enter = () => {
    const now = findItems(query, sources, true).list;
    run(now.find((it) => it.id === items[active]?.id) ?? now[0]);
  };
  const point = (index: number) => {
    setActive(index);
    setAsking(null);
  };
  const move = (d: number) => {
    if (!items.length) return;
    const next = roundFrom(items.length, active, d);
    point(next);
    document.getElementById(`palette-${next}`)?.scrollIntoView({ block: "nearest" });
  };

  return (
    <Dialog.Root
      open
      // The page itself never scrolls: locking it would only lay the whole review out again.
      modal="trap-focus"
      onOpenChange={(open, details) => {
        if (open) return;
        // Esc on a row asking its question takes the question back; the palette stays.
        if (asking && details.reason === "escape-key") {
          details.cancel();
          return setAsking(null);
        }
        dismissed.current = true;
        close();
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50" />
        <Dialog.Popup
          data-modal
          aria-label={DIALOG_NAMES[mode] ?? "Command palette"}
          initialFocus={inputRef}
          finalFocus={() => (dismissed.current && before ? before : false)}
          className="fixed top-11 inset-x-0 mx-auto z-50 flex max-h-[min(520px,70vh)] w-[600px] max-w-[calc(100vw-32px)] flex-col overflow-hidden rounded-window bg-overlay shadow-modal outline-none"
        >
          <SearchRow
            ref={inputRef}
            mode={mode}
            query={query}
            activeId={items[active] && !changingTo ? `palette-${active}` : undefined}
            onType={(text) => {
              hold();
              setQuery(text);
              point(0);
            }}
            onMove={move}
            onEnter={enter}
          />
          <div id="palette-list" ref={listRef} role="listbox" tabIndex={-1} className="min-h-0 flex-1 scrolls py-1">
            {changingTo ? (
              <output className="flex items-center justify-center gap-2 px-4 py-10 text-ink-2">
                <Spinner />
                Changing the base to {baseLabel(changingTo)}…
              </output>
            ) : items.length ? (
              items.map((it, i) => (
                <div key={it.id}>
                  <Headings it={it} before={items[i - 1]} isGrouped={!needle || GROUPED.has(mode)} />
                  <PaletteRow
                    it={it}
                    index={i}
                    isActive={i === active}
                    isAsking={asking === it.id}
                    onPoint={point}
                    onRun={run}
                  />
                </div>
              ))
            ) : (
              <NoRows mode={mode} query={query} isLooking={isLooking} error={basesError} />
            )}
          </div>
          <Footer mode={mode} isBases={opened === "bases"} />
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function SearchRow({
  ref,
  mode,
  query,
  activeId,
  onType,
  onMove,
  onEnter,
}: {
  ref: RefObject<HTMLInputElement | null>;
  mode: Mode;
  query: string;
  activeId: string | undefined;
  onType: (text: string) => void;
  onMove: (by: number) => void;
  onEnter: () => void;
}) {
  const said = MODES[mode];
  return (
    <div className="flex h-10 shrink-0 items-center gap-2 px-3 shadow-hairline-b">
      {/* The mode the query is in, as soon as its first character says so. */}
      <span className="flex size-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-4">
        {said?.icon ?? <Search />}
      </span>
      {said ? <span className="shrink-0 text-body text-ink-3">{said.name}</span> : null}
      <input
        ref={ref}
        // Focus in the same frame the palette opens, so keys typed right after ⌘K land here
        // (the dialog's own initial focus can arrive a few hundred ms later).
        // biome-ignore lint/a11y/noAutofocus: the palette exists to type into
        autoFocus
        role="combobox"
        aria-expanded
        aria-controls="palette-list"
        aria-activedescendant={activeId}
        value={query}
        onChange={(e) => onType(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "n")) onMove(1);
          else if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "p")) onMove(-1);
          else if (e.key === "Enter") onEnter();
          else return;
          e.preventDefault();
        }}
        placeholder={said?.placeholder ?? "Search files and commands…"}
        className="h-full min-w-0 flex-1 bg-transparent text-reading text-ink outline-none placeholder:text-ink-3"
      />
      <Kbd k="Esc" quiet />
    </div>
  );
}

/** The modes whose groups are headed while you type too; other results are one ranked list. */
const GROUPED = new Set<Mode>(["symbols", "repo", "line"]);

/** What stands over a row: its group's name where the group starts, and the file its line of code is in. */
function Headings({ it, before, isGrouped }: { it: Item; before: Item | undefined; isGrouped: boolean }) {
  const isFirst = before?.group !== it.group && (isGrouped || HEADED.has(groupName(it.group)));
  return (
    <>
      {isFirst ? (
        <div
          className={`flex h-6 items-center px-3 text-caption text-ink-3 ${before ? "mt-1 border-t border-line-soft pt-1" : ""}`}
        >
          {it.group}
        </div>
      ) : null}
      {it.code && !isSameFile(it, before) ? <FileName path={placeOf(it).path} /> : null}
    </>
  );
}

const NO_ROWS: Partial<Record<Mode, string>> = {
  bases: "",
  repo: "# finds definitions by their exact name.",
  line: "Type a line number after the colon.",
};

function NoRows({
  mode,
  query,
  isLooking,
  error,
}: {
  mode: Mode;
  query: string;
  isLooking: boolean;
  error: Error | null;
}) {
  if (error) return <EmptyList title="nit couldn't read the branches">{error.message}</EmptyList>;
  return (
    <EmptyList title={isLooking ? "Looking…" : `No results for “${query}”`}>
      {NO_ROWS[mode] ?? "Try part of a file name or a command."}
    </EmptyList>
  );
}

/** The prefixes, as the footer teaches them. */
const PREFIXED = [
  { mode: "commands", does: "commands" },
  { mode: "symbols", does: "symbols" },
  { mode: "repo", does: "definitions" },
  { mode: "line", does: "line" },
] as const;

function Footer({ mode, isBases }: { mode: Mode; isBases: boolean }) {
  return (
    <div className="flex h-7 shrink-0 items-center gap-4 px-3 text-caption text-ink-3 shadow-hairline-t">
      <span className="flex items-center gap-1.5">
        <Kbd k="ArrowUp" quiet />
        <Kbd k="ArrowDown" quiet /> Move
      </span>
      <span className="flex items-center gap-1.5">
        <Kbd k="Enter" quiet /> {isBases ? "Compare" : "Open"}
      </span>
      <span className="ml-auto flex items-center gap-1">
        {(isBases ? [] : PREFIXED).map((p) => (
          <span
            key={p.mode}
            data-on={mode === p.mode || undefined}
            className="flex items-center gap-1 px-1.5 data-on:text-ink"
          >
            <b className="font-mono font-medium text-ink-2">{MODES[p.mode]?.prefix}</b>
            {p.does}
          </span>
        ))}
      </span>
    </div>
  );
}
