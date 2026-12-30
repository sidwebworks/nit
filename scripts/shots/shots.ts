// The pictures of nit on its website and in its docs, taken from a debug build in a browser of
// their own. Run it again after the UI changes:
//   mise run build:ui && cargo build -p nit
//   bun scripts/shots/shots.ts [name…]   all of them, or the ones named, into docs/public (shots/, or a scene's own `out`)

import { execFileSync } from "node:child_process";
import { mkdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { type Browser, type BrowserContextOptions, chromium, type Page } from "../../e2e/node_modules/@playwright/test";
import { type FakeGitHub, startGitHub } from "../../e2e/github.ts";
import { type Nit, type Repo, startNit } from "../../e2e/nit.ts";
import { SHOTS } from "./scenes.ts";
import { CHANGES, type Change, cloneNit } from "./repo.ts";

const PUBLIC = join(import.meta.dir, "../../docs/public");
export const OUT = join(PUBLIC, "shots");

export type Size = { width: number; height: number };
export const SIZE: Size = { width: 1160, height: 680 };

/** What a scene has to work with. */
export class Stage {
  constructor(
    readonly page: Page,
    readonly nit: Nit,
    readonly github: FakeGitHub,
  ) {}

  /** Opens a change of nit's own. */
  async open(change: Change = CHANGES.mergeCheck): Promise<Repo> {
    const repo = cloneNit(change);
    this.github.reset(repo.git("rev-parse", "HEAD"), repo.git("rev-parse", "main"));
    this.github.title = change.title ?? repo.git("log", "-1", "--format=%s").trim();
    this.github.description = change.description ?? repo.git("log", "-1", "--format=%b").trim();
    await this.page.goto(this.nit.review(repo), { waitUntil: "commit" });
    await this.page.getByRole("treeitem").first().waitFor({ timeout: 30_000 });
    // The code gets the room the outline takes.
    await this.page.waitForTimeout(600);
    const outline = this.button(/^Hide the right pane/);
    if (await outline.isVisible()) await outline.click();
    await this.settle();
    return repo;
  }

  async file(name: string) {
    await this.page.getByRole("treeitem", { name: new RegExp(`^${name.replace(".", "\\.")}`) }).click();
    await this.settle();
  }

  /** The code of line `n` of the file as the change leaves it, in one column or two. */
  line = (n: number) => this.page.locator(`[data-line="${n}"]:not([data-line-type="change-deletion"])`).last();

  /** Puts the cursor on line `n`: on `word` in it, or at its start. */
  async click(n: number, word?: string) {
    const line = this.line(n);
    await (word ? line.getByText(word, { exact: true }).last() : line).click(word ? {} : { position: { x: 90, y: 8 } });
    await this.settle();
  }

  button = (name: string | RegExp) => this.page.getByRole("button", { name }).first();

  /** Until fonts, colours and animations are still. */
  async settle(ms = 350) {
    await this.page.waitForTimeout(ms);
  }

  /** Presses keys one after the other. */
  async press(keys: string) {
    for (const key of keys.split(" ")) await this.page.keyboard.press(key);
    await this.settle();
  }

  async type(text: string) {
    await this.page.keyboard.type(text);
    await this.settle();
  }
}

/** Writes what the page shows as the picture `name`: a WebP in shots/, or the PNG at `out` under docs/public. */
async function write(page: Page, name: string, out?: string) {
  if (out) {
    await page.screenshot({ path: join(PUBLIC, out), animations: "disabled", caret: "initial" });
    console.log(`${name}: ${Math.round(statSync(join(PUBLIC, out)).size / 1024)} KB`);
    return;
  }
  const png = join(tmpdir(), `nit-shot-${name}.png`);
  const webp = join(OUT, `${name}.webp`);
  await page.screenshot({ path: png, animations: "disabled", caret: "initial" });
  execFileSync("cwebp", ["-quiet", "-q", "86", "-m", "6", "-sharp_yuv", png, "-o", webp]);
  rmSync(png);
  console.log(`${name}: ${Math.round(statSync(webp).size / 1024)} KB`);
}

type Setup = { isSplit?: boolean; theme?: string; context: BrowserContextOptions };

/** Runs `run` on a nit of its own, in Night Owl like the site unless given another dark theme, and clears up after it. */
export async function onStage(browser: Browser, name: string, setup: Setup, run: (stage: Stage) => Promise<Repo>) {
  const github = await startGitHub();
  const nit = await startNit(github.url);
  const config = join(nit.configDir, "config.toml");
  const text = await Bun.file(config).text();
  const themed = text.replace("[appearance]\n", `[appearance]\ntheme = "dark"\ndark-theme = "${setup.theme ?? "night-owl"}"\n`);
  writeFileSync(config, `${themed}[diff]\nlayout = "${setup.isSplit ? "split" : "unified"}"\n`);
  const context = await browser.newContext({ colorScheme: "dark", ...setup.context });
  context.setDefaultTimeout(8000);
  context.setDefaultNavigationTimeout(30_000);
  const stage = new Stage(await context.newPage(), nit, github);
  let repo: Repo | undefined;
  try {
    repo = await run(stage);
  } catch (error) {
    await stage.page.screenshot({ path: join(tmpdir(), `nit-shot-${name}.png`) }).catch(() => {});
    // The link that signs the browser in stays out of what is printed.
    const why = String(error).replace(/\/auth\/\S+/g, "/auth/…");
    console.error(`${name} failed; the page then: ${join(tmpdir(), `nit-shot-${name}.png`)}\n${why}`);
    process.exitCode = 1;
  } finally {
    await context.close();
    nit.stop();
    await github.close();
    repo?.remove();
  }
}

function take(browser: Browser, name: string) {
  const scene = SHOTS[name];
  if (!scene) throw new Error(`No picture named ${name}`);
  const context = { viewport: scene.size ?? SIZE, deviceScaleFactor: 2, reducedMotion: "reduce" as const };
  const setup: Setup = {
    ...(scene.isSplit !== undefined ? { isSplit: scene.isSplit } : {}),
    ...(scene.theme !== undefined ? { theme: scene.theme } : {}),
    context,
  };
  return onStage(browser, name, setup, async (stage) => {
    const repo = await scene.run(stage);
    await write(stage.page, name, scene.out);
    return repo;
  });
}

if (import.meta.main) {
  const names = process.argv.slice(2).length ? process.argv.slice(2) : Object.keys(SHOTS);
  const unknown = names.filter((n) => !SHOTS[n]);
  if (unknown.length) throw new Error(`No picture named ${unknown.join(", ")}. There are: ${Object.keys(SHOTS).join(", ")}`);
  mkdirSync(OUT, { recursive: true });
  const browser = await chromium.launch({ channel: "chrome" });
  try {
    // Three at a time: each has a nit of its own.
    const left = [...names];
    await Promise.all(
      Array.from({ length: 3 }, async () => {
        for (let name = left.shift(); name; name = left.shift()) await take(browser, name);
      }),
    );
  } finally {
    await browser.close();
  }
}
