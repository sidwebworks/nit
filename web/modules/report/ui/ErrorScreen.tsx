import { type ReactNode, useState } from "react";
import { isUnreachable, Refused, reasonOf } from "~/shared/server/answers";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { setState } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { EmptyState } from "~/ui/EmptyState";
import { Check, Copy, Plugs, WarningCircle } from "~/ui/icons";
import { LogViewer } from "~/ui/LogViewer";
import { Disclosure, Waiting } from "~/ui/marks";
import { asSentence, detailsText, factsOf, problemOf, systemHere, withoutHome } from "../report";

/**
 * Something broke where a page or a pane would be: what, why and what to do now, then the details for
 * whoever looks into it, and the way to report it. With no nit to answer, it says how to start it.
 */
export function ErrorScreen({
  error,
  title,
  body,
  actions,
}: {
  error: unknown;
  title: string;
  /** What still works, or what to try. The error's own words go under it. */
  body?: string;
  actions: ReactNode;
}) {
  if (isUnreachable(error)) return <Stopped error={error} />;
  const isPage = !(error instanceof Refused);
  return (
    <EmptyState
      icon={<WarningCircle />}
      title={title}
      // The page's own errors are for whoever fixes them: those are in the details.
      body={[isPage ? null : asSentence(withoutHome(reasonOf(error))), body].filter(Boolean).join(" ")}
      actions={
        <>
          {actions}
          <ReportButton error={error} />
        </>
      }
    >
      <Problem error={error} />
    </EmptyState>
  );
}

/** Opens the report with this error in it. */
export const ReportButton = ({ error }: { error: unknown }) => (
  <Button tone="ghost" onClick={() => setState({ report: { problem: problemOf(error) } })}>
    Report a problem
  </Button>
);

/** The error's details, with a button that copies them whether they are open or not. */
export function Problem({ error }: { error: unknown }) {
  const clipboard = useService(IClipboardService);
  const [copied, setCopied] = useState(false);
  // As it was when it broke: drawn again later, it is still that time.
  const [problem] = useState(() => problemOf(error));
  const facts = factsOf(problem, systemHere(), navigator.userAgent);
  return (
    <ErrorDetails
      actions={
        <IconButton
          label={copied ? "Copied" : "Copy the details"}
          size="sm"
          onClick={async () => setCopied(await clipboard.write(detailsText(facts, problem.stack)))}
        >
          {copied ? <Check /> : <Copy />}
        </IconButton>
      }
    >
      <Facts facts={facts} more={problem.stack ? [{ name: "Where it broke", text: withoutHome(problem.stack) }] : []} />
    </ErrorDetails>
  );
}

/** nit's server didn't answer: how to bring it back. The tab loads again by itself once it is (main.tsx). */
export function Stopped({ error }: { error: unknown }) {
  const clipboard = useService(IClipboardService);
  const [copied, setCopied] = useState(false);
  return (
    <div className="contents" data-unreachable>
      <EmptyState
        icon={<Plugs />}
        title="nit isn't running"
        body="Start it in a terminal, in any folder. This tab comes back by itself, and your comments are saved."
        facts={<Waiting className="text-body text-ink-3">Waiting for nit</Waiting>}
        actions={
          <>
            <button
              type="button"
              aria-label="Copy the command nit"
              onClick={async () => setCopied(await clipboard.write("nit"))}
              className="flex h-7 w-40 items-center gap-2 rounded-control bg-field px-2.5 font-mono text-body text-ink hover:bg-hover active:scale-97"
            >
              <span className="text-ink-3">$</span> nit
              <span className="ml-auto text-ink-3">
                {copied ? <Check width={14} height={14} /> : <Copy width={14} height={14} />}
              </span>
            </button>
            <ReportButton error={error} />
          </>
        }
      >
        <Problem error={error} />
      </EmptyState>
    </div>
  );
}

/** The facts of a report, a name and a value a line, and under them what is too long for one. */
export function Facts({
  facts,
  more,
}: {
  facts: [name: string, value: string][];
  /** Where the page broke, or nit's log: as written, scrolled in place; a log gets the terminal. */
  more: { name: string; text: string; log?: boolean }[];
}) {
  const clipboard = useService(IClipboardService);
  return (
    <div className="font-mono text-caption">
      <dl className="grid grid-cols-[5.5rem_minmax(0,1fr)] gap-y-1 px-3 py-2.5">
        {facts.map(([name, value]) => (
          <div key={name} className="contents">
            <dt className="text-ink-3">{name}</dt>
            <dd className="wrap-anywhere text-ink-2">{value}</dd>
          </div>
        ))}
      </dl>
      {more.map(({ name, text, log }) =>
        log ? (
          <section key={name} aria-label={name} className="px-3 py-2 shadow-hairline-t">
            <LogViewer
              lines={text.split("\n")}
              status="done"
              title={name}
              emptyLabel="The log is empty."
              className="h-44"
              copy={(text) => clipboard.write(text)}
            />
          </section>
        ) : (
          <section key={name} aria-label={name} className="shadow-hairline-t">
            <pre className="max-h-44 scrolls px-3 py-2.5 whitespace-pre text-ink-3 select-text">{text}</pre>
          </section>
        ),
      )}
    </div>
  );
}

/** What there is to know about an error, shut until you want it: the reason above is for everyone. */
export function ErrorDetails({ actions, children }: { actions: ReactNode; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <section className="overflow-hidden rounded-card bg-canvas ring ring-line">
      <div className="flex h-9 items-center pr-1">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex h-full min-w-0 flex-1 items-center gap-2 px-3 text-left text-body text-ink-2 outline-none hover:text-ink focus-visible:shadow-focus-field"
        >
          <Disclosure open={open} className="text-ink-3" />
          Error details
        </button>
        {actions}
      </div>
      {open ? <div className="shadow-hairline-t">{children}</div> : null}
    </section>
  );
}
