import { notifyManager, useQuery } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { ConfigSetting } from "~/shared/server/nit";
import { configQuery, queryClient } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService, useServices } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Switch } from "~/ui/Field";
import { Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import type { Def, Value } from "../../settings-defs";
import { Segmented, Stepper, TextField } from "./fields";
import { Row } from "./layout";

/** A setting drawn from its definition. */
export function Setting({ def, example, before }: { def: Def; example?: ReactNode; before?: ReactNode }) {
  const services = useServices();
  const value = useStore(def.get);
  // Changed and reset follow the file when the server lists it: changed is what the file says
  // (or the value just set here, before the file is read again), and reset takes the key out.
  const entry = useEntry(def.configKey);
  const notifications = useService(INotificationService);
  const reset = async () => {
    if (!entry || !def.configKey) return def.set(def.default, services);
    try {
      // Out of the file, so its default applies.
      await saveKey(def.configKey, null);
      // The default applies here through the definition, whatever kind it is: the server's push
      // carries preferences and the theme only, and a default it is sent isn't written to the file.
      def.set(def.default, services);
    } catch (e) {
      notifications.error(`Couldn't reset ${def.label}`, { why: reasonOf(e), again: () => void reset() });
    }
  };
  return (
    <Row
      label={def.label}
      doc={def.doc}
      more={def.more}
      example={example}
      action={def.action}
      configKey={def.configKey}
      error={entry?.error}
      find={def.find}
      changed={value !== def.default || !!entry?.changed}
      onReset={reset}
    >
      {before}
      <Control def={def} value={value} />
    </Row>
  );
}

function Control({ def, value }: { def: Def; value: Value }) {
  const services = useServices();
  const set = (v: Value) => def.set(v, services);
  const c = def.control;
  if (c.type === "segmented")
    return <Segmented label={def.label} value={String(value)} options={c.options} onChange={set} />;
  if (c.type === "select") {
    // A value written in the file by hand that the list doesn't offer is listed too, as it is.
    const options = c.options.some((o) => o.value === String(value))
      ? c.options
      : [...c.options, { value: String(value), label: def.say?.(value) ?? String(value) }];
    return <Select label={def.label} value={String(value)} options={options} onChange={set} />;
  }
  if (c.type === "switch") return <Switch label={def.label} on={value === true} onChange={set} />;
  if (c.type === "stepper") return <Stepper label={def.label} value={Number(value)} {...c} onChange={set} />;
  return (
    <TextField label={def.label} value={String(value)} placeholder={c.placeholder} onSave={set} width="w-[180px]" />
  );
}

/**
 * `~/.config/nit/config.toml` as the server lists it for Settings: the file, what is wrong in it,
 * and every setting by its key with its default, whether it is changed, and its own problem
 * (crates/nit-app/src/conf/page.rs `listing`).
 */
export function useConfig() {
  return useQuery(configQuery).data;
}

/** One setting's entry, by its key in the file. */
export function useEntry(key: string | undefined): ConfigSetting | undefined {
  const config = useConfig();
  return key ? config?.entries.find((e) => e.key === key) : undefined;
}

/** The file changed (a setting was saved, or reset): ask again. */
export const refreshConfig = () => void queryClient.invalidateQueries({ queryKey: configQuery.queryKey });

/** Writes a setting's key in the file, or takes it out (null), and shows it as the server then has it. */
async function saveKey(key: string, value: unknown) {
  const entry = await api.setConfig(key, value);
  queryClient.setQueryData(configQuery.queryKey, (c) =>
    c ? { ...c, entries: c.entries.map((e) => (e.key === key ? { ...e, ...entry } : e)) } : c,
  );
}

/** Queries tell their readers of a new value a moment after it is in: this is when they have been told. */
const readersAreTold = () => new Promise<void>((done) => notifyManager.schedule(done));

/**
 * A switch the server keeps: it moves at once, and stays moved while `save` runs; then it is where
 * the server has it (`on`), so a failure, said in a toast, puts it back.
 */
export function SavedSwitch({
  label,
  on,
  save,
  disabled,
}: {
  label: string;
  on: boolean;
  save: (on: boolean) => Promise<unknown>;
  disabled?: boolean;
}) {
  const saving = useWork();
  const notifications = useService(INotificationService);
  const set = (value: boolean) =>
    saving.start(
      () =>
        save(value)
          .catch((e) =>
            notifications.error(`Couldn't turn ${value ? "on" : "off"} “${label}”`, {
              why: reasonOf(e),
              again: () => set(value),
            }),
          )
          .then(readersAreTold),
      value ? "on" : "off",
    );
  const shown = saving.isWorking ? saving.of === "on" : on;
  return <Switch on={shown} onChange={set} label={label} {...(disabled !== undefined ? { disabled } : {})} />;
}

/** A config value that is on when it is `true`. */
const isTrue = (v: unknown) => v === true;

/** A switch for a setting of config.toml alone (no preference behind it). `on` reads the file's value. */
export function ConfigSwitch({
  configKey,
  label,
  doc,
  more,
  find,
  on = isTrue,
  after,
  disabled = false,
}: {
  configKey: string;
  label: string;
  doc: string;
  more?: string;
  find?: string;
  on?: (value: unknown) => boolean;
  /** What else changes with it, once it is saved. */
  after?: () => void;
  /** Shown, but not to be changed now (what it depends on is off). */
  disabled?: boolean;
}) {
  const entry = useEntry(configKey);
  if (!entry) return null;
  const save = async (value: boolean) => {
    await saveKey(configKey, value);
    after?.();
  };
  return (
    <Row label={label} doc={doc} more={more} configKey={configKey} find={find}>
      <SavedSwitch label={label} on={on(entry.value)} save={save} disabled={disabled} />
    </Row>
  );
}
