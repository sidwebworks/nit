import { afterSeeing, liveGitHub } from "~/modules/review/live";
import { reasonOf } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { GitHubState } from "~/shared/server/github";
import type { INotificationService } from "~/shared/services/notification-service";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import { readyGitHub, type State } from "~/shared/state/state";

/** The store's fields this service owns: the pull request and its comments new to you. */
export type GitHubSlice = Pick<State, "github" | "freshComments">;

/** The pull request and its threads on GitHub. */
export interface IGitHubService {
  /** Loads the pull request and its threads without blocking anything else. */
  loadPullRequest(fresh?: boolean): Promise<void>;
  /** Asks GitHub again now, for Try again: false when nit couldn't ask at all, which its caller says. */
  checkPullRequest(): Promise<boolean>;
  /**
   * The pull request's new state, pushed while the page is open: comments nobody here has seen
   * yet (not yours) are marked new until you look at their thread.
   */
  applyLiveUpdate(github: GitHubState): void;
  /** A thread was looked at: its comments are no longer new. */
  markThreadSeen(id: string): void;
  /** Resolve or reopen a thread: the screen changes at once, and changes back if GitHub refuses. */
  setThreadResolved(id: string, isResolved: boolean): Promise<void>;
}

export const IGitHubService = createServiceId<IGitHubService>("gitHubService");

/** What the service asks of nit's server. */
export type GitHubApi = Pick<typeof api, "github" | "resolveThread">;

export class GitHubService implements IGitHubService {
  /**
   * Counts loads, live pushes and resolves: a load answered after any of those since it was asked
   * is older than the screen, and is dropped.
   */
  private changeCount = 0;

  constructor(
    private readonly state: IStore<GitHubSlice>,
    private readonly api: GitHubApi,
    private readonly notifications: INotificationService,
  ) {}

  async loadPullRequest(fresh = false) {
    await this.load(fresh);
  }

  checkPullRequest() {
    return this.load(true);
  }

  /** Whether the server answered: one that can't be reached leaves the screen as it was, and local review keeps working. */
  private async load(fresh: boolean) {
    const loadNumber = ++this.changeCount;
    try {
      const github = await this.api.github(fresh);
      if (loadNumber === this.changeCount) this.state.set({ github });
      return true;
    } catch {
      return false;
    }
  }

  applyLiveUpdate(github: GitHubState) {
    this.changeCount++;
    this.state.set((s) => liveGitHub(s, github));
  }

  markThreadSeen(id: string) {
    const freshComments = afterSeeing(this.state.get(), id);
    if (freshComments) this.state.set({ freshComments });
  }

  async setThreadResolved(id: string, isResolved: boolean) {
    const showResolved = (to: boolean) =>
      this.state.set((s) => {
        const gh = readyGitHub(s);
        return gh
          ? { github: { ...gh, threads: gh.threads.map((t) => (t.id === id ? { ...t, resolved: to } : t)) } }
          : {};
      });
    this.changeCount++;
    showResolved(isResolved);
    try {
      await this.api.resolveThread(id, isResolved);
    } catch (error) {
      showResolved(!isResolved);
      this.notifications.error("GitHub didn't accept that", { why: reasonOf(error) });
    }
  }
}
