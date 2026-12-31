import { useActor } from "@xstate/react";
import { type ReactNode, useState } from "react";
import { createAsyncLogic } from "xstate";
import { stateOf } from "~/modules/symbols/ui/IntelStatus";
import { type ReadProviders, useServerSwitch } from "~/modules/symbols/ui/server-controls";
import { reasonOf } from "~/shared/server/answers";
import type { IntelProvider, Language, Linter, YourServer } from "~/shared/server/nit";
import { useService } from "~/shared/state/service";
import { Button, IconButton } from "~/ui/Button";
import { Switch } from "~/ui/Field";
import { Check, EditPencil, Plus, Trash, Undo, Xmark } from "~/ui/icons";
import { SidePanel, SidePanelBody } from "~/ui/SidePanel";
import { useConfirm, useWork } from "~/ui/use-work";
import { languageDrawerMachine, type Purpose, type Save } from "../language-drawer-machine";
import {
  choicesOf,
  commandLine,
  formOf,
  ILanguageServersService,
  linterChoicesOf,
  newForm,
  type ServerChoice,
} from "../language-servers-service";
import { Unread } from "./controls/CheckAgain";
import { Card, Pending, Row, Section, useRepoName, useSettingsRepo } from "./controls/layout";
import { AddTile } from "./controls/tiles";
import {
  chosenName,
  EverywhereSwitch,
  healthOf,
  LanguageMark,
  nameOf,
  openLanguage,
  ServerControls,
  ServerTile,
  ServerUnder,
  useLanguageServers,
  useServer,
} from "./LanguageServers";
import { ServerForm } from "./ServerForm";

/**
 * One language, in a drawer over Settings → Languages: the server that answers for it
 * (nit's choice, another nit knows, or one of yours), where it starts, and your servers that lint
 * its files beside it. What you choose is yours, in config.toml: a server starts in every
 * repository or only where one turns it on, and each repository can turn it on or off over that.
 * A language with no server says what nit reads of it, and adds one.
 */
export function LanguageDrawer({ id }: { id: string | null }) {
  const { review } = useSettingsRepo();
  const { q } = useLanguageServers(review);
  // The language stays drawn while the drawer leaves.
  const [shown, setShown] = useState(id);
  if (id !== null && id !== shown) setShown(id);
  const language = shown ? q.data?.languages.find((l) => l.id === shown) : undefined;
  const about = language
    ? `Files: ${Object.keys(language.files)
        .map((f) => `.${f}`)
        .join(" ")}`
    : undefined;
  return (
    <SidePanel
      open={id !== null}
      onOpenChange={(isOpen) => !isOpen && openLanguage(null)}
      title={language ? nameOf(language) : (shown ?? "")}
      {...(about !== undefined ? { about } : {})}
      width="w-[560px]"
    >
      <SidePanelBody className="px-5 pt-1 pb-6">
        <div data-look="roomy" className="@container/settings">
          {shown ? <LanguageBody key={shown} id={shown} /> : null}
        </div>
      </SidePanelBody>
    </SidePanel>
  );
}

function LanguageBody({ id }: { id: string }) {
  const { review } = useSettingsRepo();
  const { q, read } = useLanguageServers(review);
  const service = useService(ILanguageServersService);
  const [machine] = useState(() =>
    languageDrawerMachine.provide({
      actors: {
        save: createAsyncLogic<unknown, Save>({ run: ({ input }) => service.save(input.saving, input.review) }),
      },
    }),
  );
  const [now, send] = useActor(machine);
  const language = q.data?.languages.find((l) => l.id === id);
  const yours = q.data?.yours ?? [];

  if (q.isError)
    return (
      <Section>
        <Unread label="Languages" find="lsp language server" onCheck={() => void q.refetch()} />
      </Section>
    );
  if (!q.data)
    return (
      <Section>
        <Pending labels={["Server", "Linters"]} />
      </Section>
    );
  if (!language)
    return (
      <Section>
        <p data-row className="py-2 text-body text-ink-2">
          nit has no language “{id}” now: it may have come from a config.toml that changed.
        </p>
      </Section>
    );

  if (language.kind === "no-server") return <NoServer language={language} review={review} />;

  const { purpose, was, error } = now.context;
  if (now.matches("writing") || now.matches("saving")) {
    const editing = was ? yours.find((s) => s.id === was) : undefined;
    return (
      <ServerForm
        language={was ? null : language}
        initial={editing ? formOf(editing) : newForm(language)}
        was={was}
        purpose={purpose}
        error={error}
        isSaving={now.matches("saving")}
        review={review}
        onSave={(saving) => send({ type: "SAVE", saving, review })}
        onCancel={() => send({ type: "CANCEL" })}
      />
    );
  }

  const add = (purpose: Purpose) => send({ type: "ADD", purpose });
  const edit = (id: string, purpose: Purpose) => send({ type: "EDIT", id, purpose });
  return (
    <>
      <ServerSection language={language} yours={yours} review={review} read={read} onAdd={add} onEdit={edit} />
      <StartsSection language={language} review={review} read={read} />
      {language.nitsChoice !== null ? (
        <LintersSection
          language={language}
          yours={yours}
          review={review}
          read={read}
          isPicking={now.matches("picking")}
          onPick={() => send({ type: "PICK_LINTER" })}
          onCancel={() => send({ type: "CANCEL" })}
          onAdd={add}
          onEdit={edit}
        />
      ) : null}
    </>
  );
}

/**
 * Where the language's server starts: in every repository (nit's languages only), and this
 * repository's own choice over that. A server with a caution never starts on its own, so a switch
 * for every repository would do nothing: it is there only to turn off one config.toml has on.
 */
function StartsSection({ language, review, read }: { language: Language; review: string | null; read: ReadProviders }) {
  const server = language.answering;
  const caution = server?.caution ?? null;
  const hasDefault = language.kind === "nit" && (caution === null || language.starts.everywhere);
  return (
    <Section
      title="Where it starts"
      about={
        caution === null
          ? "nit starts it when a question needs it"
          : "It may run the branch's own code, so you turn it on in each repository"
      }
    >
      <Card>
        {hasDefault ? (
          <Row
            label="Every repository"
            doc={
              caution === null
                ? "Starts in each one that doesn't turn it off."
                : "Does nothing for this server: each repository turns it on itself."
            }
          >
            <EverywhereSwitch language={language} caution={caution} />
          </Row>
        ) : null}
        {review && server ? (
          <HereRow language={language} server={server} review={review} read={read} hasDefault={hasDefault} />
        ) : null}
      </Card>
    </Section>
  );
}

/**
 * This repository's switch for the server. Until it is flipped it follows every repository's;
 * flipped, it is this repository's own, and the row's reset has it follow again.
 */
function HereRow({
  language,
  server,
  review,
  read,
  hasDefault,
}: {
  language: Language;
  server: IntelProvider;
  review: string;
  read: ReadProviders;
  /** Every repository has a switch above it, so there is something to follow. */
  hasDefault: boolean;
}) {
  const { isOn, flip } = useServerSwitch(server, read, review);
  const { here, held } = language.starts;
  const followed = held ? `${held} Turn it on to start it here.` : "Same as every repository.";
  const own = `${here ? "On" : "Off"} here, whatever every repository is set to.`;
  return (
    <Row
      label={useRepoName()}
      doc={server.caution ?? (here === null ? followed : own)}
      changed={hasDefault && here !== null}
      onReset={() => flip(null)}
    >
      <Switch on={isOn} onChange={flip} label={`${nameOf(language)} server in this repository`} />
    </Row>
  );
}

/**
 * A language no server serves: what nit reads of it on its own, and a server of yours added for
 * it. Saved, the server is a language of its own, and the drawer opens on it.
 */
function NoServer({ language, review }: { language: Language; review: string | null }) {
  const service = useService(ILanguageServersService);
  const saving = useWork();
  const [isAdding, setAdding] = useState(false);
  if (isAdding)
    return (
      <ServerForm
        language={null}
        initial={newForm(language)}
        was={null}
        purpose="server"
        error={saving.error ? reasonOf(saving.error) : null}
        isSaving={saving.isWorking}
        review={review}
        onSave={(s) => saving.start(() => service.save(s, review).then(() => openLanguage(s.entry.id)))}
        onCancel={() => setAdding(false)}
      />
    );
  const yes = (on: boolean) =>
    on ? (
      <span className="flex items-center gap-1 text-caption text-ink-2">
        <Check aria-hidden width={14} height={14} />
        Yes
      </span>
    ) : (
      <span className="text-caption text-ink-3">No</span>
    );
  return (
    <>
      <Section title="What nit reads" about="With no server">
        <Row
          label="Outline, definitions and references"
          doc={language.reads.definitions ? "From nit's own reading of its files." : "Search finds its names as text."}
        >
          {yes(language.reads.definitions)}
        </Row>
        <Row label="Syntax diff" doc="Changes compared by the code's structure, beside the line diff.">
          {yes(language.reads.syntaxDiff)}
        </Row>
        <Row label="Types on hover, implementations and callers" doc="These need a language server.">
          {yes(false)}
        </Row>
      </Section>
      <Section title="Server" about="nit knows none for it">
        <div data-row className="flex flex-col">
          <AddTile label="Add a server" hint="One you run, from its command" onClick={() => setAdding(true)} />
        </div>
      </Section>
    </>
  );
}

/** The server that answers for the language, and the choice of it. */
function ServerSection({
  language,
  yours,
  review,
  read,
  onAdd,
  onEdit,
}: {
  language: Language;
  yours: YourServer[];
  review: string | null;
  read: ReadProviders;
  onAdd: (purpose: Purpose) => void;
  onEdit: (id: string, purpose: Purpose) => void;
}) {
  const service = useService(ILanguageServersService);
  const choosing = useWork();
  const choose = (server: string | null) =>
    choosing.start(() => service.choose(language.id, server, review), server ?? "");
  const shown = choosing.isWorking ? choosing.of || null : language.chosen;
  const reset =
    language.chosen && language.nitsChoice !== null ? (
      <Button size="sm" tone="ghost" onClick={() => choose(null)}>
        <Undo width={14} height={14} />
        Back to nit's choice
      </Button>
    ) : null;
  const server = language.answering;
  return (
    <Section title="Server" about="Answers definitions, hover and callers" action={reset}>
      {server ? (
        <AnsweringTile language={language} yours={yours} server={server} read={read} review={review} />
      ) : language.problem ? (
        <div
          data-row
          role="alert"
          className="flex items-center gap-3 rounded-card bg-red-tint px-3 py-2.5 text-caption text-pretty text-red-ink"
        >
          <p className="flex-1">{language.problem} Until it runs, nit's own reading answers.</p>
          {reset}
        </div>
      ) : null}
      {language.nitsChoice === null ? null : (
        <fieldset className="mt-4 min-w-0">
          <legend className="mb-2 text-caption font-medium text-ink-2">Answers with</legend>
          <div className="flex flex-col gap-1.5">
            {choicesOf(language, yours).map((c) => (
              <ChoiceCard
                key={c.id ?? ""}
                choice={c}
                language={language.id}
                isChosen={c.id === shown}
                isBusy={choosing.isWorking}
                review={review}
                onChoose={() => choose(c.id)}
                onEdit={() => c.yours && onEdit(c.yours.id, "server")}
              />
            ))}
            <AddTile label="Add your own…" hint="A server you run, from its command" onClick={() => onAdd("server")} />
          </div>
          {choosing.error ? (
            <p role="alert" className="mt-1.5 text-caption text-pretty text-red-ink">
              {reasonOf(choosing.error)}
            </p>
          ) : null}
        </fieldset>
      )}
    </Section>
  );
}

/** The server answering for the language now: how it is doing, and its install. Where it starts turns it on or off. */
function AnsweringTile({
  language,
  yours,
  server,
  read,
  review,
}: {
  language: Language;
  yours: YourServer[];
  server: IntelProvider;
  read: ReadProviders;
  review: string | null;
}) {
  const s = useServer(server, read, review);
  return (
    <ServerTile
      mark={<LanguageMark id={language.id} size="lg" />}
      title={
        <span className="truncate text-body font-medium text-ink">{chosenName(language, yours) ?? server.name}</span>
      }
      {...healthOf(server)}
      state={stateOf(server)}
      detail={server.program ? [server.program, server.version].filter(Boolean).join(" ") : null}
      controls={<ServerControls s={s} toggle={false} />}
    >
      <ServerUnder s={s} />
    </ServerTile>
  );
}

/**
 * One server the language can have, as a card you pick: its name and what it is, a ring that fills
 * on the one chosen, and Edit and Remove for yours. The whole card is its label.
 */
function ChoiceCard({
  choice: c,
  language,
  isChosen,
  isBusy,
  review,
  onChoose,
  onEdit,
}: {
  choice: ServerChoice;
  language: string;
  isChosen: boolean;
  isBusy: boolean;
  review: string | null;
  onChoose: () => void;
  onEdit: () => void;
}) {
  const about = `${language}-${c.id ?? "nit"}-about`;
  return (
    <div
      data-row
      className="flex min-h-14 items-center gap-2 rounded-card bg-surface pr-2 inset-ring inset-ring-line-soft transition duration-150 ease-out hover:inset-ring-line has-checked:bg-accent-tint has-checked:inset-ring-accent-solid has-focus-visible:shadow-focus-field"
    >
      <label className="group flex min-w-0 flex-1 cursor-pointer items-center gap-3 self-stretch py-2.5 pl-3 has-disabled:cursor-default">
        <input
          type="radio"
          name={`${language}-server`}
          aria-label={c.name}
          aria-describedby={about}
          checked={isChosen}
          disabled={isBusy}
          onChange={onChoose}
          className="peer sr-only"
        />
        <span className="flex size-4 shrink-0 items-center justify-center rounded-full bg-surface ring ring-line-strong transition-colors duration-150 group-has-checked:bg-accent-solid group-has-checked:ring-accent-solid">
          <span className="size-1.5 scale-50 rounded-full bg-on-accent opacity-0 transition duration-150 ease-out group-has-checked:scale-100 group-has-checked:opacity-100" />
        </span>
        <span className="flex min-w-0 flex-col">
          <span className="flex items-center gap-2">
            <span className="truncate text-body font-medium text-ink">{c.name}</span>
            {c.yours ? (
              <span className="shrink-0 rounded-chip bg-inset px-1.5 text-micro leading-5 text-ink-2">Yours</span>
            ) : null}
          </span>
          <span id={about} className={`text-caption text-pretty ${c.problem ? "text-red-ink" : "text-ink-3"}`}>
            {c.problem ?? c.about}
          </span>
        </span>
      </label>
      {c.yours ? <YoursActions server={c.yours} review={review} onEdit={onEdit} /> : null}
    </div>
  );
}

/** Edit and Remove, for a server of yours. Remove asks first: it takes it out of config.toml. */
function YoursActions({ server, review, onEdit }: { server: YourServer; review: string | null; onEdit: () => void }) {
  const service = useService(ILanguageServersService);
  const removing = useConfirm({ isBrief: true });
  const [error, setError] = useState<string | null>(null);
  return (
    <span className="flex shrink-0 items-center gap-1">
      {error ? <span className="max-w-60 truncate text-caption text-red-ink">{error}</span> : null}
      <IconButton label={`Edit ${server.name}`} side="top" onClick={onEdit}>
        <EditPencil width={16} height={16} />
      </IconButton>
      <Button
        size="sm"
        tone={removing.isAsking ? "secondary" : "ghost"}
        className={removing.isAsking ? "text-red-ink" : ""}
        onClick={() =>
          removing.press(async () => {
            setError(null);
            await service.remove(server.id, review).catch((e) => setError(reasonOf(e)));
          })
        }
        onBlur={removing.leave}
      >
        <Trash width={14} height={14} />
        {removing.isAsking ? `Remove ${server.name}?` : "Remove"}
      </Button>
    </span>
  );
}

/** Your servers that check the language's files beside its server. */
function LintersSection({
  language,
  yours,
  review,
  read,
  isPicking,
  onPick,
  onCancel,
  onAdd,
  onEdit,
}: {
  language: Language;
  yours: YourServer[];
  review: string | null;
  read: ReadProviders;
  isPicking: boolean;
  onPick: () => void;
  onCancel: () => void;
  onAdd: (purpose: Purpose) => void;
  onEdit: (id: string, purpose: Purpose) => void;
}) {
  return (
    <Section title="Linters" about="Their problems show beside the server's">
      <div className="flex flex-col gap-1.5">
        {language.linters.map((l) => (
          <LinterLine
            key={l.id}
            linter={l}
            server={yours.find((s) => s.id === l.id) ?? null}
            language={language}
            review={review}
            read={read}
            onEdit={() => onEdit(l.id, "linter")}
          />
        ))}
        {isPicking ? null : (
          <span data-row className="contents">
            <AddTile label="Add a linter" hint="One of your servers, like oxc" onClick={onPick} />
          </span>
        )}
      </div>
      {isPicking ? (
        <LinterPicker language={language} yours={yours} review={review} onCancel={onCancel} onAdd={onAdd} />
      ) : null}
    </Section>
  );
}

/** One linter: its state and switch, Edit, and Remove from this language (it stays yours). */
function LinterLine({
  linter,
  server,
  language,
  review,
  read,
  onEdit,
}: {
  linter: Linter;
  server: YourServer | null;
  language: Language;
  review: string | null;
  read: ReadProviders;
  onEdit: () => void;
}) {
  const service = useService(ILanguageServersService);
  const removing = useWork();
  const name = server?.name ?? linter.id;
  const actions = (
    <>
      <IconButton label={`Edit ${name}`} side="top" onClick={onEdit}>
        <EditPencil width={16} height={16} />
      </IconButton>
      <IconButton
        label={`Remove ${name} from ${nameOf(language)}`}
        side="top"
        loading={removing.isSlow}
        onClick={() => removing.start(() => service.lint(language.id, linter.id, false, review))}
      >
        <Xmark width={16} height={16} />
      </IconButton>
    </>
  );
  const title = <span className="truncate text-body font-medium text-ink">{name}</span>;
  const detail = server ? commandLine(server.command) : null;
  const failed = removing.error ? <span className="text-red-ink">{reasonOf(removing.error)}</span> : null;
  if (linter.server) return <LinterTile {...{ server: linter.server, title, detail, actions, failed, read, review }} />;
  return (
    <ServerTile
      mark={<LanguageMark id="" size="sm" />}
      title={title}
      health={linter.problem ? "bad" : "idle"}
      says={linter.problem ? "Can't start" : "Not running"}
      detail={detail}
      controls={actions}
      note={failed ?? (linter.problem ? <span className="text-red-ink">{linter.problem}</span> : null)}
    />
  );
}

function LinterTile({
  server,
  title,
  detail,
  actions,
  failed,
  read,
  review,
}: {
  server: IntelProvider;
  title: ReactNode;
  detail: string | null;
  actions: ReactNode;
  failed: ReactNode;
  read: ReadProviders;
  review: string | null;
}) {
  const s = useServer(server, read, review);
  return (
    <ServerTile
      mark={<LanguageMark id="" size="sm" />}
      title={title}
      {...healthOf(server)}
      state={stateOf(server)}
      detail={detail}
      controls={
        <>
          <ServerControls s={s} />
          {actions}
        </>
      }
      note={failed}
    >
      <ServerUnder s={s} />
    </ServerTile>
  );
}

/** Picks one of your servers to lint the language's files, or starts a new one. */
function LinterPicker({
  language,
  yours,
  review,
  onCancel,
  onAdd,
}: {
  language: Language;
  yours: YourServer[];
  review: string | null;
  onCancel: () => void;
  onAdd: (purpose: Purpose) => void;
}) {
  const service = useService(ILanguageServersService);
  const adding = useWork();
  const choices = linterChoicesOf(language, yours);
  const add = (id: string) =>
    adding.start(async () => {
      await service.lint(language.id, id, true, review);
      onCancel();
    }, id);
  return (
    <div data-row className="mt-3 rounded-card bg-surface p-3 inset-ring inset-ring-line-soft">
      <p className="text-caption text-ink-2">
        {choices.length
          ? `Your servers that read ${nameOf(language)} files:`
          : `None of your servers reads ${nameOf(language)} files yet.`}
      </p>
      {choices.length ? (
        <ul className="mt-1.5 flex flex-col">
          {choices.map((s) => (
            <li key={s.id} className="flex items-center gap-2 py-1">
              <span className="min-w-0 flex-1">
                <span className="text-body text-ink">{s.name}</span>{" "}
                <span className="font-mono text-caption text-ink-3">{commandLine(s.command)}</span>
              </span>
              <Button size="sm" loading={adding.isSlow && adding.of === s.id} onClick={() => add(s.id)}>
                Add {s.name}
              </Button>
            </li>
          ))}
        </ul>
      ) : null}
      {adding.error ? (
        <p role="alert" className="mt-1.5 text-caption text-pretty text-red-ink">
          {reasonOf(adding.error)}
        </p>
      ) : null}
      <Footer>
        <Button size="sm" tone="ghost" onClick={() => onAdd("linter")}>
          <Plus width={14} height={14} />
          Add your own…
        </Button>
        <Button size="sm" onClick={onCancel}>
          Cancel
        </Button>
      </Footer>
    </div>
  );
}

const Footer = ({ children }: { children: ReactNode }) => (
  <div className="mt-2 flex items-center justify-end gap-2">{children}</div>
);
