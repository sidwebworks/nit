import { settledWithin } from "~/shared/lib/async";
import { noop } from "~/shared/lib/lifecycle";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { IntelProvider } from "~/shared/server/nit";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useWork } from "~/ui/use-work";

/** How often an install under way is looked at. */
const LOOK_EVERY_MS = 1500;

/** What the server says now of every language server. */
export type ReadProviders = () => Promise<readonly IntelProvider[] | undefined>;

/** Installs a language server, and settles once it is there; fails with why it couldn't be. */
async function installed(id: string, read: ReadProviders, review?: string | null) {
  const look = async () => (await read())?.find((p) => p.id === id);
  await api.intelInstall(id, review);
  let now = await look();
  while (now?.state === "installing") {
    await settledWithin([new Promise(noop)], LOOK_EVERY_MS);
    now = await look();
  }
  if (now?.installFailed) throw new Error(now.installFailed);
}

/**
 * One language server's switch and its install, for Settings → Languages: the switch moves at once and the server's answer follows. A refusal puts the switch
 * back where the server has it. That, and an install that fails, are said in a toast, with Try
 * again, though its row may be gone by then. `read` asks the server again.
 *
 * `turnOn`: a server that installs is turned on for the repository too. `saysWhy`: whether the row
 * is there to say why an install failed, so that no toast has to.
 */
export function useServerSwitch(p: IntelProvider, read: ReadProviders, review?: string | null) {
  const notifications = useService(INotificationService);
  const switching = useWork();
  const installing = useWork();

  // `null` puts it back to its language's default, which is the server's to say.
  const flip = (on: boolean | null) =>
    switching.start(
      async () => {
        try {
          await api.intelSwitch(p.id, on, review);
          await read();
        } catch (e) {
          const what =
            on === null ? `put back the ${p.name} server's default` : `turn ${on ? "on" : "off"} the ${p.name} server`;
          notifications.error(`Couldn't ${what}`, { why: reasonOf(e), again: () => flip(on) });
        }
      },
      on === null ? "default" : on ? "on" : "off",
    );

  const install = ({ turnOn = false, saysWhy = () => false }: { turnOn?: boolean; saysWhy?: () => boolean } = {}) =>
    installing.start(async () => {
      const notInstalled = `Couldn't set up the ${p.name} server`;
      notifications.retractError(notInstalled);
      try {
        await installed(p.id, read, review);
      } catch (e) {
        const again = () => install({ turnOn, saysWhy });
        // A request nit refused leaves nothing on the row, so it is always said.
        const isOnRow = (await read())?.some((now) => now.id === p.id && now.installFailed);
        if (!isOnRow || !saysWhy()) notifications.error(notInstalled, { why: reasonOf(e), again });
        return;
      }
      if (turnOn) flip(true);
    });

  const isOn = switching.isWorking && switching.of !== "default" ? switching.of === "on" : p.enabled;
  return { isOn, flip, install, isSwitching: switching.isWorking };
}
