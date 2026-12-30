import { Menu } from "@base-ui/react/menu";
import { openConflicts, useConflicts } from "~/modules/conflicts/session";
import { useMergeCheck } from "~/modules/pull-request/merge-steps";
import { INavigationService } from "~/modules/review/navigation-service";
import { noop } from "~/shared/lib/lifecycle";
import { basename, counted } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import { conflictsQuery, queryClient } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { GitMerge } from "~/ui/icons";
import { POPUP } from "~/ui/Menu";
import { Spinner, statusItem } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { usePending } from "~/ui/use-work";

type Merge = NonNullable<ReturnType<typeof useMergeCheck>>;

const ROW =
  "flex h-7 cursor-default items-center gap-2 rounded-chip px-2 text-body text-ink-2 outline-none select-none data-highlighted:bg-selected data-highlighted:text-ink";
const HEADING = "px-2 pt-1.5 pb-1 text-caption text-ink-3";

/**
 * What merging the base in would do, before anyone merges: the files that would conflict, and
 * the new lines that name something the base removed or changed. Absent when there is neither.
 */
export function MergeChip() {
  const merge = useMergeCheck();
  const stopped = useConflicts();
  // A merge that already stopped on conflicts comes first: it is what there is to do.
  if (stopped?.operation) return <Stopped left={stopped.files.filter((f) => !f.resolved).length} />;
  return merge && (merge.conflicts?.length || merge.breaks?.symbols.length) ? <WouldBe merge={merge} /> : null;
}

/** A merge under way: how many files are still in conflict. */
function Stopped({ left }: { left: number }) {
  const label = left ? `${counted(left, "file")} in conflict. Resolve` : "Conflicts resolved. Open";
  return (
    <Tooltip label={label} side="top">
      <button
        type="button"
        aria-label={label}
        onClick={() => openConflicts()}
        className={statusItem(left ? "text-red-ink" : "text-green-ink")}
      >
        <GitMerge width={14} height={14} />
        <span className="@max-lg/status:sr-only">{left ? counted(left, "conflict") : "Resolved"}</span>
      </button>
    </Tooltip>
  );
}

function WouldBe({ merge }: { merge: Merge }) {
  const { base } = merge;
  const conflicts = merge.conflicts ?? [];
  const breaks = merge.breaks?.symbols ?? [];
  const mayBreak = breaks.length ? `${counted(breaks.length, "name")} may break` : "";
  const would = conflicts.length ? `${counted(conflicts.length, "file")} would conflict` : "";
  const label = `Merging ${base}: ${[would, mayBreak].filter(Boolean).join(", ")}`;
  return (
    <Menu.Root>
      <Tooltip side="top" label={label}>
        <Menu.Trigger aria-label={label} className={statusItem(conflicts.length ? "text-red-ink" : "text-orange-ink")}>
          <GitMerge width={14} height={14} />
          <span className="@max-lg/status:sr-only">
            {conflicts.length ? counted(conflicts.length, "conflict") : mayBreak}
          </span>
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal>
        <Menu.Positioner className="z-50 outline-none" side="top" sideOffset={6} align="start">
          <Menu.Popup
            className={`${POPUP} max-h-[60vh] max-w-[420px] min-w-[260px] overflow-y-auto overscroll-y-none p-1`}
          >
            {conflicts.length ? <Conflicts merge={merge} /> : null}
            {breaks.length ? (
              <>
                <div className={HEADING}>May break after merging: {base} changed these</div>
                {breaks.map((b) => (
                  <Break key={`${b.path}:${b.name}`} broken={b} />
                ))}
              </>
            ) : null}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** The files that would conflict, and starting the merge to resolve them here. */
function Conflicts({ merge }: { merge: Merge }) {
  const navigation = useService(INavigationService);
  const notifications = useService(INotificationService);
  // The merge itself, started here and stopped before its commit: the conflict view takes it from there.
  const start = async () => {
    try {
      await api.startMerge();
      await queryClient.query(conflictsQuery).catch(noop);
      openConflicts();
    } catch (error) {
      notifications.error("Couldn't start the merge", { why: reasonOf(error) });
    }
  };
  const [isMerging, click] = usePending(start);
  // A file the review doesn't list opens on its own.
  const open = (path: string) => navigation.openPath(path);
  return (
    <>
      {/* The menu stays while git merges, which can take seconds; it goes with what it said once the merge stops. */}
      <Menu.Item className={`${ROW} text-ink`} closeOnClick={false} aria-busy={isMerging || undefined} onClick={click}>
        {isMerging ? <Spinner /> : <GitMerge width={14} height={14} />}
        <span className="min-w-0 flex-1 truncate">
          {isMerging ? `Merging ${merge.base}…` : `Merge ${merge.base} and resolve here`}
        </span>
      </Menu.Item>
      <div className={HEADING}>
        Would conflict with {merge.base} ({counted(merge.behind, "new commit")})
      </div>
      {merge.conflicts?.map((c) => (
        <Menu.Item key={c.path} className={ROW} onClick={() => open(c.path)}>
          <span className="min-w-0 flex-1 truncate font-mono text-caption" title={c.path}>
            {c.path}
          </span>
          <span className="shrink-0 text-micro text-red tabular-nums">{c.regions || ""}</span>
        </Menu.Item>
      ))}
    </>
  );
}

/** A name the base removed or changed, and the first place that uses it. */
function Break({ broken: b }: { broken: NonNullable<Merge["breaks"]>["symbols"][number] }) {
  const navigation = useService(INavigationService);
  const at = b.places[0];
  return (
    <Menu.Item className={ROW} onClick={() => at && navigation.openLocation({ path: at.path, line: at.line })}>
      <span className={`shrink-0 font-mono text-caption ${b.removed ? "text-red line-through" : ""}`}>{b.name}</span>
      <span className="min-w-0 flex-1 truncate text-right font-mono text-micro text-ink-3">
        {at ? `${basename(at.path)}:${at.line}` : ""}
        {b.uses > 1 ? ` +${b.uses - 1}` : ""}
      </span>
    </Menu.Item>
  );
}
