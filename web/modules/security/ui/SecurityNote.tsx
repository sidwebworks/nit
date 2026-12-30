import { useState } from "react";
import type { SecurityVerdict } from "~/shared/server/wire";
import { useStore } from "~/shared/state/state";
import { OpenNewWindow, ShieldWarning } from "~/ui/icons";
import { MessageLine, MessageSlot } from "~/ui/Message";
import { LEVEL_INK, LEVEL_WORDS, notesOf, scannerOf, verdictOf } from "../security-service";

/** What the scanners found on these lines, under them: the worst first, each naming its scanner, all of it on a click. */
export function SecurityNote({ path, end }: { path: string; end: number }) {
  const [open, setOpen] = useState(false);
  const verdicts = useStore((s) => s.data?.coreview?.security);
  const scan = useStore((s) => s.security);
  const here = scan ? notesOf(scan.findings, path).get(end) : undefined;
  if (!here?.length) return null;
  const [worst] = here;
  if (!worst) return null;
  const scanners = [...new Set(here.map((f) => scannerOf(scan, f)))];
  return (
    <MessageSlot>
      <MessageLine
        mark={<ShieldWarning className={LEVEL_INK[worst.severity]} />}
        label={scanners.length === 1 ? scanners[0] : "Security"}
        text={
          here.length === 1
            ? `${LEVEL_WORDS[worst.severity]} · ${worst.title}`
            : `${here.length} findings · ${worst.title}`
        }
        open={open}
        onToggle={() => setOpen((o) => !o)}
      >
        <ul className="flex flex-col gap-1.5">
          {here.map((f) => (
            <li key={`${f.scanner}·${f.rule}`} className="flex min-w-0 items-baseline gap-2">
              <span className={`w-14 shrink-0 text-caption font-medium ${LEVEL_INK[f.severity]}`}>
                {LEVEL_WORDS[f.severity]}
              </span>
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span>
                  <span className="text-ink">{f.title}</span>{" "}
                  <span className="text-caption text-ink-3">
                    {f.rule} · {scannerOf(scan, f)}
                  </span>
                </span>
                <VerdictLine verdict={verdictOf(verdicts, f)} />
              </span>
              {f.url ? (
                <a
                  href={f.url}
                  target="_blank"
                  rel="noreferrer"
                  className="flex shrink-0 items-center gap-1 text-caption text-ink-3 hover:text-ink"
                >
                  Read more
                  <OpenNewWindow width={12} height={12} />
                </a>
              ) : null}
            </li>
          ))}
        </ul>
      </MessageLine>
    </MessageSlot>
  );
}

/** The co-review's word on a finding: whether this code reaches it, and why. */
export function VerdictLine({ verdict, className = "" }: { verdict: SecurityVerdict | null; className?: string }) {
  if (!verdict) return null;
  return (
    <span className={`line-clamp-2 text-caption text-pretty ${className}`} title={verdict.why}>
      <span className={verdict.matters ? "font-medium text-red-ink" : "text-ink-3"}>
        {verdict.matters ? "Matters here" : "Doesn't apply"}
      </span>
      <span className="text-ink-2"> · {verdict.why}</span>
    </span>
  );
}
