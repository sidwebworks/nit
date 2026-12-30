import { Cause, Effect, Exit } from "effect";
import { indexBy, oncePer } from "~/shared/lib/memo";
import { counted } from "~/shared/lib/words";
import {
  reasonOf,
  type ScannerRun,
  type ScannerState,
  type SecurityFinding,
  type SecurityLevel,
  type SecurityScan,
} from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { SecurityVerdict } from "~/shared/server/wire";
import { createServiceId, type IStore } from "~/shared/state/service";

export type SecurityServer = Pick<typeof api, "scanSecurity">;

/**
 * Security scanners, built into nit: the server runs each scanner it finds, and a plugin's, as a
 * review loads, keeps the scan by its patch, and adds GitHub's alerts on a pull request. This keeps
 * the page's copy and asks for a scan again. What they find is drawn in the status bar
 * (`ui/SecurityStatus.tsx`) and on the diff's lines (`ui/SecurityNote.tsx`).
 */
export interface ISecurityService {
  /** The review's scan as it stands, started on the server when its patch has none. */
  load(): Promise<void>;
  /** Scans again now, even when this patch's scan is kept, and opens what it finds. */
  scan(): Promise<void>;
  /** You said yes: Trivy downloads its database, then scans. */
  download(): Promise<void>;
  /** A scan's news from the live connection. */
  handleEvent(scan: SecurityScan): void;
  /** The live connection opened: a page that has its scan asks for it again, as news may have passed. */
  catchUp(): Promise<void>;
  /** Opens or closes the findings in the status bar. */
  show(open: boolean): void;
}

export const ISecurityService = createServiceId<ISecurityService>("securityService");

type SecurityState = { security: SecurityScan | null; securityOpen: boolean };

export class SecurityService implements ISecurityService {
  private readonly ask: (again: boolean, download?: boolean) => Effect.Effect<SecurityScan | null, unknown>;
  /** Loaded once: before that, asking would start a scan for a page nobody has seen. */
  private loaded = false;

  constructor(
    private readonly state: IStore<SecurityState>,
    private readonly server: SecurityServer,
  ) {
    const scanServer = this.server;
    this.ask = Effect.fn("Security.scan")(function* (again: boolean, download = false) {
      yield* Effect.annotateCurrentSpan("security.again", again);
      yield* Effect.annotateCurrentSpan("security.download", download);
      const { scan } = yield* scanServer.scanSecurity(again, download);
      if (scan) yield* Effect.annotateCurrentSpan("security.running", isScanning(scan));
      return scan;
    });
  }

  async load() {
    this.loaded = true;
    this.put(await Effect.runPromise(this.ask(false)));
  }

  // A quick scan can end before the page's live connection opens, and its end is then told to nobody.
  async catchUp() {
    if (this.loaded) await this.load();
  }

  scan() {
    return this.runScan(true, false);
  }

  download() {
    return this.runScan(false, true);
  }

  private async runScan(again: boolean, download: boolean) {
    this.state.set({ securityOpen: true });
    const asked = await Effect.runPromiseExit(this.ask(again, download));
    if (Exit.isSuccess(asked)) this.put(asked.value);
    else {
      const now = this.state.get().security;
      this.put({
        seq: (now?.seq ?? 0) + 1,
        key: now?.key ?? "",
        startedAt: Date.now(),
        scanners: [
          {
            id: "nit",
            name: "nit",
            source: "nit",
            state: "failed",
            tookMs: null,
            found: 0,
            error: `nit couldn't ask for a scan: ${reasonOf(Cause.squash(asked.cause))}`,
            fix: null,
            link: null,
          },
        ],
        findings: [],
        outside: 0,
      });
    }
  }

  handleEvent(scan: SecurityScan) {
    this.put(scan);
  }

  show(open: boolean) {
    this.state.set({ securityOpen: open });
  }

  /** Keeps `scan` unless the page has later news: a fast scan's end can pass the answer that started it. */
  private put(scan: SecurityScan | null) {
    const now = this.state.get().security;
    if (scan && !(now && scan.seq < now.seq)) this.state.set({ security: scan });
  }
}

/** Whether any scanner is still running. */
export const isScanning = (scan: SecurityScan | null | undefined) =>
  !!scan?.scanners.some((s) => s.state === "running");

export const LEVEL_WORDS: Record<SecurityLevel, string> = {
  critical: "Critical",
  high: "High",
  medium: "Medium",
  low: "Low",
};

/** The colour of a finding's severity, and of the status bar's count, by the worst finding. */
export const LEVEL_INK: Record<SecurityLevel, string> = {
  critical: "text-red-ink",
  high: "text-red-ink",
  medium: "text-orange-ink",
  low: "text-ink-3",
};

/** The scanner that found `f`, as the page names it: GitHub's are marked as GitHub's. */
export function scannerOf(scan: SecurityScan | null | undefined, f: Pick<SecurityFinding, "scanner">) {
  const run = scan?.scanners.find((s) => s.id === f.scanner);
  if (!run) return f.scanner;
  return run.source === "github" ? `${run.name} on GitHub` : run.name;
}

/** "3 findings: 1 critical, 2 high". */
export function countOf(findings: readonly SecurityFinding[]) {
  const n = findings.length;
  if (!n) return "No findings";
  const counts: Record<SecurityLevel, number> = { critical: 0, high: 0, medium: 0, low: 0 };
  for (const f of findings) counts[f.severity]++;
  const by = (["critical", "high", "medium", "low"] as const)
    .filter((l) => counts[l] > 0)
    .map((l) => `${counts[l]} ${l}`);
  return `${counted(n, "finding")}: ${by.join(", ")}`;
}

/** The findings on one file's lines, by the line their notes sit under (their last). */
export function notesOf(findings: readonly SecurityFinding[], path: string) {
  const byEnd = new Map<number, SecurityFinding[]>();
  for (const f of findings) {
    if (f.path !== path) continue;
    const at = byEnd.get(f.end);
    if (at) at.push(f);
    else byEnd.set(f.end, [f]);
  }
  return byEnd;
}

/** What the status bar says of a scan, and whether it says anything unasked. */
export type Summary = { text: string; tone: "quiet" | "warn" | "fail"; quiet: boolean };

/**
 * The scan in a few words: its findings, else that it runs, else what wants you (a database to
 * download, a scanner that failed), else that nothing was found. Quiet when no scanner of yours
 * ran: all off or not installed, and GitHub with nothing to say.
 */
export function summaryOf(scan: SecurityScan): Summary {
  const by = (state: ScannerRun["state"]) => scan.scanners.filter((s) => s.state === state);
  const [failed, waiting] = [by("failed"), by("needs_database")];
  const ran = scan.scanners.some((s) => s.state === "done" && s.source !== "github");
  if (scan.findings.length) {
    const worst = scan.findings[0]?.severity;
    const tone = worst === "low" ? "quiet" : "warn";
    return { text: counted(scan.findings.length, "finding"), tone, quiet: false };
  }
  if (isScanning(scan)) return { text: "Scanning", tone: "quiet", quiet: false };
  if (waiting.length) return { text: `${waiting[0]?.name} needs its database`, tone: "quiet", quiet: false };
  if (failed.length === 1) return { text: `${failed[0]?.name} failed`, tone: "fail", quiet: false };
  if (failed.length) return { text: `${failed.length} scanners failed`, tone: "fail", quiet: false };
  if (ran) return { text: "No findings", tone: "quiet", quiet: false };
  const installed = scan.scanners.some((s) => s.source !== "github" && s.state !== "missing");
  return { text: installed ? "Scanners are off" : "No scanner installed", tone: "quiet", quiet: true };
}

/** The scanners worth a line of their own: those that ran or want something; off and missing ones are counted. */
export function scannersShown(scan: SecurityScan) {
  const shown = scan.scanners.filter((s) => s.state !== "off" && s.state !== "missing");
  const missing = scan.scanners.filter((s) => s.state === "missing");
  const off = scan.scanners.filter((s) => s.state === "off");
  return { shown, missing, off };
}

/**
 * What a scanner's link is called, by its state: none for one that is scanning, waiting for its
 * database, done or failed. Each of those is installed, and a failure's error says the way on.
 */
const WAY_OUT: Record<ScannerState, string | null> = {
  missing: "Install",
  disabled: "Turn on",
  no_access: "Tokens",
  off: null,
  needs_database: null,
  running: null,
  done: null,
  failed: null,
};

/** The link a scanner's line offers as its way on, with its words; null when its state has none. */
export function wayOut(run: ScannerRun) {
  const words = WAY_OUT[run.state];
  return words && run.link ? { words, href: run.link } : null;
}

const verdictKey = (v: Pick<SecurityVerdict, "scanner" | "path" | "rule">) => `${v.scanner}\0${v.path}\0${v.rule}`;
const verdictsByKey = oncePer((verdicts: readonly SecurityVerdict[]) => indexBy(verdicts, verdictKey));

/** The co-review's word on `f`, if it gave one: by its scanner, path and rule. */
export const verdictOf = (verdicts: readonly SecurityVerdict[] | undefined, f: SecurityFinding) =>
  (verdicts && verdictsByKey(verdicts).get(verdictKey(f))) ?? null;

/** The findings that matter here first, then those not judged, then those that don't apply; worst first within each. */
export function byVerdict(findings: readonly SecurityFinding[], verdicts: readonly SecurityVerdict[] | undefined) {
  const rank = (f: SecurityFinding) => {
    const v = verdictOf(verdicts, f);
    return v === null ? 1 : v.matters ? 0 : 2;
  };
  // Ranked once each, not in the comparator; the sort is stable, so equals keep their order.
  return findings
    .map((f) => ({ f, rank: rank(f) }))
    .sort((a, b) => a.rank - b.rank)
    .map(({ f }) => f);
}

/** "2 matter here, 5 don't apply", by the co-review; null when it judged none of them. */
export function verdictsSaid(findings: readonly SecurityFinding[], verdicts: readonly SecurityVerdict[] | undefined) {
  let matter = 0;
  let not = 0;
  for (const f of findings) {
    const v = verdictOf(verdicts, f);
    if (v) v.matters ? matter++ : not++;
  }
  if (!matter && !not) return null;
  const parts = [
    matter ? `${counted(matter, "matters", "matter")} here` : null,
    not ? `${counted(not, "doesn't", "don't")} apply` : null,
  ].filter(Boolean);
  return `The co-review says ${parts.join(", ")}`;
}
