import { useDebouncedValue } from "@tanstack/react-pacer/debouncer";
import { keepPreviousData, useQuery, useSuspenseQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo } from "react";
import { type BaseChoice, baseChoices, baseName, UNCOMMITTED } from "~/modules/review/base";
import { IBaseService } from "~/modules/review/base-service";
import { stats } from "~/modules/review/lines";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf } from "~/modules/review/review-service";
import { useOutline } from "~/modules/symbols/outline-model";
import type { Kept } from "~/shared/lib/storage";
import { basename, count, folderOf } from "~/shared/lib/words";
import { api } from "~/shared/server/api";
import { basesQuery, keptQuery } from "~/shared/server/query";
import { IActionRegistry } from "~/shared/services/action-registry";
import { IKeybindingService } from "~/shared/services/keybinding-service";
import { useServices } from "~/shared/state/service";
import { getState, type State, setState, useStore } from "~/shared/state/state";
import { LineCounts } from "~/ui/files";
import { fuzzyMatch } from "~/ui/fuzzy-match";
import { Code, CodeBracketsSquare, EditPencil, GitBranch, Page, Search } from "~/ui/icons";
import { available } from "../actions";

export type Opened = NonNullable<State["palette"]>;
export type Item = {
  id: string;
  /** For a row under Recent: the id it stands for. */
  remember?: string;
  group: string;
  label: string;
  hint?: string | undefined;
  meta?: ReactNode;
  keys?: string[];
  icon: ReactNode;
  run: () => void;
  /** Asked on the row before it runs (`Action.confirm`). */
  confirm?: string | undefined;
  /** A line of code: shown in mono, cut where it runs out of room, with `hint` (its place) kept whole at the row's end. */
  code?: boolean;
  /** The row closes the palette itself, or keeps it open to show what it is doing. */
  keepsOpen?: boolean;
};

const RECENT_KEY = "nit-palette-recent";
const MAX_RECENT = 5;
/** The changed files listed before anything is typed. */
const FILE_ROWS = 500;
/** What you last ran from the palette, newest first. Kept per browser: a convenience, not state. */
function recent(kept: Kept): string[] {
  try {
    const v = JSON.parse(kept.read(RECENT_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  } catch {
    return [];
  }
}
export function remember(kept: Kept, id: string) {
  kept.keep(RECENT_KEY, JSON.stringify([id, ...recent(kept).filter((x) => x !== id)].slice(0, MAX_RECENT)));
}

export type Mode = "all" | "files" | "commands" | "symbols" | "repo" | "line" | "bases";

const IDENTIFIER = /^[A-Za-z_$][\w$]*$/;
/** How many lines of the repository's text plain typing lists; the search screen has the rest. */
const CODE_ROWS = 8;
/** How many bases are listed before anything is typed; typing finds the rest. */
const BASE_ROWS = 100;
/**
 * One box, as in an editor: a file name (changed files first, then the rest of the repo, `:120`
 * to land on a line), `>` commands, `@` symbols in this file, `#` definitions across the repo,
 * `:` a line in this file.
 */
export function parse(query: string, opened: Opened): { mode: Mode; needle: string; line?: number } {
  // A branch's name can start with any of the prefixes.
  if (opened === "bases") return { mode: "bases", needle: query.trim() };
  if (query.startsWith(">")) return { mode: "commands", needle: query.slice(1).trim() };
  if (query.startsWith("@")) return { mode: "symbols", needle: query.slice(1) };
  if (query.startsWith("#")) return { mode: "repo", needle: query.slice(1).trim() };
  if (/^:\d*$/.test(query)) {
    const line = Number(query.slice(1));
    return { mode: "line", needle: "", ...(line ? { line } : {}) };
  }
  const at = /^(.*?):(\d+)$/.exec(query);
  const mode = opened === "symbols" ? "all" : opened;
  if (!at) return { mode, needle: query };
  return { mode, needle: at[1] ?? "", line: Number(at[2]) };
}

/**
 * What the palette finds rows in: this review and its files, and what nit's index answers as you
 * type. Those are asked once typing pauses, with the last answer kept on screen meanwhile; what is
 * already here filters at once.
 */
export function usePaletteSources(query: string, opened: Opened) {
  const { mode, needle } = parse(query, opened);
  const services = useServices();
  const { data: kept } = useSuspenseQuery(keptQuery);
  const files = useStore((s) => s.files);
  const current = useStore((s) => currentFileOf(s));
  // What is searched, said in the headings: this branch's folder as it is on disk, and the base.
  const branch = useStore((s) => s.data?.branch ?? "");
  const base = useStore((s) => s.data?.base ?? "");
  const rev = useStore((s) => s.data?.rev ?? "");
  const github = useStore((s) => s.github);
  const outline = useOutline(current?.name, current?.prevName);
  const [asked] = useDebouncedValue(needle, { wait: 120 });
  const from = useMemo(() => {
    const { cursor, browse } = getState();
    if (browse) return { path: browse.path, side: "additions" as const, line: browse.line };
    return current
      ? { path: current.name, side: cursor?.side ?? ("additions" as const), line: cursor?.line ?? 1 }
      : null;
  }, [current]);
  const isIndexed = mode === "all" || mode === "files" || mode === "repo";

  // Each answer is taken apart here: the object it comes in is new on every draw, and the list
  // would be built again with it.
  // Its answers come as one: each on its own would push down the rows another had just added.
  const {
    data: index,
    isFetching: indexIsFetching,
    isPlaceholderData: indexIsOld,
    isPending: indexIsPending,
  } = useQuery({
    queryKey: ["palette-index", mode, asked, from?.path],
    queryFn: async () => {
      const none = () => [];
      const [files, definitions, code] = await Promise.all([
        mode === "repo" ? [] : api.files(asked).catch(none),
        // Plain typing asks too: a name typed with no prefix is as likely a name in the code as a file.
        mode !== "files" && from && IDENTIFIER.test(asked)
          ? api.definition(from, { name: asked }).then((r) => r.results, none)
          : [],
        // The repository's text, as the search screen reads it: the first lines that hold it.
        mode === "all" && asked.trim().length >= 3
          ? api.search(asked, false, false).then((r) => r.matches.slice(0, CODE_ROWS), none)
          : [],
      ]);
      return { files, definitions, code };
    },
    enabled: isIndexed && asked.length >= 2,
    placeholderData: keepPreviousData,
  });
  // The search reads the folder as it is on disk: lines the change removed are only on the base.
  const { data: removed, isPlaceholderData: removedIsOld } = useQuery({
    queryKey: ["palette-removed", asked, rev],
    queryFn: () => api.searchRemoved(asked).catch(() => []),
    enabled: mode === "all" && asked.trim().length >= 3,
    placeholderData: keepPreviousData,
  });
  const {
    data: bases,
    error: basesError,
    isPending: basesIsPending,
  } = useQuery({ ...basesQuery, enabled: opened === "bases" });

  // Kept between draws, so the list is built again only when something in it changed.
  const sources = useMemo(
    () => ({
      opened,
      services,
      files,
      current,
      branch,
      base,
      github,
      outline,
      asked,
      index,
      indexIsOld,
      removed,
      removedIsOld,
      bases,
      kept,
    }),
    [
      opened,
      services,
      files,
      current,
      branch,
      base,
      github,
      outline,
      asked,
      index,
      indexIsOld,
      removed,
      removedIsOld,
      bases,
      kept,
    ],
  );
  return {
    sources,
    /** This text's answers from nit's index aren't in yet. */
    isComing: isIndexed && needle.length >= 2 && (asked !== needle || indexIsOld || indexIsPending),
    isLooking: (mode === "repo" && indexIsFetching) || (mode === "bases" && basesIsPending),
    basesError: mode === "bases" ? basesError : null,
  };
}

type Sources = ReturnType<typeof usePaletteSources>["sources"];
/** Which letters of a row were matched, by the span they are drawn in (`data-hl`). */
type Marks = Map<string, number[]>;
type Found = { list: Item[]; marks: Marks };
const only = (list: Item[]): Found => ({ list, marks: new Map() });

const PLAIN = /[^a-z0-9]/g;
/** A name as it is compared with another: its letters and digits, case ignored. */
const plain = (text: string) => text.toLowerCase().replace(PLAIN, "");

/** Letters matched in `text`, split where its second part starts: those before `cut` (a slash apart), and those from it. */
function split(positions: number[], cut: number) {
  return {
    before: positions.filter((p) => p < cut - 1),
    after: positions.filter((p) => p >= cut).map((p) => p - cut),
  };
}

/**
 * The rows `text` finds. `fresh`: only answers from nit's index for this very text (the list on
 * screen keeps the last answer meanwhile).
 */
export function findItems(text: string, of: Sources, fresh: boolean): Found {
  const { mode, needle, line } = parse(text, of.opened);
  if (mode === "bases") return findBases(needle, of);
  if (mode === "line") return only(lineItems(line, of));
  const isAnswered = (old: boolean) => !fresh || (of.asked === needle && !old);
  const index = isAnswered(of.indexIsOld) ? of.index : undefined;
  const removed = isAnswered(of.removedIsOld) && of.index ? of.removed : undefined;
  if (mode === "repo") return only(definitionItems(needle, index?.definitions, of));
  if (!needle) return only(itemsBeforeTyping(mode, line, of));

  const { list, marks } = findNamed(mode, needle, line, of);
  if (mode === "symbols" || mode === "commands") return { list, marks };
  const elsewhere = findElsewhere(needle, index?.files ?? [], of, marks);
  const repoItem = (path: string) => repositoryItem(path, line, of);
  if (mode === "files") return { list: [...list, ...elsewhere.map(repoItem)], marks };
  // Plain typing is the whole repository: its files by name, where the name is declared, and
  // the lines that hold the text. A file whose own name holds what was typed comes before the
  // code; one that only resembles it comes after, so a name in the code isn't under files
  // that merely share its letters.
  const typed = plain(needle);
  const isNamed = (path: string) => !!typed && plain(basename(path)).includes(typed);
  const declared = new Set(of.index?.definitions.map((loc) => `${loc.path}:${loc.line}`));
  return {
    list: [
      ...list,
      ...elsewhere.filter(isNamed).map(repoItem),
      ...definitionItems(needle, index?.definitions, of),
      ...codeItems(
        (index?.code ?? []).filter((m) => !declared.has(`${m.path}:${m.line}`)),
        of,
      ),
      ...elsewhere.filter((p) => !isNamed(p)).map(repoItem),
      ...(needle.trim().length >= 3 ? [searchItem(needle.trim(), of)] : []),
      // Read from the base, which in a large repository takes longer than the rest: at the end,
      // where it moves nothing as it comes in.
      ...removedItems(removed ?? [], of),
    ],
    marks,
  };
}

/** The actions on what is selected, in focus or open, listed first in this order where they can run. */
const HERE = [
  "reply",
  "edit-comment",
  "apply-suggestion",
  "accept-proposal",
  "resolve",
  "comment",
  "suggest",
  "ask",
  "viewed",
];

/**
 * Before anything is typed: the whole of a mode's list, or what acts on what is here, what you
 * ran last and every command.
 */
function itemsBeforeTyping(mode: Mode, line: number | undefined, of: Sources): Item[] {
  if (mode === "symbols") return symbolItems(of);
  if (mode === "commands") return actionItems(of);
  const files = fileItems(line, of);
  if (mode === "files") {
    if (files.length <= FILE_ROWS) return files;
    // A big review's every file would be a list nobody scrolls: the first, and the way to the rest.
    const group = `Changed files · ${FILE_ROWS} of ${count(files.length)}, type to find the rest`;
    return files.slice(0, FILE_ROWS).map((it) => ({ ...it, group }));
  }
  const actions = actionItems(of);
  const known = new Map([...files, ...actions].map((it) => [it.id, it]));
  const here = HERE.flatMap((id) => {
    const it = known.get(id);
    return it ? [{ ...it, id: `here:${id}`, group: "Here", remember: id }] : [];
  });
  const recents = recent(of.kept).flatMap((id) => {
    const it = known.get(id) ?? (id.startsWith("open:") ? repositoryItem(id.slice(5), line, of) : null);
    return it ? [{ ...it, id: `recent:${it.id}`, group: "Recent", remember: it.id }] : [];
  });
  return [...here, ...recents, ...actions];
}

/** What matches by name of what is here already: changed files, commands, this file's symbols. */
function findNamed(mode: Mode, needle: string, line: number | undefined, of: Sources): Found {
  const pools: Partial<Record<Mode, () => Item[]>> = {
    symbols: () => symbolItems(of),
    files: () => fileItems(line, of),
    commands: () => actionItems(of),
  };
  const pool = pools[mode]?.() ?? [...actionItems(of), ...fileItems(line, of)];
  // Files match on dir/name; the hits split back onto the two spans for painting.
  const hintOf = (it: Item) => (mode === "symbols" ? "" : (it.hint ?? ""));
  const found = fuzzyMatch(pool, needle, (it) => (hintOf(it) ? `${hintOf(it)}/${it.label}` : it.label), 60);
  const marks: Marks = new Map();
  for (const { item, positions } of found) {
    const cut = hintOf(item) ? hintOf(item).length + 1 : 0;
    const { before, after } = split(positions, cut);
    marks.set(`${item.id}|l`, after);
    if (cut) marks.set(`${item.id}|h`, before);
  }
  return { list: found.map((r) => r.item), marks };
}

/** Then the rest of the repository's files, in the order nit's index ranks them. */
function findElsewhere(needle: string, indexed: string[], of: Sources, marks: Marks): string[] {
  const changed = new Set(of.files.map((f) => f.name));
  const others = indexed.filter((p) => !changed.has(p));
  // By the same rule as the changed files. When it finds none, nit's index knew better (a typo).
  const hits = new Map(fuzzyMatch(others, needle, (p) => p).map((r) => [r.item, r.positions]));
  for (const [path, positions] of hits) {
    const { before, after } = split(positions, path.length - basename(path).length);
    marks.set(`open:${path}|l`, after);
    marks.set(`open:${path}|h`, before);
  }
  return hits.size ? others.filter((p) => hits.has(p)) : others;
}

function findBases(needle: string, { bases, github, services }: Sources): Found {
  const item = (c: Pick<BaseChoice, "base" | "note"> & { group: string; label?: string }): Item => {
    // The base the review has: picking it only closes the palette.
    const isCurrent = c.base === bases?.base;
    return {
      id: `base:${c.base}`,
      group: c.group,
      label: c.label ?? (c.base === UNCOMMITTED ? "Uncommitted changes" : baseName(c.base)),
      hint: c.note,
      icon: c.base === UNCOMMITTED ? <EditPencil /> : <GitBranch />,
      meta: isCurrent ? <span className="text-caption text-ink-3">Current</span> : undefined,
      keepsOpen: !isCurrent,
      run: () => {
        if (isCurrent) return;
        const changing = services.get(IBaseService);
        void changing.changeBase(c.base);
        // The palette says the base is changing until the page leaves; a pick that couldn't
        // start (a suggestion is open) closes it, for the toast that says why.
        if (changing.changingTo === null) setState({ palette: null });
      },
    };
  };
  const choices = bases ? baseChoices(bases, github).map(item) : [];
  if (!needle) return only(choices.slice(0, BASE_ROWS));
  const found = fuzzyMatch(choices, needle, (it) => it.label, 60);
  // The very name typed, before names that only hold it.
  const isNamed = (it: Item) => it.id === `base:${needle}`;
  const list = found.map((r) => r.item).sort((a, b) => Number(isNamed(b)) - Number(isNamed(a)));
  // A commit, a tag, or a branch the list doesn't have: nit says when there is none.
  if (!list.some(isNamed) && bases)
    list.push(item({ base: needle, group: "Branches", label: `Compare with “${needle}”` }));
  return { list, marks: new Map(found.map(({ item, positions }) => [`${item.id}|l`, positions])) };
}

function lineItems(line: number | undefined, { current, services }: Sources): Item[] {
  const { browse, current: index } = getState();
  const path = browse?.path ?? current?.name;
  if (!path || !line) return [];
  return [
    {
      id: `line:${line}`,
      group: "Go to line",
      label: `Go to line ${line}`,
      hint: basename(path),
      icon: <CodeBracketsSquare />,
      run: () => {
        if (browse) setState({ browse: { ...browse, line } });
        else void services.get(INavigationService).goToLine(index, "additions", line);
      },
    },
  ];
}

function fileItems(line: number | undefined, { files, services }: Sources): Item[] {
  const navigation = services.get(INavigationService);
  return files.map((f, i) => {
    const { add, del } = stats(f);
    return {
      id: `file:${f.name}`,
      group: "Changed files",
      label: basename(f.name),
      hint: folderOf(f.name),
      icon: <Page />,
      meta: <LineCounts add={add} del={del} className="font-mono text-micro" />,
      run: () => (line ? void navigation.goToLine(i, "additions", line) : navigation.goToFile(i)),
    };
  });
}

const repositoryItem = (path: string, line: number | undefined, { services }: Sources): Item => ({
  id: `open:${path}`,
  group: "Repository",
  label: basename(path),
  hint: folderOf(path),
  icon: <Page />,
  run: () => services.get(INavigationService).openLocation({ path, line: line ?? 1 }),
});

function actionItems({ services }: Sources): Item[] {
  const keys = services.get(IKeybindingService);
  return services
    .get(IActionRegistry)
    .actions.filter((a) => !a.hidden && a.id !== "files" && available(a, services))
    .map((a) => ({
      id: a.id,
      group: a.group,
      label: a.label,
      keys: [...keys.getKeys(a)],
      icon: a.icon,
      run: () => a.run(services),
      confirm: a.confirm,
    }));
}

function symbolItems({ outline, services }: Sources): Item[] {
  return (outline?.new ?? []).map((sym) => ({
    id: `sym:${sym.line}:${sym.name}`,
    group: "Symbols",
    label: sym.name,
    hint: sym.kind,
    icon: <CodeBracketsSquare />,
    meta: <span className="font-mono text-micro text-ink-3">:{sym.line}</span>,
    run: () => void services.get(INavigationService).revealSymbol(sym, "additions"),
  }));
}

type Index = NonNullable<Sources["index"]>;

function definitionItems(needle: string, found: Index["definitions"] = [], { services }: Sources): Item[] {
  if (!IDENTIFIER.test(needle)) return [];
  return found.map((loc) => ({
    id: `def:${loc.path}:${loc.line}`,
    group: "Definitions",
    label: needle,
    hint: `${loc.path}:${loc.line}`,
    icon: <CodeBracketsSquare />,
    meta: loc.kind ? <span className="text-micro text-ink-3">{loc.kind}</span> : undefined,
    run: () => services.get(INavigationService).openLocation(loc),
  }));
}

const codeItems = (found: Index["code"], { branch, services }: Sources): Item[] =>
  found.map((m) => ({
    id: `code:${m.path}:${m.line}`,
    group: branch ? `In the code · ${branch}, as on disk` : "In the code",
    label: m.text.trim().slice(0, 160),
    hint: `${m.path}:${m.line}`,
    code: true,
    icon: <Code />,
    run: () => services.get(INavigationService).openLocation({ path: m.path, line: m.line }),
  }));

const removedItems = (found: NonNullable<Sources["removed"]>, { files, base, services }: Sources): Item[] =>
  found.flatMap((m) => {
    const index = files.findIndex((f) => f.name === m.path || f.prevName === m.path);
    if (index === -1) return [];
    return [
      {
        id: `code:removed:${m.path}:${m.line}`,
        group: base ? `Removed by this change · was on ${base}` : "Removed by this change",
        label: m.text.trim().slice(0, 160),
        hint: `${m.path}:${m.line}`,
        code: true,
        icon: <Code />,
        run: () => void services.get(INavigationService).goToLine(index, "deletions", m.line),
      },
    ];
  });

const searchItem = (query: string, { services }: Sources): Item => ({
  id: "search-repo",
  group: "Search",
  label: `Search the repository for “${query}”`,
  keys: [...services.get(IKeybindingService).keysOf("search")],
  icon: <Search />,
  run: () => {
    setState({ search: { query, regex: false, caseSensitive: false } });
    services.get(INavigationService).openSearch();
  },
});
