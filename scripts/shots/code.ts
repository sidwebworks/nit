// The code in the site's animated examples (docs/src/components/demos): read off a real nit, so its
// lines, marks and colours are nit's own.
//
//   bun scripts/shots/code.ts   into docs/src/components/demos/code.json

import { join } from "node:path";
import { chromium, type Locator } from "../../e2e/node_modules/@playwright/test";
import { CHANGES, mergePull5, NEXT_COMMIT } from "./repo.ts";
import { onStage, type Stage } from "./shots.ts";

const OUT = join(import.meta.dir, "../../docs/src/components/demos/code.json");

/** A piece of a line: its colour's place in `palette`, its text, and 1 when it is what changed in the line. */
type Piece = [color: number, text: string, isChanged?: 1];
type Line = { n: number; k?: "add" | "del"; t: Piece[] };

const palette: string[] = [];
const files: Record<string, Line[]> = {};

/**
 * The lines nit shows in `where`, top to bottom. Those nit numbers in CSS are numbered from `from`.
 * In a file with folds, what a fold names (the function it is in) isn't one of its lines: see `folds`.
 */
async function lines(where: Locator, from = 1): Promise<Line[]> {
  const numbered = where.locator("[data-line]");
  return read(await numbered.count() ? numbered : where.locator(".line"), from);
}

async function read(found: Locator, from: number): Promise<Line[]> {
  const read = await found.evaluateAll((all) =>
    all.map((line) => {
      const { line: n, lineType } = (line as HTMLElement).dataset;
      const pieces: { color: string; text: string; isChanged: boolean }[] = [];
      const walk = (node: Node, color: string, isChanged: boolean) => {
        if (node.nodeType === 3) {
          const last = pieces.at(-1);
          const text = node.textContent ?? "";
          if (last && last.isChanged === isChanged && (last.color === color || !text.trim())) last.text += text;
          else if (text) pieces.push({ color, text, isChanged });
          return;
        }
        const el = node as HTMLElement;
        const own = el.style?.getPropertyValue("--diffs-token-dark") || el.style?.getPropertyValue("--hls-dark");
        for (const child of el.childNodes) walk(child, own || color, isChanged || el.hasAttribute("data-diff-span"));
      };
      walk(line, "#d6deeb", false);
      return { n, lineType, pieces };
    }),
  );
  return read.map(({ n, lineType, pieces }, i) => ({
    n: n ? Number(n) : from + i,
    ...(lineType === "change-addition" ? { k: "add" as const } : lineType === "change-deletion" ? { k: "del" as const } : {}),
    t: pieces.map(({ color, text, isChanged }): Piece => {
      if (!palette.includes(color)) palette.push(color);
      const at = palette.indexOf(color);
      return isChanged ? [at, text, 1] : [at, text];
    }),
  }));
}

/** The functions a file's folds name, top to bottom. */
const folds = (where: Locator) => read(where.locator(".line:not([data-line])"), 0);

const pane = (s: Stage) => s.page.getByRole("main").first();
const between = (all: Line[], first: number, last: number) => all.filter((l) => l.n >= first && l.n <= last);

const SCENES: Record<string, (s: Stage) => ReturnType<Stage["open"]>> = {
  async mergeCheck(s) {
    const repo = await s.open(CHANGES.mergeCheck);
    for (const [name, file] of [["query", "query.ts"], ["changedTree", "ChangedTree.tsx"], ["mergedTest", "merged.e2e.ts"]] as const) {
      await s.file(file);
      files[name] = await lines(pane(s));
      if (name === "mergedTest") files["mergedTestFolds"] = await folds(pane(s));
    }
    await s.file("query.ts");
    await s.click(280);
    await s.press("g r");
    const card = s.page.getByRole("region", { name: /References/ }).or(s.page.locator(".peek")).first();
    await s.settle(900);
    await s.press("ArrowDown");
    await s.settle(500);
    files["changedTreeUse"] = (await lines(card, 329)).slice(0, 14);
    await s.press("ArrowDown ArrowDown Enter");
    await s.settle(1200);
    files["mergeChip"] = between(await lines(pane(s)), 1, 40);
    return repo;
  },
  async servers(s) {
    const repo = await s.open(CHANGES.servers);
    await s.file("state.rs");
    files["state"] = await lines(pane(s));
    files["stateFolds"] = await folds(pane(s));
    await s.press("v");
    files["daemon"] = (await lines(pane(s))).slice(0, 30);
    files["daemonFolds"] = await folds(pane(s));
    repo.git("reset", "-q", "--hard", NEXT_COMMIT);
    await s.page.getByText("Out of date").first().waitFor({ timeout: 20_000 });
    await s.press("r");
    await s.settle(2500);
    files["daemonNow"] = (await lines(pane(s))).slice(0, 30);
    await s.file("state.rs");
    await s.settle(600);
    files["stateNow"] = (await lines(pane(s))).slice(0, 30);
    await s.page.getByText("Since you viewed").first().click();
    await s.settle(600);
    files["stateSince"] = (await lines(pane(s))).slice(0, 30);
    return repo;
  },
  async openSource(s) {
    const repo = await s.open(CHANGES.openSource);
    await s.press("g p");
    await s.settle(1200);
    await s.button(/^Start reading/).click();
    await s.settle(1500);
    files["settingsPages"] = between(await lines(pane(s)), 1, 26);
    return repo;
  },
  async conflict(s) {
    const repo = await s.open(CHANGES.install);
    mergePull5(repo);
    await s.button(/in conflict/).click();
    await s.settle(1200);
    const sides = async (name: string, before: number) => {
      const around = s.page.locator(".merged [data-code]");
      files[`${name}Before`] = (await lines(around.nth(0), before)).slice(-12);
      const first = s.page.getByRole("region", { name: "Conflict 1", exact: true });
      files[`${name}Current`] = await lines(first.locator("section").nth(0));
      files[`${name}Incoming`] = await lines(first.locator("section").nth(1));
    };
    await sides("conf", 696);
    await s.page.getByText("SettingsPages.tsx").first().click();
    await s.settle(1200);
    await sides("settings", 1);
    files["settingsAfter"] = await lines(s.page.locator(".merged [data-code]").nth(1), 35);
    return repo;
  },
};

const browser = await chromium.launch({ channel: "chrome" });
const context = { viewport: { width: 1500, height: 2600 }, reducedMotion: "reduce" as const };
await Promise.all(Object.entries(SCENES).map(([name, run]) => onStage(browser, `code-${name}`, { context }, run)));
await browser.close();
if (process.exitCode) throw new Error("Not written: a file is missing");
const rows = Object.entries(files).map(([name, all]) => `  "${name}": [\n${all.map((l) => `    ${JSON.stringify(l)}`).join(",\n")}\n  ]`);
await Bun.write(OUT, `{\n"palette": ${JSON.stringify(palette)},\n"files": {\n${rows.join(",\n")}\n}}\n`);
for (const [name, all] of Object.entries(files)) console.log(name, all.length, all[0]?.n, all.at(-1)?.n);
