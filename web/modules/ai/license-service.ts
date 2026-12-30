import { type QueryClient, QueryObserver, useQuery } from "@tanstack/react-query";
import { Disposable, noop, toDisposable } from "~/shared/lib/lifecycle";
import { KeychainWaits, licenseQuery, type NotStarted, readLicense } from "~/shared/server/api";
import type { LicenseStatus } from "~/shared/server/nit";
import type { INotificationService } from "~/shared/services/notification-service";
import { atSettings } from "~/shared/sheets";
import { createServiceId, type IStore } from "~/shared/state/service";
import type { State } from "~/shared/state/state";

/** The Settings fields this service opens. */
export type LicenseSlice = Pick<State, "settingsOpen" | "settingsPage">;

const isCommunity = (license: LicenseStatus | undefined) => license?.edition.edition === "community";

/** Which edition this nit is, for a component; undefined until it is known. */
export const useLicense = () => useQuery(licenseQuery).data;
/** Whether AI features are locked: Community. Unknown counts as unlocked. */
export const useIsAiLocked = () => isCommunity(useLicense());
/** The same, for what is read outside React. */
export const isAiLockedIn = (queries: Pick<QueryClient, "getQueryData">) =>
  isCommunity(queries.getQueryData(licenseQuery.queryKey));

/** Puts in the licence a change or a check just gave. A read still on its way is older: it is dropped. */
export async function putLicense(queries: QueryClient, license: LicenseStatus) {
  await queries.cancelQueries({ queryKey: licenseQuery.queryKey });
  queries.setQueryData(licenseQuery.queryKey, license);
}

/** Which edition this nit is: Community or Pro. The server decides; the page only saves a trip to be told. */
export interface ILicenseService {
  /**
   * Asks the server again which edition this nit is: it just refused something as locked. Quiet
   * when it can't say. `check` also has nit ask Dodo about the key now (Settings' Check again),
   * and throws when it couldn't, for the press to say so.
   */
  loadLicense(check?: boolean): Promise<void>;
  /** Whether AI features are locked: Community. Unknown counts as unlocked. */
  readonly isAiLocked: boolean;
  /** Opens Settings at nit Pro. */
  openProSettings(): void;
}

export const ILicenseService = createServiceId<ILicenseService>("licenseService");

const KEYCHAIN_WAITING =
  "Your system is asking whether nit may read its keychain. Answer it to turn on nit Pro and your saved keys.";

/** How long until a licence the keychain holds back is asked for again. */
const ASK_AGAIN_MS = 2000;

export class LicenseService extends Disposable implements ILicenseService {
  constructor(
    private readonly state: IStore<LicenseSlice>,
    private readonly queryClient: QueryClient,
    /** Says why the edition isn't known yet. */
    say: (message: string) => void = noop,
  ) {
    super();
    // Read as the page loads, and again and again while the system's prompt is unanswered.
    const edition = new QueryObserver(queryClient, {
      ...licenseQuery,
      refetchInterval: ({ state }) => state.error instanceof KeychainWaits && ASK_AGAIN_MS,
    });
    let isHeld = false;
    this.register(
      toDisposable(
        edition.subscribe(({ error, isFetching }) => {
          // Asked again, it has no error until the answer: still the same prompt.
          if (isFetching) return;
          const wasHeld = isHeld;
          isHeld = error instanceof KeychainWaits;
          if (isHeld && !wasHeld) say(KEYCHAIN_WAITING);
        }),
      ),
    );
  }

  async loadLicense(check = false) {
    try {
      if (check) await putLicense(this.queryClient, await readLicense(true));
      else await this.queryClient.invalidateQueries({ queryKey: licenseQuery.queryKey });
    } catch (error) {
      // Held back: from here on it is asked for until the prompt is answered.
      if (error instanceof KeychainWaits) void this.loadLicense();
      throw error;
    }
  }

  get isAiLocked() {
    return isAiLockedIn(this.queryClient);
  }

  openProSettings() {
    this.state.set(atSettings("pro"));
  }
}

/**
 * An AI pass or job that didn't start. Locked (this nit is Community) says why, with a way to nit
 * Pro, rather than an error. With no answer it may have started all the same: it shows once the
 * live connection is back (`catchUp`).
 */
export function sayAiNotStarted(
  failure: NotStarted,
  fallback: string,
  notifications: INotificationService,
  license: Pick<ILicenseService, "loadLicense" | "openProSettings">,
) {
  switch (failure._tag) {
    case "Locked":
      void license.loadLicense();
      return notifications.notify(failure.message, { label: "nit Pro", run: () => license.openProSettings() });
    case "Refused":
      return notifications.error(failure.message);
    case "Unsure":
      return notifications.error(fallback, {
        why: "nit didn't answer. If it started, it shows here once nit is back.",
      });
  }
}
