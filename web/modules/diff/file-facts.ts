import type { FileDiffMetadata } from "@pierre/diffs";
import { basename, dirname } from "~/shared/lib/words";

/** git's id for a file with nothing in it, however short it is written. */
const isEmptyBlob = (id: string | undefined) =>
  !!id && id.length >= 7 && "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".startsWith(id);
const runs = (mode: string | undefined) => mode === "100755";

type Changed = Pick<
  FileDiffMetadata,
  "name" | "prevName" | "type" | "mode" | "prevMode" | "prevObjectId" | "newObjectId"
>;

/** What happened to a file, as the icon over it says it (`NoLines.tsx`). */
export type Happened = "added" | "deleted" | "bytes" | "renamed" | "moved" | "mode" | "same";

export type FileFacts = {
  title: string;
  /** Why there is nothing to read, or what the change means. */
  about: string;
  happened: Happened;
  /** Its bytes changed, came or went: their sizes are worth telling. */
  isBinary: boolean;
  /** Where it was, for a file that moved or has a new name. */
  from: string | null;
  /** Whether it could be run as a program before and can now; null when that is as it was. */
  runs: { before: boolean; after: boolean } | null;
};

/** Empty files that do something by being there, by name. */
const MARKERS: Record<string, string> = {
  ".gitkeep": "It keeps its folder in git, which leaves empty folders out.",
  ".keep": "It keeps its folder in git, which leaves empty folders out.",
  "__init__.py": "It makes its folder a Python package.",
  "py.typed": "It tells type checkers this Python package has types.",
  ".nojekyll": "It tells GitHub Pages to publish the files as they are.",
};
const NOT_TEXT = "It isn't text, so there are no lines to compare.";

/** Where a renamed file was, and whether only its folder changed ("Moved"); null when it kept its path. */
export function renameOf(file: { name: string; prevName?: string }): { from: string; isMoved: boolean } | null {
  const from = file.prevName && file.prevName !== file.name ? file.prevName : null;
  return from ? { from, isMoved: basename(from) === basename(file.name) } : null;
}

/** What a change with no lines to show did to its file. */
export function fileFacts(file: Changed): FileFacts {
  const rename = renameOf(file);
  const from = rename?.from ?? null;
  const [before, after] = [runs(file.prevMode), runs(file.mode)];
  const mode = file.prevMode && file.mode && before !== after ? { before, after } : null;
  const base = { from, runs: mode, isBinary: false };
  if (file.type === "new" || file.type === "deleted") {
    const isNew = file.type === "new";
    const happened = isNew ? "added" : "deleted";
    if (isEmptyBlob(isNew ? file.newObjectId : file.prevObjectId)) {
      const marks = MARKERS[basename(file.name)];
      return isNew
        ? {
            ...base,
            title: "Added, with nothing in it",
            about: marks ?? "The file is empty, so there are no lines to review.",
            happened,
          }
        : {
            ...base,
            title: "Deleted, and it had nothing in it",
            about: marks ? `${marks} That goes with it.` : "The file was empty, so no lines went with it.",
            happened,
          };
    }
    return {
      ...base,
      isBinary: true,
      title: isNew ? "Binary file added" : "Binary file deleted",
      about: NOT_TEXT,
      happened,
    };
  }
  if (file.newObjectId && file.newObjectId !== file.prevObjectId)
    return { ...base, isBinary: true, title: "Binary file changed", about: NOT_TEXT, happened: "bytes" };
  if (rename) {
    return {
      ...base,
      title: `${rename.isMoved ? "Moved" : "Renamed"}, with nothing changed inside`,
      about: "Every line is as it was.",
      happened: rename.isMoved ? "moved" : "renamed",
    };
  }
  if (mode)
    return {
      ...base,
      title: mode.after ? "Made executable" : "No longer executable",
      about: `It can ${mode.after ? "now" : "no longer"} be run as a program. Every line is as it was.`,
      happened: "mode",
    };
  return { ...base, title: "No lines changed", about: "Every line is as it was.", happened: "same" };
}

/** The part of two paths that differs, between what they start and end with alike, in whole words. */
export function pathChange(from: string, to: string) {
  const most = Math.min(from.length, to.length);
  let start = 0;
  while (start < most && from[start] === to[start]) start++;
  while (start > 0 && /\w/.test(from[start - 1] ?? "")) start--;
  let end = 0;
  while (end < most - start && from.at(-1 - end) === to.at(-1 - end)) end++;
  while (end > 0 && /\w/.test(from.at(-end) ?? "") && /\w/.test((from.at(-end - 1) ?? "") + (to.at(-end - 1) ?? "")))
    end--;
  const cut = (path: string) => [
    path.slice(0, start),
    path.slice(start, path.length - end),
    path.slice(path.length - end),
  ];
  return { from: cut(from), to: cut(to) };
}

/** The images shown as pictures, not as a "binary files differ" diff (`image_type` in crates/nit/src/server/review.rs serves the same list). */
const IMAGE = /\.(png|jpe?g|gif|webp|avif|bmp|ico|svg)$/i;
export const isImage = (name: string) => IMAGE.test(name);
/** A changed picture with a before and an after, which a pixel diff can compare. */
export const hasPixelDiff = (file: FileDiffMetadata | null | undefined) =>
  !!file && isImage(file.name) && file.type !== "new" && file.type !== "deleted";

const MOST = 6;

/** How many folders two paths have in common: a moved file keeps most of them. */
function shared(a: string, b: string) {
  const [x, y] = [dirname(a).split("/").filter(Boolean), dirname(b).split("/").filter(Boolean)];
  return x.filter((part) => y.includes(part)).length;
}

const stem = (path: string) => basename(path).replace(/\..*$/, "").toLowerCase();

/**
 * Where a file that isn't there may have gone: the files with its name, the likeliest folder
 * first, then those with the name and another extension.
 */
export function namesakes(path: string, all: readonly string[]) {
  const name = basename(path);
  return all
    .filter((p) => p !== path && stem(p) === stem(path))
    .sort(
      (a, b) =>
        Number(basename(b) === name) - Number(basename(a) === name) ||
        shared(path, b) - shared(path, a) ||
        a.localeCompare(b),
    )
    .slice(0, MOST);
}
