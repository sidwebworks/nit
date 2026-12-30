import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useActor } from "@xstate/react";
import { createCallbackLogic, type EventObject, setup, types } from "xstate";
import { eachOf } from "~/shared/lib/async";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import { aboutQuery, launchpadQuery, setWaiting, waitingQuery } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { changes } from "./entries";

/** Reviews read at the same time: each reads a diff and what uses the code it changes. */
const AT_ONCE = 4;
/**
 * Everything on the Launchpad, read anew: each of `reviews` from its folder, the pull requests from
 * GitHub (past the answer nit keeps) and nit's own version. A row changes as soon as its review is
 * read. `says` is what to show beside the button: how far it is, then what came of it.
 */
export function useRefresh(reviews: string[]) {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const notifications = useService(INotificationService);
  const [at, send] = useActor(refreshMachine);

  const now = () => ({
    reviews: queryClient.getQueryData(launchpadQuery.queryKey)?.reviews ?? [],
    waiting: queryClient.getQueryData(waitingQuery.queryKey),
  });

  /** The pull requests waiting for you. False when a host didn't answer, which the page says itself. */
  const askGitHub = async () => {
    await queryClient.cancelQueries({ queryKey: waitingQuery.queryKey });
    const found = await api.waiting(true);
    await setWaiting(found);
    for (const { host, why } of found.failed) notifications.error(`${host} didn't answer: ${why}`);
    const [out] = found.signedOut;
    if (out)
      notifications.notify(`Not signed in to ${out}`, {
        label: "Sign in",
        run: () => void navigate({ to: "/settings", search: { page: "plugins/github" } }),
      });
    return !found.failed?.length;
  };

  /** Each review from its folder. False when one couldn't be read. */
  const readReviews = async (onRead: (count: number) => void) => {
    const failed: unknown[] = [];
    let read = 0;
    await eachOf(reviews, AT_ONCE, async (id) => {
      await api.readReview(id).catch((err) => failed.push(err));
      read += 1;
      onRead(read);
      await queryClient.refetchQueries({ queryKey: launchpadQuery.queryKey });
    });
    if (failed.length)
      notifications.error(failed.length === 1 ? "A review wasn't read" : `${failed.length} reviews weren't read`, {
        why: reasonOf(failed[0]),
      });
    return !failed.length;
  };

  /** What came of it: how much changed, or that nothing did; null when something failed, which has been said. */
  const readAll: ReadAll = async (onRead) => {
    const before = now();
    try {
      const [asked, read] = await Promise.all([
        askGitHub(),
        readReviews(onRead),
        queryClient.refetchQueries({ queryKey: launchpadQuery.queryKey }),
        queryClient.refetchQueries({ queryKey: aboutQuery.queryKey }),
      ]);
      const count = changes(before, now());
      return count ? `${count} changed` : asked && read ? "Up to date" : null;
    } catch (err) {
      notifications.error(reasonOf(err));
      return null;
    }
  };

  const { read, of, outcome } = at.context;
  const isRefreshing = at.matches("refreshing");
  return {
    refresh: () => send({ type: "REFRESH", of: reviews.length, readAll }),
    isRefreshing,
    says: isRefreshing
      ? of
        ? `Reading ${Math.min(read + 1, of)} of ${of}`
        : null
      : at.matches("said")
        ? outcome
        : null,
  };
}

/** Reads everything, saying each review read; resolves to what came of it, or null when that was said elsewhere. */
export type ReadAll = (onRead: (count: number) => void) => Promise<string | null>;

/** How long the outcome stays beside the button. */
const SAID_MS = 4000;

type Said = { type: "READ"; count: number } | { type: "DONE"; outcome: string | null };

const readAll = createCallbackLogic<EventObject, { readAll: ReadAll }, Said>(({ sendBack, input }) => {
  void input
    .readAll((count) => sendBack({ type: "READ", count }))
    .then(
      (outcome) => sendBack({ type: "DONE", outcome }),
      () => sendBack({ type: "DONE", outcome: null }),
    );
});

const begun = ({ of, readAll }: { of: number; readAll: ReadAll }) => ({
  input: { readAll },
  context: { read: 0, of, outcome: null },
});

/** Refresh on the Launchpad: how far it is, then what came of it for a moment. One at a time. */
export const refreshMachine = setup({
  schemas: {
    context: types<{ read: number; of: number; outcome: string | null }>(),
    events: {
      REFRESH: types<{ of: number; readAll: ReadAll }>(),
      READ: types<{ count: number }>(),
      DONE: types<{ outcome: string | null }>(),
    },
  },
  states: { idle: {}, refreshing: { schemas: { input: types<{ readAll: ReadAll }>() } }, said: {} },
  actors: { readAll },
  delays: { said: SAID_MS },
}).createMachine({
  context: { read: 0, of: 0, outcome: null },
  initial: "idle",
  states: {
    idle: { on: { REFRESH: ({ event }) => ({ target: "refreshing", ...begun(event) }) } },
    refreshing: {
      invoke: { src: "readAll", input: ({ input }) => input },
      on: {
        READ: ({ event }) => ({ context: { read: event.count } }),
        DONE: ({ event }) =>
          event.outcome === null ? { target: "idle" } : { target: "said", context: { outcome: event.outcome } },
      },
    },
    said: {
      on: { REFRESH: ({ event }) => ({ target: "refreshing", ...begun(event) }) },
      after: { said: { target: "idle" } },
    },
  },
});
