import type { FileDiffMetadata } from "@pierre/diffs";
import { hasNewsAt } from "~/modules/ai/agent-news";
import { draftCountsOf } from "~/modules/comments/drafts";
import { stats } from "~/modules/review/lines";
import { fileIndexOf } from "~/modules/review/patch-files";
import { IReviewService } from "~/modules/review/review-service";
import { isIn } from "~/shared/lib/memo";
import { basename, folderOf, shortCount } from "~/shared/lib/words";
import { useService, useServices } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { RightClick } from "~/ui/Menu";
import { ChangedMark, countWidths, ViewedMark } from "./ChangedTree";
import { fileMenu } from "./file-menu";

const LETTER: Record<FileDiffMetadata["type"], { text: string; ink: string }> = {
  new: { text: "A", ink: "text-green" },
  deleted: { text: "D", ink: "text-red" },
  // Most files are: it goes without saying, as in the tree.
  change: { text: "", ink: "" },
  "rename-pure": { text: "R", ink: "text-accent-ink" },
  "rename-changed": { text: "R", ink: "text-accent-ink" },
};

/** Two columns that line up down the list, grey until you are on the row, as in the tree. */
function Counts({ add, del }: { add: number; del: number }) {
  const width = countWidths(useStore((s) => s.files));
  return (
    <>
      <span
        className="text-right text-ink-3 group-hover:text-green-ink group-aria-current:text-green-ink"
        style={{ minWidth: `${width.add}ch` }}
      >
        {add ? `+${shortCount(add)}` : null}
      </span>
      <span
        className="text-right text-ink-3 group-hover:text-red-ink group-aria-current:text-red-ink"
        style={{ minWidth: `${width.del}ch` }}
      >
        {del ? `−${shortCount(del)}` : null}
      </span>
    </>
  );
}

function Row({ index, hasLetters }: { index: number; hasLetters: boolean }) {
  const review = useService(IReviewService);
  const file = useStore((s) => s.files[index]);
  const current = useStore((s) => s.current === index);
  const viewed = useStore((s) => s.viewed.has(file.name));
  const changed = useStore((s) => s.changedSinceViewed.has(file.name));
  const drafts = useStore((s) => draftCountsOf(s.drafts).get(file.name) ?? 0);
  const news = useStore((s) => hasNewsAt(s, file.name));
  const { add, del } = stats(file);
  const folder = folderOf(file.name);
  const letter = LETTER[file.type];
  return (
    <button
      type="button"
      onPointerEnter={() => review.prepareFile(file.name)}
      onClick={() => review.openFile(index)}
      aria-current={current ? "true" : undefined}
      data-path={file.name}
      title={viewed ? `${file.name} · Viewed` : changed ? `${file.name} · Changed since you viewed it` : file.name}
      className="group flex h-6 w-full items-center gap-2 pr-3 pl-7.5 text-left text-body text-ink hover:bg-hover aria-current:bg-open-row"
    >
      <span className="min-w-0 flex-1 truncate">
        <span className={viewed && !current ? "text-ink-3" : ""}>{basename(file.name)}</span>
        {folder ? <span className="ml-1.5 text-caption text-ink-3">{folder}</span> : null}
      </span>
      {news ? <span title="Your agent changed it" className="size-1.75 shrink-0 rounded-full bg-accent" /> : null}
      {viewed ? (
        <ViewedMark />
      ) : changed ? (
        <ChangedMark />
      ) : (
        <span className="flex shrink-0 gap-2 font-mono text-micro">
          {drafts ? <span className="text-orange">{drafts}</span> : null}
          <Counts add={add} del={del} />
        </span>
      )}
      {hasLetters ? (
        <span className={`w-2 shrink-0 text-center font-mono text-micro ${letter.ink}`}>{letter.text}</span>
      ) : null}
    </button>
  );
}

/**
 * The files in the order Claude suggests reading them: chapters of a few files that belong
 * together, the heart of the change first. j / k walk it in this order.
 */
export function GuideList({ paths }: { paths: string[] }) {
  const guide = useStore((s) => s.data?.guide);
  const files = useStore((s) => s.files);
  // Only the files the list shows, as in the tree.
  const chapters = (guide ?? [])
    .map((c) => ({
      ...c,
      rows: c.files
        .filter((n) => isIn(paths, n))
        .map((n) => fileIndexOf(files, n))
        .filter((i) => i >= 0),
    }))
    .filter((c) => c.rows.length);
  const hasLetters = files.some((f) => f.type !== "change");
  const services = useServices();
  return (
    <RightClick
      resolve={(target) => {
        const path = target.closest<HTMLElement>("[data-path]")?.dataset.path;
        return path ? fileMenu(path, services) : null;
      }}
      className="flex min-h-0 flex-1 flex-col"
    >
      <nav aria-label="Files in reading order" className="min-h-0 flex-1 scrolls pb-2">
        {chapters.map((c, n) => (
          <section key={c.title} className="pt-2">
            <h3 className="flex items-baseline gap-2 px-3 text-caption font-medium text-ink">
              <span className="w-2.5 shrink-0 text-ink-3 tabular-nums">{n + 1}</span>
              <span className="min-w-0">{c.title}</span>
            </h3>
            <p className="mb-1 pr-3 pl-7.5 text-caption leading-4 text-ink-3">{c.why}</p>
            {c.rows.map((i) => (
              <Row key={i} index={i} hasLetters={hasLetters} />
            ))}
          </section>
        ))}
      </nav>
    </RightClick>
  );
}
