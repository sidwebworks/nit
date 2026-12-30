// Releases nit from a Mac: `mise run release:local`.
// Bump package.json and crates/nit/Cargo.toml and add the version's notes to CHANGES.md, commit,
// then tag the commit (`git tag -a v1.6.0`). The notes are CHANGES.md's section, on GitHub and in
// nit alike (crates/nit/src/app/changes.rs), and the file goes up with the downloads, for a nit
// to say what this one would bring. This checks that, reads nit Pro's build settings from the
// repository's variables (gh) and the seal from your Keychain, builds all four targets
// (scripts/compile.ts), tries each build, and after you say yes pushes the tag and publishes the
// release on sidwebworks/nit and the Homebrew formula. Run it in a clone of sidwebworks/nit.
//   --no-publish   build and try only
//   --yes          publish without asking (needed when not run in a terminal)
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";
import pkg from "../package.json" with { type: "json" };
import {
  assetName,
  buildTarget,
  buildUi,
  clean,
  host,
  type LicenceVar,
  out,
  pack,
  REPO as PUBLIC,
  stopAll,
  TARGETS,
  TRIPLES,
  type Target,
} from "./compile";
import { notices } from "./notices";

const root = join(import.meta.dir, "..");
const TAP = "sidwebworks/homebrew-tap";
const SEAL_ITEM = "nit-license-seal";
/** What rustup must add to cross-compile: every target's triple but this machine's own. */
const RUST_TARGETS = TARGETS.filter((t) => t !== host).map((t) => TRIPLES[t]);

const args = new Set(process.argv.slice(2));
const tty = Boolean(process.stdout.isTTY);
const version = pkg.version;
const tag = `v${version}`;

// The steps on screen: each line redrawn in place on a terminal, printed once as it ends otherwise.
type State = "wait" | "run" | "done" | "fail" | "skip";
type Step = { label: string; state: State; note: string; started?: number; ended?: number };
const SPIN = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const paint = (code: string, text: string) => (tty ? `\x1b[${code}m${text}\x1b[0m` : text);
const icon: Record<State, (frame: number) => string> = {
  wait: () => paint("2", "·"),
  run: (f) => paint("36", SPIN[f % SPIN.length] ?? ""),
  done: () => paint("32", "✓"),
  fail: () => paint("31", "✗"),
  skip: () => paint("33", "–"),
};
const clock = (ms: number) => {
  const s = Math.round(ms / 1000);
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
};

class Board {
  steps: Step[];
  drawn = 0;
  frame = 0;
  timer?: ReturnType<typeof setInterval>;
  constructor(labels: string[]) {
    this.steps = labels.map((label) => ({ label, state: "wait", note: "" }));
    if (tty) this.timer = setInterval(() => this.draw(), 100);
    this.draw();
  }
  line(s: Step) {
    const time = s.started ? clock((s.ended ?? Date.now()) - s.started) : "";
    const head = `  ${icon[s.state](this.frame)} ${s.label.padEnd(14)} ${paint("2", time.padEnd(8))} `;
    // The note cut to what's left of the terminal's width: a wrapped line would throw the redraw off.
    const room = (process.stdout.columns || 100) - 28;
    return head + (tty ? s.note.slice(0, Math.max(0, room)) : s.note);
  }
  draw() {
    if (!tty) return;
    this.frame++;
    const up = this.drawn ? `\x1b[${this.drawn}A` : "";
    process.stdout.write(`${up}${this.steps.map((s) => `\x1b[2K${this.line(s)}`).join("\n")}\n`);
    this.drawn = this.steps.length;
  }
  at(i: number) {
    const s = this.steps[i];
    if (!s) throw new Error(`no step at ${i}`);
    return s;
  }
  set(i: number, state: State, note?: string) {
    const s = this.at(i);
    if (state === "run" && !s.started) s.started = Date.now();
    if (state !== "run" && state !== "wait" && s.started) s.ended = Date.now();
    s.state = state;
    if (note !== undefined) s.note = note;
    if (!tty && state !== "run") console.log(this.line(s));
    this.draw();
  }
  note(i: number, note: string) {
    this.at(i).note = note;
  }
  stop() {
    clearInterval(this.timer);
    this.draw();
  }
}

/** Runs `work` as step `i`: its note on success, the step marked failed and the run ended on error. */
async function step(board: Board, i: number, work: () => Promise<string | undefined>) {
  board.set(i, "run");
  try {
    const note = await work();
    board.set(i, "done", note ?? board.at(i).note);
  } catch (e) {
    stopAll();
    board.set(i, "fail", "");
    board.stop();
    console.error(`\n${paint("31", "Stopped:")} ${e instanceof Error ? e.message : e}`);
    process.exit(1);
  }
}

const quiet = async (cmd: ReturnType<typeof $>) => {
  const r = await cmd.quiet().nothrow();
  return { ok: r.exitCode === 0, out: r.stdout.toString().trim(), err: r.stderr.toString().trim() };
};

// What only publishing needs: a build to try can come before them.
const unready: string[] = [];

async function checks() {
  if ((await quiet($`git status --porcelain --untracked-files=no`.cwd(root))).out) {
    unready.push("the working tree has uncommitted changes: commit them, or release from a clean checkout");
  }
  const tags = (await quiet($`git tag --points-at HEAD`.cwd(root))).out.split("\n");
  if (!tags.includes(tag)) {
    unready.push(`${tag} isn't on this commit: tag it, git tag -a ${tag}`);
  }
  // The tag is a release's source, so it has to go where the release is.
  const origin = (await quiet($`git remote get-url --push origin`.cwd(root))).out;
  const bare = origin.replace(/\.git$/, "");
  if (!bare.endsWith(`/${PUBLIC}`) && !bare.endsWith(`:${PUBLIC}`)) {
    unready.push(`origin is ${origin || "not set"}, not ${PUBLIC}: release from a clone of ${PUBLIC}`);
  }
  if (!section()) unready.push(`CHANGES.md has no notes for ${version}: add its section, ## ${version}`);
  if ((await quiet($`gh release view ${tag} -R ${PUBLIC}`)).ok) unready.push(`${tag} is already released on ${PUBLIC}`);
  if (unready.length && !args.has("--no-publish")) throw new Error(unready.join("\n  "));
  const cargo = /^version = "(.+)"$/m.exec(readFileSync(join(root, "crates/nit/Cargo.toml"), "utf8"))?.[1];
  if (cargo !== version) throw new Error(`package.json says ${version}, crates/nit/Cargo.toml says ${cargo}`);
  if (!(await quiet($`gh auth status`)).ok) throw new Error("gh isn't signed in: gh auth login");
  const installed = (await quiet($`rustup target list --installed`.cwd(root))).out.split("\n");
  const missing = RUST_TARGETS.filter((t) => !installed.includes(t));
  if (missing.length && !(await quiet($`rustup target add ${missing}`.cwd(root))).ok) {
    throw new Error(`couldn't add the Rust targets ${missing.join(", ")}`);
  }
  for (const tool of ["zig", "cargo-zigbuild"]) {
    if (!Bun.which(tool)) throw new Error(`${tool} isn't installed: run this as mise run release:local`);
  }
  const added = missing.length ? `, added ${missing.join(", ")}` : "";
  return unready.length ? `not ready to publish (${unready.length})${added}` : `${tag} on this commit${added}`;
}

/** This version's section of CHANGES.md: what it brings, as nit shows it too. */
function section() {
  const text = readFileSync(join(root, "CHANGES.md"), "utf8");
  const heading = `\n## ${version}\n`;
  const at = text.indexOf(heading);
  if (at === -1) return "";
  const rest = text.slice(at + heading.length);
  const end = rest.indexOf("\n## ");
  return (end === -1 ? rest : rest.slice(0, end)).trim();
}

const INSTALL = [
  "Install",
  "",
  `    curl -fsSL https://raw.githubusercontent.com/${PUBLIC}/main/install.sh | sh`,
  "    brew install sidwebworks/tap/nit",
  "",
  "Already on nit? Run nit update.",
].join("\n");

/** The release's notes on GitHub: CHANGES.md's section, and how to install. */
const notes = () => `nit ${version}\n\nWhat's new\n\n${section()}\n\n${INSTALL}`;

/** nit Pro's build-time settings (crates/nit-app/src/license.rs). */
async function settings() {
  const listed = await quiet($`gh variable list --json name,value`.cwd(root));
  if (!listed.ok) throw new Error(`couldn't read the repository's variables: ${listed.err}`);
  const vars = Object.fromEntries((JSON.parse(listed.out) as { name: string; value: string }[]).map((v) => [v.name, v.value]));
  const fromEnv = Boolean(process.env["NIT_LICENSE_SEAL"]);
  const seal = process.env["NIT_LICENSE_SEAL"] || (await quiet($`security find-generic-password -s ${SEAL_ITEM} -w`)).out;
  if (!seal) {
    throw new Error(`the licence seal isn't in your Keychain. Add it once (it asks for the value):\n  security add-generic-password -a "$USER" -s ${SEAL_ITEM} -w`);
  }
  // Typed by compile.ts's list, so a setting the builds pass on can't be left out here.
  const env: Record<LicenceVar, string | undefined> = {
    NIT_DODO_MODE: "live",
    NIT_DODO_PRODUCT_YEAR: vars["NIT_DODO_PRODUCT_YEAR"],
    NIT_DODO_PRODUCT_LIFETIME: vars["NIT_DODO_PRODUCT_LIFETIME"],
    NIT_DODO_PRODUCT_SHARED: vars["NIT_DODO_PRODUCT_SHARED"],
    NIT_BUY_URL: vars["NIT_BUY_URL"],
    NIT_LICENSE_SEAL: seal,
    // When this version was released, the same on every platform: the tag's commit time.
    NIT_RELEASED_AT: (await quiet($`git log -1 --format=%ct`.cwd(root))).out,
  };
  const absent = (["NIT_DODO_PRODUCT_YEAR", "NIT_BUY_URL"] as const).filter((k) => !env[k]);
  if (absent.length) throw new Error(`the repository's variables lack ${absent.join(", ")}`);
  for (const [k, v] of Object.entries(env)) if (v) process.env[k] = v;
  const products = (["YEAR", "LIFETIME", "SHARED"] as const)
    .filter((p) => env[`NIT_DODO_PRODUCT_${p}`])
    .map((p) => p.toLowerCase());
  return `live, ${products.join(" + ")}, seal from ${fromEnv ? "NIT_LICENSE_SEAL" : "Keychain"}`;
}

/**
 * Builds and packs one target, its note following cargo: crates compiled and the one it's on. The
 * four build at once, each in its own folder: the release profile's whole-program pass at the end
 * of each runs on one core, so together they use the rest.
 */
async function buildOne(board: Board, i: number, target: Target) {
  let crates = 0;
  const onLine = (line: string) => {
    const compiling = /^\s*Compiling (\S+)/.exec(line);
    if (compiling) board.note(i, `${++crates} crates · ${compiling[1]}`);
    else if (/^\s*Finished/.test(line)) board.note(i, "packing");
  };
  const bin = await buildTarget(target, onLine, join(root, "crates/target/release-local", target));
  await pack(target, bin, `pkg-${target}`);
  const size = (Bun.file(join(out, assetName(target))).size / 1048576).toFixed(1);
  return `${crates ? `${crates} ${crates === 1 ? "crate" : "crates"} rebuilt, ` : ""}${size} MB`;
}

/** Each archive unpacked and tried as far as this Mac can: runs where it can, its format elsewhere. */
async function tryBuilds() {
  const docker = (await quiet($`docker info`)).ok;
  const said: string[] = [];
  for (const target of TARGETS) {
    const dir = mkdtempSync(join(tmpdir(), `nit-${target}-`));
    try {
      await $`tar -xzf ${join(out, assetName(target))} -C ${dir}`.quiet();
      const bin = join(dir, "nit");
      const format = (await quiet($`file -b ${bin}`)).out;
      const want = target.endsWith("x64") ? /x86[-_]64/ : /arm64|aarch64/;
      if (!want.test(format)) throw new Error(`${target} isn't the right kind of binary: ${format}`);
      let ran: string | undefined;
      if (target === host) ran = (await quiet($`${bin} --version`)).out;
      else if (target === "linux-arm64" && docker) {
        ran = (await quiet($`docker run --rm -v ${bin}:/nit:ro alpine:3 /nit --version`)).out;
      }
      if (ran !== undefined && ran !== version) throw new Error(`${target} says it is ${ran || "nothing"}, not ${version}`);
      said.push(ran !== undefined ? `${target} ran` : `${target} format`);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
  // The x64 builds need an x86-64-v3 CPU (.cargo/config.toml), which neither Rosetta nor
  // Docker's emulation gives: only their format is checked here.
  return said.join(", ") + (docker ? "" : " (Docker isn't running: linux-arm64 not run)");
}

async function ask(question: string) {
  if (args.has("--yes")) return true;
  if (!process.stdin.isTTY) throw new Error("not in a terminal: pass --yes to publish");
  return /^y(es)?$/i.test((prompt(question) ?? "").trim());
}

async function publish() {
  const file = join(mkdtempSync(join(tmpdir(), "nit-notes-")), "notes.md");
  writeFileSync(file, `${notes()}\n`);
  // CHANGES.md goes up beside the downloads: an older nit reads what this one brings from it.
  const assets = [
    ...TARGETS.flatMap((t) => [join(out, assetName(t)), join(out, `${assetName(t)}.sha256`)]),
    join(root, "CHANGES.md"),
  ];
  // Without --verify-tag, GitHub would make a missing tag itself, on main's latest commit.
  const made = await quiet($`gh release create ${tag} ${assets} --repo ${PUBLIC} --verify-tag --title ${tag} --notes-file ${file}`);
  if (!made.ok) throw new Error(`gh release create: ${made.err}`);
  return made.out;
}

async function homebrew() {
  const formula = (await quiet($`bun scripts/formula.ts ${out}`.cwd(root))).out;
  if (!formula.includes(`version "${version}"`)) throw new Error("the formula didn't come out for this version");
  const dir = mkdtempSync(join(tmpdir(), "nit-tap-"));
  try {
    const cloned = await quiet($`gh repo clone ${TAP} ${dir} -- -q`);
    if (!cloned.ok) throw new Error(`couldn't clone ${TAP}: ${cloned.err}`);
    writeFileSync(join(dir, "Formula/nit.rb"), `${formula}\n`);
    for (const cmd of [$`git add Formula/nit.rb`, $`git commit -q -m ${`nit ${tag}`}`, $`git push -q origin HEAD`]) {
      const r = await quiet(cmd.cwd(dir));
      if (!r.ok) throw new Error(`${TAP}: ${r.err}`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  return `${TAP} at ${version}`;
}

async function pushTag() {
  const pushed = await quiet($`git push origin ${tag}`.cwd(root));
  if (!pushed.ok) throw new Error(`git push origin ${tag}: ${pushed.err}`);
  return `origin has ${tag}`;
}

console.log(`\n  nit ${tag}\n`);
const builds = TARGETS.map((t) => t as string);
const board = new Board(["Checks", "Settings", "Page", ...builds, "Try"]);
await step(board, 0, checks);
await step(board, 1, settings);
await step(board, 2, async () => {
  // Made here and not at the packing, so one that can't be made stops the release before the builds.
  await notices();
  await buildUi("error");
  clean();
  return "dist/ui";
});
await Promise.all(TARGETS.map((target, n) => step(board, 3 + n, () => buildOne(board, 3 + n, target))));
await step(board, 3 + TARGETS.length, tryBuilds);
board.stop();

if (args.has("--no-publish")) {
  const before = unready.map((u) => `\n  Before publishing: ${u}`).join("");
  console.log(`\n  Built in ${out}. Nothing published (--no-publish).${before}\n`);
  process.exit(0);
}
console.log("");
if (!(await ask(`  Publish nit ${tag} to ${PUBLIC} and Homebrew? [y/N] `))) {
  console.log("  Nothing published.\n");
  process.exit(0);
}
console.log("");
const after = new Board(["Tag", "Release", "Homebrew"]);
await step(after, 0, pushTag);
await step(after, 1, publish);
await step(after, 2, homebrew);
after.stop();
console.log(`\n  nit ${tag} is out: https://github.com/${PUBLIC}/releases/tag/${tag}\n`);
