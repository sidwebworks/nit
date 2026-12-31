import { Toast } from "@base-ui/react/toast";
import { HotkeysProvider } from "@tanstack/react-hotkeys";
import { QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { createRoot, type Root } from "react-dom/client";
import { onceShown } from "~/shared/lib/event";
import { DisposableStore, noop, toDisposable } from "~/shared/lib/lifecycle";
import { aboutQuery, keptQuery, launchpadQuery, waitingQuery } from "~/shared/server/query";
import { Connection } from "./app/Connection";
import { createServices } from "./app/services";
import { Toasts } from "./app/Toasts";
import { isYours } from "./modules/comments/drafts";
import { IDraftsService } from "./modules/comments/drafts-service";
import { IGitHubService } from "./modules/pull-request/github-service";
import { ReportPanel } from "./modules/report/ui/ReportPanel";
import { ILiveService } from "./modules/review/live-service";
import { INavigationService } from "./modules/review/navigation-service";
import { IReviewService } from "./modules/review/review-service";
import { WhatsNew } from "./modules/updates/ui/WhatsNew";
import { IUpdateService, mayReload } from "./modules/updates/update-service";
import { createPages } from "./router";
import { settledWithin } from "./shared/lib/async";
import { onDom } from "./shared/lib/event";
import type { Kept } from "./shared/lib/storage";
import { base, onDidNotReach } from "./shared/server/api";
import { browserPresence, events } from "./shared/server/events";
import { commitsQuery, mergeQuery, queryClient } from "./shared/server/query";
import { IConnectionService } from "./shared/services/connection-service";
import { ownerAvatar } from "./shared/services/host-links";
import { KeybindingsProvider } from "./shared/services/keybinding-service";
import { INotificationService } from "./shared/services/notification-service";
import { IThemeService } from "./shared/services/theme-service";
import { addressNow, placeInAddress } from "./shared/state/address";
import { keepSeen, readSeen } from "./shared/state/last-seen";
import { ServicesProvider } from "./shared/state/service";
import { getState, readyGitHub, type State, setState, store, subscribeToStore } from "./shared/state/state";
import { followFocus, followHand } from "./ui/focus";
import { IconContext } from "./ui/icons";
import { TooltipProvider } from "./ui/Tooltip";

/** An icon beside text is 14px; one alone in a button is 16 (IconButton). Even sizes only: see tokens.css. */
const ICONS = { size: 14 };
/** How long the first draw waits for what it is better drawn with. */
const FIRST_DRAW_MS = 300;

/** The names and counts of the review, for the next load of it. */
function rememberReview(kept: Kept) {
  const s = getState();
  // Drawn ahead of a click that never came: you weren't here to leave.
  if (!s.data || document.prerendering) return;
  const commits = queryClient.getQueryData(commitsQuery(s.rev).queryKey);
  keepSeen(kept, location.pathname, {
    branch: s.data.branch,
    base: s.data.base,
    files: s.files.length,
    commits: commits?.own ? commits.commits.length : null,
    pending: s.drafts.filter(isYours).length,
    merge: queryClient.getQueryData(mergeQuery(s.rev).queryKey) ?? null,
    github: readyGitHub(s),
  });
}

// This file can run twice in one page (a hot update after files move under the dev server). A
// second root would mount a second app beside the first, every shortcut registered twice: render
// into the one already there. What the last run started (its services, its listeners) ends first.
const container = document.getElementById("root") as HTMLElement & {
  root?: Root;
  pageLifetime?: DisposableStore;
};
container.pageLifetime?.dispose();
const pageLifetime = new DisposableStore();
container.pageLifetime = pageLifetime;

// A review's address with ?settings (an older menu bar panel's gear) goes to Settings, for its repository.
if (base && new URLSearchParams(location.search).has("settings"))
  location.replace(`/settings?repo=${base.slice("/r/".length)}`);

// The page's first code and data, what this browser keeps among them (router.tsx), start loading
// now: the page is made once they are in.
const router = createPages({ queryClient });
const pageLoaded = router.load();

pageLifetime.add(followFocus());
pageLifetime.add(followHand());

// A rebuilt or updated nit replaces the page's code files. A page from before then asks for one
// that's gone (opening the pull request, say) and showed "Something went wrong". Load the new
// page instead, once: a second failure right after is something else.
pageLifetime.add(
  onDom(window, "vite:preloadError", (event) => {
    if (!mayReload(Date.now())) return;
    event.preventDefault();
    location.reload();
  }),
);

// nit's server notifies you on your device only while no nit page is the window in front, and
// watches a review only while a page of it is seen: this page says both on its connection, once
// it is shown. The server forgets it when the connection closes.
pageLifetime.add(onceShown(() => pageLifetime.add(events.tellPresence(browserPresence()))));
pageLifetime.add(events);

// The settings screen's code size, for Pierre's shadow roots (style.css reads --code-size).
// Colour vision and less motion are marks on the page, as nit's boot script (theme-boot.js) set them.
const systemMotion = matchMedia("(prefers-reduced-motion: reduce)");
const applyLook = () => {
  const { fontSize, codeFont, colorVision, reduceMotion } = getState().prefs;
  const root = document.documentElement;
  root.style.setProperty("--code-size", `${fontSize}px`);
  // The chosen code font leads the mono stack; empty falls back to tokens.css's --font-mono.
  if (codeFont) root.style.setProperty("--font-mono", `"${codeFont}", ui-monospace, "SF Mono", Menlo, monospace`);
  else root.style.removeProperty("--font-mono");
  root.dataset["vision"] = colorVision;
  root.dataset["motion"] = reduceMotion || systemMotion.matches ? "less" : "full";
};
applyLook();
pageLifetime.add(toDisposable(subscribeToStore(applyLook)));
pageLifetime.add(onDom(systemMotion, "change", applyLook));

/** Resolves when a pull request can be drawn at once, its owner's picture too. */
const descriptionDrawn = async (github: State["github"]) => {
  if (github?.status !== "ready") return;
  const picture = new Image();
  picture.src = ownerAvatar(github.pr.url) ?? "";
  await picture.decode().catch(noop);
};

type Page = { kept: Kept; services: ReturnType<typeof createServices> };

// The page's services are made with what this browser keeps: the query the root route loads, asked
// here too (it is read once). A hot update may dispose this page's lifetime first: make nothing.
const pageMade: Promise<Page | null> = queryClient.query(keptQuery).then((kept) => {
  if (pageLifetime.isDisposed) return null;
  return { kept, services: pageLifetime.add(createServices(kept)) };
});

// A page says when nit's server is gone, and reads it again when it is back. A request that found no
// server before the services were made is said once they are.
pageLifetime.add(
  onDidNotReach(() => {
    if (pageLifetime.isDisposed) return;
    void pageMade.then((made) => {
      if (made && !pageLifetime.isDisposed) made.services.get(IConnectionService).lost();
    });
  }),
);
void pageMade.then((made) => made && startPage(made));

/** The page's services at work, then the page drawn with them. */
async function startPage({ kept, services }: Page) {
  if (pageLifetime.isDisposed) return;
  // A page that showed nothing for want of nit's server loads again when it is back.
  const connection = services.get(IConnectionService);
  pageLifetime.add(
    connection.onDidReturn(() => {
      if (document.querySelector("[data-unreachable]")) return location.reload();
      for (const { queryKey } of [launchpadQuery, waitingQuery, aboutQuery])
        void queryClient.invalidateQueries({ queryKey });
    }),
  );

  // ?debug exposes the store for poking at state from the console.
  if (new URLSearchParams(location.search).has("debug"))
    Object.assign(window, {
      nit: store,
      nitNav: services.get(INavigationService),
      nitThemes: services.get(IThemeService).controller,
      nitToasts: services.get(INotificationService),
      nitUpdates: services.get(IUpdateService),
    });

  /**
   * Loads what colours code. Every page waits for it with its own code, as for Markdown's parser
   * (router.tsx): the first block drawn, in a comment, an answer or a hover, is never plain first.
   */
  const codeColoured = async () => {
    // The Launchpad draws no code, so it doesn't load the highlighter and its themes.
    if (!base && !location.pathname.startsWith("/settings")) return;
    const { darkThemeName: dark, lightThemeName: light } = services.get(IThemeService).controller.getState();
    const { loadHighlighting } = await import("./modules/highlight/ui/CodeBlock");
    await loadHighlighting({ dark, light });
  };

  // A review is asked for while the page's own code is still on its way: the two come in together. The
  // URL says where you were, so a reload or a shared link opens there.
  if (base) {
    // The pull request you last saw, drawn until it is read again.
    setState({ github: readSeen(kept, location.pathname)?.github ?? null });
    const navigation = services.get(INavigationService);
    const pullRequest = services
      .get(IGitHubService)
      .loadPullRequest()
      .then(() => descriptionDrawn(getState().github));
    void services
      .get(IReviewService)
      // The pull request you last saw is on screen already, so there is nothing to wait for.
      .loadReview({ at: placeInAddress(), ...(getState().github ? {} : { beside: pullRequest }) })
      .then(() => {
        if (!pageLifetime.isDisposed) navigation.applyUrl();
      })
      .then(() => {
        if (!pageLifetime.isDisposed)
          pageLifetime.add(onceShown(() => void services.get(IDraftsService).restoreBackups()));
      });
    // What the window shows as you leave it is what a reload starts from (last-seen.ts).
    pageLifetime.add(onDom(window, "pagehide", () => rememberReview(kept)));
  } else {
    // The Launchpad and Settings hear nit's own news (updates, notifications). A review's page
    // hears it with the review's events (App.tsx).
    pageLifetime.add(onceShown(() => pageLifetime.add(services.get(ILiveService).connect())));
  }

  // The page's first code and data, then the page: until then index.html's own frame stays.
  await Promise.all([
    pageLoaded,
    // Not loaded, code shows plain: the page is drawn all the same.
    codeColoured().catch(noop),
    // The owner's picture, which a review's first draw would otherwise get a frame or two late.
    settledWithin(
      base && addressNow().panel !== "settings" ? [descriptionDrawn(getState().github)] : [],
      FIRST_DRAW_MS,
    ),
  ]);
  if (pageLifetime.isDisposed) return;
  container.root ??= createRoot(container);
  container.root.render(
    // A key a component handled itself (and prevented) is never also a shortcut.
    <ServicesProvider services={services}>
      <KeybindingsProvider>
        <HotkeysProvider defaultOptions={{ hotkey: { ignoreDefaultPrevented: true } }}>
          <QueryClientProvider client={queryClient}>
            <IconContext.Provider value={ICONS}>
              <TooltipProvider>
                <Toast.Provider toastManager={services.get(INotificationService).toastManager} limit={3}>
                  <RouterProvider router={router} />
                  <Connection />
                  <Toasts />
                  <WhatsNew />
                  <ReportPanel />
                </Toast.Provider>
              </TooltipProvider>
            </IconContext.Provider>
          </QueryClientProvider>
        </HotkeysProvider>
      </KeybindingsProvider>
    </ServicesProvider>,
  );
}
