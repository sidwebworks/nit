import type { QueryClient } from "@tanstack/react-query";
import {
  createRootRouteWithContext,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Outlet,
} from "@tanstack/react-router";
import { isQueue, type Place } from "./modules/launchpad/entries";
import { loadWords } from "./modules/markdown/safe-html";
import { ErrorScreen } from "./modules/report/ui/ErrorScreen";
import { loadSettings, picked, repositories } from "./modules/settings/ui/SettingsEntry";
import { settledWithin } from "./shared/lib/async";
import { Refused } from "./shared/server/answers";
import { askForSettings, keptQuery, launchpadQuery, waitingQuery } from "./shared/server/query";
import { AllReviews, EmptyState, Reload } from "./ui/EmptyState";
import { Search } from "./ui/icons";

/** What the pages' loaders ask with. */
type RouteContext = { queryClient: QueryClient };

/**
 * nit's pages, each loaded when it's opened. Moving between the Launchpad and Settings stays in
 * the page; a review is a page of its own (`/r/<id>/`): its address sets where its API is and its
 * navigation keeps its own history (`navigation-service.ts`), so a link to it loads the document.
 */
const root = createRootRouteWithContext<RouteContext>()({
  component: Outlet,
  // Before any page draws: what this browser keeps, and Markdown's parser.
  loader: async ({ context: { queryClient } }) => {
    await Promise.all([queryClient.query(keptQuery), loadWords()]);
  },
});

/** How long the Launchpad's first draw waits for GitHub. */
const WAITING_MS = 500;

const launchpad = createRoute({
  getParentRoute: () => root,
  path: "/",
  // What the list is narrowed to, so Back, Forward and a reload keep it.
  validateSearch: (search: Record<string, unknown>): Place =>
    isQueue(search["show"])
      ? { show: search["show"] }
      : typeof search["repo"] === "string"
        ? { repo: search["repo"] }
        : {},
  loader: async ({ context: { queryClient } }) => {
    // Over your reviews in the list, so the page is drawn with them: the last answer at once, a
    // first one if GitHub gives it soon enough. After that they come in on their own.
    const waiting = settledWithin([queryClient.query(waitingQuery)], WAITING_MS);
    await queryClient.query({ ...launchpadQuery, staleTime: "static" });
    await waiting;
  },
  component: lazyRouteComponent(() => import("./modules/launchpad/ui/Launchpad"), "Launchpad"),
});

/**
 * Settings: nit's own, so it opens with no review. What one repository decides is shown for the
 * one in `?repo=` (a review's id), else the latest reviewed (`modules/settings/ui/SettingsEntry.tsx`). Its
 * page is `?page=`, so each one is an entry in history.
 */
export const settings = createRoute({
  getParentRoute: () => root,
  path: "/settings",
  validateSearch: (search: Record<string, unknown>): { repo?: string; page?: string } => ({
    ...(typeof search["repo"] === "string" ? { repo: search["repo"] } : {}),
    ...(typeof search["page"] === "string" ? { page: search["page"] } : {}),
  }),
  loaderDeps: ({ search }) => ({ repo: search.repo }),
  loader: async ({ deps, context: { queryClient } }) => {
    const { reviews } = await queryClient.query({ ...launchpadQuery, staleTime: "static" });
    const repos = repositories(reviews);
    const repo = picked(reviews, repos, deps.repo);
    // Every page's answers before Settings shows, so none arrives late.
    await askForSettings(repo);
    return { repos, repo };
  },
  component: lazyRouteComponent(() => import("./modules/settings/ui/SettingsPage"), "SettingsPage"),
});

/**
 * A link to a page of a repository (`nit://github.com/acme/shop/blob/main/x.ts#L12`): opens the
 * review that shows it. The repository's own page, and any page under it.
 */
const openLink = lazyRouteComponent(() => import("./modules/launchpad/ui/open-review"), "OpenLink");
const repository = createRoute({ getParentRoute: () => root, path: "/$host/$owner/$repo", component: openLink });
const repositoryPage = createRoute({
  getParentRoute: () => root,
  path: "/$host/$owner/$repo/$",
  component: openLink,
});

/**
 * A review. Its first draw is of the place in its address: `state.ts` opens the panel named there, the
 * review itself comes in under it (`main.tsx`), and what Settings needs is loaded here. Once, as the
 * page opens: from then on the address follows what you do, and Settings asks for its own.
 */
const review = createRoute({
  getParentRoute: () => root,
  path: "/r/$id",
  validateSearch: (search: Record<string, unknown>): Record<string, unknown> & { panel?: unknown } => search,
  loader: async ({ params, location }) => {
    if ((location.search as { panel?: unknown }).panel !== "settings") return;
    await Promise.all([loadSettings(), askForSettings(params.id)]);
  },
  staleTime: Number.POSITIVE_INFINITY,
  component: lazyRouteComponent(() => import("./app/App"), "App"),
});

export const createPages = (context: RouteContext) =>
  createRouter({
    context,
    routeTree: root.addChildren([launchpad, settings, repository, repositoryPage, review]),
    // A link's page is loaded as you point at it. How long that is fresh is the queries' to say.
    defaultPreload: "intent",
    defaultPreloadStaleTime: 0,
    trailingSlash: "preserve",
    defaultNotFoundComponent: () => (
      <EmptyState
        icon={<Search />}
        title="Nothing here"
        body="nit has no page at this address."
        actions={<AllReviews tone="primary" />}
      />
    ),
    // A page whose code didn't load (nit stopped, or restarting), or one that broke: two things to do about.
    defaultErrorComponent: ({ error }) => (
      <ErrorScreen
        error={error}
        title={error instanceof Refused ? "nit couldn't open this page" : "Something broke on this page"}
        body="Your comments are saved."
        actions={
          <>
            <Reload />
            {location.pathname === "/" ? null : <AllReviews />}
          </>
        }
      />
    ),
  });

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createPages>;
  }
}
