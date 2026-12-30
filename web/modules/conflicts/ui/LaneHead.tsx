import { type FileDiffMetadata, parsePatchFiles } from "@pierre/diffs";
import { type ReactNode, useMemo } from "react";
import type { ConflictSide, ConflictVersion } from "~/shared/server/repo";
import { LineCounts } from "~/ui/files";
import { Tooltip } from "~/ui/Tooltip";
import { about, nameOf, type Operation, SIDE, TINT } from "../sides";

/**
 * The head of a side's lane: which side it is, the last commit that touched the file there, and
 * on the right what can be done with it.
 */
export function LaneHead({
  side,
  op,
  last = null,
  note,
  children,
}: {
  side: "ours" | "theirs";
  op: Operation;
  last?: ConflictSide | null;
  /** In the commit's place, where the lane isn't about one. */
  note?: string;
  children: ReactNode;
}) {
  const label = op[side];
  return (
    <div className="flex h-7 shrink-0 items-center gap-2 pr-2 pl-3 font-sans text-body">
      <Tooltip label={about(op, side)}>
        <span
          className={`flex h-5 shrink-0 items-center gap-1.5 rounded-chip px-1.5 font-mono text-caption ${TINT[side]}`}
        >
          <span className="font-sans font-medium">{SIDE[side]}</span>
          {nameOf(label)}
        </span>
      </Tooltip>
      {last ? (
        <Tooltip label={`${last.commit} by ${last.author}: the last change to this file on ${nameOf(label)}`}>
          <span className="min-w-0 truncate text-ink-3">{last.subject}</span>
        </Tooltip>
      ) : null}
      {note ? <span className="truncate text-ink-3">{note}</span> : null}
      <span className="ml-auto flex shrink-0 items-center gap-2">{children}</span>
    </div>
  );
}

/** A version's lines as the diff draws them; null when it has none to show. `id` says which lines they are: two with one id are drawn as one. */
export function useVersionDiff(version: ConflictVersion | null, path: string, id: string): FileDiffMetadata | null {
  return useMemo(() => {
    if (!version?.patch) return null;
    const file = parsePatchFiles(version.patch, { cacheKeyPrefix: id })[0]?.files[0];
    if (!file) return null;
    // git names the sides by their ids: the path is what says how to colour them.
    const { prevName: _prevName, ...rest } = file;
    return { ...rest, name: path };
  }, [version, path, id]);
}

/** How many lines a diff adds and removes. */
export function Counts({ diff }: { diff: FileDiffMetadata }) {
  const added = diff.hunks.reduce((n, h) => n + h.additionLines, 0);
  const removed = diff.hunks.reduce((n, h) => n + h.deletionLines, 0);
  return <LineCounts add={added} del={removed} className="font-mono text-caption" />;
}
