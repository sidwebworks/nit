import { type FileDiffMetadata, INDEX_LINE_METADATA, processFile } from "@pierre/diffs";
import { oncePer } from "~/shared/lib/memo";
import type { PatchFile } from "~/shared/server/wire";

/** What parsing a file's hunks fills in; everything else comes from its header. */
const LINES = [
  "hunks",
  "splitLineCount",
  "unifiedLineCount",
  "additionLines",
  "deletionLines",
  "additionCharacterCount",
  "deletionCharacterCount",
] as const;

type LineField = (typeof LINES)[number];

/** Each file's added and removed line counts, known before its hunks are parsed. */
const counts = new WeakMap<FileDiffMetadata, { add: number; del: number }>();

/** A file's added and removed line counts, if they were counted without parsing it. */
export const countsOf = (file: FileDiffMetadata) => counts.get(file);

/**
 * Walks the patch once for `part`: each call says how often it was found since the last call,
 * before `to`. One walk for all files: searching from each file afresh rescans to the next hit,
 * which for a review of only new files (no line starts with "-") is the rest of the patch.
 */
function counter(patch: string, part: string) {
  let at = patch.indexOf(part);
  return (to: number) => {
    let n = 0;
    for (; at !== -1 && at < to; at = patch.indexOf(part, at + 1)) n++;
    return n;
  };
}

/**
 * A git patch cut into its files' parts as the server cuts it (`parts_of` in `review.rs`): from
 * one `diff --git` line to the next, each file's header up to its first hunk, the hunks' lines
 * that start with + and −, and the whole part.
 */
export function patchParts(patch: string): (PatchFile & { text: string })[] {
  const starts = patch.startsWith("diff --git") ? [0] : [];
  for (let at = patch.indexOf("\ndiff --git"); at !== -1; at = patch.indexOf("\ndiff --git", at + 1))
    starts.push(at + 1);
  const [added, removed] = [counter(patch, "\n+"), counter(patch, "\n-")];
  let firstHunk = patch.indexOf("\n@@ ");
  return starts.map((start, i) => {
    const end = starts[i + 1] ?? patch.length;
    if (firstHunk !== -1 && firstHunk < start) firstHunk = patch.indexOf("\n@@ ", start);
    const body = firstHunk === -1 || firstHunk >= end ? end : firstHunk + 1;
    // The header's ---/+++ lines aren't counted; the hunks' lines start after the newline at body - 1.
    added(body - 1);
    removed(body - 1);
    return {
      head: patch.slice(start, body),
      add: added(end - 1),
      del: removed(end - 1),
      text: patch.slice(start, end),
    };
  });
}

/**
 * A review's files, as Pierre's `parsePatchFiles` reads them, from the server's list of their parts:
 * each file's header is read up front and its hunks the first time something reads them (the whole
 * patch of a 100,000-file review took 1.5 s to parse). A small patch comes with the list (`addWhole`).
 * A big one's parts come a few at a time (`add`), as their files are about to be shown. A file read
 * before its part came reads as its header alone, and is made again once it is in (`arrived`), so
 * what drew it draws it again.
 */
export class PatchParts {
  /** The files, in the patch's order. */
  readonly files: FileDiffMetadata[] = [];
  private readonly texts: (string | undefined)[];
  /** Each file's place in the server's list. */
  private readonly places = new WeakMap<FileDiffMetadata, number>();
  private readonly missed = new Set<FileDiffMetadata>();
  /** What a file's lazy fields parse from, and what they read as before its part is in. */
  private readonly deferred = new WeakMap<FileDiffMetadata, { i: number; header: FileDiffMetadata }>();
  private readonly accessors: Record<LineField, PropertyDescriptor>;

  constructor(
    private readonly list: readonly PatchFile[],
    /** The patch's fingerprint: what its parts are asked for by, and its files' cache keys. */
    readonly rev: string,
    patch: string | null,
  ) {
    this.texts = Array.from({ length: list.length }, () => undefined);
    const parts = this;
    this.accessors = Object.fromEntries(
      LINES.map((key) => [
        key,
        {
          get(this: FileDiffMetadata) {
            return parts.readField(this, key);
          },
          set(this: FileDiffMetadata, value: unknown) {
            parts.writeField(this, key, value);
          },
          enumerable: true,
          configurable: true,
        },
      ]),
    ) as Record<LineField, PropertyDescriptor>;
    for (let i = 0; i < list.length; i++) {
      const file = this.createFile(i);
      if (file) this.files.push(file);
    }
    if (patch !== null) this.addWhole(patch);
  }

  /** Whether every file's part is here. */
  get complete() {
    return this.list.every((f, i) => this.texts[i] !== undefined || f.add + f.del === 0);
  }

  /** The places in the list of these files whose lines aren't here yet. */
  lacking(files: readonly (FileDiffMetadata | undefined)[]): number[] {
    const places = files.map((f) => (f ? this.places.get(f) : undefined));
    return places.filter((i): i is number => {
      if (i === undefined) return false;
      const file = this.list[i];
      return this.texts[i] === undefined && !!file && file.add + file.del > 0;
    });
  }

  /** The part of the file at place `i` in the list. */
  add(i: number, text: string) {
    if (this.texts[i] !== undefined) return;
    const file = this.list[i];
    // A file with no changed lines is read from its header alone: its part's text is never used.
    if (!file || file.add + file.del === 0) return;
    this.texts[i] = text;
  }

  /** The whole patch: false, and nothing taken, when it isn't the one the list was made from. */
  addWhole(patch: string) {
    const parts = patchParts(patch);
    if (parts.length !== this.list.length || parts.some((p, i) => p.head !== this.list[i]?.head)) return false;
    for (const [i, p] of parts.entries()) this.add(i, p.text);
    return true;
  }

  /** Files read before their lines came that have them now, each with a new copy to draw. */
  arrived() {
    const now = new Map<FileDiffMetadata, FileDiffMetadata>();
    for (const file of this.missed) {
      const i = this.places.get(file) as number;
      if (this.texts[i] === undefined) continue;
      this.missed.delete(file);
      const again = this.createFile(i);
      if (again) now.set(file, again);
    }
    return now;
  }

  /**
   * Lets go of a file's part text and parsed hunks: a file outside what is shown keeps neither.
   * Its part can be asked for again (`lacking` reports it, and `arrived` hands back a new copy if
   * its lines are read while it is gone). Returns whether it had a part to let go of.
   */
  forget(file: FileDiffMetadata): boolean {
    const i = this.places.get(file);
    if (i === undefined) return false;
    const had = this.texts[i] !== undefined;
    this.texts[i] = undefined;
    this.missed.delete(file);
    if (this.deferred.has(file)) for (const key of LINES) Object.defineProperty(file, key, this.accessors[key]);
    return had;
  }

  private createFile(i: number) {
    const entry = this.list[i];
    if (!entry) return undefined;
    const { head, add, del } = entry;
    const cacheKey = `p${this.rev}-${i}`;
    const file = plainHeader(head, cacheKey) ?? processFile(head, { cacheKey, isGitDiff: true });
    if (!file) return undefined;
    // A new or deleted file's patch already holds every line of it. Pierre won't hydrate those (and
    // needn't); left partial, suggestions and the whole-file view refused them.
    if (file.type === "new" || file.type === "deleted") file.isPartial = false;
    counts.set(file, { add, del });
    this.places.set(file, i);
    if (add + del > 0) this.defer(file, i);
    return file;
  }

  /** Puts off parsing a file's hunks until one of the fields they fill is read or written. */
  private defer(file: FileDiffMetadata, i: number) {
    this.deferred.set(file, { i, header: { ...file } });
    for (const key of LINES) Object.defineProperty(file, key, this.accessors[key]);
  }

  private readField(file: FileDiffMetadata, key: LineField): unknown {
    const state = this.deferred.get(file);
    if (!state) return file[key];
    const text = this.texts[state.i];
    if (text === undefined) {
      this.missed.add(file);
      return state.header[key];
    }
    this.loadField(file, state, text);
    return file[key];
  }

  private writeField(file: FileDiffMetadata, key: LineField, value: unknown) {
    const state = this.deferred.get(file);
    if (state) {
      const text = this.texts[state.i];
      if (text !== undefined) this.loadField(file, state, text);
    }
    Object.defineProperty(file, key, { value, writable: true, enumerable: true, configurable: true });
  }

  private loadField(file: FileDiffMetadata, state: { i: number; header: FileDiffMetadata }, text: string) {
    const full =
      processFile(text, {
        ...(file.cacheKey !== undefined ? { cacheKey: file.cacheKey } : {}),
        isGitDiff: true,
      }) ?? state.header;
    for (const key of LINES)
      Object.defineProperty(file, key, { value: full[key], writable: true, enumerable: true, configurable: true });
  }
}

/**
 * A plain header (a file changed, added or removed, its names unquoted and its mode unchanged) read
 * as Pierre's `processFile` reads it, without copying each field out of the patch: Pierre's copies
 * (a TextEncoder round trip each) were most of reading 100,000 headers. Null for any other header,
 * which Pierre reads.
 */
export function plainHeader(header: string, cacheKey: string): FileDiffMetadata | null {
  if (header.includes('"') || header.includes("\t") || header.includes("\r")) return null;
  const lines = header.split("\n");
  const line1 = lines[1];
  if (line1 === undefined) return null;
  const added = line1.startsWith("new file mode ");
  const removed = line1.startsWith("deleted file mode ");
  const at = added || removed ? 2 : 1;
  if (lines.length !== at + 4 || lines[at + 3] !== "") return null;
  const indexLine = lines[at];
  const [old, now] = [lines[at + 1], lines[at + 2]];
  if (indexLine === undefined || old === undefined || now === undefined) return null;
  const index = indexLine.match(INDEX_LINE_METADATA);
  if (!index || !old.startsWith("--- ") || !now.startsWith("+++ ")) return null;
  const [, prevObjectId, newObjectId, mode] = index;
  if (prevObjectId === undefined || newObjectId === undefined) return null;
  const nameOf = (line: string) => {
    const name = line.slice(4).trim();
    return name.startsWith("a/") || name.startsWith("b/") ? name.slice(2) : name;
  };
  const [oldName, newName] = [nameOf(old), nameOf(now)];
  return {
    name: newName === "/dev/null" ? oldName : newName,
    type: added ? "new" : removed ? "deleted" : "change",
    hunks: [],
    splitLineCount: 0,
    unifiedLineCount: 0,
    isPartial: true,
    additionLines: [],
    deletionLines: [],
    additionCharacterCount: 0,
    deletionCharacterCount: 0,
    cacheKey,
    prevObjectId,
    newObjectId,
    ...(mode || at === 2 ? { mode: mode ?? line1.slice(added ? 13 : 17).trim() } : {}),
  };
}

const indexesOf = oncePer((files: readonly FileDiffMetadata[]) => {
  const by = new Map<string, number>();
  files.forEach((file, i) => {
    if (!by.has(file.name)) by.set(file.name, i);
  });
  return by;
});

/** Where the file at `path` is in `files`, -1 when it isn't. */
export const fileIndexOf = (files: readonly FileDiffMetadata[], path: string | undefined): number =>
  path === undefined ? -1 : (indexesOf(files).get(path) ?? -1);

/** The file at `path`, if the review has it. */
export const fileAt = (files: readonly FileDiffMetadata[], path: string | undefined): FileDiffMetadata | undefined =>
  files[fileIndexOf(files, path)];
