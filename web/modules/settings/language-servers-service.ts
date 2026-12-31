import { Cause, Effect, Exit } from "effect";
import type { LanguageServersSaved, Refused, Unsure } from "~/shared/server/answers";
import type { api, ServerEntry, ServerSaving } from "~/shared/server/api";
import type { Language, YourServer } from "~/shared/server/nit";
import { createServiceId } from "~/shared/state/service";

/**
 * Settings → Languages: which server answers for a language, whether it starts in every
 * repository, the linters beside it, and your own servers. Each change is written to your config.toml by nit's server
 * (`crates/nit/src/server/languages.rs`), and the page asks again once it is.
 */
export interface ILanguageServersService {
  /** The server that answers for `language`; null puts back nit's choice. */
  choose(language: string, server: string | null, review: string | null): Promise<void>;
  /** Your server written whole, and chosen or added as a linter where `saving` says. */
  save(saving: ServerSaving, review: string | null): Promise<void>;
  /** Your server gone, from every language that named it. */
  remove(id: string, review: string | null): Promise<void>;
  /** One of yours checks `language`'s files beside its server, or stops. */
  lint(language: string, id: string, on: boolean, review: string | null): Promise<void>;
  /** `language`'s server starts in every repository that doesn't turn it off, or only where one turns it on. */
  startEverywhere(language: string, on: boolean, review: string | null): Promise<void>;
}

export const ILanguageServersService = createServiceId<ILanguageServersService>("languageServersService");

export type LanguageServersApi = Pick<
  typeof api,
  "chooseServer" | "saveServer" | "removeServer" | "lintWith" | "startEverywhere"
>;

/** Said when nit's answer never came: it may have written the change. */
export const NO_ANSWER = "nit didn't answer, so this may have been saved. Look at the page again before you try again.";

export class LanguageServersService implements ILanguageServersService {
  constructor(
    private readonly api: LanguageServersApi,
    /** Asks again for what the page shows of the servers. */
    private readonly refresh: () => Promise<unknown>,
  ) {}

  choose(language: string, server: string | null, review: string | null) {
    return this.run(this.api.chooseServer(language, server, review));
  }

  save(saving: ServerSaving, review: string | null) {
    return this.run(this.api.saveServer(saving, review));
  }

  remove(id: string, review: string | null) {
    return this.run(this.api.removeServer(id, review));
  }

  lint(language: string, id: string, on: boolean, review: string | null) {
    return this.run(this.api.lintWith(language, id, on, review));
  }

  startEverywhere(language: string, on: boolean, review: string | null) {
    return this.run(this.api.startEverywhere(language, on, review));
  }

  /** Settles once the change is written and the page has asked again; fails with why it wasn't. */
  private async run(change: Effect.Effect<LanguageServersSaved, Refused | Unsure>) {
    const done = await Effect.runPromiseExit(
      change.pipe(Effect.catchTag("Unsure", () => Effect.fail(new Error(NO_ANSWER)))),
    );
    // Asked again either way: a refusal may follow a change made by hand.
    await this.refresh();
    if (Exit.isFailure(done)) throw Cause.squash(done.cause);
  }
}

/** One choice of a language's server: nit's, one nit knows, or one of yours. */
export type ServerChoice = {
  /** Null for nit's choice. */
  id: string | null;
  name: string;
  /** In words, under its name. */
  about: string;
  /** Yours, which can be edited and removed. */
  yours: YourServer | null;
  /** Why it can't answer as it is: not installed, or written wrong. */
  problem: string | null;
};

/** Your servers that serve any of `language`'s files. */
export const yoursFor = (language: Language, yours: readonly YourServer[]) =>
  yours.filter((s) => Object.keys(s.extensions).some((ext) => ext in language.files));

/** Your server's command as one line. */
export const commandLine = (command: readonly string[]) => command.map(quoted).join(" ");

const quoted = (word: string) => (/[\s"']/.test(word) || word === "" ? JSON.stringify(word) : word);

/**
 * Every server that can answer for `language`, nit's choice first. One of yours that is a linter
 * of it isn't one: a linter answers nothing.
 */
export function choicesOf(language: Language, yours: readonly YourServer[]): ServerChoice[] {
  const linters = new Set(language.linters.map((l) => l.id));
  return [
    { id: null, name: "nit's choice", about: language.nitsChoice ?? "", yours: null, problem: null },
    ...language.servers.map((k) => ({
      id: k.id,
      name: k.name,
      about: k.found ? "Installed" : `Not installed. ${k.install}`,
      yours: null,
      problem: null,
    })),
    ...yoursFor(language, yours)
      .filter((s) => !linters.has(s.id))
      .map((s) => ({ id: s.id, name: s.name, about: commandLine(s.command), yours: s, problem: s.problem })),
  ];
}

/** Your servers that could be added as `language`'s linters: those that serve its files, not already one, nor its server. */
export const linterChoicesOf = (language: Language, yours: readonly YourServer[]) =>
  yoursFor(language, yours).filter((s) => s.id !== language.chosen && !language.linters.some((l) => l.id === s.id));

/** A file type of the form: an extension and its LSP language id. */
export type FileType = { ext: string; languageId: string };

/** What the form holds as you type. */
export type ServerForm = {
  name: string;
  command: string;
  files: FileType[];
  /** JSON text, or empty. */
  options: string;
};

/** The form for a new server of `language`: its file types filled in. */
export const newForm = (language: Pick<Language, "files"> | null): ServerForm => ({
  name: "",
  command: "",
  files: language ? Object.entries(language.files).map(([ext, languageId]) => ({ ext, languageId })) : [],
  options: "",
});

/** The form for one of yours, as config.toml has it. */
export const formOf = (s: YourServer): ServerForm => ({
  name: s.id,
  command: commandLine(s.command),
  files: Object.entries(s.extensions).map(([ext, languageId]) => ({ ext, languageId })),
  options: s.initializationOptions,
});

/**
 * A command line in words, as a shell would split it without running anything: spaces part words,
 * and quotes keep them together.
 */
export function wordsOf(line: string): string[] {
  const words: string[] = [];
  let word = "";
  let quote: string | null = null;
  let isWord = false;
  for (const c of line) {
    if (quote) {
      if (c === quote) quote = null;
      else word += c;
    } else if (c === '"' || c === "'") {
      quote = c;
      isWord = true;
    } else if (/\s/.test(c)) {
      if (isWord) words.push(word);
      word = "";
      isWord = false;
    } else {
      word += c;
      isWord = true;
    }
  }
  if (isWord) words.push(word);
  return words;
}

/** What the form sends: what nit checks and saves. An extension is written without its dot. */
export const entryOf = (form: ServerForm): ServerEntry => ({
  id: form.name.trim(),
  command: wordsOf(form.command),
  extensions: Object.fromEntries(
    form.files
      .map((f) => [f.ext.trim().replace(/^\./, ""), f.languageId.trim()] as const)
      .filter(([ext]) => ext !== ""),
  ),
  initializationOptions: form.options.trim(),
});
