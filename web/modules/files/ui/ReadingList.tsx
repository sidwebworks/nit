import { createFileTreeIconResolver, getBuiltInSpriteSheet } from "@pierre/trees";
import { type ReactNode, useMemo, useState } from "react";
import { INavigationService } from "~/modules/review/navigation-service";
import { useRatingAnswer } from "~/modules/review/rated";
import { LEVEL, NO_RISKS_WHY, readLine, riskWhy } from "~/modules/review/rating";
import { IReviewService } from "~/modules/review/review-service";
import { LookForRisks, placeOf, Ring } from "~/modules/review/ui/RatingView";
import { IViewedService, listedOf } from "~/modules/review/viewed-service";
import { basename, count, counted, dirname, folderOf, shortCount } from "~/shared/lib/words";
import type { Rating, RatingRisk } from "~/shared/server/code";
import { useLastSeen } from "~/shared/state/last-seen";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Check, CheckCircle, ShieldCheck, Sparks } from "~/ui/icons";
import { Disclosure, ProgressRing, Skeleton } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { areaOf, type ChangedFile, changedFiles, linesOf, type Part } from "../change-parts";
import { KIND_NAME, nextToRead, reasonsOf, riskIn, type Stage, stagesOf } from "../reading-order";
import { factsOf, Marks, MOST, Some, walkRows } from "./file-rows";

/** Every changed file, with what the review and its rating know of it. */
function useChangedFiles(rating: Rating | undefined) {
  const files = useStore((s) => s.files);
  const categories = useStore((s) => s.categories);
  const viewed = useStore((s) => s.viewed);
  const github = useStore((s) => s.github);
  const drafts = useStore((s) => s.drafts);
  return useMemo(
    () => changedFiles({ files, categories, viewed, github, drafts }, rating),
    [files, categories, viewed, github, drafts, rating],
  );
}

/**
 * The change as a list to work through, in the order to read it. Its header holds the way in and
 * stays in sight: under a long description it waits at the foot of the pane, and over the list
 * it stays at the top.
 */
export function ReadingList() {
  const answer = useRatingAnswer();
  const rating = answer ?? undefined;
  const files = useChangedFiles(rating);
  const stages = useMemo(() => stagesOf(files), [files]);
  const found = rating?.risks.filter((r) => r.kind === "found") ?? [];
  // What to look at first comes from the rating: without it the list would show one order, then another.
  if (answer === undefined) return <ReadingListPlace />;
  return (
    // No box of its own while it is under the description: the header sticks to the pane, not to this.
    <section aria-label="Review effort" className={LIST}>
      <header className={HEAD}>
        {rating ? <Ring rating={rating} size={16} /> : null}
        <h2 className="shrink-0 text-body font-medium text-ink">
          {rating ? `${LEVEL[rating.level]} review` : "Changed files"}
        </h2>
        <span className="min-w-0 flex-1 truncate text-caption text-ink-3 tabular-nums">
          {rating ? readLine(rating) : null}
        </span>
        <StartReading files={files} stages={stages} />
      </header>
      {/* biome-ignore lint/a11y/noStaticElementInteractions: the arrow keys of the rows in it */}
      <div className="@container/list pb-8 [--inset:12px]" onKeyDown={walkRows}>
        {stages.map((stage) =>
          stage.id === "closely" ? (
            rating ? (
              <Closely key={stage.id} stage={stage} rating={rating} found={found} />
            ) : null
          ) : stage.files.length ? (
            <section key={stage.id} aria-label={NAME[stage.id]}>
              <Strip name={NAME[stage.id]} files={stage.files} />
              {stage.groups.length ? (
                <Some of={stage.groups} noun="part" className={MORE}>
                  {(g) => <GroupRow key={g.name} group={g} />}
                </Some>
              ) : (
                <Some of={stage.files} noun="file" className={MORE}>
                  {(f) => <FileLine key={f.path} file={f} />}
                </Some>
              )}
            </section>
          ) : null,
        )}
      </div>
    </section>
  );
}

const LIST =
  "contents @5xl/main:relative @5xl/main:block @5xl/main:min-w-0 @5xl/main:flex-1 @5xl/main:scrolls @5xl/main:shadow-hairline-l";
const HEAD = "sticky top-0 bottom-0 z-10 flex h-9 shrink-0 items-center gap-2 bg-canvas pr-1.5 pl-3 shadow-hairline-y";

/** Where the list comes: its header and rows in their places, grey if the wait is long enough to see. */
export function ReadingListPlace() {
  const lastSeen = useLastSeen();
  const files = useStore((s) => (s.data ? s.files.length : (lastSeen?.files ?? MOST)));
  return (
    <section aria-label="Review effort" aria-busy="true" className={LIST}>
      <header className={HEAD}>
        <Skeleton className="coming size-4" />
        <Skeleton className="coming w-40" />
      </header>
      <div aria-hidden className="@container/list coming pb-8 [--inset:12px]">
        <div className="flex h-8 items-end px-3 pb-2.5">
          <Skeleton className="w-24" />
        </div>
        {Array.from({ length: Math.min(files, MOST) }, (_, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: bars that never move
          <div key={i} className={`${ROW} hover:bg-transparent`}>
            <Skeleton className="size-4 rounded-chip" />
            <span style={{ width: `${40 + ((i * 17) % 45)}%` }}>
              <Skeleton />
            </span>
            <span className="hidden @lg/list:block" style={{ width: `${24 + ((i * 29) % 30)}%` }}>
              <Skeleton />
            </span>
          </div>
        ))}
      </div>
    </section>
  );
}

const NAME = { closely: "Look closely", code: "Code", skim: "Skim" };

/** The way in: the first file on the list you haven't viewed, and how many are left. */
function StartReading({ files, stages }: { files: ChangedFile[]; stages: Stage[] }) {
  const navigation = useService(INavigationService);
  const listed = useStore(listedOf);
  const shown = useMemo(() => new Set(listed.shown), [listed.shown]);
  const next = useMemo(() => nextToRead(stages, (path) => shown.has(path)), [stages, shown]);
  const left = files.length - listed.viewed;
  if (!next)
    return left === 0 ? (
      <span className="flex shrink-0 items-center gap-1.5 pr-1.5 text-caption text-green-ink">
        <CheckCircle width={14} height={14} />
        Every file viewed
      </span>
    ) : null;
  return (
    <button
      type="button"
      title={next}
      onClick={() => navigation.openPath(next)}
      className="flex h-6 shrink-0 items-center gap-2 rounded-control bg-surface px-2 text-caption shadow-raised hover:wash-hover active:scale-97"
    >
      <span className="font-medium text-ink">{listed.viewed ? "Continue reading" : "Start reading"}</span>
      <span className="text-ink-3 tabular-nums">{count(left)} left</span>
    </button>
  );
}

/** What can break: each file that something outside the change leans on, or nothing tests, and why. */
function Closely({ stage, rating, found }: { stage: Stage; rating: Rating; found: RatingRisk[] }) {
  return (
    <section aria-label={NAME.closely}>
      <Strip name={NAME.closely} files={stage.files} isRisk={rating.risks.length > 0}>
        <LookForRisks />
      </Strip>
      {found.map((r) => (
        <FoundLine key={`${r.path}:${r.kind}`} risk={r} />
      ))}
      <Some of={stage.files} noun="file" className={MORE}>
        {(f) => <FileLine key={f.path} file={f} rating={rating} />}
      </Some>
      {rating.risks.length ? null : (
        <Tooltip label={NO_RISKS_WHY}>
          <p className="flex h-7 w-fit items-center gap-2 px-3 text-body text-ink-2 @lg/list:gap-3">
            <ShieldCheck width={16} height={16} className="text-green" />
            Nothing stands out
          </p>
        </Tooltip>
      )}
    </section>
  );
}

/** What a stretch of the list is, over its rows. */
function Strip({
  name,
  files,
  isRisk = false,
  children,
}: {
  name: string;
  files: ChangedFile[];
  isRisk?: boolean;
  children?: ReactNode;
}) {
  const lines = files.reduce((n, f) => n + linesOf(f), 0);
  return (
    <div className="flex h-8 items-end gap-2 px-3 pb-1 text-caption not-first:mt-3">
      <h3 className={`font-medium ${isRisk ? "text-orange-ink" : "text-ink-2"}`}>{name}</h3>
      {files.length ? (
        <span className="text-ink-3 tabular-nums">
          {counted(files.length, "file")}, {counted(lines, "line")}
        </span>
      ) : null}
      <span className="flex-1" />
      {children ? <span className="-mb-1 flex">{children}</span> : null}
    </div>
  );
}

/* The picture, the name, what to know, then what every row counts, in columns down the whole list. */
const ROW =
  "group/row relative grid h-7 grid-cols-[16px_minmax(0,1fr)_auto_24px] items-center gap-x-2 pr-3 pl-(--inset) text-body hover:bg-hover @lg/list:grid-cols-[16px_minmax(0,14rem)_minmax(0,1fr)_auto_96px_24px] @lg/list:gap-x-3";
/** The whole row is this button; its box to tick, and a file's name in a group, lie over it. */
const COVER =
  "min-w-0 truncate text-left outline-none after:absolute after:inset-0 focus-visible:after:shadow-focus-field";
/** The row that asks for the rest of a list. */
const MORE =
  "flex h-7 w-full items-center pl-[calc(var(--inset)+24px)] text-left text-caption text-ink-3 outline-none hover:bg-hover hover:text-ink focus-visible:shadow-focus-field @lg/list:pl-[calc(var(--inset)+28px)]";

/** A part of the codebase, or a kind of file: what is in it, and how far you got. */
function GroupRow({ group }: { group: Part }) {
  const navigation = useService(INavigationService);
  const [isOpen, setIsOpen] = useState(false);
  const left = group.files.filter((f) => !f.viewed);
  const read = group.files.length - left.length;
  const add = group.files.reduce((n, f) => n + f.add, 0);
  const isOneFolder = new Set(group.files.map((f) => dirname(f.path))).size === 1;
  return (
    <>
      <div className={ROW}>
        <Disclosure open={isOpen} className="mx-auto text-ink-3" />
        <button
          type="button"
          data-row
          aria-expanded={isOpen}
          aria-label={`${group.name}, ${counted(group.lines, "line")}, ${read} of ${counted(group.files.length, "file")} viewed`}
          title={group.name}
          onClick={() => setIsOpen(!isOpen)}
          className={`${COVER} ${left.length ? "font-medium text-ink" : "text-ink-3"}`}
        >
          {group.name}
        </button>
        {/* As many names as there is room for: one that doesn't fit whole is left out. */}
        <span
          aria-hidden
          className="hidden h-6 min-w-0 flex-wrap items-center gap-x-3 overflow-hidden text-caption @lg/list:flex"
        >
          {left.slice(0, 5).map((f) => (
            <button
              key={f.path}
              type="button"
              tabIndex={-1}
              title={f.path}
              onClick={() => void navigation.openLocation({ path: f.path, line: 1 })}
              className="relative h-6 max-w-full truncate text-ink-3 hover:text-ink hover:underline"
            >
              {basename(f.path)}
            </button>
          ))}
        </span>
        <Marks files={group.files} />
        <Counts add={add} del={group.lines - add} />
        <Tick files={group.files} name={group.name} />
      </div>
      {isOpen ? (
        <div className="[--inset:36px]">
          <Some of={group.files} noun="file" className={MORE}>
            {(f) => <FileLine key={f.path} file={f} {...(isOneFolder ? { place: "" } : {})} />}
          </Some>
        </div>
      ) : null}
    </>
  );
}

/** A file: why to look at it where there is a reason, else where it is. It opens at the reason. */
function FileLine({
  file,
  rating,
  place,
}: {
  file: ChangedFile;
  rating?: Rating;
  /** Said when there is nothing else to say of it: its folder, unless every file around it is in that one. */
  place?: string;
}) {
  const navigation = useService(INavigationService);
  const review = useService(IReviewService);
  const reasons = reasonsOf(file, rating);
  const where = place ?? folderOf(file.path);
  const words = [...reasons.map((r) => [r.n, r.words].filter(Boolean).join(" ")), ...factsOf(file)];
  const risk = riskIn(file.path, rating);
  const open = () => {
    if (risk) navigation.openLocation(placeOf(risk));
    else navigation.openPath(file.path);
  };
  return (
    <div className={ROW} onPointerEnter={() => review.prepareFile(file.path)}>
      <FileIcon path={file.path} />
      <button
        type="button"
        data-row
        title={risk ? `${file.path}\n${riskWhy(risk)}` : file.path}
        aria-label={[file.path, `+${file.add} −${file.del}`, ...words].join(", ")}
        onClick={open}
        className={`${COVER} ${file.viewed ? "text-ink-3" : "text-ink"}`}
      >
        {basename(file.path)}
        {/* Where its place in the row is taken by a reason, the part it is in goes with its name. */}
        {reasons.length ? <span className="pl-2 text-caption text-ink-3">{areaOf(file.path)}</span> : null}
      </button>
      <span className="hidden min-w-0 truncate text-caption text-ink-3 @lg/list:block">
        {reasons.length
          ? reasons.map((r, i) => (
              <span key={r.words}>
                {i ? <span className="px-1.5">·</span> : null}
                <span className={`font-medium tabular-nums ${file.viewed ? "" : "text-orange-ink"}`}>{r.n}</span>{" "}
                {r.words}
              </span>
            ))
          : file.kind === "read"
            ? where
            : [KIND_NAME[file.kind], where].filter(Boolean).join(" · ")}
      </span>
      <Marks files={[file]} />
      <Counts add={file.add} del={file.del} />
      <Tick files={[file]} name={file.path} />
    </div>
  );
}

/** What a co-review found: it opens on the lines it cites. */
function FoundLine({ risk }: { risk: RatingRisk }) {
  const navigation = useService(INavigationService);
  if (risk.kind !== "found") return null;
  const more = risk.count > 1 ? `, and ${risk.count - 1} more` : "";
  return (
    <div className={ROW}>
      <Sparks width={16} height={16} className="text-accent-ink" />
      <button
        type="button"
        data-row
        title={risk.path}
        onClick={() => navigation.openLocation(placeOf(risk))}
        className={`${COVER} text-ink`}
      >
        {basename(risk.path)}
      </button>
      <span className="hidden truncate text-caption text-ink-2 @lg/list:col-span-4 @lg/list:block">
        {risk.said}
        {more}
      </span>
    </div>
  );
}

/** A count its column has room for: "2,374", then "20k". */
const wide = (n: number) => (n < 10_000 ? count(n) : shortCount(n));

/** Lines added and removed, each in its own column; coloured on the row under the pointer, as in the file list. */
const Counts = ({ add, del }: { add: number; del: number }) => (
  <span className="hidden grid-cols-2 text-right text-caption text-ink-3 tabular-nums @lg/list:grid">
    <span className="group-hover/row:text-green-ink">{add ? `+${wide(add)}` : null}</span>
    <span className="group-hover/row:text-red-ink">{del ? `−${wide(del)}` : null}</span>
  </span>
);

/** Viewed or not, and the way to say so from here, for a file or everything in a group. */
function Tick({ files, name }: { files: ChangedFile[]; name: string }) {
  const service = useService(IViewedService);
  const read = files.filter((f) => f.viewed).length;
  const isDone = read === files.length;
  const paths = files.map((f) => f.path);
  const label = isDone
    ? "Mark as not viewed"
    : files.length === 1
      ? "Mark as viewed"
      : `${read ? `${read} of ${files.length} viewed. ` : ""}Mark all ${files.length} as viewed`;
  return (
    <Tooltip label={label}>
      {/* biome-ignore lint/a11y/useSemanticElements: an input draws neither how far a group is nor its tick */}
      <button
        type="button"
        role="checkbox"
        aria-checked={isDone ? true : read ? "mixed" : false}
        aria-label={`Viewed ${name}`}
        onClick={() => service.markViewed(isDone ? paths : files.filter((f) => !f.viewed).map((f) => f.path), !isDone)}
        className="group/tick relative flex size-6 items-center justify-center rounded-control outline-none hover:bg-hover focus-visible:shadow-focus-field"
      >
        {isDone ? (
          <Check width={14} height={14} weight="bold" className="text-green" />
        ) : (
          <>
            <span className="flex group-hover/tick:opacity-0">
              <ProgressRing value={read / files.length} />
            </span>
            <Check
              width={14}
              height={14}
              weight="bold"
              className="absolute text-ink-2 opacity-0 group-hover/tick:opacity-100"
            />
          </>
        )}
      </button>
    </Tooltip>
  );
}

/** The file list's own icons, for a file named anywhere else: the same picture in the same colour. */
const { resolveIcon } = createFileTreeIconResolver({ set: "complete", colored: true });
const PICTURES = new Map(
  [...getBuiltInSpriteSheet("complete").matchAll(/<symbol id="([^"]+)" viewBox="([^"]+)">([\s\S]*?)<\/symbol>/g)].map(
    ([, name, viewBox, drawing]) => [name, { viewBox, drawing }],
  ),
);

/** Which colour (`styles/overview.css`) a kind of file is drawn in; grey for the rest. */
const HUES: Record<string, string[]> = {
  blue: ["biome", "c", "cpp", "docker", "python", "typescript", "vscode", "webpack"],
  cyan: ["go", "oxc", "react", "tailwind"],
  green: ["bash", "markdown", "svgo", "vue"],
  indigo: ["bootstrap", "css", "eslint", "terraform", "wasm"],
  orange: ["claude", "git", "html", "json", "rust", "svg", "swift", "zig", "zip"],
  pink: ["graphql", "image", "sass"],
  purple: ["astro", "database", "vite"],
  red: ["npm", "postcss", "ruby", "svelte", "yml"],
  teal: ["mcp", "prettier", "table"],
  yellow: ["babel", "browserslist", "javascript"],
};
const HUE = new Map(Object.entries(HUES).flatMap(([hue, kinds]) => kinds.map((kind) => [kind, hue])));

export function FileIcon({ path }: { path: string }) {
  const icon = resolveIcon("file-tree-icon-file", path);
  const picture = PICTURES.get(icon.name);
  const drawing = picture?.drawing;
  if (!picture || !drawing) return null;
  return (
    <svg
      aria-hidden="true"
      width={16}
      height={16}
      viewBox={picture.viewBox}
      data-file-hue={HUE.get(icon.token ?? "")}
      className="shrink-0 text-ink-3"
      // biome-ignore lint/security/noDangerouslySetInnerHtml: a drawing from the icon library, picked by name
      dangerouslySetInnerHTML={{ __html: drawing }}
    />
  );
}
