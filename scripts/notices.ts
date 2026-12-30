// The third-party notices nit ships: every crate in crates/Cargo.lock, every package the page
// bundles (package.json's dependencies and theirs), each with its licence and the licence files it
// ships, read from cargo's registry and node_modules, identical texts printed once; then NOTICE,
// for the code in nit's own files that came from elsewhere.
// Each release archive carries them as THIRD-PARTY-NOTICES.txt beside the binary, made as it is
// packed (scripts/compile.ts); `nit notices` says where they are.
//   bun scripts/notices.ts   write them to dist/, to read
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { $ } from "bun";

const root = join(import.meta.dir, "..");
const LICENCE_FILE = /^(licen[cs]e|copying|notice|unlicense|copyright)([-._].*)?$/i;

type Entry = { name: string; version: string; licence: string; texts: string[]; source?: string };

function licenceTexts(dir: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((f) => LICENCE_FILE.test(f) && statSync(join(dir, f)).isFile())
    .sort()
    .map((f) => readFileSync(join(dir, f), "utf8").replace(/\r\n/g, "\n").trim())
    .filter((t) => t.length > 0);
}

function crates(): Entry[] {
  const lock = Bun.TOML.parse(readFileSync(join(root, "crates/Cargo.lock"), "utf8")) as {
    package: { name: string; version: string; source?: string }[];
  };
  const registry = join(process.env["CARGO_HOME"] ?? join(homedir(), ".cargo"), "registry/src");
  const indexes = existsSync(registry) ? readdirSync(registry).map((d) => join(registry, d)) : [];
  return lock.package
    .filter((p) => p.source?.startsWith("registry+"))
    .map((p) => {
      const dir = indexes.map((i) => join(i, `${p.name}-${p.version}`)).find(existsSync);
      if (!dir) throw new Error(`${p.name} ${p.version} isn't in cargo's registry, so its licence can't be read`);
      const manifest = Bun.TOML.parse(readFileSync(join(dir, "Cargo.toml"), "utf8")) as {
        package?: { license?: string; "license-file"?: string; repository?: string };
      };
      const licence = manifest.package?.license ?? manifest.package?.["license-file"] ?? "see its files";
      const source = manifest.package?.repository;
      return {
        name: p.name,
        version: p.version,
        licence,
        texts: licenceTexts(dir),
        ...(source !== undefined ? { source } : {}),
      };
    });
}

function npm(): Entry[] {
  const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
  const seen = new Map<string, Entry>();
  // Node's lookup: the package's own node_modules, then each one above it.
  const find = (name: string, from: string): string | undefined => {
    for (let dir = from; dir.startsWith(root); dir = join(dir, "..")) {
      const at = join(dir, "node_modules", name);
      if (existsSync(join(at, "package.json"))) return at;
      if (dir === root) break;
    }
    return undefined;
  };
  const visit = (name: string, from: string) => {
    const dir = find(name, from);
    if (!dir || seen.has(dir)) return;
    const manifest = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
    const licence =
      typeof manifest.license === "string" ? manifest.license : (manifest.license?.type ?? "see its files");
    const repo = typeof manifest.repository === "string" ? manifest.repository : manifest.repository?.url;
    seen.set(dir, { name: manifest.name, version: manifest.version, licence, texts: licenceTexts(dir), source: repo });
    for (const dep of Object.keys(manifest.dependencies ?? {})) visit(dep, dir);
  };
  for (const dep of Object.keys(pkg.dependencies ?? {})) visit(dep, root);
  return [...seen.values()];
}

function render(sections: [string, Entry[]][]): string {
  const texts = new Map<string, number>();
  const lines: string[] = [
    "Third-party software in nit",
    "",
    "nit includes the software listed below. Each is listed with its licence; the licence texts",
    "it ships follow, each printed once and numbered.",
    "",
  ];
  const body: string[] = [];
  for (const [title, entries] of sections) {
    lines.push(title, "");
    for (const e of entries.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))) {
      const refs = e.texts.map((t) => {
        if (!texts.has(t)) {
          texts.set(t, texts.size + 1);
          body.push(`---------- [${texts.size}] ----------`, "", t, "");
        }
        return `[${texts.get(t)}]`;
      });
      // A package without licence files is named by its source, where its licence is.
      const where = refs.length
        ? `  ${refs.join(" ")}`
        : `  (no licence file in the package${e.source ? `; ${e.source}` : ""})`;
      lines.push(`  ${e.name} ${e.version}  ${e.licence}${where}`);
    }
    lines.push("");
  }
  lines.push("Licence texts", "", ...body, "", readFileSync(join(root, "NOTICE"), "utf8"));
  return `${lines.join("\n").trimEnd()}\n`;
}

let made: Promise<string> | undefined;

/** The whole text, made once however many archives ask for it. */
export function notices() {
  made ??= (async () => {
    // Every platform's crates: the notices list them all, and a build fetches only its own.
    await $`cargo fetch --locked --manifest-path ${join(root, "crates/Cargo.toml")}`.quiet();
    return render([
      ["Rust crates (the server)", crates()],
      ["npm packages (the page)", npm()],
    ]);
  })();
  return made;
}

if (import.meta.main) {
  const out = join(root, "dist/THIRD-PARTY-NOTICES.txt");
  await Bun.write(out, await notices());
  console.log(out);
}
