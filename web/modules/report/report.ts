import { isoOf } from "~/shared/lib/date";
import { askedOf, Refused, reasonOf } from "~/shared/server/answers";

/**
 * What a bug report says: the problem, this nit and the browser it shows in, as text to copy and as a
 * GitHub issue with that text filled in. It holds nothing about your code on purpose: a path keeps no
 * home folder, an address keeps no file, and nit's log goes in only when you ask.
 */

const ISSUES = "https://github.com/sidwebworks/nit/issues/new";
/** GitHub refuses an address much past 8,000 characters. */
const LONGEST_ADDRESS = 7_500;

export type System = { version: string; os: string; arch: string };

/** This nit and its machine, as the page came with them (`page.rs`): known with the server gone, too. */
export const systemHere = (): System | null => window.nitSystem ?? null;

export type Problem = {
  said: string;
  /** What broke, by name: `TypeError`. */
  type: string;
  /** The request that failed, and the status it was answered with. */
  asked: string | null;
  status: number | null;
  stack: string | null;
  page: string;
  at: number;
};

/** The screen an address is, without what it shows there. */
export function pageName(path: string) {
  if (path === "/") return "Home";
  if (path.startsWith("/settings")) return "Settings";
  if (path.startsWith("/r/")) return "Review";
  return /\/pull\/\d+/.test(path) ? "Pull request link" : "Unknown address";
}

export const problemOf = (error: unknown, path = location.pathname, at = Date.now()): Problem => ({
  said: reasonOf(error) || "No message",
  type: error instanceof Error ? error.name : typeof error,
  asked: askedOf(error),
  status: error instanceof Refused ? error.status : null,
  // A refused request broke nothing in the page: where it was made says nothing.
  stack: error instanceof Refused || !(error instanceof Error) ? null : framesOf(error),
  page: pageName(path),
  at,
});

/** The calls that led to it, without the message Chrome repeats above them. */
function framesOf(error: Error) {
  const frames = (error.stack ?? "")
    .split("\n")
    .filter((l) => /^\s*at |@/.test(l))
    .map((l) => l.trim().replaceAll(/https?:\/\/[^/\s]+/g, ""));
  return frames.length ? frames.slice(0, 12).join("\n") : null;
}

const BROWSERS: [name: string, version: RegExp][] = [
  ["Edge", /Edg\/(\d+)/],
  ["Firefox", /Firefox\/(\d+)/],
  ["Chrome", /Chrome\/(\d+)/],
  ["Safari", /Version\/(\d+[.\d]*).*Safari/],
];

/** "Chrome 143", from what a browser calls itself. */
export function browserName(agent: string) {
  for (const [name, version] of BROWSERS) {
    const found = version.exec(agent);
    if (found) return `${name} ${found[1]}`;
  }
  return "Another browser";
}

const ARCHES: Record<string, string> = { aarch64: "arm64", x86_64: "x64" };
const systemName = (s: System) => `${s.os} (${ARCHES[s.arch] ?? s.arch})`;

/** A reason as a sentence of its own. nit's name keeps its small letter. */
export const asSentence = (reason: string) =>
  reason.replace(/^(?!nit\b)[a-z]/, (c) => c.toUpperCase()).replace(/[^.!?]$/, "$&.");

/**
 * Your home folder's name is yours, and so are Windows drive homes and macOS temp folders:
 * `/Users/ann/shop` is `~/shop`, `C:\Users\ann\shop` is `~\shop`, and
 * `/private/var/folders/xx/yyyy/T/nit` is `~/nit`.
 */
export const withoutHome = (text: string) =>
  text.replaceAll(
    /(?:[A-Za-z]:[\\/][Uu]sers[\\/][^/\\\s"':]+|\/(?:Users|home)\/[^/\s"':]+|\/(?:private\/)?var\/folders\/[^/\s"':]+\/[^/\s"':]+\/T|\/private\/var\/tmp\/[^/\s"':]+)/g,
    "~",
  );

/** A report's facts in the order they are read: what failed, then where it runs. */
export function factsOf(
  problem: Problem | null,
  system: System | null,
  agent: string,
): [name: string, value: string][] {
  const facts: [string, string | null | undefined][] = [
    ["Error", problem && withoutHome(problem.type === "Refused" ? problem.said : `${problem.type}: ${problem.said}`)],
    ["Request", problem?.asked && `${problem.asked} → ${problem.status ?? "no answer"}`],
    ["Page", problem?.page],
    ["Time", problem && isoOf(problem.at).replace(/\.\d+Z$/, "Z")],
    ["nit", system?.version ?? "Unknown"],
    ["System", system ? systemName(system) : "Unknown"],
    ["Browser", browserName(agent)],
  ];
  return facts.filter((f): f is [string, string] => !!f[1]);
}

/** The facts as text whose values line up, then where it broke, then nit's log. */
export function detailsText(facts: [string, string][], stack: string | null | undefined, log?: string | null) {
  const width = Math.max(...facts.map(([name]) => name.length)) + 2;
  return [
    facts.map(([name, value]) => `${name.padEnd(width)}${value}`).join("\n"),
    stack ? withoutHome(stack) : null,
    log ? `Log\n${withoutHome(log)}` : null,
  ]
    .filter(Boolean)
    .join("\n\n");
}

export type Report = { what: string; details: string; system: System | null; problem: Problem | null };

/** The whole report, to paste anywhere. */
export const reportText = ({ what, details }: Report) =>
  [what.trim(), `\`\`\`text\n${details}\n\`\`\``].filter(Boolean).join("\n\n");

/** The first line of what you wrote, else the error, as the issue's title. */
function titleOf({ what, problem }: Report) {
  const line = what.trim().split("\n")[0] || (problem ? withoutHome(problem.said) : "");
  return line.length > 90 ? `${line.slice(0, 89).trimEnd()}…` : line;
}

/**
 * GitHub's new issue page with nit's bug form (`.github/ISSUE_TEMPLATE/bug.yml`) filled in. Details too
 * long for an address lose their end, and say so.
 */
export function issueUrl(report: Report) {
  const { what, details, system } = report;
  const address = (kept: string) =>
    `${ISSUES}?${new URLSearchParams({
      template: "bug.yml",
      title: titleOf(report),
      what: what.trim(),
      version: system?.version ?? "",
      os: system ? systemName(system) : "",
      log: kept,
    })}`;
  let lines = details.split("\n");
  let url = address(details);
  while (url.length > LONGEST_ADDRESS && lines.length > 1) {
    lines = lines.slice(0, Math.max(1, Math.floor(lines.length * 0.85)));
    url = address(`${lines.join("\n")}\n… cut to fit: Copy in nit has all of it`);
  }
  return url;
}
