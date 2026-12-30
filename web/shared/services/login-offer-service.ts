import { noop } from "../lib/lifecycle";
import type { AboutNit } from "../server/nit";
import { createServiceId } from "../state/service";
import type { INotificationService, ToastLook } from "./notification-service";

/** Offers to start nit at login, once: the server keeps whether it was answered (`daemon/update.rs`). */
export interface ILoginOfferService {
  /** Offers it, if the server says to and this page hasn't. */
  offer(about?: AboutNit): Promise<void>;
}

export const ILoginOfferService = createServiceId<ILoginOfferService>("loginOfferService");

const TOAST_ID = "nit-login";

export class LoginOfferService implements ILoginOfferService {
  private hasOffered = false;

  constructor(
    private readonly notifications: INotificationService,
    private readonly api: {
      about(): Promise<AboutNit>;
      setLoginService(on: boolean): Promise<unknown>;
      declineLogin(): Promise<unknown>;
    },
  ) {}

  async offer(known?: AboutNit) {
    const about = known ?? (await this.api.about().catch(() => null));
    if (!about?.offerLogin || this.hasOffered) return;
    this.hasOffered = true;
    let isAnswered = false;
    this.notifications.toastManager.add({
      id: TOAST_ID,
      title: "Start nit when you log in?",
      timeout: 0,
      data: { kind: "question" } satisfies ToastLook,
      actionProps: {
        children: "Start at login",
        onClick: () => {
          isAnswered = true;
          this.notifications.toastManager.close(TOAST_ID);
          this.api.setLoginService(true).then(
            () => this.notifications.info("nit starts when you log in"),
            (e: Error) => this.notifications.error(e.message),
          );
        },
      },
      // Dismissed: not asked again. Settings has the switch.
      onClose: () => {
        if (!isAnswered) void this.api.declineLogin().catch(noop);
      },
    });
  }
}
