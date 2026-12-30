// How a review is scored against its case, with no model: a finding is an expected one when it
// is in the same file, near its lines, and says one of its words. What matches nothing expected
// is counted as unmatched, not as wrong: it may be a real problem the case doesn't list.

import type { Case, Expected } from "./cases";
import type { Finding, Usage } from "./stream";

/** How far, in lines, a finding may be from what it is about. */
const NEAR = 3;

/** Whether `f` is the expected finding `e`. */
export function isFinding(f: Finding, e: Expected): boolean {
  if (f.path !== e.path) return false;
  const [first, last = first] = e.lines;
  if (f.line < first - NEAR || f.line > last + NEAR) return false;
  if (!e.words?.length) return true;
  const said = `${f.title} ${f.body}`.toLowerCase();
  return e.words.some((w) => said.includes(w.toLowerCase()));
}

/** One run of one arm on one case. */
export type Run = {
  case: string;
  arm: string;
  ms: number;
  usage: Usage;
  findings: Finding[];
  /** The ids of the expected findings it raised. */
  found: string[];
  /** Its findings that are none of the expected. */
  unmatched: number;
};

/** A run's findings against its case. */
export function scored(c: Case, arm: string, ms: number, usage: Usage, findings: Finding[]): Run {
  const found = c.expected.filter((e) => findings.some((f) => isFinding(f, e))).map((e) => e.id);
  const unmatched = findings.filter((f) => !c.expected.some((e) => isFinding(f, e))).length;
  return { case: c.name, arm, ms, usage, findings, found, unmatched };
}

/** One arm over every case: the numbers to compare arms and runs by. */
export type Summary = {
  arm: string;
  runs: number;
  failed: number;
  /** Expected findings raised, of those there were. */
  found: number;
  expected: number;
  /** Findings that matched nothing expected, per run. */
  unmatched: number;
  /** Per run. */
  turns: number;
  toolCalls: number;
  executeCalls: number;
  inputTokens: number;
  outputTokens: number;
  costUsd: number | null;
  seconds: number;
};

const mean = (xs: number[]) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0);

/** Each arm's runs, summed and averaged, in the order the arms were given. */
export function summarize(runs: Run[], cases: Case[], arms: string[]): Summary[] {
  return arms.map((arm) => {
    const mine = runs.filter((r) => r.arm === arm);
    const ok = mine.filter((r) => !r.usage.failed);
    const calls = (r: Run, only?: (tool: string) => boolean) =>
      Object.entries(r.usage.tools)
        .filter(([t]) => !only || only(t))
        .reduce((a, [, n]) => a + n, 0);
    const costs = ok.map((r) => r.usage.costUsd).filter((c): c is number => c !== null);
    const expected = mine.reduce((a, r) => a + (cases.find((c) => c.name === r.case)?.expected.length ?? 0), 0);
    return {
      arm,
      runs: mine.length,
      failed: mine.length - ok.length,
      found: mine.reduce((a, r) => a + r.found.length, 0),
      expected,
      unmatched: mean(ok.map((r) => r.unmatched)),
      turns: mean(ok.map((r) => r.usage.turns)),
      toolCalls: mean(ok.map((r) => calls(r))),
      executeCalls: mean(ok.map((r) => calls(r, (t) => t.endsWith("__execute")))),
      inputTokens: mean(ok.map((r) => r.usage.inputTokens)),
      outputTokens: mean(ok.map((r) => r.usage.outputTokens)),
      costUsd: costs.length ? mean(costs) : null,
      seconds: mean(ok.map((r) => r.ms / 1000)),
    };
  });
}

const round = (n: number, places = 1) => Number(n.toFixed(places));

/** The summaries as a table, with each number's change from `before`'s same arm when given. */
export function table(now: Summary[], before: Summary[] = []): string {
  const head = ["arm", "found", "unmatched", "turns", "tools", "execute", "in tok", "out tok", "$", "s", "failed"];
  const rows = now.map((s) => {
    const b = before.find((x) => x.arm === s.arm);
    const cell = (v: number | null, was: number | null | undefined, places = 1) => {
      if (v === null) return "–";
      const said = String(round(v, places));
      if (was === undefined || was === null) return said;
      const d = round(v - was, places);
      return d === 0 ? said : `${said} (${d > 0 ? "+" : ""}${d})`;
    };
    return [
      s.arm,
      `${s.found}/${s.expected}${b ? ` (was ${b.found}/${b.expected})` : ""}`,
      cell(s.unmatched, b?.unmatched),
      cell(s.turns, b?.turns),
      cell(s.toolCalls, b?.toolCalls),
      cell(s.executeCalls, b?.executeCalls),
      cell(s.inputTokens, b?.inputTokens, 0),
      cell(s.outputTokens, b?.outputTokens, 0),
      cell(s.costUsd, b?.costUsd, 2),
      cell(s.seconds, b?.seconds, 0),
      String(s.failed),
    ];
  });
  const widths = head.map((h, i) => Math.max(h.length, ...rows.map((r) => (r[i] ?? "").length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i] ?? c.length)).join("  ").trimEnd();
  return [line(head), ...rows.map(line)].join("\n");
}
