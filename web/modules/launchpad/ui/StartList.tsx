import { useQuery } from "@tanstack/react-query";
import { type KeyboardEvent, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { baseName, UNCOMMITTED } from "~/modules/review/base";
import { IReviewService } from "~/modules/review/review-service";
import { ago } from "~/shared/lib/date";
import { roundFrom } from "~/shared/lib/words";
import { basesQuery, commitSizesQuery, commitsQuery, waitingQuery } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Field } from "~/ui/Field";
import { LineCounts } from "~/ui/files";
import { paintMatches } from "~/ui/fuzzy-match";
import { ArrowRight, GitBranch, GitCommit, GitPullRequest, Search } from "~/ui/icons";
import { Spinner } from "~/ui/marks";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { useOpenOther } from "../open-other";
import { type Choice, findChoices, startChoices } from "../start-choices";

const ICON: Record<Choice["group"], ReactNode> = {
  Branches: <GitBranch />,
  "Latest commits": <GitCommit />,
  "Waiting for your review": <GitPullRequest />,
  "As typed": <ArrowRight />,
};

/**
 * A review with nothing in it: what was compared, and everything else in this repository there is
 * to review, a click or a few letters away. Changes made here fill the review in by themselves.
 */
export function StartList() {
  const review = useService(IReviewService);
  const base = useStore((s) => s.data?.base ?? "");
  const repo = useStore((s) => s.data?.web?.url);
  const rev = useStore((s) => s.rev);
  const stale = useStore((s) => s.stale);
  const bases = useQuery(basesQuery);
  const commits = useQuery(commitsQuery(rev));
  const sizes = useQuery(commitSizesQuery(rev));
  const waiting = useQuery(waitingQuery);
  const [typed, setTyped] = useState("");
  const [at, setAt] = useState(0);
  // A name you typed that there is none of is said by the field, where you change it; a row that
  // doesn't open, in a toast.
  const [error, setError] = useState<string | null>(null);
  const notifications = useService(INotificationService);
  const listRef = useRef<HTMLDivElement>(null);

  // Nothing here to lose: a change underneath is read at once, with no bar to click.
  useEffect(() => {
    if (stale) void review.refreshFromCode();
  }, [stale, review]);

  // All read from this clone: drawn together, so no group pushes another down.
  const isRead = !bases.isPending && !commits.isPending && !sizes.isPending;
  const here = (waiting.data?.pullRequests ?? []).filter((pr) => repo?.endsWith(`/${pr.repo}`));
  const all = isRead && bases.data ? startChoices(bases.data, commits.data?.commits ?? [], sizes.data ?? {}, here) : [];
  const { list, marks } = findChoices(all, typed);
  const { opening, open } = useOpenOther((why, target, again) => {
    const row = all.find((c) => c.target === target);
    if (row) notifications.error(`${row.name} didn't open`, { why, again });
    else setError(why);
  });
  const active = list.length ? Math.min(at, list.length - 1) : -1;

  useLayoutEffect(() => paintMatches("nit-palette", listRef.current, marks));
  useEffect(() => () => void CSS.highlights?.delete("nit-palette"), []);

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    const by = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (by && list.length) {
      e.preventDefault();
      const next = roundFrom(list.length, active, by);
      setAt(next);
      listRef.current?.querySelector(`#start-${next}`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter" && active !== -1) {
      const choice = list[active];
      if (!choice) return;
      e.preventDefault();
      void open(choice.target);
    } else if (e.key === "Escape") {
      if (typed) setTyped("");
      else e.currentTarget.blur();
      e.stopPropagation();
    }
  };

  return (
    <section aria-label="Start a review" className="@container/page min-w-0 flex-1 scrolls bg-page">
      <div className="group/start mx-auto flex max-w-[760px] flex-col px-6 pt-10 pb-12 @max-xl/page:px-3 @max-xl/page:pt-5">
        <h1 className="flex flex-wrap items-baseline gap-x-1.5 px-2.5 text-title font-semibold text-ink">
          {base === UNCOMMITTED ? "Nothing uncommitted" : "No changes against"}
          <Tooltip label="Change base" keys="g b">
            <button
              type="button"
              aria-haspopup="dialog"
              onClick={() => setState({ palette: "bases" })}
              className="-mx-1 rounded-chip px-1 underline decoration-line-strong decoration-dotted underline-offset-4 hover:bg-hover active:scale-97"
            >
              {base === UNCOMMITTED ? "Compare with a branch" : baseName(base)}
            </button>
          </Tooltip>
        </h1>
        <p className="mt-1 px-2.5 text-body text-ink-3">
          New edits and commits show here by themselves. Or review something else in this repository.
        </p>

        <Field
          className="mt-5 h-9 px-2.5"
          icon={<Search width={14} height={14} />}
          trailing={<Kbd k="Enter" quiet />}
          role="combobox"
          aria-label="Find something to review"
          aria-expanded
          aria-controls="start-list"
          aria-activedescendant={active === -1 ? undefined : `start-${active}`}
          aria-invalid={error ? true : undefined}
          placeholder="Branch, commit or pull request"
          spellCheck={false}
          value={typed}
          onKeyDown={onKeyDown}
          onChange={(e) => {
            setTyped(e.target.value);
            setAt(0);
            setError(null);
          }}
        />
        {error ? (
          <p role="alert" className="px-2.5 pt-2 text-caption text-red-ink">
            {error}
          </p>
        ) : null}
        {bases.error ? (
          <p className="px-2.5 pt-3 text-caption text-ink-3">nit couldn't read the branches: {bases.error.message}</p>
        ) : null}

        <div ref={listRef} id="start-list" role="listbox" aria-label="To review" className="mt-2">
          {list.map((c, i) => (
            <div key={`${c.group}:${c.target}`} role="presentation" className="pb-0.5">
              {c.group !== list[i - 1]?.group && c.group !== "As typed" ? (
                <div role="presentation" className="px-2.5 pt-4 pb-1 text-caption text-ink-3">
                  {c.group}
                </div>
              ) : null}
              <Row
                id={`start-${i}`}
                choice={c}
                isActive={i === active}
                isOpening={opening === c.target}
                onPick={() => {
                  setAt(i);
                  setError(null);
                  void open(c.target);
                }}
              />
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}

function Row({
  id,
  choice,
  isActive,
  isOpening,
  onPick,
}: {
  id: string;
  choice: Choice;
  isActive: boolean;
  isOpening: boolean;
  onPick: () => void;
}) {
  const { target, group, name, title, at, change } = choice;
  return (
    // biome-ignore lint/a11y/useKeyWithClickEvents: the field above moves through the options and opens one
    <div
      id={id}
      role="option"
      tabIndex={-1}
      aria-selected={isActive}
      aria-busy={isOpening || undefined}
      onClick={onPick}
      className="group/row flex h-8.5 cursor-default items-center gap-2.5 rounded-control px-2.5 text-body outline-none hover:bg-hover group-focus-within/start:aria-selected:bg-selected"
    >
      <span className="flex size-4 shrink-0 items-center justify-center text-ink-3 group-aria-selected/row:text-ink-2">
        {isOpening ? <Spinner /> : ICON[group]}
      </span>
      {group === "As typed" ? (
        <span className="min-w-0 truncate text-ink">
          Review <span className="font-mono text-caption">{name}</span>
        </span>
      ) : (
        <>
          <span
            data-hl={`${target}|n`}
            className={`truncate ${group === "Branches" ? "max-w-[60%] shrink-0 text-ink" : "w-16 shrink-0 font-mono text-caption text-ink-3"}`}
          >
            {name}
          </span>
          <span
            data-hl={`${target}|t`}
            className={`min-w-0 flex-1 truncate ${group === "Branches" ? "text-ink-3" : "text-ink"}`}
          >
            {title}
          </span>
          {change ? (
            <LineCounts add={change.add} del={change.del} className="font-mono text-caption @max-xl/page:hidden" />
          ) : null}
          <span className="w-20 shrink-0 text-right text-caption text-ink-3 tabular-nums">{ago(at)}</span>
        </>
      )}
    </div>
  );
}
