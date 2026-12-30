import { useState } from "react";
import { isImage } from "~/modules/diff/file-facts";
import { PlainDiff } from "~/modules/diff/ui/pool";
import { reviewApi } from "~/shared/server/api";
import type { ConflictFile } from "~/shared/server/nit";
import type { ConflictVersion } from "~/shared/server/repo";
import { Button } from "~/ui/Button";
import { fileSize } from "~/ui/files";
import { Kbd } from "~/ui/Tooltip";
import { sidesOf } from "../session";
import { nameOf, type Operation } from "../sides";
import { Counts, LaneHead, useVersionDiff } from "./LaneHead";
import { useCodeStyle } from "./MergedFile";

type SideName = "ours" | "theirs";

/** What happened, in a line: the lanes under it show it. */
function whatHappened(file: ConflictFile, op: Operation) {
  const [ours, theirs] = [nameOf(op.ours), nameOf(op.theirs)];
  if (file.generated) return "A tool writes this file. Take either side to go on, then run the tool again.";
  switch (file.kind) {
    case "deleted-by-them":
      return `${theirs} deleted this file and ${ours} changed it.`;
    case "deleted-by-us":
      return `${ours} deleted this file and ${theirs} changed it.`;
    case "added-by-us":
      return `Only ${ours} has this file. ${theirs} may have it under another name.`;
    case "added-by-them":
      return `Only ${theirs} has this file. ${ours} may have it under another name.`;
    case "both-deleted":
      return "Both sides renamed this file, each to a different name.";
    default:
      return "Both sides changed this file, and it can't be merged by lines. Keep one.";
  }
}

/**
 * A path taken whole, because a side deleted it, a tool writes it, or it has no lines: the two
 * sides next to each other, each with what it did to the file, and the choice at its head.
 */
export function WholeFile({
  file,
  op,
  narrow,
  onTake,
}: {
  file: ConflictFile;
  op: Operation;
  narrow: boolean;
  onTake: (side: SideName | "delete") => void;
}) {
  const style = useCodeStyle(999);
  const has = sidesOf(file);
  return (
    <div className="merged flex min-h-0 flex-1 flex-col overflow-auto overscroll-none font-mono" style={style}>
      <p className="shrink-0 px-4 py-2.5 font-sans text-body text-ink-2 shadow-hairline-b">{whatHappened(file, op)}</p>
      <div className={`grid flex-1 ${narrow ? "" : "grid-cols-2"}`}>
        {(["ours", "theirs"] as const).map((side, i) => (
          <WholeSide
            key={side}
            side={side}
            op={op}
            file={file}
            has={has[side]}
            version={file.versions?.[i] ?? null}
            onTake={onTake}
          />
        ))}
      </div>
    </div>
  );
}

function WholeSide({
  side,
  op,
  file,
  has,
  version,
  onTake,
}: {
  side: SideName;
  op: Operation;
  file: ConflictFile;
  has: boolean;
  version: ConflictVersion | null;
  onTake: (side: SideName | "delete") => void;
}) {
  const diff = useVersionDiff(version, file.path, `whole:${file.seen}:${side}`);
  const picture = has && isImage(file.path);
  return (
    <section data-lane={side} aria-label={nameOf(op[side])} className="flex min-w-0 flex-col">
      <LaneHead side={side} op={op} last={file.last[side === "ours" ? 0 : 1]}>
        {diff && !picture ? <Counts diff={diff} /> : null}
        <Button tone="ghost" size="sm" onClick={() => onTake(has ? side : "delete")}>
          {has ? "Take" : "Delete the file"}{" "}
          <Kbd action={has ? (side === "ours" ? "conflict-ours" : "conflict-theirs") : "conflict-delete"} quiet />
        </Button>
      </LaneHead>
      {picture ? (
        <Picture
          src={`${reviewApi}/conflicts/picture?${new URLSearchParams({ path: file.path, side, v: file.seen })}`}
          label={`${file.path} on ${nameOf(op[side])}`}
          size={version?.size ?? null}
        />
      ) : diff ? (
        <PlainDiff diff={diff} />
      ) : (
        <p className="px-3 py-2 font-sans text-body text-ink-3">{without(version, has)}</p>
      )}
    </section>
  );
}

/** Why a side has no lines to show. */
function without(version: ConflictVersion | null, has: boolean) {
  if (!has) return version?.shown === "binary" ? "Deleted here" : "Not on this side";
  const size = version?.size == null ? "" : `, ${fileSize(version.size)}`;
  if (version?.shown === "same") return "Unchanged on this side";
  if (version?.shown === "big") return `Too many changed lines to show${size}`;
  return `Binary file${size}`;
}

/** A side's picture, at its own size or as large as the lane allows, over a checkerboard. */
export function Picture({ src, label, size }: { src: string; label: string; size: number | null }) {
  const [dims, setDims] = useState<{ w: number; h: number } | "broken" | null>(null);
  return (
    <figure className="flex min-h-60 flex-1 flex-col">
      <div className="relative min-h-0 flex-1">
        {dims === "broken" ? (
          <span className="absolute inset-0 grid place-items-center font-sans text-body text-ink-3">
            Couldn't load this picture
          </span>
        ) : (
          <img
            src={src}
            alt={label}
            className="image-backdrop absolute inset-6 m-auto max-h-[calc(100%-3rem)] max-w-[calc(100%-3rem)] object-contain"
            onLoad={(e) => setDims({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })}
            onError={() => setDims("broken")}
          />
        )}
      </div>
      <figcaption className="flex h-9 shrink-0 items-center gap-3 px-3 font-sans text-caption text-ink-3 tabular-nums">
        {dims && dims !== "broken" ? (
          <span>
            {dims.w} × {dims.h}
          </span>
        ) : null}
        {size === null ? null : <span>{fileSize(size)}</span>}
      </figcaption>
    </figure>
  );
}
