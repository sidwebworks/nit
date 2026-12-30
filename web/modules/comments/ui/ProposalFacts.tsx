import type { ReactNode } from "react";
import { Note } from "~/modules/ai/ui/agent-parts";
import { INavigationService } from "~/modules/review/navigation-service";
import { basename } from "~/shared/lib/words";
import type { Proposal } from "~/shared/server/wire";
import { useService } from "~/shared/state/service";
import { ArrowUpRight, Book, Page, WarningTriangle } from "~/ui/icons";
import { Tooltip } from "~/ui/Tooltip";

/** The places a finding rests on that its own words don't already link to. */
const alsoRead = (proposal: Proposal, said: string) => proposal.evidence.filter((e) => !said.includes(e));

/** Whether a finding has anything to show behind its "why": a trigger, a rule, or a place its words don't name. */
export const hasFacts = (proposal: Proposal, said: string) =>
  !!proposal.trigger || !!proposal.guideline || alsoRead(proposal, said).length > 0;

/**
 * What a finding rests on, in a line or two: when it fails, the places AI read that its words
 * don't already link to, and the rule it cites. A place the words name is a link there, so it
 * isn't listed again.
 */
export function ProposalFacts({ proposal, said }: { proposal: Proposal; said: string }) {
  const navigation = useService(INavigationService);
  const also = alsoRead(proposal, said);
  if (!hasFacts(proposal, said)) return null;
  const open = (path: string, line: number) => navigation.openLocation({ path, line });
  // Each thing the finding rests on, with where it came from.
  return (
    <div className="mt-2 space-y-1.5">
      {proposal.trigger || also.length ? (
        <ContextCard icon={<WarningTriangle />} title="When it fails">
          {proposal.trigger ? <Note text={proposal.trigger} /> : null}
          {also.length ? (
            <span className="mt-1.5 flex flex-wrap gap-1">
              {also.map((e) => {
                const m = /^(.+?):(\d+)/.exec(e);
                const path = m?.[1];
                return m && path ? (
                  <SourceChip key={e} title={e} onOpen={() => open(path, Number(m[2]))}>
                    {basename(path)}:{m[2]}
                  </SourceChip>
                ) : null;
              })}
            </span>
          ) : null}
        </ContextCard>
      ) : null}
      {proposal.guideline ? (
        <ContextCard icon={<Book />} title="Guideline">
          <span className="text-ink-2">{proposal.guideline.quote}</span>
          <span className="mt-1.5 flex">
            <SourceChip title={proposal.guideline.file}>{basename(proposal.guideline.file)}</SourceChip>
          </span>
        </ContextCard>
      ) : null}
    </div>
  );
}

/** One thing a finding rests on: what it is, then the text, then where it came from. */
function ContextCard({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <div className="rounded-control bg-inset px-2.5 py-2 text-caption leading-snug text-ink-3">
      <span className="mb-1 flex items-center gap-1.5 font-medium text-ink-2 [&_svg]:size-3.5">
        {icon}
        {title}
      </span>
      {children}
    </div>
  );
}

/** A file a finding read, as a chip that opens it there. */
function SourceChip({ title, onOpen, children }: { title: string; onOpen?: () => void; children: ReactNode }) {
  // A guideline's file is named, not opened: it is often outside the change.
  if (!onOpen)
    return (
      <span
        title={title}
        className="flex h-5 items-center gap-1 rounded-chip bg-selected px-1.5 font-mono text-micro text-ink-2"
      >
        <Book width={12} height={12} className="text-ink-3" />
        {children}
      </span>
    );
  return (
    <button
      type="button"
      title={title}
      onClick={(ev) => {
        ev.stopPropagation();
        onOpen();
      }}
      className="flex h-5 items-center gap-1 rounded-chip bg-selected px-1.5 font-mono text-micro text-ink-2 hover:text-ink"
    >
      <Page width={12} height={12} className="text-ink-3" />
      {children}
      <ArrowUpRight width={12} height={12} className="text-ink-3" />
    </button>
  );
}

/**
 * How sure AI is: three bars for a finding it checked, two
 * for one resting on a thing it couldn't verify.
 */
export function Confidence({ verdict }: { verdict: Proposal["verdict"] }) {
  const sure = verdict === "CONFIRMED";
  return (
    <Tooltip label={sure ? "AI checked what it rests on" : "Rests on one thing AI couldn't verify"}>
      <span className="flex h-6 items-center gap-1.5 text-caption text-ink-3">
        <span className="flex items-end gap-0.5" aria-hidden>
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className={`w-0.75 rounded-full ${["h-1.5", "h-2", "h-2.5"][i]} ${
                i < (sure ? 3 : 2) ? (sure ? "bg-green" : "bg-orange") : "bg-line-strong"
              }`}
            />
          ))}
        </span>
        {sure ? "Verified" : "Unverified"}
      </span>
    </Tooltip>
  );
}
