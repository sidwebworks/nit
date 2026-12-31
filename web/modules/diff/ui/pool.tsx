import type { FileDiffMetadata } from "@pierre/diffs";
import {
  EditProvider,
  FileDiff,
  useWorkerPool,
  WorkerPoolContextProvider,
  type WorkerPoolOptions,
} from "@pierre/diffs/react";
import DiffWorker from "@pierre/diffs/worker/worker.js?worker";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { ISuggestionService } from "~/modules/comments/suggestion-service";
import { HIGHLIGHTER } from "~/modules/highlight/ui/CodeBlock";
import { HIGHLIGHT_AT_ONCE, lineDiffOf, withTokenDiff } from "~/modules/review/lines";
import { neighboursOf } from "~/modules/review/viewed-service";
import { settledWithin } from "~/shared/lib/async";
import { noop } from "~/shared/lib/lifecycle";
import { queryClient, tokenDiffQuery } from "~/shared/server/query";
import { useTheme } from "~/shared/services/theme-service";
import { useService } from "~/shared/state/service";
import { getState, type Style, useStore } from "~/shared/state/state";
import { DIFF_CSS } from "../code-view";

// Pierre's worker from source, bundled by Vite, so nit's patch to Pierre reaches it too.
/**
 * Highlighting for every diff and file view. Pierre's recommended setup: Highlights on the
 * main thread for anything up to 100k characters (about 2ms), a worker for bigger files so a
 * 300 KB file paints plain text at once instead of blocking ~60ms. Results are cached by the
 * diff's cacheKey, so going back to a file is instant.
 */
const POOL: WorkerPoolOptions = {
  workerFactory: () => new DiffWorker(),
  // One worker: only files too big for the main thread reach it, and one is drawn at a time, so
  // a second worker would hold its own copy of the highlight engine and never be used.
  poolSize: 1,
  // Highlights beats a worker round trip on anything this size; Shiki stays in the workers.
  ...(HIGHLIGHTER === "highlights" ? { mainThreadMaxCharacters: HIGHLIGHT_AT_ONCE } : {}),
};

/** How many highlighted files and diffs each kind of cache keeps around the open one. */
const CACHE_KEEP = 24;

function oldestKeys(cache: { keys(): Iterator<string> }, count: number) {
  const keys: string[] = [];
  for (let it = cache.keys(), next = it.next(); !next.done && keys.length < count; next = it.next())
    keys.push(next.value);
  return keys;
}

function trimCache(cache: { size: number; keys(): Iterator<string> }, evict: (key: string) => boolean) {
  const excess = cache.size - CACHE_KEEP;
  if (excess <= 0) return;
  for (const key of oldestKeys(cache, excess)) evict(key);
}

function trimPoolCaches(pool: NonNullable<ReturnType<typeof useWorkerPool>>) {
  const { fileCache, diffCache } = pool.inspectCaches();
  trimCache(fileCache, (key) => pool.evictFileFromCache(key));
  trimCache(diffCache, (key) => pool.evictDiffFromCache(key));
}

/**
 * The pool's caches are LRUs already, and cut again here as the review moves: a former review's
 * entries go at once, and each cache keeps only a bounded number of highlighted results. Trimming
 * the oldest cannot drop the file on screen or what was prepared for the next keys.
 */
function BoundedCaches() {
  const pool = useWorkerPool();
  const rev = useStore((s) => s.rev);
  const current = useStore((s) => s.current);
  const lastRev = useRef<string | null>(null);
  useEffect(() => {
    if (!pool) return;
    const previous = lastRev.current;
    lastRev.current = rev;
    if (previous === null || previous === rev) return;
    const prefix = `p${previous}-`;
    const { fileCache, diffCache } = pool.inspectCaches();
    for (const key of oldestKeys(fileCache, fileCache.size)) if (key.startsWith(prefix)) pool.evictFileFromCache(key);
    for (const key of oldestKeys(diffCache, diffCache.size)) if (key.startsWith(prefix)) pool.evictDiffFromCache(key);
  }, [pool, rev]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: trim when the open file changes so caches stay bounded
  useEffect(() => {
    if (!pool) return;
    trimPoolCaches(pool);
    return () => trimPoolCaches(pool);
  }, [pool, current]);
  return null;
}

/** The pool owns the theme and how changed words are marked; this keeps it on what you chose. */
function ThemeSync() {
  const pool = useWorkerPool();
  const { darkThemeName: dark, lightThemeName: light } = useTheme();
  const lineDiffType = useStore((s) => lineDiffOf(s.prefs.inlineChanges));
  useEffect(() => {
    // `setRenderOptions` loads both themes and the shared highlighter on the main thread; the
    // plain-diff path preloads it too. No separate eager preload, so the engine costs nothing
    // until a diff actually draws.
    void pool?.setRenderOptions({ theme: { dark, light }, lineDiffType });
  }, [pool, dark, light, lineDiffType]);
  return null;
}

/**
 * The open file, when it is under another page, and those j, k and v open next, highlighted ahead
 * where they are big enough for a worker: opened before that, one is plain text until it answers.
 */
function HighlightAhead() {
  const pool = useWorkerPool();
  const { darkThemeName: dark, lightThemeName: light } = useTheme();
  const files = useStore((s) => s.files);
  const current = useStore((s) => s.current);
  const rev = useStore((s) => s.rev);
  const syntax = useStore((s) => s.prefs.inlineChanges === "syntax");
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new theme's colours are highlighted ahead too
  useEffect(() => {
    if (!pool) return;
    for (const i of [current, ...neighboursOf(current, getState())]) {
      const file = files[i];
      if (!file || file.isPartial || pool.shouldHighlightOnMainThread(file)) continue;
      const drawn = async () => {
        const tokens = syntax
          ? await queryClient.query({ ...tokenDiffQuery(rev, file.name), staleTime: "static" }).catch(() => null)
          : null;
        await pool.primeDiffHighlightCache(tokens ? withTokenDiff(file, tokens) : file);
      };
      drawn().catch(noop); // highlighted when it's opened, as before
    }
  }, [pool, files, current, rev, syntax, dark, light]);
  return null;
}

/** The longest a big file's colours hold it back. */
const COLOURS_WAIT_MS = 150;

/**
 * Whether to show the file just opened: a big one, coloured in a worker, would be plain text for a
 * few frames first. Once it has shown it stays, whatever is highlighted anew.
 */
export function useIsColoured(diff: FileDiffMetadata | null): boolean {
  const pool = useWorkerPool();
  const name = diff?.name ?? null;
  const [shown, setShown] = useState<string | null>(null);
  const isAwaited =
    shown !== name &&
    !!pool &&
    !!diff?.cacheKey &&
    !diff.isPartial &&
    !pool.shouldHighlightOnMainThread(diff) &&
    !pool.getDiffResultCache(diff);
  if (!isAwaited && shown !== name) setShown(name);
  useEffect(() => {
    if (!isAwaited || !pool || !diff) return;
    let isStill = true;
    void settledWithin([pool.primeDiffHighlightCache(diff)], COLOURS_WAIT_MS).then(() => isStill && setShown(name));
    return () => {
      isStill = false;
    };
  }, [isAwaited, pool, diff, name]);
  return !isAwaited;
}

export function HighlightPool({ children }: { children: ReactNode }) {
  const { darkThemeName: dark, lightThemeName: light } = useTheme();
  return (
    <WorkerPoolContextProvider
      poolOptions={POOL}
      highlighterOptions={{
        theme: { dark, light },
        preferredHighlighter: HIGHLIGHTER,
        lineDiffType: lineDiffOf(getState().prefs.inlineChanges),
        // ⌘-click and link hover need per-token elements.
        useTokenTransformer: true,
      }}
    >
      <ThemeSync />
      <BoundedCaches />
      <HighlightAhead />
      {children}
    </WorkerPoolContextProvider>
  );
}

/**
 * What a page that draws code needs around it: the highlighting pool and editing a suggestion
 * in place. Only the review and Settings mount it, so the Launchpad starts no highlighting
 * workers it would never use.
 */
export function CodeProviders({ children }: { children: ReactNode }) {
  const suggestions = useService(ISuggestionService);
  return (
    <HighlightPool>
      <EditProvider createEditor={suggestions.createEditor}>{children}</EditProvider>
    </HighlightPool>
  );
}

type Theme = Pick<ReturnType<typeof useTheme>, "darkThemeName" | "lightThemeName" | "resolvedColorScheme">;

/** How a change shown inside something else is drawn: in the review's own colours, with no file header. */
export const plainDiffOptions = ({ darkThemeName, lightThemeName, resolvedColorScheme }: Theme, diffStyle: Style) => ({
  theme: { dark: darkThemeName, light: lightThemeName },
  themeType: resolvedColorScheme,
  diffStyle,
  preferredHighlighter: HIGHLIGHTER,
  diffIndicators: "bars" as const,
  lineDiffType: "word-alt" as const,
  hunkSeparators: "line-info-basic" as const,
  disableFileHeader: true,
  unsafeCSS: DIFF_CSS,
});

/** A change in one column, in the review's own colours, with nothing around it: one shown inside something else. */
export function PlainDiff({ diff }: { diff: FileDiffMetadata }) {
  return <FileDiff fileDiff={diff} options={plainDiffOptions(useTheme(), "unified")} />;
}
