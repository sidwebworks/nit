import { Popover } from "@base-ui/react/popover";
import type { ReactNode } from "react";
import { INavigationService } from "~/modules/review/navigation-service";
import { counted } from "~/shared/lib/words";
import type { ScannerRun, SecurityFinding, SecurityScan } from "~/shared/server/answers";
import type { SecurityVerdict } from "~/shared/server/wire";
import { openSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, buttonLook } from "~/ui/Button";
import { Download, OpenNewWindow, ShieldCheck, ShieldWarning, WarningCircle } from "~/ui/icons";
import { Spinner, statusItem, useAfter } from "~/ui/marks";
import { PopupCard, PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import {
  byVerdict,
  countOf,
  ISecurityService,
  isScanning,
  LEVEL_INK,
  LEVEL_WORDS,
  scannerOf,
  scannersShown,
  summaryOf,
  verdictOf,
  verdictsSaid,
  wayOut,
} from "../security-service";
import { VerdictLine } from "./SecurityNote";

/** A scan quicker than this shows nothing while it runs. */
const SHOW_SCANNING_AFTER_MS = 400;

/**
 * The security scanners in the status bar: scanning, then what they found, coloured by the worst.
 * Nothing shows when no scanner of yours runs, unless you asked for a scan: then it says why, and
 * the way on.
 */
export function SecurityStatus() {
  const scan = useStore((s) => s.security);
  const open = useStore((s) => s.securityOpen);
  const shown = useAfter((scan?.startedAt ?? 0) + SHOW_SCANNING_AFTER_MS);
  const security = useService(ISecurityService);
  if (!scan) return null;
  const summary = summaryOf(scan);
  const scanning = isScanning(scan);
  const isQuiet = summary.quiet || (scanning && !shown && !scan.findings.length);
  const isHidden = isQuiet && !open;
  return (
    <>
      {/* What the bar shows, said aloud as it changes. */}
      <output className="sr-only">{isHidden ? "" : `Security: ${summary.text}`}</output>
      {isHidden ? null : (
        <Popover.Root open={open} onOpenChange={(isOpen) => security.show(isOpen)}>
          <Popover.Trigger className={statusItem(toneOf(scan))} aria-label={`Security: ${summary.text}`}>
            {scanning && !scan.findings.length ? <Spinner className="size-3" /> : <Mark scan={scan} />}
            <span className="truncate @max-lg/status:sr-only">{summary.text}</span>
          </Popover.Trigger>
          <StatusPopup className="flex max-h-[min(520px,70vh)] w-[min(420px,calc(100vw-16px))] flex-col">
            <Body scan={scan} />
          </StatusPopup>
        </Popover.Root>
      )}
    </>
  );
}

function toneOf(scan: SecurityScan) {
  const summary = summaryOf(scan);
  if (summary.tone === "fail") return "text-orange-ink";
  const [worst] = scan.findings;
  return worst && worst.severity !== "low" ? LEVEL_INK[worst.severity] : undefined;
}

function Mark({ scan }: { scan: SecurityScan }) {
  const summary = summaryOf(scan);
  if (scan.findings.length) return <ShieldWarning width={12} height={12} />;
  if (summary.tone === "fail") return <WarningCircle width={12} height={12} />;
  if (scan.scanners.some((s) => s.state === "needs_database")) return <Download width={12} height={12} />;
  return <ShieldCheck width={12} height={12} />;
}

function Body({ scan }: { scan: SecurityScan }) {
  const security = useService(ISecurityService);
  const { shown, missing, off } = scannersShown(scan);
  const waiting = scan.scanners.find((s) => s.state === "needs_database");
  // GitHub's alerts alone, with nothing in them, aren't a scan of yours: say how to get one.
  if (!scan.findings.length && !shown.some((s) => s.source !== "github")) {
    return (
      <PopupCard
        className="p-3"
        title={off.length ? "Your scanners are off" : "No scanner installed"}
        detail={
          off.length
            ? "Turn one on in Plugins, or install another, and nit scans each review with it."
            : "Install one, like Trivy or Semgrep, and nit scans each review with it."
        }
      >
        <Button tone="ghost" onClick={() => security.scan()}>
          Scan again
        </Button>
        <Button
          tone="primary"
          onClick={() => {
            security.show(false);
            openSettings("plugins");
          }}
        >
          Open Settings
        </Button>
      </PopupCard>
    );
  }
  return (
    <>
      {waiting ? (
        <PopupCard
          className="shrink-0 border-b border-line-soft p-3"
          title={`Download ${waiting.name}'s database?`}
          detail={`${waiting.name} needs its vulnerability database to check dependencies: about 2 GB on disk, kept up to date. The other scanners don't wait for it.`}
        >
          <Button tone="ghost" onClick={() => security.show(false)}>
            Not now
          </Button>
          <Button tone="primary" onClick={() => security.download()}>
            Download and scan
          </Button>
        </PopupCard>
      ) : null}
      <Findings scan={scan} titled={!waiting} />
      <Scanners runs={shown} />
      <div className="flex shrink-0 items-center justify-between gap-2 px-3 py-2">
        <button
          type="button"
          className="truncate text-caption text-ink-3 hover:text-ink"
          onClick={() => {
            security.show(false);
            openSettings("plugins");
          }}
        >
          {[
            missing.length ? `${counted(missing.length, "scanner")} not installed` : null,
            off.length ? `${counted(off.length, "scanner")} off` : null,
          ]
            .filter(Boolean)
            .join(" · ") || "Scanners"}
        </button>
        <Button
          tone={scan.scanners.some((s) => s.state === "failed") ? "primary" : "secondary"}
          onClick={() => security.scan()}
        >
          Scan again
        </Button>
      </div>
    </>
  );
}

/** The findings, worst first; `titled` when they name the popup (the database's ask does when it shows). */
function Findings({ scan, titled }: { scan: SecurityScan; titled: boolean }) {
  const verdicts = useStore((s) => s.data?.coreview?.security);
  const elsewhere = scan.outside ? `${scan.outside} more in files this change leaves alone` : null;
  const judged = verdictsSaid(scan.findings, verdicts);
  const summary = summaryOf(scan);
  const title = scan.findings.length
    ? countOf(scan.findings)
    : isScanning(scan)
      ? "Scanning the changed files"
      : summary.tone === "fail"
        ? summary.text
        : "Nothing found in the changed files";
  return (
    <>
      <div className="shrink-0 px-3 pt-3 pb-2">
        {titled ? <PopupTitle>{title}</PopupTitle> : <p className="text-body font-medium text-ink">{title}</p>}
        {judged || elsewhere ? (
          <Popover.Description className="mt-0.5 text-caption text-ink-3">
            {[judged, elsewhere].filter(Boolean).join(" · ")}
          </Popover.Description>
        ) : null}
      </div>
      {scan.findings.length ? (
        <ul className="min-h-0 flex-1 overflow-y-auto overscroll-y-none border-y border-line-soft py-1">
          {byVerdict(scan.findings, verdicts).map((f) => (
            <Finding
              key={`${f.scanner}·${f.rule}·${f.path}·${f.line}`}
              finding={f}
              by={scannerOf(scan, f)}
              verdict={verdictOf(verdicts, f)}
            />
          ))}
        </ul>
      ) : null}
    </>
  );
}

function Finding({
  finding: f,
  by,
  verdict,
}: {
  finding: SecurityFinding;
  by: string;
  verdict: SecurityVerdict | null;
}) {
  const navigation = useService(INavigationService);
  const security = useService(ISecurityService);
  return (
    <li>
      <button
        type="button"
        onClick={() => {
          security.show(false);
          navigation.openLocation({ path: f.path, line: f.line });
        }}
        className="flex w-full min-w-0 flex-col gap-0.5 px-3 py-1.5 text-left outline-none hover:bg-hover focus-visible:bg-hover"
      >
        <span className="flex min-w-0 items-baseline gap-2">
          <span className={`w-14 shrink-0 text-caption font-medium ${LEVEL_INK[f.severity]}`}>
            {LEVEL_WORDS[f.severity]}
          </span>
          <span className={`min-w-0 truncate text-body ${verdict?.matters === false ? "text-ink-2" : "text-ink"}`}>
            {f.title}
          </span>
        </span>
        <span className="flex min-w-0 gap-2 pl-16 text-caption text-ink-3">
          <span className="min-w-0 truncate font-mono">
            {f.path}:{f.line}
          </span>
          <span className="shrink-0">{f.rule}</span>
          <span className="shrink-0">{by}</span>
        </span>
        <VerdictLine verdict={verdict} className="pl-16" />
      </button>
    </li>
  );
}

/** One line per scanner that ran or wants something: how it went, and the way on when it didn't. */
function Scanners({ runs }: { runs: readonly ScannerRun[] }) {
  return (
    <ul className="shrink-0 border-b border-line-soft py-1.5">
      {runs.map((run) => (
        <ScannerLine key={run.id} run={run} />
      ))}
    </ul>
  );
}

function ScannerLine({ run }: { run: ScannerRun }) {
  const name = run.source === "github" ? `${run.name} on GitHub` : run.name;
  const way = wayOut(run);
  return (
    <li className="flex min-w-0 flex-col gap-0.5 px-3 py-1">
      <span className="flex min-w-0 items-baseline justify-between gap-2 text-caption">
        <span className="truncate text-ink">{name}</span>
        <span className={`shrink-0 tabular-nums ${run.state === "failed" ? "text-orange-ink" : "text-ink-3"}`}>
          {stateWords(run)}
        </span>
      </span>
      {run.error ? (
        <span className="text-caption text-pretty wrap-anywhere whitespace-pre-line text-ink-2">{run.error}</span>
      ) : null}
      {run.fix || way ? (
        <span className="flex min-w-0 items-center gap-2">
          {run.fix ? <code className="min-w-0 truncate font-mono text-caption text-ink-2">{run.fix}</code> : null}
          {way ? <Link href={way.href}>{way.words}</Link> : null}
        </span>
      ) : null}
    </li>
  );
}

function stateWords(run: ScannerRun) {
  switch (run.state) {
    case "running":
      return "Scanning";
    case "done": {
      const took = run.tookMs === null ? "" : ` · ${(run.tookMs / 1000).toFixed(1)} s`;
      return `${run.found ? counted(run.found, "finding") : "Nothing found"}${took}`;
    }
    case "failed":
      return "Failed";
    case "needs_database":
      return "Needs its database";
    case "no_access":
      return "Can't read";
    case "disabled":
      return "Off on GitHub";
    case "missing":
      return "Not installed";
    case "off":
      return "Off";
  }
}

const Link = ({ href, children }: { href: string; children: ReactNode }) => (
  <a href={href} target="_blank" rel="noreferrer" className={`${buttonLook("ghost", "sm")} -my-0.5`}>
    {children}
    <OpenNewWindow width={12} height={12} />
  </a>
);
