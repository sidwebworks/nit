import { AgentService, IAgentService } from "~/modules/ai/agent-service";
import { IJobService, JobService } from "~/modules/ai/job-service";
import { ILicenseService, LicenseService } from "~/modules/ai/license-service";
import { actions } from "~/modules/commands/actions";
import { DraftsService, IDraftsService } from "~/modules/comments/drafts-service";
import { ISuggestionService, SuggestionService } from "~/modules/comments/suggestion-service";
import { IPluginsService, PluginsService } from "~/modules/plugins/plugins-service";
import { GitHubService, IGitHubService } from "~/modules/pull-request/github-service";
import { browserSummaryStore, IReviewPostService, ReviewPostService } from "~/modules/pull-request/review-post-service";
import { BaseService, IBaseService } from "~/modules/review/base-service";
import { browserLiveEnvironment, ILiveService, LiveService } from "~/modules/review/live-service";
import {
  browserNavigationEnvironment,
  INavigationService,
  NavigationService,
} from "~/modules/review/navigation-service";
import { IReviewService, ReviewService } from "~/modules/review/review-service";
import { IViewedService, ViewedService } from "~/modules/review/viewed-service";
import { ISecurityService, SecurityService } from "~/modules/security/security-service";
import { ILanguageServersService, LanguageServersService } from "~/modules/settings/language-servers-service";
import { HoverService, IHoverService } from "~/modules/symbols/hover-service";
import { ILookupService, LookupService } from "~/modules/symbols/lookup-service";
import { packageOf } from "~/modules/symbols/packages";
import { ITokenLinkService, TokenLinkService } from "~/modules/symbols/token-link-service";
import { IUpdateService, UpdateService } from "~/modules/updates/update-service";
import { onceShown } from "~/shared/lib/event";
import { noop } from "~/shared/lib/lifecycle";
import type { Kept } from "~/shared/lib/storage";
import { api, base, pageReview } from "~/shared/server/api";
import { configQuery, conflictsQuery, hoverQuery, identifiersQuery, queryClient } from "~/shared/server/query";
import { ActionRegistry, IActionRegistry } from "~/shared/services/action-registry";
import {
  browserConnectionEnvironment,
  ConnectionService,
  IConnectionService,
} from "~/shared/services/connection-service";
import { editorTheme } from "~/shared/services/editor-themes";
import { IKeybindingService, KeybindingService } from "~/shared/services/keybinding-service";
import { browserLayoutEnvironment, ILayoutService, LayoutService } from "~/shared/services/layout-service";
import { ILoginOfferService, LoginOfferService } from "~/shared/services/login-offer-service";
import {
  browserClipboardEnvironment,
  ClipboardService,
  IClipboardService,
  INotificationService,
  NotificationService,
  showInBrowser,
} from "~/shared/services/notification-service";
import { IPreferencesService, PreferencesService } from "~/shared/services/preferences-service";
import { browserThemeEnvironment, IThemeService, ThemeService } from "~/shared/services/theme-service";
import { ServiceCollection } from "~/shared/state/service";
import { getState, store } from "~/shared/state/state";

/**
 * Makes the page's services in the order they depend on each other, by hand: each is given the
 * ones it uses, and what this browser keeps, once it is read. main.tsx owns the result and disposes
 * it before a hot update makes them afresh.
 */
export function createServices(kept: Kept): ServiceCollection {
  const services = new ServiceCollection();

  const notifications = services.set(INotificationService, new NotificationService());
  services.set(IClipboardService, new ClipboardService(notifications, browserClipboardEnvironment()));
  const connection = services.set(IConnectionService, new ConnectionService(store, browserConnectionEnvironment()));
  const loginOffer = services.set(ILoginOfferService, new LoginOfferService(notifications, api));
  const updates = services.set(IUpdateService, new UpdateService(notifications, store, queryClient));
  // The saved choice comes with the page (the server writes it into the boot script).
  const savedTheme = window.nitTheme ?? null;
  const themes = services.set(
    IThemeService,
    new ThemeService(notifications, api.saveTheme, savedTheme, browserThemeEnvironment(editorTheme)),
  );
  const preferences = services.set(
    IPreferencesService,
    new PreferencesService(store, api.savePrefs, notifications, queryClient),
  );
  services.set(ILayoutService, new LayoutService(store, api.saveLayout, queryClient, browserLayoutEnvironment()));

  // Drafts whose save or delete is on its way: the review's reloads leave them as they are.
  const draftsInFlight = { unsaved: new Set<string>(), deleted: new Set<string>() };
  const gitHub = services.set(IGitHubService, new GitHubService(store, api, notifications));
  const review = services.set(
    IReviewService,
    new ReviewService(store, api, queryClient, notifications, preferences, draftsInFlight, gitHub),
  );
  const drafts = services.set(
    IDraftsService,
    new DraftsService(store, api, review, notifications, draftsInFlight, kept),
  );
  services.set(ISuggestionService, new SuggestionService(store, review, drafts, notifications));
  const viewed = services.set(IViewedService, new ViewedService(store, api.setViewed, notifications, review));
  const navigation = services.set(
    INavigationService,
    new NavigationService(store, review, api, notifications, browserNavigationEnvironment()),
  );
  services.set(ILookupService, new LookupService(store, api, navigation));
  const reviewPost = services.set(
    IReviewPostService,
    new ReviewPostService(
      store,
      api,
      drafts,
      review,
      gitHub,
      notifications,
      browserSummaryStore(kept, `nit:review-summary:${base}`),
      (id) => browserSummaryStore(kept, `nit:review-summary:/r/${id}`),
      () => void loginOffer.offer(),
    ),
  );
  services.set(
    IBaseService,
    new BaseService(store, api, drafts, reviewPost, notifications, (id) => location.assign(`/r/${id}/`)),
  );
  const license = services.set(
    ILicenseService,
    new LicenseService(store, queryClient, (m) => void onceShown(() => notifications.notify(m))),
  );
  const agent = services.set(IAgentService, new AgentService(store, api, notifications, review, license, drafts));
  const jobs = services.set(
    IJobService,
    new JobService(store, api, notifications, review, drafts, navigation, license, preferences),
  );
  const actionRegistry = services.set(IActionRegistry, new ActionRegistry());
  actionRegistry.registerActions(actions);
  const plugins = services.set(IPluginsService, new PluginsService(store, api, actionRegistry));
  const security = services.set(ISecurityService, new SecurityService(store, api));
  services.set(
    ILanguageServersService,
    new LanguageServersService(api, () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ["intel-status"] }),
        queryClient.invalidateQueries({ queryKey: configQuery.queryKey }),
      ]),
    ),
  );
  services.set(
    ILiveService,
    new LiveService(
      store,
      {
        // Settings saved in another tab or another repo's nit (they're shared by every nit).
        settings: (e) => {
          themes.applySharedTheme(e.theme);
          preferences.applySharedPreferences(e.prefs);
        },
        // The file changed (an edit by hand, a problem in it): whatever lists it reads it again.
        config: () => void queryClient.invalidateQueries({ queryKey: configQuery.queryKey }),
        // git stopped on conflicts in the checkout, or was done with them.
        conflicts: () => void queryClient.invalidateQueries({ queryKey: conflictsQuery.queryKey }),
        hello: (e) => updates.handleHello(e.build),
        update: (e) => updates.handleUpdateFound(e),
        "update-progress": (e) => updates.handleProgress(e),
        "update-failed": (e) => updates.handleFailure(e.reason),
        notify: showInBrowser,
        github: (e) => gitHub.applyLiveUpdate(e.github),
        viewed: (e) => viewed.applyMarks(e.paths, e.viewed),
        "viewed-refused": (e) => viewed.sayRefused(e.reason),
        drafts: (e) => {
          agent.handleEvent(e); // first: it tells the new answers from those the page has
          drafts.addArrived(e.drafts);
        },
        plugin: (e) => plugins.handleEvent(e.run),
        security: (e) => security.handleEvent(e.scan),
        // A pass is the agent's; a job (and its streamed answer) is the job service's.
        job: (e) => jobs.handleEvent(e),
        delta: (e) => jobs.handleEvent(e),
        run: (e) => agent.handleEvent(e),
        text: (e) => agent.handleEvent(e),
        tool: (e) => agent.handleEvent(e),
        desk: (e) => agent.handleEvent(e),
      },
      browserLiveEnvironment(pageReview),
      {
        onMissed: () => {
          agent.catchUp();
          jobs.catchUp();
          security.catchUp().catch(noop);
        },
        onLost: () => connection.lost(),
        drafts,
      },
    ),
  );

  const hover = services.set(
    IHoverService,
    new HoverService((at, col) => queryClient.query(hoverQuery(getState().rev, at, col)).catch(() => null)),
  );
  services.set(
    ITokenLinkService,
    new TokenLinkService(
      hover,
      (at) => queryClient.query({ ...identifiersQuery(getState().rev, at), staleTime: "static" }).catch(() => []),
      (element, path, col) => !!packageOf(element, path, col),
    ),
  );
  const keybindings = services.set(
    IKeybindingService,
    new KeybindingService(
      // The settings file as Settings shows it, asked once for both.
      { configListing: () => queryClient.query(configQuery), setConfig: api.setConfig },
      actionRegistry,
    ),
  );
  // Your keys are read through a review's server; the Launchpad keeps the defaults.
  if (base) keybindings.loadBindings().catch(noop);
  // Plugins run on a review's server too.
  if (base) plugins.load().catch(noop);
  // Loading starts a scan: a page drawn ahead of a click waits until it's seen.
  if (base) onceShown(() => void security.load().catch(noop));
  return services;
}
