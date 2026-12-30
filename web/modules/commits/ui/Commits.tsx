import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { useOpenCommit } from "~/modules/launchpad/open-other";
import { baseName } from "~/modules/review/base";
import { isoOf, shortWhen } from "~/shared/lib/date";
import { counted, shortSha } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { commitPatchQuery, commitSizesQuery, commitsQuery } from "~/shared/server/query";
import type { CommitSize } from "~/shared/server/repo";
import type { SizedCommit } from "~/shared/server/types";
import { setState, useStore } from "~/shared/state/state";
import { EmptyLine } from "~/ui/EmptyState";
import { Spinner, useHeld } from "~/ui/marks";
import { commitGraph, type GraphRow } from "../commit-graph";
import { ChangeSize, CommitDetail } from "./CommitDetail";
import { GraphBase, GraphCell, RefLabels } from "./GraphCell";

/** A commit listed after the sizes were read: they are on their way. */
const UNSIZED: CommitSize = { add: 0, del: 0, files: [] };

/** How long the commit read before stays while the one picked comes in. */
const HELD_MS = 200;

/**
 * The commits this review is made of, as a graph from the newest down to the base they start
 * from: the branch's own line, and beside it what was merged into it. The one you pick is read on
 * the right. Without room for that, a click opens it.
 */
export function Commits() {
  const rev = useStore((s) => s.rev);
  const base = baseName(useStore((s) => s.data?.base ?? ""));
  const picked = useStore((s) => s.pickedCommit);
  const listed = useQuery(commitsQuery(rev));
  const sizes = useQuery(commitSizesQuery(rev));
  // Drawn with what each changed, so no row fills in after it shows.
  const data = sizes.data && listed.data;
  const error = listed.error ?? sizes.error;
  const { opening, open } = useOpenCommit();
  const list = useRef<HTMLDivElement>(null);
  const detail = useRef<HTMLElement>(null);
  const commits: SizedCommit[] = data?.commits.map((c) => ({ ...UNSIZED, ...c, ...sizes.data?.[c.sha] })) ?? [];
  const most = Math.max(1, ...commits.map((c) => c.add + c.del));
  const graph = commitGraph(commits);
  const hasAuthors = new Set(commits.map((c) => c.author)).size > 1;
  const current = commits.find((c) => c.sha === picked) ?? commits[0];
  // The last one read stays until the one you picked can be drawn with its files: they come in as one.
  const patch = useQuery({ ...commitPatchQuery(current?.sha ?? ""), enabled: !!current });
  // Its id is held, not the commit: that is a new object each time the list is put together.
  const shown = current?.sha;
  const held = useHeld(patch.isPending ? null : (shown ?? null), HELD_MS);
  const read = commits.find((c) => c.sha === held) ?? current;

  // Picked from elsewhere (a line's history, a parent), its row can be out of sight.
  useEffect(() => {
    if (shown) list.current?.querySelector(`[data-commit="${shown}"]`)?.scrollIntoView({ block: "nearest" });
  }, [shown]);

  const pick = (sha: string) => {
    if (detail.current?.offsetParent) setState({ pickedCommit: sha });
    else void open(sha);
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    const by = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    const rows = [...(list.current?.querySelectorAll<HTMLElement>("[data-commit]") ?? [])];
    const from = rows.indexOf(document.activeElement as HTMLElement);
    const next = commits[from + by];
    if (!by || from === -1 || !next) return;
    e.preventDefault();
    e.stopPropagation();
    rows[from + by]?.focus();
    setState({ pickedCommit: next.sha });
  };

  if (!data)
    return (
      <section aria-label="Commits" className="min-w-0 flex-1 bg-page">
        <EmptyLine>
          <span className="coming">
            {error ? `nit couldn't read the commits: ${reasonOf(error)}` : "Reading commits…"}
          </span>
        </EmptyLine>
      </section>
    );
  return (
    <section aria-label="Commits" className="@container/page isolate flex min-w-0 flex-1 bg-page">
      <div className="@container/list flex min-w-0 flex-1 flex-col">
        <header className="flex h-9 shrink-0 items-center gap-2 px-3 text-body shadow-hairline-b">
          <h1 className="shrink-0 font-medium text-ink">
            {data.own ? `${counted(commits.length, "commit")}` : "Latest commits"}
          </h1>
          <span className="truncate text-caption text-ink-3">
            {data.own ? `not on ${base} yet` : `nothing here that isn't on ${base}`}
          </span>
        </header>
        {/* biome-ignore lint/a11y/noStaticElementInteractions: the arrow keys of the rows in it */}
        <div ref={list} onKeyDown={onKeyDown} className="min-h-0 flex-1 scrolls">
          <ul className="pt-1 pb-12">
            {commits.map((c, i) => {
              const row = graph.rows[i];
              if (!row) return null;
              return (
                <Row
                  key={c.sha}
                  commit={c}
                  graph={row}
                  lanes={graph.lanes}
                  most={most}
                  hasAuthor={hasAuthors}
                  isPicked={c === current}
                  isOpening={opening === c.sha}
                  onPick={() => pick(c.sha)}
                  onOpen={() => void open(c.sha)}
                />
              );
            })}
            {data.own ? (
              <li className="flex h-7 items-center gap-2 px-3 text-body text-ink-3">
                <GraphBase open={graph.open} lanes={graph.lanes} />
                <span>
                  Starts from <span className="font-mono text-caption text-ink-2">{base}</span>
                </span>
              </li>
            ) : null}
          </ul>
        </div>
      </div>
      {read ? (
        <aside
          ref={detail}
          aria-label={`Commit ${shortSha(read.sha)}`}
          className="relative flex w-1/2 max-w-[760px] shrink-0 flex-col shadow-hairline-l @max-3xl/page:hidden"
        >
          <CommitDetail
            key={read.sha}
            commit={read}
            commits={commits}
            isOpening={opening === read.sha}
            onOpen={() => void open(read.sha)}
          />
        </aside>
      ) : null}
    </section>
  );
}

function Row({
  commit,
  graph,
  lanes,
  most,
  hasAuthor,
  isPicked,
  isOpening,
  onPick,
  onOpen,
}: {
  commit: SizedCommit;
  graph: GraphRow;
  lanes: number;
  most: number;
  /** One person's commits don't say whose they are on every row. */
  hasAuthor: boolean;
  isPicked: boolean;
  isOpening: boolean;
  onPick: () => void;
  onOpen: () => void;
}) {
  const isMerge = commit.parents.length > 1;
  return (
    <li className="group/commit">
      <button
        type="button"
        data-commit={commit.sha}
        aria-current={isPicked || undefined}
        onClick={onPick}
        onDoubleClick={onOpen}
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          e.preventDefault();
          onOpen();
        }}
        title={commit.subject}
        className="flex h-7 w-full items-center gap-2 px-3 text-left text-body hover:bg-hover @3xl/page:aria-current:bg-open-row"
      >
        <GraphCell row={graph} lanes={lanes} isMerge={isMerge} />
        <RefLabels refs={commit.refs} />
        <span className={`min-w-0 flex-1 truncate ${isMerge ? "text-ink-3" : "text-ink"}`}>{commit.subject}</span>
        {isOpening ? <Spinner /> : null}
        {hasAuthor ? (
          <span className="w-20 shrink-0 truncate text-caption text-ink-3 @max-lg/list:hidden">{commit.author}</span>
        ) : null}
        <span className="contents @max-2xl/list:[&_[data-bar]]:hidden">
          <ChangeSize add={commit.add} del={commit.del} most={most} />
        </span>
        <time dateTime={isoOf(commit.at)} className="w-16 shrink-0 text-right text-caption text-ink-3 tabular-nums">
          {shortWhen(commit.at)}
        </time>
      </button>
    </li>
  );
}
