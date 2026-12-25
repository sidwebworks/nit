import { useState } from "react";
import { api, type IntelProvider } from "./api";

/** A record without one key. */
const without = <T>(record: Record<string, T>, key: string) => {
  const rest = { ...record };
  delete rest[key];
  return rest;
};

/**
 * Turning a language server on or off, and installing one, for the outline's status and Settings →
 * Languages: the switch moves at once and the server's answer follows. A refusal puts the switch
 * back where the server has it, and `failed` says why for that server's row.
 */
export function useServerSwitch(refetch: () => Promise<unknown>, review?: string | null) {
  const [flipped, setFlipped] = useState<Record<string, boolean>>({});
  const [failed, setFailed] = useState<Record<string, string>>({});
  const flip = async (p: IntelProvider, on: boolean) => {
    if (p.id in flipped) return;
    setFlipped((f) => ({ ...f, [p.id]: on }));
    await api
      .intelSwitch(p.id, on, review)
      .then(async () => {
        setFailed((f) => without(f, p.id));
        await refetch();
      })
      .catch((e) =>
        setFailed((f) => ({ ...f, [p.id]: e instanceof Error ? e.message : "Couldn't switch the server." })),
      )
      .finally(() => setFlipped((f) => without(f, p.id)));
  };
  const install = (p: IntelProvider) =>
    api
      .intelInstall(p.id, review)
      .then(async () => {
        setFailed((f) => without(f, p.id));
        await refetch();
      })
      .catch((e) =>
        setFailed((f) => ({ ...f, [p.id]: e instanceof Error ? e.message : "Couldn't start the install." })),
      );
  return { flipped, failed, flip, install };
}
