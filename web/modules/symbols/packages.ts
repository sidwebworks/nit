/**
 * Which package a word names: a bare import in JavaScript, TypeScript or Go, or a dependency in
 * package.json, Cargo.toml, go.mod, requirements*.txt or pyproject.toml. Read from the one line,
 * so nothing is fetched to know it. ⌘-click on one opens its card (`openPackage`).
 *
 * One line at a time, so a manifest's section isn't known: any `"name": "^1.2"` pair in
 * package.json and any `name = "1.2"` in Cargo.toml counts, bar the keys that are never packages.
 * Read the file's sections on the server if a wrong card ever matters. Rust and Python imports
 * are identifiers, which the language server answers; their manifests are covered here.
 */

import { basename } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { PackageInfo } from "~/shared/server/api";
import { packageQuery, queryClient } from "~/shared/server/query";
import type { IHoverService } from "./hover-service";

export type Ecosystem = "npm" | "cargo" | "go" | "pypi";
export type Package = {
  eco: Ecosystem;
  name: string;
  /** The version or range as the manifest writes it; none from an import. */
  spec?: string;
  /** Where the name is on the line. */
  col: number;
  end: number;
};

const SCRIPT_FILE = /\.(?:[cm]?[jt]sx?|vue|svelte|astro)$/;
const NPM_NAME = /^(?:@[a-z0-9~][\w.~-]*\/)?[a-z0-9~][\w.~-]*/i;
/** A version, range or protocol a dependency is given: not a script, a path or a description. */
const NPM_SPEC = /^(?:[\^~<>=]*\s*v?\d|\*$|latest$|next$|workspace:|catalog:|npm:)/;
const NOT_NPM = new Set(["version", "node", "npm", "pnpm", "yarn", "bun", "vscode"]);
const NOT_CRATE = new Set(
  "name version edition authors license description repository homepage documentation readme rust-version resolver publish path members default opt-level lto codegen-units debug panic strip keywords categories build links workspace package".split(
    " ",
  ),
);

function toPackage(eco: Ecosystem, line: string, name: string, from: number, spec?: string): Package | null {
  const col = line.indexOf(name, from);
  return col < 0 ? null : { eco, name, ...(spec ? { spec } : {}), col, end: col + name.length };
}

/** Every package named on the line; `packageAt` picks the one under a column. */
export function packagesOn(path: string, line: string): Package[] {
  const file = basename(path);
  const out: (Package | null)[] = [];
  let m: RegExpExecArray | null;
  if (file === "package.json") {
    m = /^\s*"([^"]+)"\s*:\s*"([^"]*)"/.exec(line);
    const name = m?.[1];
    const spec = m?.[2];
    if (name && spec !== undefined && NPM_NAME.exec(name)?.[0] === name && NPM_SPEC.test(spec) && !NOT_NPM.has(name))
      out.push(toPackage("npm", line, name, 0, spec));
  } else if (file === "Cargo.toml") {
    m = /^\s*\[(?:[\w.'"()=\s-]*\.)?(?:dev-|build-)?dependencies\.([\w-]+)\]/.exec(line);
    const section = m?.[1];
    if (section) out.push(toPackage("cargo", line, section, line.lastIndexOf(".")));
    m = /^\s*([\w-]+)\s*=\s*(?:"([^"]*)"|\{(.*)\})/.exec(line);
    const crate = m?.[1];
    if (m && crate && !NOT_CRATE.has(crate)) {
      const quoted = m[2];
      const table = m[3];
      // `foo = { package = "real-name", version = "1" }` is the crate real-name.
      const renamed = table ? /\bpackage\s*=\s*"([^"]+)"/.exec(table)?.[1] : undefined;
      const spec = quoted ?? (table ? /\bversion\s*=\s*"([^"]+)"/.exec(table)?.[1] : undefined);
      // A string is a version requirement; a table is a crates.io crate unless it only points
      // at a path or a git repository.
      const published =
        quoted !== undefined ? /^[\^~<>=*\d]/.test(quoted) : !!spec || !/\b(?:path|git)\s*=/.test(table ?? "");
      if (published) {
        const pkg = toPackage("cargo", line, crate, 0, spec);
        if (pkg) out.push({ ...pkg, name: renamed ?? crate });
      }
    }
  } else if (file === "go.mod") {
    m = /^\s*(?:require\s+|replace\s+)?([\w.-]+\.[a-z]+\/[\w./~-]+)\s+(v[\w.+-]+)/.exec(line);
    const mod = m?.[1];
    const version = m?.[2];
    if (mod && version) out.push(toPackage("go", line, mod, 0, version));
  } else if (/^requirements[\w.-]*\.txt$/.test(file) || /(^|\/)requirements\/[\w.-]+\.txt$/.test(path)) {
    m =
      /^\s*([A-Za-z0-9][\w.-]*)(?:\[[^\]]*\])?\s*((?:[=<>!~]=?|===)\s*[\w.*+!-]+(?:\s*,\s*[=<>!~]=?\s*[\w.*+!-]+)*)?/.exec(
        line,
      );
    const name = m?.[1];
    if (name && !line.trimStart().startsWith("-")) out.push(toPackage("pypi", line, name, 0, m?.[2]));
  } else if (file === "pyproject.toml") {
    // A requirement string in a list: "requests>=2.31", 'uvicorn[standard]'.
    m = /^\s*["']([A-Za-z0-9][\w.-]*)(?:\[[^\]]*\])?\s*((?:[=<>!~]=?)[^"';]*)?(?:;[^"']*)?["']\s*,?\s*$/.exec(line);
    const name = m?.[1];
    if (name) out.push(toPackage("pypi", line, name, 0, m?.[2]?.trim()));
    // Poetry's table: requests = "^2.31".
    m = /^\s*([A-Za-z0-9][\w.-]*)\s*=\s*"([\^~<>=*\d][^"]*)"/.exec(line);
    const poetry = m?.[1];
    const poetrySpec = m?.[2];
    if (poetry && poetrySpec && !NOT_CRATE.has(poetry) && poetry !== "python" && poetry !== "requires-python")
      out.push(toPackage("pypi", line, poetry, 0, poetrySpec));
  } else if (SCRIPT_FILE.test(file)) {
    const spec = /(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)(["'])([^"']+)\1/g;
    for (m = spec.exec(line); m; m = spec.exec(line)) {
      // Bare only: not a relative path, an alias (~/, #, @/) or a built-in (node:, bun:).
      const imported = m[2] ?? "";
      const name = /^[.#~/]|^@\/|:/.test(imported) ? undefined : NPM_NAME.exec(imported)?.[0];
      if (name) out.push(toPackage("npm", line, name, m.index));
    }
  } else if (file.endsWith(".go")) {
    m = /^\s*(?:import\s+)?(?:[\w.]+\s+)?"([\w.-]+\.[a-z]+\/[^"\s]+)"\s*$/.exec(line);
    const pkg = m?.[1];
    if (pkg) out.push(toPackage("go", line, pkg, 0));
  }
  return out.filter((p): p is Package => p !== null);
}

/** The package the word starting at `col` (and `length` long) names, if it names one. */
export function packageAt(path: string, line: string, col: number, length = 1): Package | null {
  return packagesOn(path, line).find((p) => col < p.end && col + length > p.col) ?? null;
}

const REGISTRY = { npm: "npm", cargo: "crates.io", go: "Go modules", pypi: "PyPI" } as const;

/**
 * A registry's words as plain text in the card's Markdown: what an author wrote in a description
 * or a deprecation notice is shown, never run (no image fetched from their server, no link of
 * theirs, not even a bare address or email GFM would make one), and stays on one line.
 */
const plain = (text: string) =>
  text
    .replace(/\s+/g, " ")
    .replace(/[\\`*_[\](){}<>#!|~:@]/g, "\\$&")
    .replace(/(www)\./gi, "$1\\.");
/** Inside a code span, where only a backtick could end it. */
const code = (text: string) => text.replace(/[`\n]/g, " ");
/** A link target: a web address with nothing that would end the link. */
const target = (url: string) => encodeURI(url).replace(/[()]/g, (c) => `%${c.charCodeAt(0).toString(16)}`);

/** The card's text for a package: what the manifest asks for, and what its registry says once it has answered. */
export function packageCardMarkdown(p: Package, info?: PackageInfo, error?: string) {
  const facts = [
    `**${plain(p.name)}**`,
    info?.latest ? `\`${code(info.latest)}\`` : null,
    info?.license ? plain(info.license) : null,
    p.spec ? `asked for \`${code(p.spec)}\`` : null,
  ].filter(Boolean);
  const lines = [facts.join(" · ")];
  if (info?.deprecated) lines.push(`> **Deprecated.** ${plain(info.deprecated)}`);
  if (info?.description) lines.push(plain(info.description));
  if (info) lines.push(info.links.map((l) => `[${plain(l.label)}](${target(l.url)})`).join(" · "));
  else lines.push(error ? plain(error) : `Asking ${REGISTRY[p.eco]}…`);
  return lines.join("\n\n");
}

/**
 * ⌘-click on a package's name (a dependency in a manifest, a bare import) opens its card: the
 * latest version, what it is, its licence, and links to its registry page (npmx for npm,
 * crates.io and docs.rs, pkg.go.dev, PyPI). The registry is asked only on that click, by nit's
 * server, with the package's name and nothing else; an answer is kept for a day (TanStack Query, in
 * IndexedDB across reloads).
 */

/** The package the word names, read from its line in the code. */
export function packageOf(el: Element, path: string, col: number): Package | null {
  const line = el.closest("[data-line]")?.textContent;
  return line ? packageAt(path, line.replace(/\n$/, ""), col, el.textContent?.length || 1) : null;
}

/** Opens the card for the package under the word, if it names one; says whether it did. */
export function openPackage(hover: IHoverService, el: Element, path: string, col: number): boolean {
  const p = packageOf(el, path, col);
  if (!p) return false;
  const query = packageQuery(p.eco, p.name, p.spec);
  // The click pins the card with what is in memory, or with who is being asked. The answer then
  // fills that card in only if it is still the one showing: put away meanwhile, it stays away.
  hover.pinCard(el, packageCardMarkdown(p, queryClient.getQueryData(query.queryKey)));
  queryClient.query(query).then(
    (info) => hover.updatePinnedCard(el, packageCardMarkdown(p, info)),
    (e) =>
      hover.updatePinnedCard(el, packageCardMarkdown(p, undefined, reasonOf(e, "The registry couldn't be reached."))),
  );
  return true;
}
