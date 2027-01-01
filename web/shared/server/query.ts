import { type AsyncStorage, experimental_createQueryPersister } from "@tanstack/query-persist-client-core";
import { type DataTag, keepPreviousData, QueryCache, QueryClient, queryOptions } from "@tanstack/react-query";
import { createStore, del, entries, get, set, type UseStore } from "idb-keyval";
import { runWhenIdle, settledWithin } from "../lib/async";
import { noop } from "../lib/lifecycle";
import { loadBrowserKept } from "../lib/storage";
import { type At, api, licenseQuery, remembered, type ServerEntry, waitingForYou } from "./api";
import type { Waiting } from "./nit";
import type { FileContents } from "./wire";

/**
 * Server data the page reads, cached by TanStack Query; what a page needs before it draws is
 * loaded by its route (`router.tsx`) into this same cache. Three kinds:
 * - fixed by its key (`FIXED`): a file's text or a hover at one version of the review, whose key
 *   holds that version (`rev`, a hash of the diff). Never stale: a reload that changes the diff
 *   asks under a new key, an unchanged one keeps everything, nothing is cleared by hand.
 * - live (`LIVE`): a sign-in, a saved key, the reviews nit remembers. Asked again whenever a
 *   screen shows it, but once for one opening (`LOADED`).
 * - everything else: fresh for half a minute, then asked again when you come back to the window.
 * Entries nobody is using are dropped after a few minutes, so big files don't pile up.
 */
export const queryClient = new QueryClient({
  // A screen that shows nothing for a failure (`UNSAID`) leaves it in the console.
  queryCache: new QueryCache({
    onError: (error, query) => {
      if (query.meta?.["isUnsaid"]) console.warn(`nit: no ${query.queryKey[0]}`, error);
    },
  }),
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      retry: 1, // nit's server is local: a second failure won't be a fluke
      refetchOnWindowFocus: true, // what's stale is asked again when you come back to the window
    },
  },
});

/** For an answer its key fixes (a version of the review, a file's text): never asked again. */
export const FIXED = { staleTime: Number.POSITIVE_INFINITY } as const;
/** For a live status: asked again whenever a screen shows it, the last answer on screen meanwhile. */
export const LIVE = { staleTime: 0 } as const;
/**
 * Live, and loaded by a route (router.tsx) before its page is drawn: the page draws with that answer
 * and doesn't ask for it a second time. Never for what git changes: a commit made just now must show.
 */
const LOADED = { staleTime: 2_000 } as const;
/**
 * For what a screen goes without: a failure is not said there, nor kept as an answer, so the next
 * screen that wants it asks again. Tried once: a late answer moves what is already drawn.
 */
const UNSAID = { retry: false, meta: { isUnsaid: true } } as const;

/**
 * How AI runs now, or what is missing (`api.aiRuns`): asked whenever a screen that needs AI shows.
 * Settings loads it before it draws (`askForSettings`).
 */
export const aiRunsQuery = queryOptions({ queryKey: ["ai-runs"], queryFn: api.aiRuns, ...LOADED });

/**
 * What this browser keeps (`storage.ts`), read once a page: the root route (router.tsx) loads it
 * before any page draws, so `useSuspenseQuery` has it at once. Never asked again, since every
 * change goes through the one in memory, and not persisted: it is the store, not an answer.
 */
export const keptQuery = queryOptions({
  queryKey: ["kept"],
  queryFn: () => loadBrowserKept(),
  staleTime: "static",
  gcTime: Number.POSITIVE_INFINITY,
  retry: false,
  networkMode: "always", // nothing goes over the network
});

/** The reviews nit remembers and its version, for the Launchpad and Settings' repositories. */
export const launchpadQuery = queryOptions({ ...remembered, ...LOADED });
/** The files of one of them, for the Launchpad to draw. */
export const reviewMapQuery = (id: string) =>
  queryOptions({ queryKey: ["launchpad", "map", id], queryFn: () => api.reviewMap(id), ...LIVE });

// What the world outside the review says (GitHub, a package registry): the same for every review and
// slow to ask, so it is kept in IndexedDB for a week and read from there by the next page, which
// asks again behind it. Entries past their week are removed when the page is idle.
const ONE_DAY_MS = 24 * 60 * 60 * 1000;
const outsidePersister = experimental_createQueryPersister({
  storage: queryStorage("nit", "queries"),
  maxAge: 7 * ONE_DAY_MS,
  prefix: "nit",
});
if (typeof window !== "undefined") runWhenIdle(() => void outsidePersister.persisterGc());

/**
 * The pull requests that ask for your review. Asked again every minute while its screen is in
 * view, so a new request shows by itself; the server keeps GitHub's answer for half of that. The
 * last answer shows meanwhile, after a reload too: a late one would push the list down.
 */
export const waitingQuery = queryOptions({
  ...waitingForYou,
  persister: outsidePersister.persisterFn,
});

/** The pull requests as just read past what nit keeps: here, and in the browser for the next page. */
export async function setWaiting(found: Waiting) {
  queryClient.setQueryData(waitingQuery.queryKey, found);
  await outsidePersister.persistQueryByKey(waitingQuery.queryKey, queryClient);
}

/** Both sides of a file's text at this version of the review. */
export const fileQuery = (rev: string, path: string, prev?: string) =>
  queryOptions({
    queryKey: ["file", rev, path, prev ?? ""],
    queryFn: ({ signal }) => api.file(path, prev, signal),
    ...FIXED,
  });

/** The most files' text kept, in characters, for files no screen shows: a long read-through holds no more. */
export const FILE_TEXT_KEPT = 64 * 1024 * 1024;

/**
 * Per-file and history query families whose entries are bounded, beyond the text of `file`: a long
 * session on many uses of one review must not keep every answer it ever read.
 */
export const BOUNDED_QUERY_FAMILIES = [
  "file",
  "blame",
  "commit",
  "commit-patch",
  "owners",
  "people",
  "line-authors",
  "sizes",
  "lockfile",
  "symbols",
  "token-diff",
  "identifiers",
  "hover",
  "highlight",
  "conflict-file",
  "search",
  "image",
  "image-diff",
  "palette-index",
  "palette-removed",
  "outside",
] as const;

const BOUNDED = new Set<string>(BOUNDED_QUERY_FAMILIES);

/** The most entries kept for each bounded family except `file`, whose text is bounded by characters. */
export const MAX_FAMILY_ENTRIES = 200;

/**
 * Bounds what the cache keeps for per-file and long-lived query families (`BOUNDED_QUERY_FAMILIES`).
 * `file` text is kept under `most` characters in all: past it, the text read longest ago goes,
 * down to three quarters of it so a read-through doesn't sort the cache at every file. Every other
 * bounded family keeps at most `MAX_FAMILY_ENTRIES` entries, dropping the unobserved ones least
 * recently updated first (ties broken by query hash). Text a screen shows stays. Each answer
 * otherwise goes five minutes after its last use (TanStack's `gcTime`).
 */
export function boundFileText(client: QueryClient, most = FILE_TEXT_KEPT) {
  const cache = client.getQueryCache();
  const sizes = new Map<string, number>();
  const counts = new Map<string, number>();
  let total = 0;
  for (const query of cache.getAll()) {
    const family = String(query.queryKey[0]);
    if (BOUNDED.has(family)) counts.set(family, (counts.get(family) ?? 0) + 1);
  }
  const sizeOf = (data: unknown) => {
    const text = data as FileContents | undefined;
    return (text?.old?.length ?? 0) + (text?.new?.length ?? 0);
  };
  const trimFileText = () => {
    const kept = cache
      .findAll({ queryKey: ["file"] })
      .toSorted((a, b) => a.state.dataUpdatedAt - b.state.dataUpdatedAt || a.queryHash.localeCompare(b.queryHash));
    for (const query of kept) {
      if (total <= (most * 3) / 4) break;
      if (query.getObserversCount() === 0) cache.remove(query);
    }
  };
  const trimFamily = (family: string) => {
    while ((counts.get(family) ?? 0) > MAX_FAMILY_ENTRIES) {
      const kept = cache
        .findAll({ queryKey: [family] })
        .toSorted((a, b) => a.state.dataUpdatedAt - b.state.dataUpdatedAt || a.queryHash.localeCompare(b.queryHash));
      const oldest = kept.find((query) => query.getObserversCount() === 0);
      if (!oldest) return;
      cache.remove(oldest);
    }
  };
  return cache.subscribe((event) => {
    const family = String(event.query.queryKey[0]);
    if (!BOUNDED.has(family)) return;
    if (event.type === "added") counts.set(family, (counts.get(family) ?? 0) + 1);
    else if (event.type === "removed") counts.set(family, Math.max(0, (counts.get(family) ?? 1) - 1));
    if (family === "file") {
      const was = sizes.get(event.query.queryHash) ?? 0;
      const now = event.type === "removed" ? 0 : sizeOf(event.query.state.data);
      if (now !== was) {
        total += now - was;
        if (now) sizes.set(event.query.queryHash, now);
        else sizes.delete(event.query.queryHash);
      }
      if (total > most) trimFileText();
      return;
    }
    const hasData = event.type === "added" && event.query.state.dataUpdatedAt > 0;
    if (event.type === "updated" || event.type === "observerRemoved" || hasData) trimFamily(family);
  });
}

boundFileText(queryClient);

export const fileSizesQuery = (rev: string, path: string, prev?: string) =>
  queryOptions({
    queryKey: ["sizes", rev, path, prev ?? ""],
    queryFn: ({ signal }) => api.fileSizes(path, prev, signal),
    ...FIXED,
  });

/** What a lockfile's change does to its packages; null when its lines are shown instead. */
export const lockfileQuery = (rev: string, path: string, prev?: string) =>
  queryOptions({
    queryKey: ["lockfile", rev, path, prev ?? ""],
    queryFn: ({ signal }) => api.lockfile(path, prev, signal),
    ...FIXED,
  });

/** Every file of the repository, at one version of the review. */
export const allFilesQuery = (rev: string) =>
  queryOptions({ queryKey: ["all-files", rev], queryFn: () => api.allFiles(), ...FIXED });

/** What this repository has to compare with, or to review. */
export const basesQuery = queryOptions({ queryKey: ["bases"], queryFn: () => api.bases(), ...LIVE });

/**
 * The review's commits, the newest first; with none of its own, the branch's latest. Live: a push
 * moves the branches on them and changes nothing of the review.
 */
export const commitsQuery = (rev: string) =>
  queryOptions({ queryKey: ["commits", rev], queryFn: () => api.commits(), ...LIVE });

/** What each of those changed, by its id. Apart from the list: git diffs every commit for it. */
export const commitSizesQuery = (rev: string) =>
  queryOptions({ queryKey: ["commits", rev, "sizes"], queryFn: () => api.commitSizes(), ...LIVE });

/** What one commit changed, as a patch. A commit never changes. */
export const commitPatchQuery = (sha: string) =>
  queryOptions({ queryKey: ["commit-patch", sha], queryFn: ({ signal }) => api.commitPatch(sha, signal), ...FIXED });

/** One commit, its message and what it changed. A commit never changes. */
export const commitQuery = (sha: string) =>
  queryOptions({ queryKey: ["commit", sha], queryFn: ({ signal }) => api.commit(sha, signal), ...FIXED });

/**
 * The commit that last changed each line of a file. Not fixed by the review's version: committing what you have changes no line of it.
 */
export const blameQuery = (rev: string, path: string) =>
  queryOptions({ queryKey: ["blame", rev, path], queryFn: ({ signal }) => api.blame(path, signal), ...UNSAID });

/**
 * A file's owners, for its header. Under the review's version: the base it is read from moves with
 * it. A header goes without them, so a failure isn't said there.
 */
export const ownersQuery = (rev: string, path: string) =>
  queryOptions({
    queryKey: ["owners", rev, path],
    queryFn: ({ signal }) => api.owners(path, signal),
    ...FIXED,
    ...UNSAID,
  });

/** Who knows a file. git blames it when asked: only for the file shown in the People pane. */
export const filePeopleQuery = (rev: string, path: string) =>
  queryOptions({
    queryKey: ["people", rev, path],
    queryFn: ({ signal }) => api.filePeople(path, signal),
    ...FIXED,
  });

/**
 * Who last changed each line of a file, for People and the diff. Read again when looked at anew:
 * committing what you have changes who wrote lines, and not the review's version.
 */
export const lineAuthorsQuery = (rev: string, path: string) =>
  queryOptions({
    queryKey: ["line-authors", rev, path],
    queryFn: ({ signal }) => api.lineAuthors(path, signal),
    staleTime: 30_000,
  });

/** The reviewers nit suggests for this version of the review. */
export const suggestionsQuery = (rev: string) =>
  queryOptions({ queryKey: ["people", rev], queryFn: ({ signal }) => api.suggestions(signal), ...FIXED });

/** A file's outline; the old side only when the diff needs it. */
export const symbolsQuery = (rev: string, path: string, prev: string | undefined, withOld: boolean) =>
  queryOptions({
    queryKey: ["symbols", rev, path, prev ?? "", withOld],
    queryFn: ({ signal }) => api.symbols(path, prev, withOld, signal),
    ...FIXED,
  });

/** What changed inside a file's changed lines, by syntax token. Without it, the word diff stays. */
export const tokenDiffQuery = (rev: string, path: string) =>
  queryOptions({
    queryKey: ["token-diff", rev, path],
    queryFn: ({ signal }) => api.tokenDiff(path, signal),
    ...FIXED,
    ...UNSAID,
  });

/**
 * What the change can break. Slow on a big change,
 * as the rating is: taking the signal, each is dropped once the review has a newer version.
 */
export const impactQuery = (rev: string) =>
  queryOptions({
    queryKey: ["impact", rev],
    queryFn: ({ signal }) => api.impact(signal),
    ...FIXED,
    ...UNSAID,
    // A language server still reading the project: its exact uses come with a later answer.
    refetchInterval: (q) => (q.state.data?.settled === false ? 3000 : false),
  });

/**
 * How much the change asks of its reviewer, for the review's version and its co-review proposals:
 * both change what it says.
 */
export const ratingQuery = (rev: string, proposals: string) =>
  queryOptions({
    queryKey: ["rating", rev, proposals],
    queryFn: ({ signal }) => api.rating(signal),
    ...FIXED,
    ...UNSAID,
  });

/**
 * How the base stands against the review. Not fixed by the review's version: the base moves on its own.
 */
export const mergeQuery = (rev: string) =>
  queryOptions({ queryKey: ["merge", rev], queryFn: ({ signal }) => api.merge(signal), ...UNSAID });

/**
 * What git stopped in and the paths it left unmerged. Asked again every few seconds while an
 * operation is in progress: it moves in the terminal, not here.
 */
export const conflictsQuery = queryOptions({
  queryKey: ["conflicts"],
  queryFn: () => api.conflicts(),
  ...LIVE,
  ...UNSAID,
  refetchInterval: (q) => (q.state.data?.operation ? 4000 : false),
});

/** One unmerged path, read again whenever the view opens it. */
export const conflictFileQuery = (path: string) =>
  queryOptions({
    queryKey: ["conflict-file", path],
    queryFn: ({ signal }) => api.conflictFile(path, signal),
    ...LIVE,
    retry: false,
  });

/** A resolved path as staged. Under the list's key: what changes the list can change this too. */
export const stagedFileQuery = (path: string) =>
  queryOptions({
    queryKey: [...conflictsQuery.queryKey, "staged", path],
    queryFn: ({ signal }) => api.stagedFile(path, signal),
    ...LIVE,
    retry: false,
  });

/** The identifiers on one line, for ⌘-hover links. */
export const identifiersQuery = (rev: string, at: At) =>
  queryOptions({
    queryKey: ["identifiers", rev, at.path, at.side, at.line],
    queryFn: ({ signal }) => api.identifiers(at, signal),
    ...FIXED,
    ...UNSAID,
  });

/**
 * What the language server says about a word, for the hover card. Only an answer is kept:
 * "nothing" may be a server that was busy, starting or had failed, so it is an error here, which
 * isn't kept, and the next rest on the word asks again. Nor is one that warns about the packages,
 * or says why the server said nothing: installing packages or adding the file to a tsconfig
 * changes nothing in the review, so the next rest asks whether the answer holds.
 */
export const hoverQuery = (rev: string, at: At, col: number) =>
  queryOptions({
    queryKey: ["hover", rev, at.path, at.line, col],
    queryFn: async ({ signal }) => {
      const answer = await api.hover(at, col, signal);
      const packages = answer.packages ?? null;
      if (answer.markdown) return { markdown: answer.markdown, packages, why: null };
      if (answer.why) return { markdown: "", packages, why: answer.why };
      throw new Error("No answer yet");
    },
    staleTime: (q) => (q.state.data?.packages || q.state.data?.why ? 0 : Number.POSITIVE_INFINITY),
    retry: false,
  });

/** A package's card from its registry. A failure isn't kept: the next ask goes out again. */
export const packageQuery = (eco: string, name: string, spec = "") =>
  queryOptions({
    queryKey: ["package", eco, name, spec],
    queryFn: () => api.packageInfo(eco, name, spec),
    staleTime: ONE_DAY_MS,
    gcTime: ONE_DAY_MS,
    retry: false, // the registry said no, or is away: say so now
    persister: outsidePersister.persisterFn,
  });

/** A release's notes (`api.changes`): they don't change once out. */
export const changesQuery = (version: string | null) =>
  queryOptions({
    queryKey: ["changes", version],
    queryFn: () => api.changes(version),
    staleTime: Number.POSITIVE_INFINITY,
  });

/** This nit and the newest release. Asked of GitHub: opening or reloading About never shows an hour-old "Up to date". */
export const aboutQuery = queryOptions({ queryKey: ["about"], queryFn: () => api.about(true), ...LOADED });
/** The end of nit's log, for a report (`modules/report/ui/ReportPanel.tsx`). */
export const logQuery = queryOptions({ queryKey: ["log"], queryFn: api.log, ...LIVE, retry: false });
export const claudeAuthQuery = queryOptions({
  queryKey: ["auth", "claude"],
  queryFn: api.auth,
  ...LOADED,
});
export const codexAuthQuery = queryOptions({
  queryKey: ["auth", "codex"],
  queryFn: api.codexAuth,
  ...LOADED,
});
export const agentsQuery = queryOptions({
  queryKey: ["agents"],
  queryFn: api.agents,
  ...LOADED,
});
/** Every repository's AI override, for Settings → AI → Per repository. */
export const repoAiQuery = queryOptions({
  queryKey: ["repo-ai"],
  queryFn: api.repoAiList,
  ...LOADED,
});
/** The logins nit may run an agent under (`[accounts]`), for the Accounts list. */
export const accountsQuery = queryOptions({
  queryKey: ["accounts"],
  queryFn: api.accounts,
  ...LOADED,
});
/** Whether one account's login folder is signed in, and as whom: it starts the agent to ask. */
export const accountStatusQuery = (name: string) =>
  queryOptions({ queryKey: ["accounts", name], queryFn: () => api.accountStatus(name), ...LOADED });
/** The open review's repository and its effective AI, for "This review"; a review only. */
export const repoAiNowQuery = (review: string | null) =>
  queryOptions({
    queryKey: ["repo-ai", "now", review ?? ""],
    queryFn: () => api.repoNow(review),
    enabled: review !== null,
    ...LOADED,
  });
/**
 * What an ACP agent offers, by the agent it was asked of. Asking starts the agent, so the answer
 * is kept for five minutes; "check again" asks anew.
 */
export const agentChoicesQuery = (agent: string, command: string) =>
  queryOptions({
    queryKey: ["agents", "choices", agent, command],
    queryFn: () => api.agentChoices(agent, command),
    staleTime: 5 * 60_000,
  });
/**
 * A source's models, as it lists them now. `asked` is what it is asked with (a key saved, an
 * address): a change of it asks again. `account` is asked on its own key.
 */
export const modelsQuery = (source: string, asked: string, account?: string) =>
  queryOptions({
    queryKey: ["ai", "models", source, asked, account ?? ""],
    queryFn: () => api.models(source, account),
    staleTime: 5 * 60_000,
    retry: false,
  });
/** The server presets from the models.dev catalog, cached by nit's server. */
export const aiProvidersQuery = queryOptions({
  queryKey: ["ai", "providers"],
  queryFn: api.providers,
  staleTime: 60 * 60_000,
  retry: false,
});
/** The GitHub account at the host of `repo`'s repository (a review's id; your latest review's when null). */
export const githubAccountQuery = (repo: string | null) =>
  queryOptions({ queryKey: ["github-account", repo ?? ""], queryFn: () => api.githubAccount(repo), ...LOADED });
export const compatibleKeyQuery = queryOptions({
  queryKey: ["compatible-key"],
  queryFn: api.compatibleKey,
  ...LIVE,
});

/** Your commands, and the ones in effect in `review`'s repository (yours alone when null). */
export const commandsQuery = (review: string | null) =>
  queryOptions({ queryKey: ["commands", review ?? ""], queryFn: () => api.commands(review), ...LOADED });

/** The settings file as nit lists it. An older nit has no such list: it isn't asked twice. */
export const configQuery = queryOptions({ queryKey: ["config"], queryFn: api.configListing, retry: false, ...LOADED });

/** How a notification reaches you, asked while it is on screen: you may be allowing it in the system's own settings. */
export const notificationsQuery = queryOptions({
  queryKey: ["notifications"],
  queryFn: api.notifications,
  refetchInterval: 3000,
});

/** Open in nit in the Mac's Services menu, asked while it is on screen: you may be changing its shortcut in System Settings. */
export const servicesMenuQuery = queryOptions({
  queryKey: ["services-menu"],
  queryFn: api.servicesMenu,
  refetchInterval: 3000,
});

/** What co-review has learned in `review`'s repository. */
export const learnedQuery = (review: string | null) =>
  queryOptions({ queryKey: ["learned", review ?? ""], queryFn: () => api.learned(review), ...LOADED });

/** Your plugins, with their commands and their state, for Settings → Plugins: asked through `review`. */
export const pluginsQuery = (review: string | null) =>
  queryOptions({ queryKey: ["plugins"], queryFn: () => api.plugins(review), enabled: review !== null, ...LOADED });

/** Every security scanner Settings lists: whether each is on, and installed. */
export const securityScannersQuery = (review: string | null) =>
  queryOptions({
    queryKey: ["security-scanners", review ?? ""],
    queryFn: () => api.securityScanners(review),
    ...LOADED,
  });

/**
 * Each language's server, its linters and your own servers, as `review`'s repository has them;
 * with no repository, what you chose. Under "intel-status", so what turns a server on asks again.
 */
export const languageServersQuery = (review: string | null) =>
  queryOptions({
    queryKey: ["intel-status", review ?? "", "language-servers"],
    queryFn: () => api.languageServers(review),
    ...LOADED,
  });

/** What nit says of a server you are writing in the form, before it is saved. */
export const serverCheckQuery = (entry: ServerEntry, was: string | null, review: string | null) =>
  queryOptions({
    queryKey: ["server-check", review ?? "", was ?? "", JSON.stringify(entry)],
    queryFn: () => api.checkServer(entry, was, review),
    placeholderData: keepPreviousData,
    staleTime: Number.POSITIVE_INFINITY,
  });

/** How long Settings waits for its answers. They take nit milliseconds; GitHub, asked who you are, may not. */
const SETTINGS_MS = 500;

/**
 * What Settings shows from its first draw, for `review`'s repository: every page's answers, so a
 * page you go to is drawn whole, not filled in as answers come.
 */
export const askForSettings = (review: string | null) =>
  settledWithin(
    [
      queryClient.query(configQuery),
      queryClient.query(licenseQuery),
      queryClient.query(aboutQuery),
      queryClient.query(notificationsQuery),
      queryClient.query(commandsQuery(review)),
      queryClient.query(githubAccountQuery(review)),
      queryClient.query(claudeAuthQuery),
      queryClient.query(codexAuthQuery),
      queryClient.query(aiRunsQuery),
      queryClient.query(agentsQuery),
      queryClient.query(languageServersQuery(review)),
      queryClient.query(securityScannersQuery(review)),
      ...(review ? [queryClient.query(learnedQuery(review)), queryClient.query(pluginsQuery(review))] : []),
    ],
    SETTINGS_MS,
  );

/** What answers go to definition and hover in a file, and how each server stands. */
export const intelStatusQuery = (path: string | undefined) =>
  queryOptions({ queryKey: ["intel-status", path ?? ""], queryFn: () => api.intelStatus(path), ...LIVE });

/** The answer to `queryKey` or, until it is in, the last one to the same question of an earlier version. */
export function latestAnswer<T>(queryKey: DataTag<string[], T, Error>): T | undefined {
  const now = queryClient.getQueryState<T>(queryKey);
  if (now?.data !== undefined) return now.data;
  // It couldn't be had for this version: what an earlier one said is no answer to it.
  if (now?.status === "error") return undefined;
  return queryClient
    .getQueryCache()
    .findAll({ queryKey: queryKey.slice(0, 1) })
    .toSorted((a, b) => b.state.dataUpdatedAt - a.state.dataUpdatedAt)[0]?.state.data as T | undefined;
}

/** The commits page as it opens: the commits, what each changed, and the newest one's patch. */
export const askForCommits = async (client: QueryClient, rev: string) => {
  const sizes = client.query(commitSizesQuery(rev));
  const [newest] = (await client.query(commitsQuery(rev))).commits;
  await Promise.all([sizes, newest && client.query(commitPatchQuery(newest.sha))]);
};

/** The most lines a commit changes for its patch to be asked for before the commits page opens. */
const WARM_LINES = 20_000;

/**
 * The commits page asked for while the page is idle, before you open it: the commits and what each
 * changed, and the newest one's patch when it is small. A big one's (a merge of a release can be
 * 50 MB) is asked for when the page opens, not held for a page you may not open.
 */
export const warmCommits = async (client: QueryClient, rev: string) => {
  const sizes = client.query(commitSizesQuery(rev));
  const [newest] = (await client.query(commitsQuery(rev))).commits;
  const size = newest && (await sizes)[newest.sha];
  if (size && size.add + size.del <= WARM_LINES) await client.query(commitPatchQuery(newest.sha));
};

/**
 * A store of idb-keyval's in IndexedDB, in the shape TanStack Query's persister reads and writes.
 * Where IndexedDB can't be used (a private window, a test) nothing is kept and nothing fails.
 */
export function queryStorage(database: string, name: string): AsyncStorage {
  // Opened when first asked: where there is no IndexedDB, opening throws.
  const kept: UseStore = (mode, use) => {
    opened ??= createStore(database, name);
    return opened(mode, use);
  };
  let opened: UseStore | undefined;
  return {
    getItem: (key) => get<string>(key, kept).catch(() => undefined),
    setItem: (key, value) => set(key, value, kept).catch(noop),
    removeItem: (key) => del(key, kept).catch(noop),
    entries: () => entries<string, string>(kept).catch(() => []),
  };
}
