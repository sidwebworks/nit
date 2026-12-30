import { type ReactNode, useState } from "react";
import { basename, count, counted, dirname, folderOf } from "~/shared/lib/words";
import { Check } from "~/ui/icons";
import { Disclosure } from "~/ui/marks";
import {
  type ChangedFile,
  FEW,
  type FillOf,
  inOrder,
  linesOf,
  type Part,
  partsOf,
  type Stretch,
  stretchesOf,
} from "../change-parts";
import { factsOf, Marks, MOST, Some, walkRows } from "./file-rows";

/** What a list draws and says of each file: a review's own, or how far AI got in it. */
export type Telling = {
  fill: FillOf;
  isDone: (f: ChangedFile) => boolean;
  /** What being done is called, over its column. */
  done: string;
  /** What to know of a file before it is opened. */
  words: (f: ChangedFile) => string[];
};

/** What is left to review: what can break first, and what you viewed last. */
export const TO_REVIEW: Telling = {
  fill: (f) => (f.viewed ? "viewed" : f.isAtRisk ? "risk" : f.kind === "read" ? "read" : "aside"),
  isDone: (f) => f.viewed,
  done: "Viewed",
  words: (f) => [
    ...(f.uses ? [`used in ${counted(f.uses, "place")} outside`] : []),
    ...(f.isBackdated ? ["dated before the base's newest"] : []),
    ...(f.untested ? [`${counted(f.untested, "change")} no test uses`] : []),
    ...factsOf(f),
  ],
};

type Shared = {
  telling: Telling;
  onPoint?: (f: ChangedFile | null) => void;
  onOpen: (f: ChangedFile) => void;
};

/* A narrow list keeps the names, the bars and how far you got; lines and what to read come with room. */
const COLUMNS =
  "grid grid-cols-[minmax(0,8rem)_minmax(0,1fr)_2.75rem] items-center gap-x-3 @md/parts:grid-cols-[minmax(0,10rem)_minmax(0,1fr)_3rem_2.75rem] @2xl/parts:grid-cols-[minmax(0,12rem)_minmax(0,1fr)_3rem_2.75rem_minmax(0,1.1fr)]";
const ROW = `${COLUMNS} group/row relative h-7 w-full rounded-control px-1.5 text-left text-body hover:bg-hover`;
/** Where a name starts. */
const INSET = { edge: "", row: "pl-4", inside: "pl-7" };
/** The row that asks for the rest of a list. */
const MORE =
  "flex h-7 w-full items-center rounded-control px-1.5 text-left text-caption text-ink-3 hover:bg-hover hover:text-ink";

/**
 * Where the lines of a change are: a row for each part of the codebase, its bar as long as there
 * is to read in it beside the others, and the files to start with named. A row opens to its files.
 * A change of a few files is those files.
 */
export function Breakdown({ files, ...shared }: Shared & { files: readonly ChangedFile[] }) {
  const parts = partsOf(files, shared.telling.fill);
  const longest = Math.max(1, ...(parts.length ? parts.map((p) => p.lines) : files.map(linesOf)));
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: the arrow keys of the rows in it
    <div className="@container/parts -mx-1.5" onKeyDown={walkRows} onPointerLeave={() => shared.onPoint?.(null)}>
      <div aria-hidden className={`${COLUMNS} h-6 px-1.5 text-caption text-ink-3`}>
        <span className={parts.length ? "pl-4" : ""}>{parts.length ? "Part" : "File"}</span>
        <span />
        <span className="hidden text-right @md/parts:block">Lines</span>
        <span className="text-right">{shared.telling.done}</span>
        <span className="hidden @2xl/parts:block">{parts.length ? "Start with" : null}</span>
      </div>
      {parts.length ? (
        <Some of={parts} most={MOST} noun="part" className={MORE} inset={INSET.row}>
          {(p) => <PartRow key={p.name} part={p} longest={longest} {...shared} />}
        </Some>
      ) : (
        <Some of={inOrder(files, shared.telling.fill)} most={FEW} noun="file" className={MORE} inset={INSET.edge}>
          {(f) => <FileRow key={f.path} file={f} longest={longest} {...shared} />}
        </Some>
      )}
    </div>
  );
}

function PartRow({ part, longest, ...shared }: Shared & { part: Part; longest: number }) {
  const [isOpen, setIsOpen] = useState(false);
  const { isDone, done } = shared.telling;
  const read = part.files.filter(isDone).length;
  const isRead = read === part.files.length;
  const isOneFolder = new Set(part.files.map((f) => dirname(f.path))).size === 1;
  return (
    <>
      <div className={ROW}>
        {/* The whole row is this button; a file's name or its stretch of the bar lies over it. */}
        <button
          type="button"
          data-row
          aria-expanded={isOpen}
          aria-label={`${part.name}, ${counted(part.lines, "line")}, ${read} of ${counted(part.files.length, "file")} ${done.toLowerCase()}`}
          onClick={() => setIsOpen(!isOpen)}
          className="flex min-w-0 items-center gap-1 outline-none after:absolute after:inset-0 after:rounded-control focus-visible:after:shadow-focus-field"
        >
          <Disclosure open={isOpen} className="text-ink-3" />
          <span title={part.name} className={`truncate ${isRead ? "text-ink-3" : "font-medium text-ink"}`}>
            {part.name}
          </span>
        </button>
        <Bar files={part.files} longest={longest} onMore={() => setIsOpen(true)} {...shared} />
        <Lines n={part.lines} />
        <span className="text-right text-caption text-ink-3 tabular-nums">
          {isRead ? <Done /> : `${read}/${part.files.length}`}
        </span>
        <span className="hidden min-w-0 items-center gap-2 @2xl/parts:flex">
          <StartWith files={part.files.filter((f) => !isDone(f))} {...shared} />
          <Marks files={part.files} className="shrink-0" />
        </span>
      </div>
      {isOpen ? (
        <div className="pb-1.5">
          <Some of={part.files} most={FEW} noun="file" className={MORE} inset={INSET.inside}>
            {(f) => (
              <FileRow
                key={f.path}
                file={f}
                longest={longest}
                inset="inside"
                {...(isOneFolder ? { place: "" } : {})}
                {...shared}
              />
            )}
          </Some>
        </div>
      ) : null}
    </>
  );
}

/** The files to read first, as many names as there is room for: one that doesn't fit whole is left out. */
function StartWith({ files, onOpen, onPoint }: Shared & { files: ChangedFile[] }) {
  const code = files.filter((f) => f.kind === "read");
  return (
    <span aria-hidden className="flex h-6 min-w-0 flex-1 flex-wrap items-center gap-x-3 overflow-hidden text-caption">
      {(code.length ? code : files).slice(0, 4).map((f) => (
        <button
          key={f.path}
          type="button"
          tabIndex={-1}
          title={f.path}
          onClick={() => onOpen(f)}
          onPointerEnter={() => onPoint?.(f)}
          className="relative flex h-6 max-w-full items-center gap-1.5 text-ink-2 hover:text-ink hover:underline"
        >
          {f.isAtRisk ? <span aria-hidden data-fill="risk" className="size-1.5 shrink-0" /> : null}
          <span className="truncate">{basename(f.path)}</span>
        </button>
      ))}
    </span>
  );
}

function FileRow({
  file,
  longest,
  inset = "edge",
  place,
  telling,
  onPoint,
  onOpen,
}: Shared & {
  file: ChangedFile;
  longest: number;
  inset?: keyof typeof INSET;
  /** Said when there is nothing else to say of it: its folder, when left out. */
  place?: string;
}) {
  const isDone = telling.isDone(file);
  const words = telling.words(file);
  const said = words.filter((w) => w !== telling.done.toLowerCase());
  return (
    <button
      type="button"
      data-row
      title={file.path}
      aria-label={[file.path, `+${file.add} −${file.del}`, ...words].join(", ")}
      onClick={() => onOpen(file)}
      onPointerEnter={() => onPoint?.(file)}
      onFocus={() => onPoint?.(file)}
      className={ROW}
    >
      <span className={`truncate ${INSET[inset]} ${isDone ? "text-ink-3" : "text-ink"}`}>{basename(file.path)}</span>
      <Track lines={linesOf(file)} longest={longest}>
        <span data-fill={telling.fill(file)} className="flex-1" />
      </Track>
      <Lines n={linesOf(file)} />
      <span className="text-right">{isDone ? <Done /> : null}</span>
      <span className="hidden min-w-0 truncate text-caption text-ink-3 @2xl/parts:block">
        {said.length ? (
          <span className={file.isAtRisk && !isDone ? "text-orange-ink" : "text-ink-2"}>{said.join(" · ")}</span>
        ) : (
          (place ?? folderOf(file.path))
        )}
      </span>
    </button>
  );
}

const Track = ({ lines, longest, children }: { lines: number; longest: number; children: ReactNode }) => (
  // A shortcut for the pointer: the row says and opens the same.
  <span aria-hidden className="flex h-2 min-w-0">
    <span className="flex min-w-0.5 gap-px" style={{ width: `${(lines / longest) * 100}%` }}>
      {children}
    </span>
  </span>
);

/** Its files end to end. A stretch of one file opens it; one of several opens the row. */
function Bar({
  files,
  longest,
  telling,
  onPoint,
  onOpen,
  onMore,
}: Shared & { files: ChangedFile[]; longest: number; onMore: () => void }) {
  const lines = files.reduce((n, f) => n + linesOf(f), 0);
  const onlyOf = (s: Stretch) => (s.files.length === 1 ? s.files[0] : undefined);
  const nameOf = (s: Stretch) => {
    const only = onlyOf(s);
    return only ? only.path : counted(s.files.length, s.files.length === files.length ? "file" : "smaller file");
  };
  return (
    <Track lines={lines} longest={longest}>
      {stretchesOf(files, longest, telling.fill).map((s) => {
        const only = onlyOf(s);
        return (
          <button
            key={only ? only.path : s.fill}
            type="button"
            tabIndex={-1}
            data-fill={s.fill}
            aria-label={nameOf(s)}
            title={`${nameOf(s)}, ${counted(s.lines, "line")}`}
            onClick={() => (only ? onOpen(only) : onMore())}
            onPointerEnter={() => onPoint?.(only ?? null)}
            className="relative min-w-0.5 before:absolute before:-inset-y-2.5 before:inset-x-0"
            style={{ flex: `${Math.max(s.lines, 1)} 1 0px` }}
          />
        );
      })}
    </Track>
  );
}

const Lines = ({ n }: { n: number }) => (
  <span className="hidden text-right text-caption text-ink-2 tabular-nums @md/parts:block">{count(n)}</span>
);

const Done = () => <Check width={12} height={12} weight="bold" className="ml-auto text-green" />;
