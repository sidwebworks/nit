import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { onDidAskIntel } from "~/shared/server/api";
import type { IntelProvider } from "~/shared/server/nit";
import { intelStatusQuery } from "~/shared/server/query";
import { openLanguageServers } from "~/shared/sheets";
import { WarningTriangle } from "~/ui/icons";
import { statusItem } from "~/ui/marks";

/** States that change on their own: the status is asked again until they settle. */
export const MOVING = new Set<IntelProvider["state"]>(["installing", "starting", "loading", "restarting"]);

/** A state in words: for tooltips and screen readers. On screen the dot says it. */
const STATE: Record<IntelProvider["state"], string> = {
  "not-installed": "Not installed",
  installing: "Installing",
  disabled: "Off for this repository",
  idle: "On, starts when first asked",
  starting: "Starting",
  loading: "Loading the project",
  ready: "Ready",
  restarting: "Restarting",
  off: "Stopped",
};

const HOLLOW = "inset-ring inset-ring-ink-3";
const DOT: Record<IntelProvider["state"], string> = {
  "not-installed": HOLLOW,
  installing: "animate-pulse bg-orange",
  disabled: HOLLOW,
  idle: "bg-ink-3",
  starting: "animate-pulse bg-orange",
  loading: "animate-pulse bg-orange",
  ready: "bg-green",
  restarting: "animate-pulse bg-orange",
  off: "bg-red",
};

/**
 * Why a server doesn't run, where its state alone doesn't say: its install failed, it stopped, or it
 * is one of yours whose program isn't there (nit's own have a command that installs them instead).
 */
export const whyNot = (p: IntelProvider): string | null =>
  p.installFailed ?? (p.state === "off" || (p.state === "not-installed" && !p.install) ? (p.note ?? null) : null);

/** Its state in words, which an install that failed is one of. */
export const stateOf = (p: IntelProvider) => (p.installFailed ? "Install failed" : STATE[p.state]);

export const Dot = ({ of }: { of: Pick<IntelProvider, "state" | "installFailed"> }) => (
  <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${of.installFailed ? "bg-red" : DOT[of.state]}`} />
);

/** Language names by the ending of their files, to name the open file's language: more than nit reads. */
const LANGUAGE: Record<string, string> = Object.fromEntries(
  Object.entries({
    TypeScript: "ts mts cts",
    "TypeScript JSX": "tsx",
    JavaScript: "js mjs cjs",
    "JavaScript JSX": "jsx",
    Rust: "rs",
    Go: "go",
    Python: "py pyi",
    Ruby: "rb",
    Java: "java",
    Kotlin: "kt kts",
    Swift: "swift",
    C: "c h",
    "C++": "cc cpp cxx hh hpp hxx",
    "C#": "cs",
    PHP: "php",
    Scala: "scala sc",
    Elixir: "ex exs",
    Lua: "lua",
    Zig: "zig",
    Dart: "dart",
    CSS: "css",
    SCSS: "scss",
    HTML: "html htm",
    Vue: "vue",
    Svelte: "svelte",
    JSON: "json jsonc",
    YAML: "yml yaml",
    TOML: "toml",
    Markdown: "md mdx",
    SQL: "sql",
    Shell: "sh bash zsh",
  }).flatMap(([name, endings]) => endings.split(" ").map((e) => [e, name])),
);

/**
 * The open file's language, and what answers go to definition, references and hover in it: a dot
 * for its language server once it has one. Clicked, it opens the language's drawer in Settings,
 * where its server is chosen, turned on, installed, and its linters are added.
 */
export function IntelStatus({ path }: { path: string | undefined }) {
  const status = useQuery({
    ...intelStatusQuery(path),
    // The last file's answer stands until this one's is in: they are mostly the same.
    placeholderData: keepPreviousData,
    // Asked again while a server is on its way up.
    refetchInterval: (q) => (q.state.data?.providers.some((p) => MOVING.has(p.state)) ? 1500 : false),
  });
  const { refetch } = status;
  // A question may have started a server: ask again.
  useEffect(() => {
    const listening = onDidAskIntel(() => void refetch());
    return () => listening.dispose();
  }, [refetch]);

  // Not known yet is not "none": nothing is said until it is.
  if (status.data === undefined) return null;
  const providers = status.data.providers;
  const answering = providers.find((p) => p.id === status.data?.file?.provider);
  // The server that would answer for this file once turned on.
  const ext = path?.slice(path.lastIndexOf(".") + 1).toLowerCase() ?? "";
  const could = providers.find((p) => p.source === "lsp" && p.state === "disabled" && p.languages.includes(ext));
  const language = status.data.file?.language ?? null;

  return (
    <button
      type="button"
      onClick={() => openLanguageServers(language)}
      title={
        answering
          ? `${answering.name}: ${stateOf(answering).toLowerCase()}${could ? `. ${could.name} server is off for this repository` : ""}${answering.warning ? `. ${answering.warning}` : ""}`
          : "No language servers configured for this file"
      }
      aria-label={`${LANGUAGE[ext] ?? "This file's"} language servers`}
      className={statusItem()}
    >
      {/* nit's own reading is always there: only a server has a state worth a dot. */}
      {answering?.source === "lsp" ? <Dot of={answering} /> : null}
      <span className="max-w-40 truncate @max-lg/status:sr-only">
        {LANGUAGE[ext] ?? (ext && ext.length < 6 ? `.${ext}` : "Text")}
      </span>
      {answering?.warning ? (
        <WarningTriangle aria-label={answering.warning} width={12} height={12} className="shrink-0 text-orange" />
      ) : null}
    </button>
  );
}
