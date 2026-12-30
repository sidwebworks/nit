import { Dialog } from "@base-ui/react/dialog";
import { useQuery } from "@tanstack/react-query";
import { useActor } from "@xstate/react";
import { useEffect } from "react";
import { setup, types } from "xstate";
import { noop } from "~/shared/lib/lifecycle";
import { claudeAuthQuery } from "~/shared/server/query";
import { IClipboardService, INotificationService } from "~/shared/services/notification-service";
import { atSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { Copy } from "~/ui/icons";
import { Waiting } from "~/ui/marks";

/** Says Claude needs signing in; `retry` runs again once it is. */
export function SignInDialog() {
  const open = useStore((s) => s.signIn);
  if (!open) return null;
  return <SignIn retry={open.retry} />;
}

/**
 * What the dialog does with Claude Code's sign-in status, each time it is read: waits for it,
 * and reruns the job once a sign-in is seen to happen. One that reads as signed in without having
 * been signed out is the login that expired: rerunning on it would fail the same way, and open
 * this again, for ever. So that is said, and the rerun is left to you.
 */
export const signInMachine = setup({
  schemas: { events: { SEEN: types<{ isSignedIn: boolean }>() } },
  actions: { carryOn: noop },
}).createMachine({
  initial: "reading",
  states: {
    reading: { on: { SEEN: ({ event }) => (event.isSignedIn ? { target: "expired" } : { target: "waiting" }) } },
    waiting: {
      on: {
        SEEN: ({ event }) => {
          if (event.isSignedIn) return { target: "back" };
          return undefined;
        },
      },
    },
    expired: {
      on: {
        SEEN: ({ event }) => {
          if (!event.isSignedIn) return { target: "waiting" };
          return undefined;
        },
      },
    },
    back: { type: "final", entry: ({ actions }, enq) => enq(actions.carryOn) },
  },
});

/**
 * Claude Code's login expired (or never happened). nit doesn't sign you in itself: you sign in to
 * Claude Code the usual way, and this notices when you have and carries on. Or use an API key.
 */
function SignIn({ retry }: { retry: (() => void) | null }) {
  const clipboard = useService(IClipboardService);
  const notifications = useService(INotificationService);
  // Watch for the login to land; a terminal sign-in takes a minute, so every two seconds is plenty.
  const auth = useQuery({ ...claudeAuthQuery, refetchInterval: 2000 });
  const loggedIn = auth.isFetchedAfterMount ? auth.data?.loggedIn : undefined;
  const [now, send] = useActor(
    signInMachine.provide({
      actions: {
        carryOn: () => {
          setState({ signIn: null });
          notifications.notify("Signed in to Claude");
          retry?.();
        },
      },
    }),
  );
  useEffect(() => {
    if (loggedIn !== undefined) send({ type: "SEEN", isSignedIn: loggedIn });
  }, [loggedIn, send]);
  const isExpired = now.matches("expired");

  const close = () => setState({ signIn: null });
  const tryAgain = () => {
    close();
    retry?.();
  };
  const useKey = () => setState({ signIn: null, ...atSettings("ai") });

  return (
    <Dialog.Root open onOpenChange={(o) => !o && close()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="veil fixed inset-0 z-50" />
        <Dialog.Popup
          data-modal
          className="fixed top-[22vh] inset-x-0 mx-auto z-50 w-[min(440px,calc(100vw-32px))] rounded-window bg-overlay p-5 shadow-modal outline-none pop"
        >
          <Dialog.Title className="text-title font-medium text-ink">Claude needs signing in</Dialog.Title>
          <Dialog.Description className="mt-1.5 text-body text-ink-2">
            nit runs Claude with Claude Code's login, and it has expired. Sign in to Claude Code
            {retry ? " and nit picks up where you left off." : "."}
          </Dialog.Description>

          <ol className="mt-3 space-y-1 border-y border-line py-2 text-body text-ink-2">
            <li className="flex items-center gap-2">
              <span className="w-4 shrink-0 text-ink-3 tabular-nums">1</span>
              In a terminal, run
              <code className="rounded-chip bg-field px-1.5 py-0.5 font-mono text-caption text-ink inset-ring inset-ring-line">
                claude
              </code>
              <IconButton label="Copy the command" onClick={() => clipboard.copy("claude", "the command")}>
                <Copy />
              </IconButton>
            </li>
            <li className="flex items-center gap-2">
              <span className="w-4 shrink-0 text-ink-3 tabular-nums">2</span>
              Type
              <code className="rounded-chip bg-field px-1.5 py-0.5 font-mono text-caption text-ink inset-ring inset-ring-line">
                /login
              </code>
              and finish in your browser.
            </li>
          </ol>

          {isExpired ? (
            <p className="mt-3 text-caption text-ink-3">
              Claude Code says it's signed in, but Claude turned its login down. Sign in again, then try again.
            </p>
          ) : (
            <Waiting className="mt-3 text-caption">Waiting for Claude Code's login</Waiting>
          )}

          <div className="mt-5 flex items-center gap-2">
            <Button tone="ghost" onClick={useKey}>
              Use an API key instead
            </Button>
            <Button tone="secondary" className="ml-auto" onClick={close}>
              Not now
            </Button>
            {isExpired && retry ? (
              <Button tone="primary" onClick={tryAgain}>
                Try again
              </Button>
            ) : null}
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
