// The page's structure rules:
//   - layers: shared -> modules -> app; no import goes up. In a module, the logic is below its ui/.
//     web/ui imports only itself and shared/lib. shared/ may name a module's type, never run its code;
//   - components: a module's are in its ui/;
//   - names: a file is named in kebab-case (review-service.ts), a component's as the component is (Peek.tsx);
//   - imports: ~/ (web/) for another folder or module, ./ and ../ inside one;
//   - no barrels: no index file, and nothing passed on from another file. ui/icons.ts is the one list
//     of the icons nit draws, each from its own file of the package;
//   - time: a timer function is called only in web/shared/lib/async.ts;
//   - dates: read, said and compared by web/shared/lib/date.ts (@internationalized/date); Date.now()
//     is only a clock;
//   - queries: asked for with queryClient.query(), not the methods it replaces;
//   - listeners: none attached when a file is imported (top level);
//   - state: no module-level `let`.
// And the Rust side's: each crate depends only on crates below it (CRATE_RANK), and each part of the
// nit binary names only parts below it (PART_RANK).
//   bun scripts/layers.ts --check   fail on any file that breaks one, and say which
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const web = join(import.meta.dir, "..", "web");

/** How high a file is: it imports what is as high as it is, or lower. */
function rankOf(name: string): { layer: string; rank: number } | null {
  const [top, part, inner] = name.split("/");
  if (top === "app" || name === "main.tsx") return { layer: "app", rank: 4 };
  if (top === "modules") {
    return inner === "ui" ? { layer: `modules/${part}/ui`, rank: 3 } : { layer: `modules/${part}`, rank: 2 };
  }
  if (top === "shared") return part === "lib" ? { layer: "shared/lib", rank: 0 } : { layer: "shared", rank: 1 };
  return top === "ui" ? { layer: "ui", rank: 1 } : null;
}
const TIMER = /\b(setTimeout|setInterval|requestAnimationFrame|requestIdleCallback)\b/;
const OLD_QUERY = /\b(ensure|fetch|prefetch)(Infinite)?Query(Data)?\(/;
const TIME_FILE = "shared/lib/async.ts";
const DATE = /\bnew Date\b|\bDate\.(parse|UTC)\b|\bIntl\.DateTimeFormat\b|\.toLocale(Date|Time)String\b/;
const DATE_FILE = "shared/lib/date.ts";

function sources(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && !name.endsWith(".d.ts") ? [path] : [];
  });
}

/** The commands' list: its icons are all that is drawn in it. */
const NOT_A_COMPONENT = "modules/commands/actions.tsx";

/** review-service, or Peek for a component and its test. */
const KEBAB = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const COMPONENT = /^[A-Z][A-Za-z0-9]*$/;

/** The files, tests too, that are named another way. */
function misnamed(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === "dist" ? [] : misnamed(path);
    if (!/\.tsx?$/.test(name)) return [];
    const stem = name.replace(/(\.test|\.d)?\.tsx?$/, "");
    const isFine = KEBAB.test(stem) || (COMPONENT.test(stem) && (name.endsWith(".tsx") || name.endsWith(".test.ts")));
    return isFine ? [] : [`web/${relative(web, path)}: kebab-case, or PascalCase for a component`];
  });
}

/** What a file belongs to: its module, or its folder in web/. */
const homeOf = (name: string) => name.split("/").slice(0, name.startsWith("modules/") ? 2 : 1).join("/");
const isNested = (name: string) => name.includes("/");

/** Each rule this file breaks, with the line it breaks it on. */
function violations(file: string): string[] {
  const name = relative(web, file);
  const from = rankOf(name);
  const found: string[] = [];
  if (from?.rank === 2 && name.endsWith(".tsx") && name !== NOT_A_COMPONENT) {
    found.push(`web/${name}: a module's components go in its ui/`);
  }
  if (/(^|\/)index\.tsx?$/.test(name)) found.push(`web/${name}: an index file: import from the file itself`);
  readFileSync(file, "utf8")
    .split("\n")
    .forEach((line, index) => {
      const at = `web/${name}:${index + 1}`;
      const code = line.replace(/\/\/.*$/, "");
      if (/^\s*(\*|\/\*)/.test(line)) return;
      if (name !== TIME_FILE && TIMER.test(code)) found.push(`${at}: a timer outside shared/lib/async.ts`);
      if (name !== DATE_FILE && DATE.test(code)) found.push(`${at}: a date handled outside shared/lib/date.ts`);
      if (/^\S.*\baddEventListener\b/.test(code) && !/^(export\s+)?type\s/.test(code)) {
        found.push(`${at}: a listener attached when the file is imported`);
      }
      if (/^export\b.*\bfrom\s+["'][.~]/.test(code)) found.push(`${at}: passed on from another file: import it from there`);
      if (OLD_QUERY.test(code)) found.push(`${at}: deprecated by TanStack Query: queryClient.query()`);
      if (/^(export\s+)?let\s/.test(code)) found.push(`${at}: a module-level let`);
      if (/\b(?:private|protected)\s+(?:readonly\s+)?(?:async\s+)?(?:get\s+|set\s+)?_[A-Za-z0-9]/.test(code))
        found.push(`${at}: private/protected member starts with _`);
      const quoted = /\bfrom\s+["']([.~]\/?[^"']*)["']|\bimport\s*\(\s*["']([.~]\/?[^"']*)["']/.exec(code);
      const target = quoted?.[1] ?? quoted?.[2];
      if (!target) return;
      const path = target.startsWith("~/") ? target.slice(2) : relative(web, resolve(dirname(file), target));
      if (isNested(name) && target.startsWith(".") !== (homeOf(path) === homeOf(name))) {
        found.push(`${at}: ${target}: ~/ for another folder or module, ./ and ../ inside one`);
      }
      const to = rankOf(path);
      if (!to || !from) return;
      const isOnlyType = from.layer === "shared" && /^\s*import type\b/.test(code);
      const isUp = to.rank > from.rank && !isOnlyType;
      const isUiReach = from.layer === "ui" && to.layer === "shared";
      if (isUp || isUiReach) found.push(`${at}: ${from.layer} imports ${to.layer}, a layer above it`);
    });
  return found;
}

const crates = join(import.meta.dir, "..", "crates");

/**
 * How high each of nit's crates is: one depends only on lower ones, its tests too. A new crate,
 * or a dependency that goes up or sideways, fails here first.
 */
const CRATE_RANK: Record<string, number> = {
  "nit-core": 0,
  "nit-lsp": 0,
  "nit-agents": 0,
  "nit-app": 1,
  "nit-plugins": 2,
  "nit-repo": 2,
  "nit-code": 3,
  "nit-ai": 4,
  nit: 5,
};

/** Each dependency of a crate's Cargo.toml on another of nit's crates that goes up or sideways. */
function crateViolations(): string[] {
  return readdirSync(crates).flatMap((name) => {
    const manifest = join(crates, name, "Cargo.toml");
    if (name === "target" || !statSync(join(crates, name)).isDirectory()) return [];
    const rank = CRATE_RANK[name];
    if (rank === undefined) return [`crates/${name}: not in scripts/layers.ts's CRATE_RANK`];
    return readFileSync(manifest, "utf8")
      .split("\n")
      .flatMap((line, index) => {
        const dep = /^(nit(-[a-z]+)?)\s*[.=]/.exec(line)?.[1];
        if (!dep) return [];
        const isUp = (CRATE_RANK[dep] ?? Infinity) >= rank;
        return isUp ? [`crates/${name}/Cargo.toml:${index + 1}: ${name} depends on ${dep}, which isn't below it`] : [];
      });
  });
}

/**
 * How high each part of the nit binary (crates/nit/src) is, by its top module, or app's file:
 * this nit <- server <- daemon <- commands <- main. A part names only lower ones. typescript, a
 * test that writes the page's types from the server's and the daemon's, is above them all.
 */
const PART_RANK: Record<string, number> = {
  app: 0,
  "app/hosts": 0,
  "app/forge_link": 0,
  "app/help": 0,
  memory: 0,
  opener: 0,
  resume: 0,
  this_nit: 1,
  "app/release": 2,
  notes: 3,
  link: 3,
  "app/changes": 3,
  cli: 3,
  login_service: 4,
  desktop: 4,
  server: 5,
  menubar: 6,
  daemon: 7,
  commands: 8,
  main: 9,
  typescript: 10,
};

const binary = join(crates, "nit", "src");

/** A file's part: `daemon` for daemon.rs and daemon/x.rs, `app/hosts` for app/hosts.rs. */
function partOf(path: string): string {
  const [top = "", inner] = path.replace(/\.rs$/, "").split("/");
  return top === "app" && inner && inner !== "mod" ? `app/${inner}` : top;
}

/** What a module path names (`app::hosts::NAME`): its part. */
function namedPart(path: string[]): string {
  const [top = "", inner] = path;
  return top === "app" && inner && /^[a-z_]+$/.test(inner) ? `app/${inner}` : top;
}

/** The module a file is: `daemon::socket` for daemon/socket.rs, `app` for app/mod.rs. */
function moduleOf(name: string): string[] {
  const path = name.replace(/\.rs$/, "").split("/");
  return path.at(-1) === "mod" || name === "main.rs" ? path.slice(0, -1) : path;
}

/** `code` with its comments, strings and characters blanked, each place kept. */
function blanked(code: string): string {
  const QUOTED = /\/\/.*|\/\*[\s\S]*?\*\/|\br(#*)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\u\{[0-9a-fA-F]+\}|\\.|[^\\'\n])'/g;
  return code.replace(QUOTED, (m) => m.replace(/[^\n]/g, " "));
}

/** Where the `{` at `open` is closed. */
function closing(code: string, open: number): number {
  let depth = 0;
  for (let at = open; at < code.length; at++) {
    if (code[at] === "{") depth++;
    if (code[at] === "}" && --depth === 0) return at;
  }
  return code.length;
}

type Named = { path: string[]; index: number };

/**
 * The paths a `use` tree from `at` names, each where it starts: `a::{b, c::{d, e as f}}` is
 * a::b, a::c::d and a::c::e. Also a path in code (`a::b::call(…)`). `end` is where it stops.
 */
function tree(code: string, at: number, prefix: string[]): { names: Named[]; end: number } {
  const step = (re: RegExp, from: number) => {
    re.lastIndex = from;
    const m = re.exec(code);
    return m ? { text: m[1] ?? "", end: re.lastIndex } : null;
  };
  const start = step(/\s*/y, at)?.end ?? at;
  const path = [...prefix];
  let to = start;
  for (;;) {
    if (step(/\s*(\{)/y, to)) {
      const open = code.indexOf("{", to);
      const names: Named[] = [];
      let inside = open + 1;
      for (;;) {
        inside = step(/[\s,]*/y, inside)?.end ?? inside;
        if (inside >= code.length || code[inside] === "}") break;
        const item = tree(code, inside, path);
        names.push(...item.names);
        if (item.end === inside) break;
        inside = item.end;
      }
      return { names, end: Math.max(inside, closing(code, open)) + 1 };
    }
    const word = step(/\s*([A-Za-z_][A-Za-z0-9_]*|\*)/y, to);
    if (!word) break;
    path.push(word.text);
    to = word.end;
    const more = step(/\s*(::)/y, to);
    if (!more) break;
    to = more.end;
  }
  to = step(/\s+as\s+([A-Za-z_][A-Za-z0-9_]*)/y, to)?.end ?? to;
  const named = path.filter((p) => p !== "self");
  return { names: path.length > prefix.length ? [{ path: named, index: start }] : [], end: to };
}

/** The inline modules of a file (`mod tests { … }`): each one's name and where it is. */
function inlineModules(code: string): { name: string; from: number; to: number }[] {
  return [...code.matchAll(/\bmod\s+([a-z_][a-z0-9_]*)\s*\{/g)].flatMap((m) => {
    const name = m[1];
    if (name === undefined) return [];
    const from = m.index + m[0].length - 1;
    return [{ name, from, to: closing(code, from) }];
  });
}

/**
 * The part of the binary each `crate::` or `super::` path in a file names, with its line, once a
 * line. `name` is the file's path in crates/nit/src.
 */
export function partsNamed(name: string, source: string): { to: string; line: number }[] {
  const seen = new Set<string>();
  return namedPaths(name, source)
    .filter(({ path }) => {
      const first = path[0];
      return first !== undefined && /^[a-z_]/.test(first) && !path.includes("*");
    })
    .map(({ path, line }) => ({ to: namedPart(path), line }))
    .filter(({ to, line }) => {
      const key = `${line} ${to}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
}

/** Each module path the file names through `crate::` or `super::`, made whole, with its line. */
function namedPaths(name: string, source: string): { path: string[]; line: number }[] {
  const code = blanked(source);
  const lineAt = (index: number) => code.slice(0, index).split("\n").length;
  const own = moduleOf(name);
  const inline = inlineModules(code);
  return [...code.matchAll(/\b(crate|(?:super::)*super)::/g)].flatMap((m) => {
    const here = [...own, ...inline.filter((i) => i.from < m.index && m.index < i.to).map((i) => i.name)];
    const qualifier = m[1] ?? "";
    const prefix = qualifier === "crate" ? [] : here.slice(0, here.length - qualifier.split("::").length);
    return tree(code, m.index + m[0].length, prefix).names.map((n) => ({ path: n.path, line: lineAt(n.index) }));
  });
}

function rustSources(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return rustSources(path);
    return name.endsWith(".rs") ? [path] : [];
  });
}

/** Each `crate::` or `super::` path in the binary that names a part as high as its own, or higher. */
function partViolations(): string[] {
  return rustSources(binary).flatMap((file) => {
    const name = relative(binary, file);
    const from = partOf(name);
    const rank = PART_RANK[from];
    if (rank === undefined) return [`crates/nit/src/${name}: ${from} is not in scripts/layers.ts's PART_RANK`];
    return partsNamed(name, readFileSync(file, "utf8"))
      .filter(({ to }) => {
        if (to === from) return false;
        const toRank = PART_RANK[to];
        return toRank === undefined || !(toRank < rank);
      })
      .map(({ to, line }) => `crates/nit/src/${name}:${line}: ${from} names ${to}, which isn't below it`);
  });
}

if (import.meta.main) {
  const broken = [...misnamed(web), ...sources(web).flatMap(violations), ...crateViolations(), ...partViolations()];
  if (broken.length) {
    console.error(`The structure rules are broken (scripts/layers.ts says why):\n  ${broken.join("\n  ")}`);
    process.exit(1);
  }
}
