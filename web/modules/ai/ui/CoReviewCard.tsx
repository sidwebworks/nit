import { type ReactNode, useState } from "react";
import { isWaiting } from "~/modules/comments/drafts";
import { INavigationService } from "~/modules/review/navigation-service";
import { ago } from "~/shared/lib/date";
import { basename, counted, shortSha } from "~/shared/lib/words";
import { LENSES } from "~/shared/server/types";
import type { CoReview } from "~/shared/server/wire";
import { useService } from "~/shared/state/service";
import { getState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { ArrowUpRight, Check, Sparks } from "~/ui/icons";
import { MessageLine, MessageSlot } from "~/ui/Message";
import { Chip, Disclosure, statusItem } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import type { CoReviewNote } from "../co-review";
import { IJobService } from "../job-service";
import { Note } from "./agent-parts";

/** What the card leads with: what waits for you, else that it is all answered; an empty review is a result, not silence. */
export function headline(r: CoReview, waiting = r.found) {
  if (waiting) return `${counted(waiting, "finding")} to answer`;
  return r.found ? "All findings answered" : "Covered, nothing to raise";
}

/** One line under it: how much of the change was read, and since when. */
export function readLine(r: CoReview) {
  const since = r.since ? ` changed since ${shortSha(r.since)}` : "";
  return `Read ${r.covered.length} of ${counted(r.files, "file")}${since}`;
}

const DOT = {
  checked: "bg-green",
  cleared: "bg-ink-3",
  unchecked: "bg-orange",
  parted: "bg-red",
  finding: "bg-accent-solid",
} as const;

/** The focus it was asked for, when it had one. */
export function LensChip({ report }: { report: CoReview }) {
  const lens = LENSES.find((l) => l.id === report.lens && l.id !== "general");
  return lens ? <Chip tone="accent">{lens.label}</Chip> : null;
}

/**
 * One row: a dot for what kind of line it is, a place, and the line itself, two lines of it. A click
 * opens the whole of it in place, and keyboard focus does too; the arrow opens the file.
 * `whole` is for where there is room to read: the line is all there, and the row itself goes to
 * its place in the code.
 */
export function Row({
  dot,
  place,
  label,
  line,
  onOpen,
  action,
  whole = false,
}: {
  dot: keyof typeof DOT;
  place?: string | undefined;
  /** What kind of line it is, in words: not a place in the code. */
  label?: string;
  line: ReactNode;
  onOpen?: (() => void) | undefined;
  /** One more thing to do with what the row names, at its end. */
  action?: ReactNode;
  whole?: boolean;
}) {
  const [full, setFull] = useState(false);
  const said = (
    <>
      {label ? <span className="mr-1.5 font-medium text-ink">{label}</span> : null}
      {place ? <span className="mr-1.5 font-mono text-caption text-ink">{place}</span> : null}
      <span className="text-ink-2">{line}</span>
    </>
  );
  if (whole)
    return (
      <div
        className={`flex w-full min-w-0 items-start gap-2 rounded-chip px-2 text-caption leading-5 ${onOpen ? "hover:bg-hover focus-within:bg-hover" : ""}`}
      >
        <span aria-hidden className={`mt-[9px] size-1.5 shrink-0 rounded-full ${DOT[dot]}`} />
        {onOpen ? (
          <button type="button" onClick={onOpen} className="min-w-0 flex-1 py-0.5 text-left outline-none">
            {said}
          </button>
        ) : (
          <p className="min-w-0 flex-1 py-0.5">{said}</p>
        )}
      </div>
    );
  return (
    <div className="group/row flex w-full min-w-0 items-start gap-2 rounded-chip px-2 text-caption leading-5 hover:bg-hover focus-within:bg-hover">
      <span aria-hidden className={`mt-[9px] size-1.5 shrink-0 rounded-full ${DOT[dot]}`} />
      <button
        type="button"
        aria-expanded={full}
        onClick={() => setFull((f) => !f)}
        className={`min-w-0 flex-1 py-0.5 text-left text-pretty outline-none ${full ? "" : "line-clamp-2 focus-visible:line-clamp-none"}`}
      >
        {said}
      </button>
      {onOpen ? (
        <IconButton
          label="Open in the code"
          size="sm"
          onClick={onOpen}
          className="opacity-0 group-hover/row:opacity-100 group-focus-within/row:opacity-100"
        >
          <ArrowUpRight width={12} height={12} />
        </IconButton>
      ) : null}
      {action}
    </div>
  );
}

export function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-3 first:mt-1">
      <h4 className="px-2 pb-0.5 text-micro font-medium text-ink-3">{title}</h4>
      {children}
    </section>
  );
}

/** What the review names that reads as a file: no spaces, and an extension. */
const looksLikeFile = (path: string) => /^\S+\.[A-Za-z0-9]+$/.test(path);

/**
 * Opens a place the review names: a changed file in the diff, any other file of the repository on
 * its own (what it followed beyond the diff is read there). Nothing for what isn't a file.
 */
export function useOpen() {
  const navigation = useService(INavigationService);
  return (path: string | null, line?: number | null) => {
    if (!path) return undefined;
    const changed = getState().files.some((f) => f.name === path);
    if (!changed && !looksLikeFile(path)) return undefined;
    return () => {
      // A place named without a line (or with one that didn't parse) opens at the file's top.
      navigation.openLocation({ path, line: typeof line === "number" && Number.isFinite(line) ? line : 1 });
    };
  };
}

/** The files a report lists before the rest wait behind a button: a large review reads dozens. */
const READ_SHOWN = 4;

/** A place as a row names it: the file, and the line in it when there is one. */
const placeOf = (path: string | null, line?: number | null) =>
  path ? `${basename(path)}${line ? `:${line}` : ""}` : undefined;

/** "src/a.ts:12-18" as a file and its first line. */
function evidenceAt(evidence: string | undefined) {
  const [path, lines] = evidence?.split(":") ?? [];
  return { path: path ?? null, line: Number(lines?.split("-")[0]) };
}

type Line = Omit<Parameters<typeof Row>[0], "onOpen"> & { key: string; path: string | null; at?: number | null };

/** The rows of one kind under their name; nothing when there are none. */
function Lines({ title, of, children }: { title: string; of: Line[]; children?: ReactNode }) {
  const open = useOpen();
  if (!of.length) return null;
  return (
    <Group title={title}>
      {of.map(({ key, path, at, ...row }) => (
        <Row key={key} {...row} onOpen={open(path, at)} />
      ))}
      {children}
    </Group>
  );
}

const unproven = (u: { path: string | null; what: string }): Line => ({
  key: `${u.path}:${u.what}`,
  dot: "unchecked",
  place: placeOf(u.path),
  line: <Note text={u.what} />,
  path: u.path,
});

/** What it couldn't check, and the files it didn't say it read. */
const uncheckedOf = (r: CoReview): Line[] => [
  ...r.unchecked.map(unproven),
  ...(r.unread.length
    ? [
        {
          key: "unread",
          dot: "unchecked" as const,
          line: `Didn't say it read ${r.unread.map(basename).join(", ")}`,
          path: r.unread[0] ?? null,
        },
      ]
    : []),
];

const structureOf = ({ said, notes }: NonNullable<CoReview["structure"]>): Line[] => [
  { key: "said", dot: "checked", line: <Note text={said} />, path: null },
  ...notes.map((n) => ({
    key: `${n.path}:${n.line}:${n.note}`,
    dot: "cleared" as const,
    place: placeOf(n.path, n.line),
    line: <Note text={n.note} />,
    path: n.path,
    at: n.line,
  })),
];

const resolvedOf = (r: CoReview): Line[] =>
  r.resolved.map((x) => ({
    key: `${x.path}:${x.line}:${x.body}`,
    dot: "checked",
    place: `${basename(x.path)}:${x.line}`,
    line: <Note text={x.body} />,
    path: x.path,
    at: x.line,
  }));

const clearedOf = (r: CoReview): Line[] =>
  r.cleared.map((c) => ({
    key: `${c.path}:${c.line}:${c.concern}`,
    dot: "cleared",
    place: placeOf(c.path, c.line),
    line: (
      <>
        <Note text={c.concern} />
        <span className="text-ink-3"> · </span>
        <Note text={c.why} />
      </>
    ),
    path: c.path,
    at: c.line,
  }));

const tracedOf = (r: CoReview): Line[] =>
  r.traced.map((t) => {
    const { path, line } = evidenceAt(t.evidence[0]);
    return { key: t.what, dot: "checked", line: <Note text={t.what} />, path, at: line };
  });

const readOf = (r: CoReview): Line[] =>
  r.covered.map((c) => ({
    key: c.path,
    dot: "checked",
    place: basename(c.path),
    line: <Note text={c.note} />,
    path: c.path,
  }));

/**
 * What a co-review covered. First what is left for you: what it couldn't check, and what no test
 * covers. Then what it let go and why, what it followed, and the files it read. Every path in it was checked against the diff.
 */
export function CoReviewCard({
  report: r,
  bare = false,
}: {
  report: CoReview;
  /** Its summary is already said above it. */
  bare?: boolean;
}) {
  const [allRead, setAllRead] = useState(false);
  // One more row takes no more room than the button that would show it.
  const isFolded = !allRead && r.covered.length > READ_SHOWN + 1;
  const read = readOf(r);
  return (
    <div className="min-w-0">
      {r.summary && !bare ? (
        <p className="px-2 pb-1 text-body leading-snug text-ink-2">
          <Note text={r.summary} />
        </p>
      ) : null}
      <Lines title="Couldn't check" of={uncheckedOf(r)} />
      <Lines title="Not tested" of={(r.untested ?? []).map(unproven)} />
      {/* A report saved before nit read the change's structure has none. */}
      <Lines title="Structure" of={r.structure ? structureOf(r.structure) : []} />
      <Lines title="Resolved by the new commits" of={resolvedOf(r)} />
      <Lines title="Looked into, and fine" of={clearedOf(r)} />
      <Lines title="Followed beyond the diff" of={tracedOf(r)} />
      <Lines title="Files read" of={isFolded ? read.slice(0, READ_SHOWN) : read}>
        {isFolded ? (
          <Button tone="ghost" size="sm" className="ml-2" onClick={() => setAllRead(true)}>
            {`Show ${r.covered.length - READ_SHOWN} more`}
          </Button>
        ) : null}
      </Lines>
      {r.dropped.length ? (
        <details className="mx-2 mt-2 text-caption text-ink-3">
          <summary className="cursor-pointer">{counted(r.dropped.length, "finding")} dropped by nit's checks</summary>
          <ul className="mt-1 space-y-1">
            {r.dropped.map((d) => (
              <li key={d.body} className="leading-snug">
                <span className="text-ink-2">{d.reason}:</span> {d.body}
              </li>
            ))}
          </ul>
        </details>
      ) : null}
      <p className="mt-3 px-2 text-micro text-pretty text-ink-3">
        {r.guidelines.inline.length || r.guidelines.indexed
          ? `Guidelines from the base branch: ${r.guidelines.inline.length} in full${r.guidelines.indexed ? `, ${r.guidelines.indexed} more on request` : ""}`
          : "No project guidelines"}
      </p>
    </div>
  );
}

/**
 * The last co-review, at the foot of the file list: a mark and what waits on you, or how much it
 * read. A click goes to it: the next finding to answer, in the code, or the AI panel once none waits.
 */
export function CoReviewStatus() {
  const report = useStore((s) => s.data?.coreview ?? null);
  const waiting = useStore((s) => s.drafts.filter(isWaiting).length);
  const jobs = useService(IJobService);
  if (!report) return null;
  return (
    <Tooltip
      label={waiting ? "Go to the next finding" : `What the co-review read, ${ago(report.at)}`}
      action="coreview-summary"
      side="top"
    >
      <button
        type="button"
        aria-label={`Co-review: ${headline(report, waiting).toLowerCase()}. ${readLine(report)}`}
        onClick={() => jobs.openCoReview()}
        className={statusItem()}
      >
        <Sparks width={14} height={14} className={waiting ? "text-accent-ink" : "text-green"} />
        {/* What waits on you, in words; with nothing waiting, how much it read. */}
        {waiting ? (
          <span className="@max-lg/status:sr-only">{waiting} to answer</span>
        ) : (
          <span className="@max-lg/status:sr-only">
            Co-review read {report.covered.length}/{report.files}
          </span>
        )}
      </button>
    </Tooltip>
  );
}

/**
 * The last co-review in a line, where a review is written and where the pull request is read:
 * what it made of the change in a sentence, how much it read, and what still waits for you. A
 * click opens the rest in place. Nothing when there was no co-review.
 */
export function CoReviewLine() {
  const report = useStore((s) => s.data?.coreview ?? null);
  const waiting = useStore((s) => s.drafts.filter(isWaiting).length);
  const [open, setOpen] = useState(false);
  if (!report) return null;
  return (
    <section className="border-b border-line px-3 py-2.5">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        className="group/line flex w-full items-start gap-2.5 rounded-control text-left outline-none focus-visible:shadow-focus-field"
      >
        <Sparks width={14} height={14} className="mt-[3px] shrink-0 text-accent-ink" aria-hidden />
        <span className="min-w-0 flex-1">
          <span className={`block text-body text-ink ${open ? "" : "line-clamp-2"}`}>
            {report.summary ? <Note text={report.summary} /> : headline(report, waiting)}
          </span>
          <span className="mt-0.5 block text-caption text-ink-3 tabular-nums">
            {waiting ? <span className="text-accent-ink">{waiting} to answer · </span> : null}
            {readLine(report)} · {ago(report.at)}
          </span>
        </span>
        <Disclosure open={open} className="mt-1 text-ink-3 group-hover/line:text-ink-2" />
      </button>
      {open ? (
        <div className="pt-2 pl-6">
          <CoReviewCard report={report} bare />
        </div>
      ) : null}
    </section>
  );
}

const LABEL = { cleared: "Checked, fine", structure: "How it is built", read: "Covered" };

/**
 * What the co-review said about these lines short of a finding, under them: one quiet line on the
 * same edge as every other message. Nothing to accept or post. A click shows all of it.
 */
export function CoReviewNoteRow({ note }: { note: CoReviewNote }) {
  const [open, setOpen] = useState(false);
  return (
    <MessageSlot>
      <MessageLine
        mark={note.kind === "cleared" ? <Check /> : <Sparks />}
        label={`${LABEL[note.kind]}${note.about ? ` · line ${note.about}` : ""}`}
        text={<Note text={note.text} />}
        open={open}
        onToggle={() => setOpen((o) => !o)}
      >
        <p className="whitespace-pre-wrap">
          <Note text={note.text} />
        </p>
        {note.why ? (
          <p className="mt-1 whitespace-pre-wrap text-ink-3">
            <Note text={note.why} />
          </p>
        ) : null}
      </MessageLine>
    </MessageSlot>
  );
}
