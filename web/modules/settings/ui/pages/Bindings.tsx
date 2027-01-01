import { useQuery } from "@tanstack/react-query";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import { commandsQuery, queryClient } from "~/shared/server/query";
import type { CommandSetting, CommandSettings, RepoFileState } from "~/shared/server/repo";
import { IKeybindingService } from "~/shared/services/keybinding-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { NavArrowRight } from "~/ui/icons";
import { Tooltip } from "~/ui/Tooltip";
import { useWork } from "~/ui/use-work";
import { Status, Unread } from "../controls/CheckAgain";
import { TextField } from "../controls/fields";
import { Card, Cmd, Page, Pending, Row, Section, useSettingsRepo } from "../controls/layout";
import { Problems } from "../controls/Problems";
import { RepoPicker } from "../controls/RepoPicker";

/** A command, saved to your config file when you leave the field or press Enter. */
function CommandRow({
  name,
  label,
  doc,
  action,
  setting,
  placeholder,
  editable,
}: {
  name: "checkout" | "editor";
  label: string;
  doc: string;
  /** The action that runs the command, whose key the row shows. */
  action?: string;
  setting: CommandSetting;
  placeholder: string;
  editable: boolean;
}) {
  const { review } = useSettingsRepo();
  // A command nit refuses: the field goes back to the saved one (a new field, so what was typed
  // goes with it), and the reason stays by the row until a save is tried again.
  const saving = useWork();
  const save = (text: string) =>
    saving.start(async () => {
      const saved = await api.saveCommands({ [name]: text || null }, review);
      queryClient.setQueryData(commandsQuery(review).queryKey, saved);
    }, text);
  const refused = saving.error ? { why: reasonOf(saving.error, "nit didn't answer."), text: saving.of ?? "" } : null;
  // A repo's file or an environment variable can win over yours here: say so, and which.
  const over = setting.effective && setting.effective.run !== (setting.yours ?? "") ? setting.effective : null;
  return (
    <Row
      label={label}
      doc={doc}
      action={action}
      configKey={`commands.${name}`}
      failed={
        refused
          ? {
              said: `${refused.text || "Empty"} wasn't saved: ${refused.why.replace(/\.?$/, ".")}`,
              retry: () => save(refused.text),
            }
          : undefined
      }
      find={`${name} command shell`}
      wide
    >
      <div className="flex min-w-0 items-center gap-2">
        {over ? (
          <Tooltip label={`This repository uses ${over.run} (${over.from})`} side="top">
            <button
              type="button"
              aria-label={`Overridden: this repository uses ${over.run} (${over.from})`}
              className="flex h-5 shrink-0 items-center gap-1.5 rounded-chip px-1.5 text-caption font-medium text-ink-2 ring ring-line"
            >
              <span aria-hidden className="size-1.5 rounded-full bg-orange" />
              repo
            </button>
          </Tooltip>
        ) : null}
        <TextField
          key={saving.failures}
          label={`${label} command`}
          value={setting.yours ?? ""}
          placeholder={placeholder}
          onSave={save}
          disabled={!editable}
          mono
        />
      </div>
    </Row>
  );
}

/** The repository's own file: where it is, whether its commands count, and what is wrong with it. */
function RepoFile({ file, tracked, problems }: RepoFileState) {
  return (
    <Row
      label="Repository file"
      doc={file ?? "nit.toml at the root, or .nit/config.toml."}
      find="repository file nit.toml .nit/config.toml commands"
      hint={problems.length ? <Problems of={problems} className="py-0.5" /> : undefined}
    >
      <Status
        tone={problems.length ? "bg-orange" : file ? "bg-green" : "bg-ink-3"}
        text={file ? (tracked ? "Committed" : "Only on this machine") : problems.length ? "Not read" : "None"}
      />
    </Row>
  );
}

export function Bindings() {
  const keybindings = useService(IKeybindingService);
  const { review } = useSettingsRepo();
  const q = useQuery(commandsQuery(review));
  const s: CommandSettings | undefined = q.data;
  return (
    <Page title="Bindings" about="Your keys, and the editor and checkout commands nit runs.">
      <Section>
        <Card>
          <Row label="Keyboard shortcuts" action="shortcuts" find="keys hotkeys bindings rebind keyboard">
            {/* The sheet is its own dialog and opens over Settings: Esc there comes back here. */}
            <Button tone="ghost" className="-mr-1.5 pr-1.5" onClick={() => keybindings.openShortcutsSheet(true)}>
              See and change
              <NavArrowRight width={14} height={14} className="text-ink-3" />
            </Button>
          </Row>
        </Card>
      </Section>
      <Section
        title="Your commands"
        action={<RepoPicker />}
        about={
          q.error ? (
            <span className="text-red">{q.error.message}</span>
          ) : !s ? undefined : s.editable ? (
            <>
              Saved to <Cmd>{s.file}</Cmd>
            </>
          ) : (
            <span className="text-orange">
              <Cmd>{s.file}</Cmd> has more than [commands] in it: edit it by hand
            </span>
          )
        }
      >
        {s ? (
          <Card>
            <CommandRow
              name="editor"
              label="Editor"
              action="open-in-editor"
              doc="Opens the file you're on, at your line."
              setting={s.editor}
              placeholder="zed {file}:{line}"
              editable={s.editable}
            />
            <CommandRow
              name="checkout"
              label="Checkout"
              doc="Checks out a pull request. $NIT_PR is its number."
              setting={s.checkout}
              placeholder="my-checkout $NIT_PR"
              editable={s.editable}
            />
            {s.repo ? <RepoFile {...s.repo} /> : null}
          </Card>
        ) : q.error ? (
          <Unread label="Config file" find="editor checkout" onCheck={() => void q.refetch()} />
        ) : (
          <Pending labels={["Editor", "Checkout"]} />
        )}
      </Section>
    </Page>
  );
}
