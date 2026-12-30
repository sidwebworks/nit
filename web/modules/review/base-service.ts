import { createActor, waitFor } from "xstate";
import type { IDraftsService } from "~/modules/comments/drafts-service";
import type { IReviewPostService } from "~/modules/pull-request/review-post-service";
import { Emitter, type Event } from "~/shared/lib/event";
import { Disposable } from "~/shared/lib/lifecycle";
import { workMachine } from "~/shared/lib/work";
import { reasonOf } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { INotificationService } from "~/shared/services/notification-service";
import { createServiceId, type IStore } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import { keyLabel } from "~/ui/keys";

/** What the review is compared with. */
export interface IBaseService {
  /**
   * Opens the review compared with `base` (a branch or a commit) in place of this one. What you
   * were writing is saved first and goes with it; one that can't be saved keeps you here.
   */
  changeBase(base: string): Promise<void>;
  /**
   * The base being changed to, from the pick until the other review opens (the page leaves);
   * null when none is, or once one couldn't be. A second pick meanwhile is ignored.
   */
  readonly changingTo: string | null;
  readonly onDidChangeChanging: Event<void>;
}

export const IBaseService = createServiceId<IBaseService>("baseService");

/** What the service asks of nit's server. */
export type BaseApi = Pick<typeof api, "changeBase">;

export class BaseService extends Disposable implements IBaseService {
  /** The change under way, one at a time. Done, it stands until the page leaves: what was picked stays said meanwhile. */
  private readonly change = createActor(workMachine, { input: undefined }).start();
  private readonly didChangeChanging = new Emitter<void>();
  readonly onDidChangeChanging = this.didChangeChanging.event;

  constructor(
    private readonly state: IStore<Pick<State, "suggesting" | "data">>,
    private readonly api: BaseApi,
    private readonly drafts: Pick<IDraftsService, "finishEditing" | "readyToPost">,
    private readonly reviewPost: Pick<IReviewPostService, "moveSummary">,
    private readonly notifications: INotificationService,
    /** Goes to the review `id`, leaving this page. */
    private readonly openReview: (id: string) => void,
  ) {
    super();
    this.register(this.didChangeChanging);
    let { changingTo } = this;
    this.change.subscribe(() => {
      if (changingTo === this.changingTo) return;
      changingTo = this.changingTo;
      this.didChangeChanging.fire();
    });
  }

  override dispose() {
    this.change.stop();
    super.dispose();
  }

  get changingTo() {
    const now = this.change.getSnapshot();
    return now.matches("working") || now.matches("done") ? now.context.of : null;
  }

  async changeBase(base: string) {
    const s = this.state.get();
    if (this.changingTo !== null || base === s.data?.base) return;
    if (s.suggesting)
      return this.notifications.info(`Finish the suggestion first: ${keyLabel("Mod+Enter")} keeps it, Esc drops it.`);
    this.change.send({ type: "START", of: base, work: () => this.changeTo(base) });
    await waitFor(this.change, (now) => !now.matches("working"));
  }

  private async changeTo(base: string) {
    try {
      this.drafts.finishEditing();
      await this.drafts.readyToPost().catch(() => {
        throw new Error("nit couldn't save your comments, so the base stays. Is nit still running?");
      });
      const { id } = await this.api.changeBase(base);
      this.reviewPost.moveSummary(id);
      this.openReview(id);
    } catch (e) {
      this.notifications.error("Couldn't change the base", { why: reasonOf(e) });
      throw e;
    }
  }
}
