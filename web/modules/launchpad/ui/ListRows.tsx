import { Fragment, memo, type ReactNode } from "react";
import { LEVEL, readLine, riskChip, riskLine } from "~/modules/review/rating";
import { Bars } from "~/modules/review/ui/RatingView";
import { msOf, shortAgo } from "~/shared/lib/date";
import { count, counted } from "~/shared/lib/words";
import type { RatingRisk } from "~/shared/server/code";
import type { RecentReview, WaitingPullRequest } from "~/shared/server/nit";
import { Archive, ChatBubble, IconContext, Undo } from "~/ui/icons";
import { Disclosure, Waiting } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { against, branchOf, type Entry, REVIEWED, short } from "../entries";
import { ReadMark, RUNNING } from "./rows";

/**
 * The list is a table: what it is, whose, how much there is to read, what to look closely at, and when.
 * The strip over each group names the columns, so a row is only the values. A narrower window gives up
 * the later ones first. The title opens a row, and the rest of it shows it beside the list.
 */
const ROW =
  "flex h-8.5 w-full items-center gap-4 rounded-control px-2.5 text-left text-caption text-ink-3 outline-none data-[active=true]:bg-hover data-[shown=true]:bg-selected has-[[data-open]:focus-visible]:shadow-focus-field";
const MAIN = "flex min-w-0 flex-1 items-center gap-2";
/** A list of one repository says its name once, over the list: the column goes (`group/list`). */
const REPO = "w-28 shrink-0 truncate @max-xl/list:hidden group-data-[one-repo]/list:hidden";
const LEVELS = "w-14 shrink-0 @max-4xl/list:hidden";
const FILES = "w-16 shrink-0 truncate text-right tabular-nums @max-2xl/list:hidden";
const RISK = "w-14 shrink-0 text-right tabular-nums @max-3xl/list:hidden";
const WHEN = "w-10 shrink-0 text-right tabular-nums";

const COLUMNS: { name: string; look: string; why?: string }[] = [
  { name: "Repository", look: REPO },
  { name: "Size", look: LEVELS, why: "How much there is to read" },
  { name: "Files", look: FILES, why: "Its files, and how many you viewed once you started" },
  { name: "Affects", look: RISK, why: "Places outside the change that use what it changed or removed" },
  { name: "Untested", look: RISK, why: "Changed functions and types that no test uses" },
];

/** The columns' names, over the rows they are for. */
const ColumnNames = () => (
  <>
    {COLUMNS.map(({ name, look, why }) =>
      why ? (
        <Tooltip key={name} label={why}>
          <span className={look}>{name}</span>
        </Tooltip>
      ) : (
        <span key={name} className={look}>
          {name}
        </span>
      ),
    )}
    <span className={WHEN} />
  </>
);

type RowState = {
  /** The row Enter opens: the one you pointed at or moved to last. */
  active: boolean;
  /** The preview shows this one. */
  shown: boolean;
  onPoint: () => void;
  onPreview: () => void;
};

/** A count of what to look closely at, in the warning's colour; none is left empty, so the ones there are stand out. */
function Risk({ risk, n }: { risk: RatingRisk | undefined; n: number | undefined }) {
  if (!risk || !n) return <span className={RISK} />;
  return (
    <Tooltip label={riskLine(risk)}>
      <span className={`${RISK} text-orange-ink`}>
        <span aria-hidden>{count(n)}</span>
        <span className="sr-only">{riskLine(risk)}</span>
      </span>
    </Tooltip>
  );
}

/**
 * What few changes have and no column is for: migrations out of order, findings of a co-review.
 * Said beside the title, once each: a change with nine backdated migrations has one flag that counts them.
 */
function Flags({ review }: { review: RecentReview | undefined }) {
  const risks = review?.rating?.risks ?? [];
  const backdated = risks.filter((r) => r.kind === "backdated");
  const firstBackdated = backdated[0];
  const found = risks.find((r) => r.kind === "found");
  return (
    <>
      {firstBackdated ? (
        <Tooltip
          label={
            backdated.length === 1
              ? riskLine(firstBackdated)
              : `${counted(backdated.length, "migration")} sort before ${firstBackdated.newest}: a database that ran it runs them out of order, or never.`
          }
        >
          <span className="shrink-0 text-orange-ink">
            {backdated.length === 1
              ? "Migration out of order"
              : `${counted(backdated.length, "migration")} out of order`}
          </span>
        </Tooltip>
      ) : null}
      {found ? (
        <Tooltip label={riskLine(found)}>
          <span className="shrink-0 text-orange-ink">{riskChip(found)}</span>
        </Tooltip>
      ) : null}
    </>
  );
}

/** How many files there are, and how many of them you viewed once you started. */
function size(progress: RecentReview["progress"] | undefined) {
  if (!progress) return "";
  const { viewed, files } = progress;
  return viewed && viewed < files ? `${count(viewed)}/${count(files)}` : count(files);
}

function Columns({
  review,
  whose,
  when,
  hasButtons = false,
}: {
  review: RecentReview | undefined;
  /** Its repository, the folder it is in, and the repository's page when nit knows it. */
  whose: { name: string; title?: string; web?: string | null };
  when: number;
  hasButtons?: boolean;
}) {
  const rating = review?.rating;
  const callers = rating?.risks.find((r) => r.kind === "callers");
  const untested = rating?.risks.find((r) => r.kind === "untested");
  return (
    <>
      {whose.web ? (
        <a
          href={whose.web}
          target="_blank"
          rel="noreferrer"
          title={whose.title}
          // Opens the page, not the row's preview.
          onClick={(e) => e.stopPropagation()}
          className={`${REPO} hover:text-ink hover:underline`}
        >
          {whose.name}
        </a>
      ) : (
        <span title={whose.title} className={REPO}>
          {whose.name}
        </span>
      )}
      <span className={LEVELS}>
        {rating?.total ? (
          <Tooltip label={`${LEVEL[rating.level]} review: ${readLine(rating)}`}>
            <span className="inline-flex h-4 items-center">
              <Bars level={rating.level} />
              <span className="sr-only">{LEVEL[rating.level]} review</span>
            </span>
          </Tooltip>
        ) : null}
      </span>
      <span className={FILES}>
        {size(review?.progress)}
        {review ? <span className="sr-only"> {review.progress?.files === 1 ? "file" : "files"}</span> : null}
      </span>
      <Risk risk={callers} n={callers?.uses} />
      <Risk risk={untested} n={untested?.count} />
      {/* The time gives way to the row's buttons on the one you point at. */}
      <span
        className={`${WHEN} ${hasButtons ? "group-has-focus-visible/row:opacity-0 group-hover/row:opacity-0" : ""}`}
      >
        {shortAgo(when)}
      </span>
    </>
  );
}

/** The comments you wrote in it and haven't posted. Beside its title: few rows have any, and a column for them is a hole in the rest. */
function Drafts({ n }: { n: number }) {
  if (!n) return null;
  return (
    <span
      title={counted(n, "unposted comment")}
      className="flex shrink-0 items-center gap-1 self-center text-ink-2 tabular-nums"
    >
      <ChatBubble width={14} height={14} />
      {n}
      <span className="sr-only">unposted</span>
    </span>
  );
}

function RowButton({
  label,
  keys,
  onClick,
  children,
}: {
  label: string;
  keys: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip label={label} keys={keys}>
      <button
        type="button"
        aria-label={label}
        onClick={onClick}
        // The list keeps the focus, so the keys still act on the row and not on this button.
        onMouseDown={(e) => e.preventDefault()}
        className="flex size-6 items-center justify-center rounded-control text-ink-3 hover:bg-hover hover:text-ink"
      >
        <IconContext.Provider value={{ size: 16 }}>{children}</IconContext.Provider>
      </button>
    </Tooltip>
  );
}

/** A row and, over its end while you point at it, what else you can do with it. */
function Shell({ state, buttons, children }: { state: RowState; buttons?: ReactNode; children: ReactNode }) {
  return (
    // Space between, so the row shown and the one pointed at are two. Together they are a strip's height.
    <div className="group/row relative pb-0.5">
      {/* biome-ignore lint/a11y/noStaticElementInteractions: a wider target for Space, which shows the row from the keyboard. */}
      {/* biome-ignore lint/a11y/useKeyWithClickEvents: the list's own keys (Launchpad.tsx) do this. */}
      <div
        data-row
        data-active={state.active}
        data-shown={state.shown}
        // Moves only: a list that scrolls under a still pointer picks nothing.
        onMouseMove={state.active ? undefined : state.onPoint}
        onFocus={state.onPoint}
        onClick={(e) => {
          if (!(e.target as Element).closest("[data-open]")) state.onPreview();
        }}
        className={ROW}
      >
        {children}
      </div>
      {buttons ? (
        <span className="absolute top-0 right-1.5 bottom-0.5 flex items-center opacity-0 group-has-focus-visible/row:opacity-100 group-hover/row:opacity-100">
          {buttons}
        </span>
      ) : null}
    </div>
  );
}

/** As tall as the row, so it is no harder to hit than the row was. */
const OPEN = "group/open flex h-8.5 min-w-0 items-center text-left outline-none";

/**
 * What it is, then the few facts that tell it from the next: the title keeps its width before they do.
 * Where the repository column is gone, its repository comes first.
 */
const Title = ({
  isDim = false,
  repo,
  facts,
  children,
}: {
  isDim?: boolean;
  repo: string;
  facts: ReactNode[];
  children: ReactNode;
}) => (
  <span className="flex min-w-0 items-baseline gap-2">
    <span className="hidden max-w-[40%] shrink-0 truncate @max-xl/list:inline group-data-[one-repo]/list:hidden">
      {repo}
    </span>
    <span
      className={`min-w-0 truncate text-body decoration-ink-3 underline-offset-3 group-hover/open:underline ${isDim ? "text-ink-2" : "text-ink"}`}
    >
      {children}
    </span>
    <span className="min-w-0 shrink-[99] truncate tabular-nums empty:hidden">
      {facts.filter(Boolean).map((fact, i) => (
        <Fragment key={String(fact)}>
          {i ? " · " : null}
          {fact}
        </Fragment>
      ))}
    </span>
  </span>
);

function ReviewRow({
  r,
  state,
  onOpen,
  onArchive,
}: {
  r: RecentReview;
  state: RowState;
  onOpen: () => void;
  onArchive: () => void;
}) {
  return (
    <Shell
      state={state}
      buttons={
        <RowButton label={r.archived ? "Bring back" : "Archive"} keys="e" onClick={onArchive}>
          {r.archived ? <Undo /> : <Archive />}
        </RowButton>
      }
    >
      <ReadMark progress={r.progress} />
      <span className={MAIN}>
        <a
          href={`/r/${r.id}/`}
          data-open
          // Drawn as you rest on it (index.html), if it is open already: to open one is for a click to do.
          data-ready={r.open && !r.reopen ? true : undefined}
          onClick={(e) => {
            if (!r.reopen) return;
            e.preventDefault();
            onOpen();
          }}
          className={OPEN}
        >
          <Title isDim={r.archived} repo={r.repo ?? r.folder} facts={[r.pr ? `#${r.pr}` : null, against(r.base)]}>
            {r.title ?? r.branch}
          </Title>
        </a>
        <Drafts n={r.drafts} />
        <Flags review={r} />
      </span>
      {r.running ? <Waiting className="shrink-0">{RUNNING[r.running]}</Waiting> : null}
      <Columns
        review={r}
        whose={{ name: r.repo ?? r.folder, title: short(r.root), web: r.web }}
        when={r.openedAt}
        hasButtons
      />
    </Shell>
  );
}

/** The older reviews of the branch above it, folded: how many, and the way to them. */
function OlderRow({ n, open, onToggle }: { n: number; open: boolean; onToggle: () => void }) {
  return (
    // On the rows' beat, but only its words light up: it isn't a review, and the one above it may be lit.
    <div className="flex h-9 items-center pl-8.5">
      <button
        type="button"
        aria-expanded={open}
        onClick={onToggle}
        className="flex h-6 items-center gap-1.5 rounded-control px-2 text-caption text-ink-3 hover:bg-hover hover:text-ink-2 active:scale-97"
      >
        {n} older
        <Disclosure open={open} />
      </button>
    </div>
  );
}

function WaitingRow({
  pr,
  review,
  state,
  onOpen,
}: {
  pr: WaitingPullRequest;
  /** The review already open for it. */
  review: RecentReview | undefined;
  state: RowState;
  onOpen: () => void;
}) {
  const title = (
    <Title
      repo={pr.repo}
      facts={[
        `#${pr.number}`,
        pr.author,
        pr.draft ? "draft" : null,
        pr.yourReview ? (REVIEWED[pr.yourReview] ?? "you reviewed") : null,
      ]}
    >
      {pr.title}
    </Title>
  );
  return (
    <Shell state={state}>
      <ReadMark progress={review?.progress ?? null} />
      <span className={MAIN}>
        {pr.review ? (
          <a href={`/r/${pr.review}/`} data-open className={OPEN}>
            {title}
          </a>
        ) : (
          <button type="button" data-open onClick={onOpen} className={OPEN}>
            {title}
          </button>
        )}
        <Drafts n={review?.drafts ?? 0} />
        <Flags review={review} />
      </span>
      <Columns review={review} whose={{ name: pr.repo, web: pr.web }} when={msOf(pr.updatedAt)} />
    </Shell>
  );
}

/**
 * One of the list's rows, whichever it is. The pointer crosses many rows a second: only the one it
 * left and the one it is on are drawn again, so what a row is given stays the same between draws.
 */
export const EntryRow = memo(function EntryRow({
  e,
  review,
  active,
  shown,
  unfolded,
  onPoint,
  onPreview,
  onArchive,
  onOpen,
  onToggleOlder,
}: {
  e: Entry;
  /** The review already open for a pull request. */
  review: RecentReview | undefined;
  active: boolean;
  shown: boolean;
  /** Its branch's older reviews are listed under it. */
  unfolded: boolean;
  onPoint: (key: string) => void;
  onPreview: (e: Entry) => void;
  onArchive: (e: Entry) => void;
  onOpen: (e: Entry) => void;
  onToggleOlder: (branch: string) => void;
}) {
  const state = { active, shown, onPoint: () => onPoint(e.key), onPreview: () => onPreview(e) };
  if (e.kind !== "review") return <WaitingRow pr={e.pr} review={review} state={state} onOpen={() => onOpen(e)} />;
  return (
    <>
      <ReviewRow r={e.review} state={state} onOpen={() => onOpen(e)} onArchive={() => onArchive(e)} />
      {e.older ? <OlderRow n={e.older} open={unfolded} onToggle={() => onToggleOlder(branchOf(e.review))} /> : null}
    </>
  );
});

/** The pull requests waiting for you, or the reviews open now, under a strip that stays while they pass. */
export function Group({
  title,
  count: total,
  isWhole = false,
  isOpen,
  onToggle,
  children,
}: {
  title: string;
  count: number;
  /** It is all the list shows, so the list's own title says what it is. */
  isWhole?: boolean;
  isOpen: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  return (
    <section className="px-2">
      {/* The page's colour behind the strip: rows pass under it, not beside it. With the room above and
          below, the strip is as tall as a row, so the whole list keeps one beat. */}
      <div className="sticky top-0 z-10 bg-page py-1">
        <div className="flex h-7 items-center gap-4 rounded-control bg-canvas px-2.5 text-caption text-ink-3">
          {isWhole ? (
            <h2 className="flex-1">
              <span className="sr-only">{title}</span>
            </h2>
          ) : (
            <h2 className="flex min-w-0 flex-1">
              <button
                type="button"
                aria-expanded={isOpen}
                onClick={onToggle}
                className="flex h-7 min-w-0 flex-1 items-center gap-2 rounded-control text-left outline-none focus-visible:shadow-focus-field"
              >
                <Disclosure open={isOpen} />
                <span className="truncate font-medium text-ink">{title}</span>
                <span className="shrink-0 tabular-nums">{total}</span>
              </button>
            </h2>
          )}
          {isOpen ? <ColumnNames /> : null}
        </div>
      </div>
      {children}
    </section>
  );
}
