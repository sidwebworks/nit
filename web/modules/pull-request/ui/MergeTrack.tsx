import { type ReactNode, useId, useState } from "react";
import { INavigationService } from "~/modules/review/navigation-service";
import { counted } from "~/shared/lib/words";
import type { Check, CheckAnnotation } from "~/shared/server/github";
import { useService } from "~/shared/state/service";
import { type ReadyGitHub, setState } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Check as CheckMark, GitMerge, OpenNewWindow, Xmark } from "~/ui/icons";
import { Disclosure, Spinner } from "~/ui/marks";
import { mergeSteps, type StepState, useMergeCheck } from "../merge-steps";
import { MyReviewLine, usePendingCount } from "./ReviewSubmit";

const NODE: Record<StepState, string> = {
  done: "text-green",
  stop: "text-red",
  running: "",
  open: "text-ink-3",
};
const SAID: Record<StepState, string> = {
  done: "text-green-ink",
  stop: "text-red-ink",
  running: "text-orange-ink",
  open: "text-ink-3",
};
const NAME = { checks: "Checks", review: "Review", merge: "Merge" };

/**
 * What stands between the pull request and its merge, from the first thing to deal with to the
 * last: the checks, the review, and the merge itself, a hairline between. Each says how it stands and
 * holds what there is to do about it.
 */
export function MergeTrack({ gh }: { gh: ReadyGitHub }) {
  const merge = useMergeCheck();
  return (
    <ol aria-label="Merge steps">
      {mergeSteps(gh, merge).map((step) => (
        <li key={step.id} data-state={step.state} className="relative border-b border-line px-3 py-2 pl-9">
          <span
            aria-hidden
            className={`absolute top-2 left-3 flex h-6 w-4 items-center justify-center ${NODE[step.state]}`}
          >
            {step.state === "done" ? (
              <CheckMark width={14} height={14} weight="bold" />
            ) : step.state === "stop" ? (
              <Xmark width={14} height={14} weight="bold" />
            ) : step.state === "running" ? (
              <Spinner className="border-t-orange" />
            ) : step.id === "merge" ? (
              <GitMerge width={14} height={14} />
            ) : (
              <span className="size-2.5 rounded-full inset-ring-2 inset-ring-line-strong" />
            )}
          </span>
          {step.id === "checks" ? (
            <Checks
              said={<Said state={step.state}>{step.said}</Said>}
              checks={gh.checks}
              annotations={gh.annotations}
            />
          ) : (
            <>
              <div className="flex h-6 items-center justify-between gap-3 text-body">
                <h3 className="font-medium text-ink">{NAME[step.id]}</h3>
                <Said state={step.state}>{step.said}</Said>
              </div>
              {step.id === "review" ? <YourReview gh={gh} /> : <Merging gh={gh} />}
            </>
          )}
        </li>
      ))}
    </ol>
  );
}

const Said = ({ state, children }: { state: StepState; children: ReactNode }) => (
  <span className={`text-caption tabular-nums ${SAID[state]}`}>{children}</span>
);

const CELL: Record<Check["state"], string> = {
  success: "bg-green",
  failure: "bg-red",
  pending: "animate-pulse bg-orange",
  neutral: "bg-line-strong",
};
const ORDER: Check["state"][] = ["failure", "pending", "success", "neutral"];
const ENDED: Record<Check["state"], string> = {
  success: "passed",
  failure: "failed",
  pending: "running",
  neutral: "skipped",
};

/**
 * Every check as a cell of one bar, the ones that need you first, and under it the list of them,
 * which the heading opens and closes. It starts open while a check failed or runs, and closed once
 * all passed: then the bar says it all.
 */
function Checks({ said, checks, annotations }: { said: ReactNode; checks: Check[]; annotations: CheckAnnotation[] }) {
  const navigation = useService(INavigationService);
  const sorted = checks.toSorted((a, b) => ORDER.indexOf(a.state) - ORDER.indexOf(b.state));
  const needing = sorted.some((c) => c.state === "failure" || c.state === "pending");
  const [isOpen, setOpen] = useState(needing);
  const listId = useId();
  return (
    <>
      <h3 className="text-body">
        <button
          type="button"
          aria-expanded={isOpen}
          aria-controls={listId}
          disabled={!sorted.length}
          onClick={() => setOpen(!isOpen)}
          className="-mx-1.5 flex h-6 w-[calc(100%+12px)] items-center gap-1.5 rounded-control px-1.5 text-left hover:bg-hover disabled:hover:bg-transparent"
        >
          <span className="font-medium text-ink">Checks</span>
          {sorted.length ? <Disclosure open={isOpen} className="text-ink-3" /> : null}
          <span className="ml-auto">{said}</span>
        </button>
      </h3>
      <div className="mt-1">
        <div
          role="img"
          aria-label={ORDER.map((s) => [checks.filter((c) => c.state === s).length, ENDED[s]])
            .filter(([n]) => n)
            .map((x) => x.join(" "))
            .join(", ")}
          className="flex h-1 gap-px"
        >
          {sorted.map((c, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: matrix jobs can share a name
            <span key={i} className={`min-w-0.5 flex-1 ${CELL[c.state]}`} />
          ))}
        </div>
        <ul id={listId} hidden={!isOpen} className="mt-1">
          {sorted.map((c, i) => {
            const lines = annotations.filter((a) => a.check === c.name && a.level !== "notice");
            const first = lines[0];
            return (
              // biome-ignore lint/suspicious/noArrayIndexKey: matrix jobs can share a name
              <li key={i} className="-mx-1.5 flex h-7 items-center gap-2 rounded-control px-1.5 hover:bg-hover">
                <span className={`size-1.5 shrink-0 rounded-full ${CELL[c.state]}`} />
                <a
                  href={c.url ?? undefined}
                  target="_blank"
                  rel="noreferrer"
                  className="group/check flex min-w-0 flex-1 items-center gap-1.5 text-body text-ink-2 hover:text-ink"
                >
                  <span className="truncate">{c.name}</span>
                  <OpenNewWindow
                    width={12}
                    height={12}
                    className="shrink-0 text-ink-3 opacity-0 group-hover/check:opacity-100"
                  />
                </a>
                {first ? (
                  <button
                    type="button"
                    className="shrink-0 text-caption text-ink-3 tabular-nums hover:text-ink hover:underline"
                    onClick={() => navigation.openLocation({ path: first.path, line: first.start })}
                  >
                    {counted(lines.length, "line")}
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      </div>
    </>
  );
}

/** Your part of the review: what you said on GitHub, and what is still to be sent. */
function YourReview({ gh }: { gh: ReadyGitHub }) {
  const pending = usePendingCount();
  const isOpen = gh.pr.state === "OPEN";
  return (
    <section aria-label="Your review" className="pb-1">
      <MyReviewLine gh={gh} />
      {isOpen && pending ? (
        <Button size="sm" className="mt-1.5" onClick={() => setState({ submitOpen: true })}>
          Submit {counted(pending, "pending comment")}
        </Button>
      ) : null}
    </section>
  );
}

/** What merging would do, worked out here before anyone merges. */
function Merging({ gh }: { gh: ReadyGitHub }) {
  const navigation = useService(INavigationService);
  const merge = useMergeCheck();
  const conflicts = merge?.conflicts ?? [];
  const base = gh.pr.base?.replace(/^origin\//, "") ?? "its base";
  if (gh.pr.state !== "OPEN" || !merge) return null;
  if (!conflicts.length)
    return (
      <p className="text-caption text-ink-3">
        No conflicts with {base}
        {merge.behind ? `, ${counted(merge.behind, "commit")} ahead of this branch` : ""}
      </p>
    );
  return (
    <ul className="mt-1">
      {conflicts.slice(0, 4).map((c) => (
        <li key={c.path}>
          <button
            type="button"
            onClick={() => navigation.openPath(c.path)}
            className="-mx-1.5 flex h-7 w-[calc(100%+12px)] items-center rounded-control px-1.5 text-left text-body text-ink-2 hover:bg-hover hover:text-ink"
          >
            <span className="truncate">{c.path}</span>
          </button>
        </li>
      ))}
      {conflicts.length > 4 ? <li className="text-caption text-ink-3">and {conflicts.length - 4} more</li> : null}
    </ul>
  );
}
