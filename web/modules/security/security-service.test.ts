import { expect, test } from "bun:test";
import { Effect } from "effect";
import { counted } from "~/shared/lib/words";
import { Refused, type ScannerRun, type SecurityFinding, type SecurityScan } from "~/shared/server/answers";
import { Store } from "~/shared/state/service";
import {
  byVerdict,
  countOf,
  isScanning,
  notesOf,
  type SecurityServer,
  SecurityService,
  scannerOf,
  scannersShown,
  summaryOf,
  verdictOf,
  verdictsSaid,
  wayOut,
} from "./security-service";

const finding = (over: Partial<SecurityFinding> = {}): SecurityFinding => ({
  scanner: "trivy",
  path: "package-lock.json",
  line: 18,
  end: 22,
  severity: "high",
  rule: "CVE-2024-4068",
  title: "braces: fails to limit the number of characters",
  url: null,
  ...over,
});

const run = (over: Partial<ScannerRun> = {}): ScannerRun => ({
  id: "trivy",
  name: "Trivy",
  source: "nit",
  state: "done",
  tookMs: 400,
  found: 0,
  error: null,
  fix: null,
  link: null,
  ...over,
});

const scan = (over: Partial<SecurityScan> = {}): SecurityScan => ({
  seq: 1,
  key: "k1",
  startedAt: 1000,
  scanners: [run()],
  findings: [],
  outside: 0,
  ...over,
});

const running = (seq = 1) => scan({ seq, scanners: [run({ state: "running" })] });

function setUp(answer: Effect.Effect<{ scan: SecurityScan | null }, Refused> = Effect.succeed({ scan: running() })) {
  const state = new Store<{ security: SecurityScan | null; securityOpen: boolean }>({
    security: null,
    securityOpen: false,
  });
  const asked: boolean[] = [];
  const downloads: boolean[] = [];
  const server: SecurityServer = {
    scanSecurity: (again: boolean, download = false) => {
      asked.push(again);
      downloads.push(download);
      return answer;
    },
  };
  return { security: new SecurityService(state, server), asked, downloads, state: () => state.get() };
}

test("loading asks for the review's scan without scanning a kept one again", async () => {
  const { security, asked, state } = setUp();
  await security.load();
  expect(asked).toEqual([false]);
  expect(isScanning(state().security)).toBe(true);
  expect(state().securityOpen).toBe(false);
});

test("once its live connection opens, a page that has its scan asks for it again, and one that hasn't asks nothing", async () => {
  let answer = running(1);
  const { security, asked, state } = setUp(Effect.sync(() => ({ scan: answer })));
  await security.catchUp();
  expect(asked).toEqual([]);
  await security.load();
  answer = scan({ seq: 2 });
  await security.catchUp();
  expect(asked).toEqual([false, false]);
  expect(isScanning(state().security)).toBe(false);
});

test("scanning from the palette scans again and opens what it finds", async () => {
  const { security, asked, state } = setUp();
  await security.scan();
  expect(asked).toEqual([true]);
  expect(state().securityOpen).toBe(true);
});

test("only saying yes to the download lets Trivy download its database", async () => {
  const { security, asked, downloads, state } = setUp();
  await security.load();
  await security.scan();
  expect(downloads).toEqual([false, false]);
  await security.download();
  expect(asked.at(-1)).toBe(false);
  expect(downloads.at(-1)).toBe(true);
  expect(state().securityOpen).toBe(true);
});

test("a scan's news from the live connection replaces the page's", async () => {
  const { security, state } = setUp();
  await security.load();
  security.handleEvent(scan({ seq: 2, findings: [finding()] }));
  expect(state().security?.findings).toHaveLength(1);
});

test("a scan's end that passes the answer starting it stays: the older answer doesn't undo it", async () => {
  const { security, state } = setUp(Effect.succeed({ scan: running(5) }));
  security.handleEvent(scan({ seq: 6, scanners: [run({ state: "failed", error: "no database" })] }));
  await security.scan();
  expect(state().security?.scanners[0]?.state).toBe("failed");
});

test("a scan the server refuses shows as failed, in its words, with the way to scan again", async () => {
  const { security, state } = setUp(Effect.fail(new Refused("the review closed", "POST /api/security/scan", 503)));
  await security.scan();
  const said = state().security?.scanners[0];
  expect(said?.state).toBe("failed");
  expect(said?.error).toContain("the review closed");
  expect(state().securityOpen).toBe(true);
});

test("the count names each severity found, worst first", () => {
  expect(countOf([])).toBe("No findings");
  expect(countOf([finding({ severity: "critical" }), finding(), finding({ rule: "b" })])).toBe(
    "3 findings: 1 critical, 2 high",
  );
  expect(countOf([finding({ severity: "low" })])).toBe("1 finding: 1 low");
});

test("a file's findings sit under their last line, those on the same lines together, whichever scanner found them", () => {
  const notes = notesOf(
    [
      finding({ path: "package-lock.json", rule: "a", end: 37 }),
      finding({ path: "package-lock.json", rule: "b", end: 37, severity: "medium", scanner: "osv-scanner" }),
      finding({ path: "Dockerfile", end: 1 }),
    ],
    "package-lock.json",
  );
  expect([...notes.keys()]).toEqual([37]);
  expect(notes.get(37)?.map((f) => f.rule)).toEqual(["a", "b"]);
});

test("each finding names its scanner, and GitHub's say they are GitHub's", () => {
  const s = scan({
    scanners: [run(), run({ id: "dependabot", name: "Dependabot", source: "github" })],
  });
  expect(scannerOf(s, finding())).toBe("Trivy");
  expect(scannerOf(s, finding({ scanner: "dependabot" }))).toBe("Dependabot on GitHub");
  expect(scannerOf(s, finding({ scanner: "gone" }))).toBe("gone");
});

test("the co-review's word on a finding is matched by its scanner, path and rule", () => {
  const lodash = finding({ rule: "CVE-2021-23337" });
  const verdicts = [
    { scanner: "trivy", path: "yarn.lock", rule: "CVE-2021-23337", matters: false, why: "other file" },
    { scanner: "dependabot", path: "package-lock.json", rule: "CVE-2021-23337", matters: false, why: "other scanner" },
    {
      scanner: "trivy",
      path: "package-lock.json",
      rule: "CVE-2021-23337",
      matters: true,
      why: "renderEmail calls _.template",
    },
  ];
  expect(verdictOf(verdicts, lodash)?.why).toBe("renderEmail calls _.template");
  expect(verdictOf(verdicts, finding({ ...lodash, scanner: "dependabot" }))?.why).toBe("other scanner");
  expect(verdictOf(verdicts, finding({ rule: "CVE-1" }))).toBeNull();
  expect(verdictOf(undefined, lodash)).toBeNull();
});

test("what matters here comes first and what doesn't apply last, and the count says so", () => {
  const [a, b, c, d] = ["A", "B", "C", "D"].map((rule) => finding({ rule }));
  if (!a || !b || !c || !d) throw new Error("expected four findings");
  const verdicts = [
    { scanner: "trivy", path: a.path, rule: "A", matters: false, why: "never called" },
    { scanner: "trivy", path: c.path, rule: "C", matters: true, why: "called with the user's name" },
    { scanner: "trivy", path: d.path, rule: "D", matters: false, why: "test only" },
  ];
  expect(byVerdict([a, b, c, d], verdicts).map((f) => f.rule)).toEqual(["C", "B", "A", "D"]);
  expect(verdictsSaid([a, b, c, d], verdicts)).toBe("The co-review says 1 matters here, 2 don't apply");
  expect(verdictsSaid([b], verdicts)).toBeNull();
});

test("the status bar says findings first, then a scan running, then what wants you, else stays quiet", () => {
  expect(summaryOf(scan({ findings: [finding({ severity: "critical" })] }))).toEqual({
    text: "1 finding",
    tone: "warn",
    quiet: false,
  });
  expect(summaryOf(running()).text).toBe("Scanning");
  expect(summaryOf(scan({ scanners: [run({ state: "needs_database" })] })).text).toBe("Trivy needs its database");
  expect(summaryOf(scan({ scanners: [run({ state: "failed" })] }))).toEqual({
    text: "Trivy failed",
    tone: "fail",
    quiet: false,
  });
  expect(summaryOf(scan()).text).toBe("No findings");
  const nothingInstalled = scan({
    scanners: [run({ state: "missing" }), run({ id: "dependabot", name: "Dependabot", source: "github" })],
  });
  expect(summaryOf(nothingInstalled)).toEqual({ text: "No scanner installed", tone: "quiet", quiet: true });
  expect(summaryOf(scan({ scanners: [run({ state: "off" })] })).quiet).toBe(true);
});

test("scanners that ran get a line each; the missing and the off are counted apart", () => {
  const s = scan({
    scanners: [
      run(),
      run({ id: "semgrep", name: "Semgrep", state: "missing" }),
      run({ id: "grype", name: "Grype", state: "off" }),
      run({ id: "code-scanning", name: "Code scanning", source: "github", state: "no_access" }),
    ],
  });
  const { shown, missing, off } = scannersShown(s);
  expect(shown.map((r) => r.id)).toEqual(["trivy", "code-scanning"]);
  expect(missing.map((r) => r.id)).toEqual(["semgrep"]);
  expect(off.map((r) => r.id)).toEqual(["grype"]);
});

test("only a scanner that isn't installed offers to install it: one scanning, waiting, done or failed offers nothing", () => {
  const guide = "https://trivy.dev/docs/latest/getting-started/installation/";
  for (const state of ["running", "needs_database", "done", "failed", "off"] as const) {
    expect(wayOut(run({ state, link: guide }))).toBeNull();
  }
  expect(wayOut(run({ state: "missing", link: guide }))).toEqual({ words: "Install", href: guide });
  expect(wayOut(run({ state: "missing", link: null }))).toBeNull();
  const github = (state: ScannerRun["state"]) =>
    wayOut(run({ id: "dependabot", source: "github", state, link: "https://github.com/o/r/settings" }))?.words;
  expect(github("disabled")).toBe("Turn on");
  expect(github("no_access")).toBe("Tokens");
});

test("a scan of 50,000 findings, each judged, is ordered, counted and placed in one pass each", () => {
  const n = 50_000;
  const levels = ["critical", "high", "medium", "low"] as const;
  const many = Array.from({ length: n }, (_, i) =>
    finding({ path: `f${i % 500}.json`, rule: `R${i}`, end: i % 97, severity: levels[i % 4] ?? "low" }),
  );
  // Every third matters, every third doesn't, the rest weren't judged.
  const verdicts = many
    .filter((_, i) => i % 3 !== 2)
    .map((f, i) => ({ scanner: f.scanner, path: f.path, rule: f.rule, matters: i % 2 === 0, why: "" }));
  const ranked = byVerdict(many, verdicts);
  expect(ranked.length).toBe(n);
  const first = ranked[0];
  const last = ranked[n - 1];
  if (!first || !last) throw new Error("expected ranked findings");
  expect(verdictOf(verdicts, first)?.matters).toBe(true);
  expect(verdictOf(verdicts, last)?.matters).toBe(false);
  expect(verdictsSaid(many, verdicts)).toBe(
    `The co-review says ${counted(Math.ceil(verdicts.length / 2), "matters", "matter")} here, ${counted(Math.floor(verdicts.length / 2), "doesn't", "don't")} apply`,
  );
  expect(countOf(many)).toBe("50,000 findings: 12500 critical, 12500 high, 12500 medium, 12500 low");
  const notes = notesOf(many, "f0.json");
  expect([...notes.values()].reduce((sum, at) => sum + at.length, 0)).toBe(n / 500);
});
