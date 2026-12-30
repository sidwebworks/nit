import { type FileDiffMetadata, parsePatchFiles } from "@pierre/diffs";
import { useQuery } from "@tanstack/react-query";
import { type ComponentProps, useMemo, useState } from "react";
import { Virtuoso } from "react-virtuoso";
import { PlainDiff } from "~/modules/diff/ui/pool";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { INavigationService } from "~/modules/review/navigation-service";
import { fileIndexOf } from "~/modules/review/patch-files";
import { ago, dayAndTime, isoOf } from "~/shared/lib/date";
import { basename, count, folderOf, shortSha } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { commitPatchQuery } from "~/shared/server/query";
import type { CommitFile } from "~/shared/server/repo";
import type { SizedCommit } from "~/shared/server/types";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button, ButtonKey, IconButton } from "~/ui/Button";
import { ArrowRight, CompressLines, Copy, ExpandLines } from "~/ui/icons";
import { Disclosure } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { openAtFirst, TOO_LONG } from "../commit-graph";
import { RefLabels } from "./GraphCell";

/**
 * One commit, read where it is: what it says, who made it and on what, how much of the change it touches,
 * and what it did to each file, one under another.
 */
export function CommitDetail({
  commit,
  commits,
  isOpening,
  onOpen,
}: {
  commit: SizedCommit;
  commits: readonly SizedCommit[];
  isOpening: boolean;
  onOpen: () => void;
}) {
  const clipboard = useService(IClipboardService);
  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  const reviewed = useStore((s) => s.files);
  const own = new Set(commit.files.map((f) => f.path));
  const touched = reviewed.filter((f) => own.has(f.name)).length;
  return (
    <>
      <header className="flex h-9 shrink-0 items-center gap-1 pr-1.5 pl-3 shadow-hairline-b">
        <span className="font-mono text-caption text-ink-2">{commit.sha.slice(0, 10)}</span>
        <IconButton size="sm" label="Copy commit SHA" onClick={() => clipboard.copy(commit.sha, "the commit SHA")}>
          <Copy />
        </IconButton>
        <span className="flex-1" />
        <Button tone="secondary" size="sm" loading={isOpening} onClick={onOpen}>
          Review it alone <ButtonKey k="Enter" />
        </Button>
      </header>
      <div ref={setScroller} className="min-h-0 flex-1 scrolls">
        <div className="px-3 pt-3 pb-4">
          <h2 className="text-title font-semibold text-pretty text-ink">{commit.subject}</h2>
          {commit.body ? (
            <div className="mt-2 text-body text-ink-2">
              <Markdown source={commit.body} />
            </div>
          ) : null}
          <dl className="mt-3 grid grid-cols-[64px_minmax(0,1fr)] gap-y-1 text-caption [&_dd]:flex [&_dd]:h-5 [&_dd]:min-w-0 [&_dd]:items-center [&_dd]:gap-1.5 [&_dd]:text-ink-2 [&_dt]:leading-5 [&_dt]:text-ink-3">
            <dt>Author</dt>
            <dd>
              <span className="shrink-0">{commit.author}</span>
              <span className="truncate text-ink-3">{commit.email}</span>
            </dd>
            <dt>Date</dt>
            <dd className="tabular-nums">
              <time dateTime={isoOf(commit.at)}>{dayAndTime(commit.at)}</time>
              <span className="text-ink-3">{ago(commit.at)}</span>
            </dd>
            {commit.parents.length ? (
              <>
                <dt>{commit.parents.length > 1 ? "Parents" : "Parent"}</dt>
                <dd>
                  {commit.parents.map((sha) => (
                    <Parent key={sha} sha={sha} said={commits.find((c) => c.sha === sha)?.subject} />
                  ))}
                </dd>
              </>
            ) : null}
            {commit.refs.length ? (
              <>
                <dt>{commit.refs.every((r) => r.at === "tag") ? "Tag" : "Branch"}</dt>
                <dd>
                  <RefLabels refs={commit.refs} />
                </dd>
              </>
            ) : null}
            {reviewed.length > 1 && commit.files.length ? (
              <>
                <dt>Touches</dt>
                <dd className="tabular-nums">
                  {touched} of the {reviewed.length} files under review
                </dd>
              </>
            ) : null}
          </dl>
        </div>
        {commit.files.length ? (
          <Files commit={commit} later={commits.slice(0, commits.indexOf(commit))} scroller={scroller} />
        ) : (
          <p className="px-3 text-body text-ink-3">
            {commit.parents.length > 1 ? "A merge: it changes nothing of its own." : "It changes no files."}
          </p>
        )}
      </div>
    </>
  );
}

/** A commit this one was made on: listed here, a click shows it. */
function Parent({ sha, said }: { sha: string; said?: string | undefined }) {
  if (said === undefined) return <span className="font-mono">{shortSha(sha)}</span>;
  return (
    <button
      type="button"
      title={said}
      onClick={() => setState({ pickedCommit: sha })}
      className="font-mono text-accent-ink hover:underline"
    >
      {shortSha(sha)}
    </button>
  );
}

/** Drawn at once, before the list has measured what fits: more than a panel's worth of closed rows. */
const FIRST_ROWS = 40;

const FileRows = (props: ComponentProps<"ul">) => <ul {...props} />;
const FileItem = ({ item: _, ...props }: ComponentProps<"li"> & { item: CommitFile }) => <li {...props} />;

function Files({
  commit,
  later,
  scroller,
}: {
  commit: SizedCommit;
  /** Made after it: they may have changed its files again. */
  later: readonly SizedCommit[];
  /** The box the whole commit scrolls in: only the files in its view are drawn. */
  scroller: HTMLElement | null;
}) {
  const { data: patch, error } = useQuery(commitPatchQuery(commit.sha));
  const [open, setOpen] = useState<ReadonlySet<string>>(() => openAtFirst(commit.files));
  const diffs = useMemo(
    () =>
      new Map(
        parsePatchFiles(patch ?? "", { cacheKeyPrefix: commit.sha }).flatMap((p) => p.files.map((f) => [f.name, f])),
      ),
    [patch, commit.sha],
  );
  const again = new Set(later.flatMap((c) => c.files.map((f) => f.path)));
  const largest = Math.max(1, ...commit.files.map((f) => f.add + f.del));
  const isAllOpen = commit.files.every((f) => open.has(f.path));
  const toggle = (path: string) =>
    setOpen((o) => new Set(o.has(path) ? [...o].filter((p) => p !== path) : [...o, path]));
  return (
    <section aria-label="Files" className="pb-12">
      <div className="flex h-8 items-center gap-1.5 bg-canvas pr-1.5 pl-3 text-caption shadow-hairline-y">
        <h3 className="font-medium text-ink">Files</h3>
        <span className="flex-1 text-ink-3 tabular-nums">{count(commit.files.length)}</span>
        <IconButton
          size="sm"
          label={isAllOpen ? "Close every file" : "Open every file"}
          onClick={() => setOpen(new Set(isAllOpen ? [] : commit.files.map((f) => f.path)))}
        >
          {isAllOpen ? <CompressLines /> : <ExpandLines />}
        </IconButton>
      </div>
      {error ? (
        <p className="px-3 py-2 text-body text-ink-3">nit couldn't read what it changed: {reasonOf(error)}</p>
      ) : patch === undefined || !scroller ? null : (
        <Virtuoso
          customScrollParent={scroller}
          data={commit.files}
          computeItemKey={(_, f) => f.path}
          initialItemCount={Math.min(commit.files.length, FIRST_ROWS)}
          defaultItemHeight={28}
          increaseViewportBy={600}
          components={{ List: FileRows, Item: FileItem }}
          itemContent={(_, f) => (
            <FileChange
              file={f}
              diff={diffs.get(f.path)}
              most={largest}
              isOpen={open.has(f.path)}
              isChangedAgain={again.has(f.path)}
              onToggle={() => toggle(f.path)}
            />
          )}
        />
      )}
    </section>
  );
}

/** A file of a commit: its row, which stays at the top while its lines go by, and under it what changed. */
function FileChange({
  file,
  diff,
  most,
  isOpen,
  isChangedAgain,
  onToggle,
}: {
  file: CommitFile;
  diff: FileDiffMetadata | undefined;
  most: number;
  isOpen: boolean;
  isChangedAgain: boolean;
  onToggle: () => void;
}) {
  const navigation = useService(INavigationService);
  const index = useStore((s) => fileIndexOf(s.files, file.path));
  return (
    <>
      <div className="group/file sticky top-0 z-10 flex h-7 items-center bg-page pr-1.5 shadow-hairline-b has-[button:hover]:wash-hover">
        <button
          type="button"
          title={file.path}
          aria-expanded={isOpen}
          onClick={onToggle}
          className="flex h-full min-w-0 flex-1 items-center gap-2 pl-3 text-left text-body"
        >
          <Disclosure open={isOpen} className="text-ink-3" />
          <span className="min-w-0 truncate text-ink">{basename(file.path)}</span>
          <span className="min-w-0 flex-1 shrink-[999] truncate text-caption text-ink-3">{folderOf(file.path)}</span>
          {isChangedAgain ? (
            <Tooltip label="A later commit changes this file again">
              <span className="shrink-0 text-caption text-ink-3">changed again</span>
            </Tooltip>
          ) : null}
          <ChangeSize add={file.add} del={file.del} most={most} />
        </button>
        <span className="ml-1.5 flex w-6 justify-center">
          {index === -1 ? null : (
            <IconButton size="sm" label="Open in the review" onClick={() => void navigation.goToFile(index)}>
              <ArrowRight />
            </IconButton>
          )}
        </span>
      </div>
      {isOpen ? (
        <div className="shadow-hairline-b">
          {diff?.hunks.length && file.add + file.del <= TOO_LONG ? (
            <PlainDiff diff={diff} />
          ) : (
            <p className="py-2 pl-8 text-body text-ink-3">
              {diff?.hunks.length ? "Too long to show here. Open it in the review." : "No lines to show."}
            </p>
          )}
        </div>
      ) : null}
    </>
  );
}

/**
 * How much a commit changed: its lines, and a bar as long as they are beside the largest one's.
 * Every row's figures are as wide, so they stand in columns; a merge, with none, leaves them empty.
 */
export function ChangeSize({ add, del, most }: { add: number; del: number; most: number }) {
  const width = `${count(most).length + 1}ch`;
  return (
    <span className="flex shrink-0 items-center gap-2 text-caption tabular-nums">
      <span className="text-right text-green-ink" style={{ width }}>
        {add ? `+${count(add)}` : null}
      </span>
      <span className="text-right text-red-ink" style={{ width }}>
        {del ? `−${count(del)}` : null}
      </span>
      <span aria-hidden data-bar className="w-20 pl-1">
        <span className="flex h-1.5 gap-0.5" style={{ width: `${Math.sqrt((add + del) / most) * 100}%` }}>
          {add ? <span className="min-w-0.5 bg-green" style={{ flexGrow: add }} /> : null}
          {del ? <span className="min-w-0.5 bg-red" style={{ flexGrow: del }} /> : null}
        </span>
      </span>
    </span>
  );
}
