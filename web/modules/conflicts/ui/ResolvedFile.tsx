import { useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { isImage } from "~/modules/diff/file-facts";
import { PlainDiff } from "~/modules/diff/ui/pool";
import { reasonOf } from "~/shared/server/answers";
import { reviewApi } from "~/shared/server/api";
import { stagedFileQuery } from "~/shared/server/query";
import type { ConflictVersion } from "~/shared/server/repo";
import { IClipboardService, INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { fileSize } from "~/ui/files";
import { Check, Copy, Refresh } from "~/ui/icons";
import { stage } from "../session";
import { nameOf, type Operation } from "../sides";
import type { Listed } from "./ConflictFiles";
import { Counts, LaneHead, useVersionDiff } from "./LaneHead";
import { useCodeStyle } from "./MergedFile";
import { Picture } from "./WholeFile";

/** Where the file, and the merge with it, stands: what is done, and what is left for you to do. */
function standing(file: Listed, finish: string | null, toMake: number): [done: boolean, title: string, next: string] {
  if (file.made === "stale")
    return [false, "Stale until it is made again", "One side was taken. Run the command that makes this file."];
  if (file.made === "unstaged")
    return [false, "Made again, not staged", "Stage it so the commit has what the tool wrote."];
  if (finish && toMake)
    return [
      false,
      "Resolved, but not ready to finish",
      `${toMake} generated ${toMake === 1 ? "file is" : "files are"} still to be made again.`,
    ];
  if (finish) return [true, "Every conflict is resolved", "The commit is yours. Finish in your terminal."];
  return [true, "Resolved and staged", "The commit will have this file as it is here."];
}

/**
 * A path nit resolved: what is left to do in a line, and under it the file as staged against each
 * side, so what a side loses or gains shows before the commit is made. `finish` is the command
 * that ends the operation, once nothing is in conflict; `toMake` how many generated files wait.
 */
export function ResolvedFile({
  file,
  op,
  narrow,
  finish,
  toMake,
}: {
  file: Listed;
  op: Operation;
  narrow: boolean;
  finish: string | null;
  toMake: number;
}) {
  const notifications = useService(INotificationService);
  const clipboard = useService(IClipboardService);
  const style = useCodeStyle(999);
  const { data, error } = useQuery(stagedFileQuery(file.path));
  const [done, title, next] = standing(file, finish, toMake);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-2.5 gap-y-1.5 px-4 py-1.5 text-body shadow-hairline-b">
        <span className={`flex shrink-0 ${done ? "text-green" : "text-orange"}`}>
          {done ? <Check width={14} height={14} weight="bold" /> : <Refresh width={14} height={14} />}
        </span>
        <span className="font-medium text-ink">{title}</span>
        <span className="text-ink-3">{next}</span>
        <span className="ml-auto flex shrink-0">
          {file.made === "unstaged" ? (
            <Button
              tone="primary"
              size="sm"
              onClick={() => stage(file.path).catch((e) => notifications.error(reasonOf(e)))}
            >
              <Check width={14} height={14} weight="bold" /> Stage
            </Button>
          ) : done && finish ? (
            <Button tone="primary" size="sm" onClick={() => clipboard.copy(finish, "Command")}>
              <span className="font-mono">{finish}</span> <Copy width={14} height={14} />
            </Button>
          ) : null}
        </span>
      </div>
      <div
        className={`merged grid min-h-0 flex-1 overflow-auto overscroll-none font-mono ${narrow ? "auto-rows-min" : "grid-cols-2"}`}
        style={style}
      >
        {error ? (
          <p className="col-span-full px-4 py-3 font-sans text-body text-ink-3">{error.message}</p>
        ) : (
          (["ours", "theirs"] as const).map((side, i) => (
            <Against
              key={side}
              side={side}
              op={op}
              path={file.path}
              id={data?.id ?? ""}
              version={data?.versions[i] ?? null}
            />
          ))
        )}
      </div>
    </div>
  );
}

/** What the result changes on one side. */
function Against(props: {
  side: "ours" | "theirs";
  op: Operation;
  path: string;
  id: string;
  version: ConflictVersion | null;
}) {
  const { side, op, path, id, version } = props;
  const diff = useVersionDiff(version, path, `staged:${path}:${op[side].commit}:${id}`);
  // Each side's own picture, the one kept and the one not: two pictures have no lines between them.
  const picture = version && isImage(path);
  let shown: ReactNode = null;
  if (picture)
    shown = (
      <Picture
        src={`${reviewApi}/conflicts/picture?${new URLSearchParams({ path, side, v: op[side].commit })}`}
        label={`${path} on ${nameOf(op[side])}`}
        size={null}
      />
    );
  else if (diff) shown = <PlainDiff diff={diff} />;
  else if (version) shown = <p className="px-3 py-2 font-sans text-body text-ink-3">{without(version, op, side)}</p>;
  return (
    <section data-lane={side} aria-label={`The result against ${nameOf(op[side])}`} className="flex min-w-0 flex-col">
      <LaneHead
        side={side}
        op={op}
        note={picture ? (version.shown === "same" ? "is the result" : "isn't in the result") : "to the result"}
      >
        {diff ? <Counts diff={diff} /> : null}
      </LaneHead>
      {shown}
    </section>
  );
}

/** Why there are no lines between a side and the result. */
function without(version: ConflictVersion, op: Operation, side: "ours" | "theirs") {
  if (version.shown === "same")
    return version.size === null ? "Deleted here too" : `The result is the file as ${nameOf(op[side])} has it`;
  if (version.size === null) return "Deleted in the result";
  if (version.shown === "big") return `Too many changed lines to show, ${fileSize(version.size)}`;
  return `Another binary file, ${fileSize(version.size)}`;
}
