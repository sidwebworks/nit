import { useDebouncedValue } from "@tanstack/react-pacer/debouncer";
import { keepPreviousData, useInfiniteQuery } from "@tanstack/react-query";
import { type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { GroupedVirtuoso, type GroupedVirtuosoHandle } from "react-virtuoso";
import { INavigationService } from "~/modules/review/navigation-service";
import { fileIndexOf } from "~/modules/review/patch-files";
import { count } from "~/shared/lib/words";
import { api } from "~/shared/server/api";
import { FIXED } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { getState, type State, setState, useStore } from "~/shared/state/state";
import { Field } from "~/ui/Field";
import { FileRow, MatchedLine } from "~/ui/files";
import { Search } from "~/ui/icons";
import { Tooltip } from "~/ui/Tooltip";
import { type Found, type FoundFile, foundFiles, search as handles } from "../results";

type Results = { files: FoundFile[]; next: string | null; regexError?: string; error?: string };

// Coming back to the screen (Back from a result) shows the same results (kept by Query) at the
// same match: the match is kept here, with the search it belongs to.
const memo = { key: "", active: 0 };

const keyOf = (s: State["search"]) => `${s.regex ? 1 : 0}${s.caseSensitive ? 1 : 0}${s.query}`;

function Toggle({
  on,
  label,
  keys,
  onClick,
  children,
}: {
  on: boolean;
  label: string;
  keys: string;
  onClick: () => void;
  children: string;
}) {
  return (
    <Tooltip label={label} keys={keys}>
      <button
        type="button"
        aria-pressed={on}
        aria-label={label}
        onClick={onClick}
        className={`h-5 min-w-5 rounded-chip px-1 font-mono text-micro ${
          on ? "bg-accent-tint text-accent-ink" : "text-ink-3 hover:bg-hover hover:text-ink"
        }`}
      >
        {children}
      </button>
    </Tooltip>
  );
}

/** The diff's own edge on a line this review added or removed. */
function ChangeEdge({ change }: { change: NonNullable<Found["change"]> }) {
  return (
    <span
      role="img"
      aria-label={change === "added" ? "Added" : "Removed"}
      title={change === "added" ? "Added in this review" : "Removed in this review"}
      className={`absolute inset-y-0.5 left-0 w-0.5 rounded-full ${change === "added" ? "bg-green" : "bg-red"}`}
    />
  );
}

type Term = State["search"];

/**
 * What the search finds, page by page. Live as you type, after a short pause; the toggles wait with
 * it. A newer search wins over a slower older one, and the older results stay on screen until it
 * answers (`isAnswered`: these are this search's own).
 */
function useResults(search: Term) {
  const files = useStore((s) => s.files);
  const rev = useStore((s) => s.rev);
  const [term] = useDebouncedValue(search, { wait: 120 });
  const typed = !!search.query.trim();
  const q = useInfiniteQuery({
    queryKey: ["search", rev, term.query, term.regex, term.caseSensitive],
    // The folder is searched as it is on disk, and what the change removed is only on the base: asked
    // for with the first page, so the list comes in whole.
    queryFn: async ({ pageParam, signal }) => {
      const [found, removed] = await Promise.all([
        api.search(term.query, term.regex, term.caseSensitive, pageParam, signal),
        pageParam ? undefined : api.searchRemoved(term.query, term.regex, term.caseSensitive, signal).catch(() => []),
      ]);
      return removed === undefined ? found : { ...found, removed };
    },
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next ?? undefined,
    enabled: !!term.query.trim(),
    placeholderData: keepPreviousData,
    retry: false,
    ...FIXED,
  });
  const pages = typed ? q.data?.pages : undefined;
  const results = useMemo((): Results | null => {
    // Say so: an empty list would read as "nothing typed yet".
    if (typed && q.error) return { files: [], next: null, error: q.error.message };
    if (!pages) return null;
    const regexError = pages[0]?.regexError;
    return {
      files: foundFiles(pages, files),
      next: pages.at(-1)?.next ?? null,
      ...(regexError !== undefined ? { regexError } : {}),
    };
  }, [typed, q.error, pages, files]);
  const isAnswered = typed && !q.isPlaceholderData && !!q.data;
  const loading = typed && (term !== search || q.isFetching);
  return {
    results,
    typed,
    loading,
    key: keyOf(term),
    isAnswered,
    // Nothing more to wait for: Enter opens a match of this search, not of the one before.
    isSettled: !loading || (isAnswered && term === search),
    more: () => {
      if (q.hasNextPage && !q.isFetchingNextPage) void q.fetchNextPage();
    },
  };
}

/** The match you are at, kept for when you come back; a new search's first answer starts at its first. */
function useActiveMatch(
  key: string,
  isAnswered: boolean,
  count: number,
  list: RefObject<GroupedVirtuosoHandle | null>,
) {
  const [active, setActive] = useState(memo.key === key ? memo.active : 0);
  useEffect(() => {
    if (!isAnswered || memo.key === key) return;
    memo.key = key;
    setActive(0);
    list.current?.scrollToIndex({ index: 0 });
  }, [isAnswered, key, list]);
  useEffect(() => {
    memo.active = active;
  }, [active]);
  const at = useRef(active);
  useLayoutEffect(() => {
    at.current = active;
  }, [active]);
  const move = (by: number) => {
    if (!count) return;
    const next = Math.min(count - 1, Math.max(0, at.current + by));
    at.current = next; // key repeat can outrun renders
    setActive(next);
    list.current?.scrollIntoView({ index: next, behavior: "auto" });
  };
  return { active, setActive, move };
}

/** How far a key moves in the list; 0 for one that doesn't. */
function stepOf(e: React.KeyboardEvent) {
  if (e.key === "ArrowDown" || (e.ctrlKey && e.key === "n")) return 1;
  if (e.key === "ArrowUp" || (e.ctrlKey && e.key === "p")) return -1;
  if (e.key === "PageDown") return 10;
  return e.key === "PageUp" ? -10 : 0;
}

const set = (patch: Partial<Term>) => setState((s) => ({ search: { ...s.search, ...patch } }));

/**
 * Search across the whole repository, beside the code: a row for each match, under its file. A row
 * opens in the middle and the list stays, so you read one match after another. ↑↓ move between
 * them, Enter opens one, Esc gives the keyboard back to the code.
 */
export function SearchList() {
  const navigation = useService(INavigationService);
  const search = useStore((s) => s.search);
  const list = useRef<GroupedVirtuosoHandle>(null);
  const { results, typed, loading, key, isAnswered, isSettled, more } = useResults(search);
  const groups = results?.files ?? [];
  const flat = useMemo(() => (results?.files ?? []).flatMap((g) => g.list), [results]);
  const { active, setActive, move } = useActiveMatch(key, isAnswered, flat.length, list);

  const openAt = ({ path, line, change }: Found) => {
    if (change === "removed") void navigation.goToLine(fileIndexOf(getState().files, path), "deletions", line);
    else navigation.openLocation({ path, line });
    setState({ marking: true });
  };
  const pick = (index: number) => {
    const found = flat[index];
    if (!found) return;
    setActive(index);
    openAt(found);
  };
  // Enter before the answer is in opens its first match once it is, not one of the search before.
  const opensFirst = useRef<string | null>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: once the answer to that Enter is in
  useEffect(() => {
    const asked = opensFirst.current;
    if (asked === null || !isSettled) return;
    opensFirst.current = null;
    if (asked === keyOf(search) && flat[0]) pick(0);
  }, [isSettled]);
  const enter = () => {
    if (!isSettled) opensFirst.current = keyOf(search);
    else if (flat[active]) openAt(flat[active]);
    else return false;
    return true;
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    const isToggle = (e.metaKey || e.ctrlKey) && e.altKey;
    const step = stepOf(e);
    if (step) move(step);
    else if (e.key === "Enter") {
      // On a button or a link, Enter is its own.
      if ((e.target as Element).closest("button, a") || !enter()) return;
    } else if (e.key === "Escape") (document.activeElement as HTMLElement | null)?.blur();
    else if (isToggle && e.code === "KeyR") set({ regex: !search.regex });
    else if (isToggle && e.code === "KeyC") set({ caseSensitive: !search.caseSensitive });
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <section
      aria-label="Search the repository"
      tabIndex={-1}
      onKeyDown={onKeyDown}
      className="flex min-h-0 flex-1 flex-col outline-none"
    >
      <div className="shrink-0 px-2 pt-2">
        <SearchField search={search} />
      </div>
      <p className="flex h-7 shrink-0 items-center px-3 text-caption text-ink-3 tabular-nums" aria-live="polite">
        {typed ? summaryOf(results, flat.length, loading, search.caseSensitive) : "Files as they are on disk"}
      </p>
      {results?.regexError ? (
        <p className="shrink-0 px-3 pb-1.5 text-caption text-orange-ink">
          Not a valid regular expression: searched as plain text.
        </p>
      ) : null}
      {flat.length ? (
        <GroupedVirtuoso
          ref={list}
          tabIndex={-1}
          className="min-h-0 flex-1 scrolls"
          groupCounts={groups.map((g) => g.list.length)}
          endReached={more}
          increaseViewportBy={400}
          groupContent={(gi) => {
            const g = groups[gi];
            if (!g) return null;
            return (
              <div className="bg-canvas">
                <FileRow path={g.path} count={g.list.length} isChanged={g.isChanged} />
              </div>
            );
          }}
          itemContent={(i) => {
            const match = flat[i];
            if (!match) return null;
            return (
              <div className="px-1.5">
                <MatchRow match={match} isActive={i === active} onPick={() => pick(i)} />
              </div>
            );
          }}
        />
      ) : null}
    </section>
  );
}

/** How much it found, that it found nothing, or that it is still looking. */
function summaryOf(results: Results | null, found: number, loading: boolean, caseSensitive: boolean) {
  if (results?.error) return `Search failed: ${results.error}`;
  if (!results || (!found && loading)) return "Searching…";
  if (!found) return `No results${caseSensitive ? " with this case" : ""}`;
  const many = (n: number, one: string, more: string) =>
    `${count(n)}${results.next ? "+" : ""} ${n === 1 ? one : more}`;
  return `${many(found, "result", "results")} in ${many(results.files.length, "file", "files")}`;
}

function SearchField({ search }: { search: Term }) {
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    handles.focus = () => {
      input.current?.focus();
      input.current?.select();
    };
    return () => {
      handles.focus = null;
    };
  }, []);
  return (
    <Field
      ref={input}
      autoFocus
      icon={<Search />}
      value={search.query}
      onChange={(e) => set({ query: e.target.value })}
      onFocus={(e) => e.currentTarget.select()}
      placeholder="Search the repository"
      aria-label="Search text"
      spellCheck={false}
      className="pr-1!"
      trailing={
        <span className="flex shrink-0 items-center gap-0.5">
          <Toggle
            on={search.caseSensitive}
            label="Match case"
            keys="Mod+Alt+c"
            onClick={() => set({ caseSensitive: !search.caseSensitive })}
          >
            Aa
          </Toggle>
          <Toggle
            on={search.regex}
            label="Regular expression"
            keys="Mod+Alt+r"
            onClick={() => set({ regex: !search.regex })}
          >
            .*
          </Toggle>
        </span>
      }
    />
  );
}

function MatchRow({ match: m, isActive, onPick }: { match: Found; isActive: boolean; onPick: () => void }) {
  return (
    <button
      type="button"
      aria-current={isActive || undefined}
      onClick={onPick}
      className="relative flex h-6 w-full items-center gap-2 rounded-chip px-2 text-left text-ink-2 hover:bg-hover aria-current:bg-selected aria-current:text-ink"
    >
      {m.change ? <ChangeEdge change={m.change} /> : null}
      <MatchedLine text={m.text} ranges={m.ranges} />
      <span className="shrink-0 font-mono text-micro text-ink-3 tabular-nums">{m.line}</span>
    </button>
  );
}
