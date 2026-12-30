import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { Fragment, useState } from "react";
import { basename, folderOf } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { Conflicts } from "~/shared/server/nit";
import { conflictFileQuery } from "~/shared/server/query";
import { DEFAULT_WIDTHS, ILayoutService } from "~/shared/services/layout-service";
import { IClipboardService, INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { ArrowLeft, Check, Copy, NavArrowDown, Refresh, Undo } from "~/ui/icons";
import { POPUP } from "~/ui/Menu";
import { ProgressRing } from "~/ui/marks";
import { Resizer } from "~/ui/Resizer";
import { Tooltip } from "~/ui/Tooltip";
import { useConfirm } from "~/ui/use-work";
import { abortMergeOrSay, openConflicts, picksOf, regionsOf, startOver, useConflicts } from "../session";
import { HOW, nameOf, type Operation } from "../sides";

export type Listed = Conflicts["files"][number];

/** What git is doing, with the sides by name: "ours" and "theirs" swap meaning in a rebase. */
const TITLE: Record<Operation["kind"], (op: Operation) => [verb: string, what: string, onto: string]> = {
  merge: (op) => ["Merging", nameOf(op.theirs), "into"],
  rebase: (op) => ["Rebasing", nameOf(op.theirs), "onto"],
  "cherry-pick": (op) => ["Picking", op.theirs.commit, "onto"],
  revert: (op) => ["Reverting", op.theirs.commit, "on"],
};

type Props = { op: Operation; files: Listed[]; path: string | null };

/** What git is doing, in words: "Merging main into checkout". */
export function doing(op: Operation) {
  const [verb, what, onto] = TITLE[op.kind](op);
  return `${verb} ${what} ${onto} ${nameOf(op.ours)}`;
}

/** The left column, in the file list's place: what git is doing, and every path it left unmerged. */
export function FilesColumn({ op, files, path }: Props) {
  const layout = useService(ILayoutService);
  const width = useStore((s) => s.widths.files);
  const [verb, what, onto] = TITLE[op.kind](op);
  return (
    <aside
      className="relative flex min-h-0 max-w-[30vw] shrink-0 flex-col bg-canvas shadow-hairline-r"
      style={{ width }}
      aria-label="Files in conflict"
    >
      <Resizer
        edge="right"
        label="Resize the file list"
        value={width}
        min={200}
        max={layout.getMaxPanelWidth("files")}
        onChange={(px) => layout.setPanelWidth("files", px)}
        onReset={() => layout.setPanelWidth("files", DEFAULT_WIDTHS.files)}
      />
      <header className="@container/head flex h-9 shrink-0 items-center gap-2 px-3">
        <IconButton label="Back to the review" keys="Esc" onClick={() => setState({ view: "review" })}>
          <ArrowLeft />
        </IconButton>
        <div className="flex min-w-0 flex-1 items-baseline gap-1.5" title={doing(op)}>
          <span className="shrink-0 text-body font-medium text-ink">{verb}</span>
          <span className="truncate font-mono text-caption text-ink-2">{what}</span>
          {/* What comes in names the merge. Where it goes is the branch you're on, which the Current chip
              names too, so a list short of room drops it. */}
          <span className="shrink-0 text-caption text-ink-3 @max-[17rem]/head:hidden">{onto}</span>
          <span className="truncate font-mono text-caption text-ink-2 @max-[17rem]/head:hidden">{nameOf(op.ours)}</span>
        </div>
      </header>
      <FilesInConflict op={op} files={files} path={path} />
    </aside>
  );
}

/** The files' place in a narrow window, which has no column for them: the file's name opens them, and the way to abort. */
export function FileSwitcher({ path }: { path: string }) {
  const conflicts = useConflicts();
  const [open, setOpen] = useState(false);
  const op = conflicts?.operation;
  if (!op) return null;
  const [verb, what] = TITLE[op.kind](op);
  const own = conflicts.files.filter((f) => !f.generated);
  const done = own.filter((f) => f.resolved).length;
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        aria-label={`${basename(path)}. Files in conflict, ${done} of ${own.length} resolved`}
        className="-ml-1 flex h-7 min-w-0 items-center gap-2 rounded-control px-2 text-body font-medium text-ink hover:bg-hover data-popup-open:bg-selected"
      >
        <ProgressRing value={own.length ? done / own.length : 1} />
        <span className="truncate">{basename(path)}</span>
        <NavArrowDown width={14} height={14} className="shrink-0 text-ink-3" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner className="z-50 outline-none" align="start" sideOffset={6} collisionPadding={8}>
          <Popover.Popup
            aria-label="Files in conflict"
            className={`${POPUP} flex max-h-[min(28rem,var(--available-height))] w-[min(20rem,calc(100vw-1rem))] flex-col overflow-hidden`}
          >
            <p className="truncate px-3.5 pt-3 pb-0.5 text-body font-medium text-ink">
              {verb} <span className="font-mono text-caption font-normal text-ink-2">{what}</span>
            </p>
            <FilesInConflict op={op} files={conflicts.files} path={path} onPick={() => setOpen(false)} />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** How far the merge is, its files, and how it ends. */
function FilesInConflict({ op, files, path, onPick }: Props & { onPick?: () => void }) {
  // What a tool writes is set aside: its own group, and no part of the count of what to resolve.
  const own = files.filter((f) => !f.generated);
  const generated = files.filter((f) => f.generated);
  const done = own.filter((f) => f.resolved).length;
  return (
    <>
      <div className="flex h-7 shrink-0 items-center gap-2.5 pr-2 pl-3.5 text-caption text-ink-3">
        <Tooltip label={`${done} of ${own.length} files resolved, not counting generated files`}>
          <span className="flex shrink-0 items-center gap-1.5 whitespace-nowrap tabular-nums">
            <ProgressRing value={own.length ? done / own.length : 1} />
            <span>
              <span className={done ? "text-ink" : "text-ink-2"}>{done}</span> of {own.length} resolved
            </span>
          </span>
        </Tooltip>
      </div>
      <div className="min-h-0 flex-1 overflow-auto overscroll-none py-1">
        {own.map((f) => (
          <Fragment key={f.path}>
            <FileRow file={f} current={f.path === path} onPick={onPick} />
            {f.path === path && !f.resolved && (f.regions ?? 0) > 1 ? (
              <ConflictRows op={op} path={f.path} count={f.regions ?? 0} onPick={onPick} />
            ) : null}
          </Fragment>
        ))}
        {generated.length ? (
          <div className="px-3.5 pt-3 pb-1 text-caption font-medium text-ink-3">Generated</div>
        ) : null}
        {generated.map((f) => (
          <FileRow key={f.path} file={f} current={f.path === path} onPick={onPick} />
        ))}
      </div>
      {/* nit stops at staged: the commit is yours, so the command to finish is here to copy. */}
      <footer className="flex h-9 shrink-0 items-center gap-1 px-3 shadow-hairline-t">
        {files.every((f) => f.resolved) ? (
          <FinishCommand command={`git ${op.kind} --continue`} stale={generated.filter(isStale).length} />
        ) : (
          <span className="min-w-0 flex-1 truncate text-caption text-ink-3">Resolved files get staged</span>
        )}
        {op.kind === "merge" ? <AbortMerge /> : null}
      </footer>
    </>
  );
}

/** A generated file that has to be made again, or was and isn't staged. */
const isStale = (f: Listed) => f.made === "stale" || f.made === "unstaged";

/** The command that finishes it, and how many generated files (`stale`) are to be made again first. */
function FinishCommand({ command, stale }: { command: string; stale: number }) {
  const clipboard = useService(IClipboardService);
  return (
    <>
      {stale ? (
        <Tooltip
          label={`${stale} generated ${stale === 1 ? "file is" : "files are"} still to be made again: run the command that makes ${stale === 1 ? "it" : "them"} before you finish`}
        >
          <span className="flex h-5 shrink-0 items-center gap-1 px-1 text-micro font-medium text-orange-ink tabular-nums">
            <Refresh width={12} height={12} />
            {stale}
          </span>
        </Tooltip>
      ) : null}
      <span className="min-w-0 flex-1 truncate font-mono text-caption text-ink-2">{command}</span>
      <IconButton
        label="Copy the command that finishes it"
        size="sm"
        side="top"
        onClick={() => clipboard.copy(command, "Command")}
      >
        <Copy />
      </IconButton>
    </>
  );
}

/** Aborting drops every resolution made so far: the first press asks, the second does it. */
export function AbortMerge() {
  const notifications = useService(INotificationService);
  const { isAsking, press, leave } = useConfirm();
  // Returned, so the button shows the abort under way.
  const abort = () => press(() => abortMergeOrSay(notifications));
  return (
    <Tooltip label="End the merge and put the checkout back as it was before it" side="top">
      <Button
        tone="ghost"
        size="sm"
        className={isAsking ? "shrink-0 text-red-ink hover:text-red-ink" : "shrink-0"}
        onClick={abort}
        onBlur={leave}
      >
        {isAsking ? "Abort the merge?" : "Abort"}
      </Button>
    </Tooltip>
  );
}

function FileRow({ file, current, onPick }: { file: Listed; current: boolean; onPick?: (() => void) | undefined }) {
  const notifications = useService(INotificationService);
  return (
    <div
      aria-current={current || undefined}
      className="group flex h-6 items-center gap-1.5 pr-3 pl-3.5 hover:bg-hover aria-current:bg-open-row"
    >
      <button
        type="button"
        onClick={() => {
          openConflicts(file.path);
          onPick?.();
        }}
        className="flex h-full min-w-0 flex-1 items-center gap-1.5 text-left text-body"
        title={file.path}
      >
        <span className={`shrink-0 ${file.resolved ? "text-ink-3" : "text-ink"}`}>{basename(file.path)}</span>
        <span className="min-w-0 truncate text-caption text-ink-3">{folderOf(file.path)}</span>
      </button>
      {file.resolved ? (
        <IconButton
          label="Put back in conflict, as it was"
          className="size-5! opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
          onClick={() => startOver(file.path).catch((e) => notifications.error(reasonOf(e)))}
        >
          <Undo width={14} height={14} />
        </IconButton>
      ) : null}
      <FileMark file={file} />
    </div>
  );
}

/** The open file's conflicts, under it: a line of each, and what it was resolved to. Their places are there before the file is read. */
function ConflictRows(props: { op: Operation; path: string; count: number; onPick?: (() => void) | undefined }) {
  const { op, path, count, onPick } = props;
  const file = useQuery(conflictFileQuery(path)).data;
  const all = useStore((s) => s.conflict.picks);
  const at = useStore((s) => s.conflict.at);
  const regions = regionsOf(file);
  const picks = picksOf(file, all);
  return Array.from({ length: count }, (_, i) => {
    const region = regions[i];
    const pick = picks[i];
    const line = region ? (pick?.text || region.ours || region.theirs).split("\n").find((l) => l.trim()) : "";
    return (
      <button
        type="button"
        // biome-ignore lint/suspicious/noArrayIndexKey: conflicts keep their order
        key={i}
        aria-label={`Conflict ${i + 1} in ${basename(path)}`}
        aria-current={i === at || undefined}
        title={region && `Line ${region.lines[1]} on ${nameOf(op.ours)}, ${region.lines[2]} on ${nameOf(op.theirs)}`}
        onClick={() => {
          setState((s) => ({ conflict: { ...s.conflict, at: i } }));
          onPick?.();
        }}
        className="group flex h-6 w-full min-w-0 items-center gap-1.5 pr-3 pl-6 text-left hover:bg-hover aria-current:bg-hover"
      >
        <span
          aria-hidden
          className={`flex size-4 shrink-0 items-center justify-center font-mono text-micro font-medium ${pick ? "text-green" : "text-red-ink"}`}
        >
          {pick ? <Check width={12} height={12} weight="bold" /> : i + 1}
        </span>
        <span className="min-w-0 flex-1 truncate font-mono text-caption text-ink-3 group-aria-current:text-ink">
          {line?.trim()}
        </span>
        {pick ? <span className="shrink-0 text-caption text-ink-3">{HOW[pick.how](op, pick)}</span> : null}
      </button>
    );
  });
}

/** How a file stands: resolved, to be made again, a tool's to write, or how many conflicts are left in it. */
function FileMark({ file }: { file: Listed }) {
  const picked = useStore((s) => s.conflict.picks[file.path]?.filter(Boolean).length ?? 0);
  if (file.resolved && isStale(file))
    return (
      <span
        className="flex shrink-0 text-orange"
        title={file.made === "stale" ? "Stale: not made again yet" : "Made again, not staged"}
      >
        <Refresh width={14} height={14} />
      </span>
    );
  if (file.resolved) return <Check width={14} height={14} weight="bold" className="shrink-0 text-green" />;
  if (file.generated)
    return (
      <span className="flex shrink-0 text-ink-3" title="A tool writes this file: take a side, then make it again">
        <Refresh width={14} height={14} />
      </span>
    );
  const open = file.regions == null ? null : file.regions - picked;
  return (
    <span
      className={`flex h-4 min-w-4 shrink-0 items-center justify-center font-mono text-micro font-medium tabular-nums ${open === 0 ? "text-green" : "text-red-ink"}`}
    >
      {open === 0 ? <Check width={12} height={12} weight="bold" /> : (open ?? "!")}
    </span>
  );
}
