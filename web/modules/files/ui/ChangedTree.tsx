import type { FileDiffMetadata } from "@pierre/diffs";
import { type FileTreeRowDecoration, type GitStatus, preparePresortedFileTreeInput } from "@pierre/trees";
import { FileTree, useFileTree, useFileTreeSearch } from "@pierre/trees/react";
import { useQueries } from "@tanstack/react-query";
import { useEffect, useMemo, useRef } from "react";
import { hasNewsAt, newsPaths } from "~/modules/ai/agent-news";
import { draftTallyAt } from "~/modules/comments/drafts";
import { isLockfile, packageCounts } from "~/modules/diff/ui/LockfileChanges";
import { mergeCheck, useMergeCheck } from "~/modules/pull-request/merge-steps";
import { stats } from "~/modules/review/lines";
import { INavigationService } from "~/modules/review/navigation-service";
import { fileAt, fileIndexOf } from "~/modules/review/patch-files";
import { ratingNow, useRating } from "~/modules/review/rated";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { IViewedService } from "~/modules/review/viewed-service";
import { isIn, itemAt, oncePer } from "~/shared/lib/memo";
import { count, counted, shortCount } from "~/shared/lib/words";
import { lockfileQuery, queryClient } from "~/shared/server/query";
import type { LockfileChanges } from "~/shared/server/repo";
import { IClipboardService } from "~/shared/services/notification-service";
import type { ServiceAccessor } from "~/shared/state/service";
import { useService, useServices, useStoreSelector } from "~/shared/state/service";
import { getState, type State, setState, store, useStore } from "~/shared/state/state";
import { CheckCircle, Copy } from "~/ui/icons";
import { type MenuItem, RightClick } from "~/ui/Menu";
import { STATUS_NAMES, withTools } from "../tree-look";
import { fileMenu, inFileManager } from "./file-menu";
import { folderItem, foldersOf, letGoOfTree, pickOnly, TREE_OPTIONS, useTreeHandle } from "./tree-parts";

const STATUS: Record<FileDiffMetadata["type"], GitStatus> = {
  new: "added",
  deleted: "deleted",
  change: "modified",
  "rename-pure": "renamed",
  "rename-changed": "renamed",
};

export const statusOf = (files: FileDiffMetadata[]) => files.map((f) => ({ path: f.name, status: STATUS[f.type] }));

/** Whether two path lists have the same files in the same order. */
export function samePaths(a: readonly string[], b: readonly string[]) {
  return a === b || (a.length === b.length && a.every((path, i) => path === b[i]));
}

/** How many characters the counts of these files take, so the rows' line up in two columns. */
export const countWidths = oncePer((files: FileDiffMetadata[]) => {
  // Each count once: thousands of files share a few hundred of them.
  const [adds, dels] = [new Set<number>(), new Set<number>()];
  for (const file of files) {
    const { add, del } = stats(file);
    adds.add(add);
    dels.add(del);
  }
  const widest = (counts: Set<number>) => {
    let most = 0;
    for (const n of counts) if (n) most = Math.max(most, shortCount(n).length + 1);
    return most;
  };
  return { add: widest(adds), del: widest(dels) };
});

/**
 * Whether the tree would draw these the same: a file whose text came in is a new object with the
 * name, type and counts it had, and one comes with each file you open. Asked on every change of
 * state, so the answer for a list is kept.
 */
function isSameToTree(a: FileDiffMetadata[], b: FileDiffMetadata[]) {
  if (a === b || drawnAs.get(b) === a) return true;
  if (a.length !== b.length) return false;
  const isSame = a.every((x, i) => {
    const y = b[i];
    if (!y) return false;
    if (x === y) return true;
    if (x.name !== y.name || x.type !== y.type) return false;
    const [was, now] = [stats(x), stats(y)];
    return was.add === now.add && was.del === now.del;
  });
  if (isSame) drawnAs.set(b, a);
  return isSame;
}
/** A list of files, and the earlier one the tree draws it as. */
const drawnAs = new WeakMap<FileDiffMetadata[], FileDiffMetadata[]>();

/** Draft count, then +/−; a viewed file shows a check and greys its counts. Reads the live store. */
function decoration({ item }: { item: { path: string; kind: string } }): FileTreeRowDecoration | null {
  if (item.kind !== "file") return null;
  const s = getState();
  const file = fileAt(s.files, item.path);
  if (!file) return null;
  const { add, del } = stats(file);
  // Viewed is the one thing to see at a glance: a check replaces the counts, and the name steps back.
  const seen = s.viewed.has(item.path)
    ? { icon: "nit-viewed", said: "Viewed" }
    : // Viewed once, changed since: a hollow mark says "look again".
      s.changedSinceViewed.has(item.path)
      ? { icon: "nit-changed", said: "Changed since you viewed it" }
      : null;
  if (seen) {
    const read = itemAt(s.data?.coreview?.covered, item.path);
    const said = [
      hasNewsAt(s, item.path) ? "Your agent changed it" : "",
      seen.said,
      `+${add} −${del}`,
      read ? `AI read it: ${read.note}` : "",
    ];
    return { icon: { name: seen.icon, width: 14, height: 14 }, title: said.filter(Boolean).join(" · ") };
  }
  const facts = factsAt(s, file);
  const parts = facts.flatMap((f) => f.marks ?? []);
  const title = facts
    .map((f) => f.said)
    .filter(Boolean)
    .join(" · ");
  return { text: parts.map((p) => p.text).join(""), parts, title };
}

type Mark = { text: string; color?: string };
/** One thing a row knows of its file: the words its title says, and the marks before its counts. */
type Fact = { said?: string; marks?: Mark[] };

/** What a row says of a changed file you haven't viewed, in the order its marks are drawn. */
function factsAt(s: State, file: FileDiffMetadata): Fact[] {
  const path = file.name;
  const { add, del } = stats(file);
  // The co-review's findings that still wait for your answer, apart from your own comments.
  const { comments: drafts, findings } = draftTallyAt(s.drafts, path);
  const merge = mergeCheck(s);
  const conflict = !!itemAt(merge?.conflicts, path);
  // What the rating found here: places outside the change it reaches, code no test uses, a
  // migration dated too early. Orange, like the rating's risk row.
  const risk = itemAt(ratingNow(s)?.atRisk, path);
  // The last co-review read it: a small accent mark before the counts, what it checked last in the
  // title. One it should have read and didn't say it did gets a hollow mark instead.
  const read = itemAt(s.data?.coreview?.covered, path);
  const unread = isIn(s.data?.coreview?.unread, path);
  // Your coding agent changed it, and you haven't looked at that yet. It outranks AI's read mark.
  const news = hasNewsAt(s, path);
  const width = countWidths(s.files);
  const packages = packagesOf(s.rev, file);
  const facts: (Fact | false | undefined)[] = [
    news && { said: "Your agent changed it", marks: [{ text: "●  ", color: "var(--accent)" }] },
    conflict && { said: `Would conflict with ${merge?.base}`, marks: [{ text: "!  ", color: "var(--red)" }] },
    findings
      ? {
          said: `${counted(findings, "finding")} to answer`,
          marks: [{ text: `✦${findings}  `, color: "var(--accent-ink)" }],
        }
      : unread
        ? { marks: [{ text: "○  ", color: "var(--orange)" }] }
        : read && !news && { marks: [{ text: "•  ", color: "var(--accent-ink)" }] },
    !!drafts && {
      said: counted(drafts, "pending comment"),
      marks: [{ text: `${drafts}  `, color: "var(--orange)" }],
    },
    risk?.backdated && {
      said: "Migration dated before the base's newest",
      marks: [{ text: "!  ", color: "var(--orange)" }],
    },
    // One mark: what it reaches outside the change, else that no test covers it. The title says both.
    !!risk?.uses && {
      said: `Reaches ${counted(risk.uses, "place")} outside the change`,
      marks: [{ text: `↗${risk.uses}  `, color: "var(--orange)" }],
    },
    !!risk?.untested && {
      said: `${counted(risk.untested, "changed declaration")} no test uses`,
      marks: risk.uses ? [] : [{ text: "◌  ", color: "var(--orange)" }],
    },
    {
      ...(packages ? { said: `Packages: ${packageCounts(packages)}` } : {}),
      marks: packages ? packageParts(packages, width) : lineParts(add, del, width),
    },
    !!(add || del) && { said: `+${count(add)} −${count(del)}${packages ? " lines" : ""}` },
    // What AI read is said last; its mark came before the comments'.
    (read || unread) && { said: read ? `AI read it: ${read.note}` : "AI didn't say it read it" },
  ];
  return facts.filter((f): f is Fact => !!f);
}

/** A lockfile's packages, once read and if any changed; its rows show them in place of its line counts. */
function packagesOf(rev: string, file: FileDiffMetadata) {
  if (!isLockfile(file.name)) return null;
  const changes = queryClient.getQueryData(lockfileQuery(rev, file.name, file.prevName).queryKey);
  return changes && (changes.added.length || changes.removed.length || changes.updated.length) ? changes : null;
}

type Widths = { add: number; del: number };

function lineParts(add: number, del: number, width: Widths) {
  return [
    { text: (add ? `+${shortCount(add)}` : "").padStart(width.add), color: "var(--count-add)" },
    ...(width.add && width.del ? [{ text: " " }] : []),
    { text: (del ? `−${shortCount(del)}` : "").padStart(width.del), color: "var(--count-del)" },
  ];
}

/** Packages added, updated and removed, in the room the line counts take: "+3 ~1 −1". */
function packageParts({ added, updated, removed }: LockfileChanges, width: Widths) {
  const parts = [
    { text: added.length ? `+${shortCount(added.length)}` : "", color: "var(--count-add)" },
    { text: updated.length ? `~${shortCount(updated.length)}` : "", color: "var(--accent-ink)" },
    { text: removed.length ? `−${shortCount(removed.length)}` : "", color: "var(--count-del)" },
  ].filter((p) => p.text);
  const spaced = parts.flatMap((p, i) => (i ? [{ text: " " }, p] : [p]));
  const room = width.add + (width.add && width.del ? 1 : 0) + width.del;
  const used = spaced.reduce((n, p) => n + p.text.length, 0);
  return used < room ? [{ text: " ".repeat(room - used) }, ...spaced] : spaced;
}

/** The tree's marks for a viewed file and one changed since, drawn where the tree's sprite isn't. */
export const ViewedMark = () => (
  <svg viewBox="0 0 16 16" width={14} height={14} className="shrink-0">
    <title>Viewed</title>
    <path
      d="M3.5 8.5l3 3 6-7"
      fill="none"
      stroke="var(--green)"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
);
export const ChangedMark = () => (
  <svg viewBox="0 0 16 16" width={14} height={14} className="shrink-0">
    <title>Changed since you viewed it</title>
    <circle cx="8" cy="8" r="6.2" fill="none" stroke="var(--orange)" strokeWidth="1.6" />
    <circle cx="8" cy="8" r="2.4" fill="var(--orange)" />
  </svg>
);

const SPRITE = `<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0" aria-hidden="true" style="position:absolute"><symbol id="nit-viewed" viewBox="0 0 16 16">
<path d="M3.5 8.5l3 3 6-7" fill="none" stroke="var(--green)" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>
</symbol><symbol id="nit-changed" viewBox="0 0 16 16">
<circle cx="8" cy="8" r="6.2" fill="none" stroke="var(--orange)" stroke-width="1.6"/>
<circle cx="8" cy="8" r="2.4" fill="var(--orange)"/>
</symbol></svg>`;

/** Right-click on a row: a file's actions, or marking a whole folder viewed. */
function treeMenu(target: Element, services: ServiceAccessor): MenuItem[] | null {
  const row = target.closest<HTMLElement>("[data-item-path]");
  const path = row?.dataset["itemPath"]?.replace(/\/$/, "");
  if (!row || !path) return null;
  const s = getState();
  if (row.dataset["itemType"] !== "file") {
    const inside = s.files.map((f) => f.name).filter((n) => n.startsWith(`${path}/`));
    const all = inside.length > 0 && inside.every((n) => s.viewed.has(n));
    return [
      {
        label: all ? "Mark folder as not viewed" : `Mark ${inside.length} files as viewed`,
        icon: <CheckCircle />,
        run: () => services.get(IViewedService).markViewed(inside, !all),
      },
      { label: "Copy folder path", icon: <Copy />, run: () => services.get(IClipboardService).copy(path, "the path") },
      inFileManager(path, services),
    ];
  }
  return fileMenu(path, services);
}

/**
 * The changed file on screen, which is the row picked in the tree. None while a file outside the
 * review is open: a row picked then opens its diff in that file's place, whoever picked it.
 */
const fileOnScreen = (s: State) => (s.browse ? undefined : currentFileOf(s)?.name);

/** Reads the lockfiles' packages for their rows; a key that changes when any of them comes in. */
function usePackageCounts(files: FileDiffMetadata[]) {
  const rev = useStore((s) => s.rev);
  return useQueries({
    queries: files.filter((f) => isLockfile(f.name)).map((f) => lockfileQuery(rev, f.name, f.prevName)),
    combine: (results) => results.map((r) => (r.data ? packageCounts(r.data) : "")).join("|"),
  });
}

/** The review's changed files the list shows, `paths`, as a tree (Pierre Trees). Selecting a file opens it. */
export function ChangedTree({ paths }: { paths: string[] }) {
  const navigation = useService(INavigationService);
  const review = useService(IReviewService);
  const services = useServices();
  const files = useStoreSelector(store, (s) => s.files, isSameToTree);
  const current = useStore(fileOnScreen);
  const viewed = useStore((s) => s.viewed);
  const packages = usePackageCounts(files);
  const changedSinceViewed = useStore((s) => s.changedSinceViewed);
  // Which files have drafts, not the drafts: typing in one replaces the list.
  const drafts = useStore((s) => s.drafts.map((d) => d.path).join("\n"));
  const news = useStore((s) => newsPaths(s).join("\n"));
  const merge = useMergeCheck();
  const coreview = useStore((s) => s.data?.coreview?.at);
  const rating = useRating();

  // The store already keeps files in the tree's own order (lines.inTreeOrder): hand the tree
  // that order prepared, so it skips shaping and sorting the paths again. Keep it for this path
  // list: another object is another list to the tree.
  const preparedInput = useMemo(() => preparePresortedFileTreeInput(paths), [paths]);
  const status = useMemo(() => {
    const inTree = new Set(paths);
    return statusOf(files.filter((f) => inTree.has(f.name)));
  }, [files, paths]);
  const hasStatuses = status.some((f) => f.status !== "modified");
  const { model } = useFileTree({
    ...TREE_OPTIONS,
    preparedInput,
    labels: {
      searchPlaceholder: "Filter files",
      gitStatusTitles: STATUS_NAMES,
      containsGitStatusTitle: "", // every folder here has changes
    },
    initialExpansion: "open",
    gitStatus: status,
    renderRowDecoration: decoration,
    icons: { ...TREE_OPTIONS.icons, spriteSheet: SPRITE },
    onSelectionChange: (paths) => {
      const path = paths.at(-1);
      const s = getState();
      if (path && folderItem(model, path)) return pickOnly(model, fileOnScreen(s));
      const index = fileIndexOf(s.files, path);
      if (index === -1 || (index === s.current && !s.browse)) return;
      review.openFile(index);
      letGoOfTree(model);
    },
  });

  const search = useFileTreeSearch(model);
  const q = search.value?.trim() ?? "";
  const names = useMemo(() => new Set(files.map((f) => f.name)), [files]);
  // Matches include the folders that hold them; a match means a file.
  const firstMatch = q ? search.matchingPaths.find((p) => names.has(p)) : undefined;
  const none = !!q && !firstMatch;
  // Enter opens the focused row: keep it on a matching file as the query changes.
  useEffect(() => {
    const focused = model.getFocusedPath();
    if (firstMatch && !(focused && names.has(focused) && search.matchingPaths.includes(focused)))
      model.focusPath(firstMatch);
  }, [model, firstMatch, names, search.matchingPaths]);
  // While a file outside the review is open, picking a row would open its diff in that file's place.
  useTreeHandle(model, paths, { canPick: () => !getState().browse });
  const searchRepo = () => {
    setState((s) => ({ search: { ...s.search, query: q } }));
    model.closeSearch();
    navigation.openSearch();
  };

  // A new patch (a reload that changed files) replaces the tree's paths and statuses. The tree
  // opens every folder of new paths: the ones you closed are closed again.
  const applied = useRef(paths); // the tree was created with these paths: no reset on mount
  useEffect(() => {
    if (!samePaths(applied.current, paths)) {
      const closed = foldersOf(applied.current).filter((f) => folderItem(model, f)?.isExpanded() === false);
      model.resetPaths({ preparedInput });
      for (const folder of closed) folderItem(model, folder)?.collapse();
    }
    applied.current = paths;
    model.setGitStatus(status);
  }, [model, preparedInput, paths, status]);

  // Drafts, viewed and AI-read marks live in the decorations, which read the store when drawn.
  // biome-ignore lint/correctness/useExhaustiveDependencies: redraw when either changes
  useEffect(() => {
    model.setComposition(model.getComposition());
  }, [model, viewed, changedSinceViewed, drafts, news, files, merge, coreview, rating, packages]);

  // Keyboard and palette moves select the file in the tree and keep it in view.
  // biome-ignore lint/correctness/useExhaustiveDependencies: files changing can re-add the path
  useEffect(() => {
    pickOnly(model, current);
    if (!current) return;
    model.focusPath(current); // the tree's own focus, so a redraw can't re-select an old row
    model.scrollToPath(current, { focus: false, offset: "nearest" });
  }, [model, current, files]);

  return (
    <RightClick resolve={(target) => treeMenu(target, services)} className="flex min-h-0 flex-1 flex-col">
      <FileTree
        model={model}
        onPointerOver={(e) => {
          const target = e.nativeEvent.composedPath()[0];
          const row = target instanceof Element ? target.closest<HTMLElement>("[data-item-path]") : null;
          if (row?.dataset["itemPath"]) review.prepareFile(row.dataset["itemPath"]);
        }}
        className={`nit-changed min-h-0 ${hasStatuses ? "nit-statuses" : ""} ${none ? "nit-no-match h-9 flex-none" : "flex-1"}`}
        style={withTools(3)}
      />
      {none ? (
        <p className="px-3 pt-0.5 text-caption leading-relaxed text-ink-3">
          No changed file matches “{q}”. {/* Keeps the tree's search box focused, so Esc still clears it. */}
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={searchRepo}
            className="text-accent-ink underline-offset-2 hover:underline"
          >
            Search the repository
          </button>
        </p>
      ) : null}
    </RightClick>
  );
}
