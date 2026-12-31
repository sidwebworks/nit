import { Tabs as BaseTabs } from "@base-ui/react/tabs";
import { useQuery } from "@tanstack/react-query";
import { type ReactNode, use, useState } from "react";
import githubLogo from "~/assets/plugins/github.svg";
import gitleaksLogo from "~/assets/plugins/gitleaks.png";
import grypeLogo from "~/assets/plugins/grype.svg";
import osvScannerLogo from "~/assets/plugins/osv-scanner.svg";
import semgrepLogo from "~/assets/plugins/semgrep.svg";
import snykLogo from "~/assets/plugins/snyk.svg";
import trivyLogo from "~/assets/plugins/trivy.svg";
import { CodeBlock } from "~/modules/highlight/ui/CodeBlock";
import { CodeFrame } from "~/modules/markdown/ui/CodeFrame";
import { IPluginsService } from "~/modules/plugins/plugins-service";
import { PluginLog } from "~/modules/plugins/ui/PluginStatus";
import { ISecurityService } from "~/modules/security/security-service";
import { timeOfDay } from "~/shared/lib/date";
import { reasonOf } from "~/shared/server/answers";
import { api, pageReview } from "~/shared/server/api";
import type { PluginCommand, PluginInfo, PluginKind, ScannerSetting } from "~/shared/server/nit";
import { pluginsQuery, queryClient, securityScannersQuery } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { getState, setState } from "~/shared/state/state";
import { Button, buttonLook } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import { Field } from "~/ui/Field";
import {
  AppWindow,
  Page as FileIcon,
  FolderOpen,
  GitPullRequest,
  OpenNewWindow,
  PuzzlePiece,
  WarningCircle,
} from "~/ui/icons";
import { SidePanel, SidePanelActions, SidePanelBody } from "~/ui/SidePanel";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { useWork } from "~/ui/use-work";
import { SETTINGS } from "../settings-defs";
import { CheckAgain, Unread } from "./controls/CheckAgain";
import { Card, Find, Page, Pending, Row, Section, useSettingsRepo } from "./controls/layout";
import { SavedSwitch, Setting } from "./controls/Setting";
import { ABOVE, AddTile, type Health, HealthLine, TILE, TILE_OPEN, TileGrid } from "./controls/tiles";
import { GitHubSettings } from "./pages/Connections";
import { CopyCommand } from "./pages/Mcp";
import { GitHubAlerts } from "./pages/Security";

/** Opens a plugin in its drawer over Plugins; null closes it. */
export const openPlugin = (name: string | null) => setState({ settingsPage: "plugins", settingsDrawer: name });

/** Every review has your plugins: with none, there is nothing to ask. */
const NO_REVIEW = "Run nit in a repository to see your plugins.";

const commandsOf = (n: number) => `${n} command${n === 1 ? "" : "s"}`;

/** The real marks of the bundled plugins, on a light tile so each reads in either theme. */
const CORE_LOGOS: Record<string, string> = {
  trivy: trivyLogo,
  semgrep: semgrepLogo,
  "osv-scanner": osvScannerLogo,
  gitleaks: gitleaksLogo,
  grype: grypeLogo,
  snyk: snykLogo,
  github: githubLogo,
};

const KIND_LABEL: Record<PluginKind, string> = {
  command: "Commands",
  check: "Checks",
  forge: "Forge",
  scanner: "Scanner",
};

const KIND_TABS: { value: "all" | PluginKind; label: string }[] = [
  { value: "all", label: "All" },
  { value: "scanner", label: "Scanners" },
  { value: "forge", label: "Forges" },
  { value: "command", label: "Commands" },
  { value: "check", label: "Checks" },
];

/** The smallest plugin.lua there is, for the empty page. */
const EXAMPLE = `local nit = require("nit")

nit.plugin {
  name = "hello",
  version = "0.1.0",
  description = "Says hello.",
}

nit.command("say", function(ctx)
  ctx:log("info", "hello")
end)`;

/**
 * Asks for the plugins again, and in a review offers their commands again: a plugin turned on, off
 * or fixed changes what the palette has.
 */
function useReread() {
  const plugins = useService(IPluginsService);
  const { review } = useSettingsRepo();
  return () =>
    Promise.all([
      pageReview ? plugins.load() : null,
      queryClient.invalidateQueries({ queryKey: pluginsQuery(review).queryKey }),
    ]);
}

/** Turns a plugin on or off in config.toml (`[plugins.<name>] on`), then reads the plugins again. */
function useSwitch(plugin: PluginInfo) {
  const reread = useReread();
  return async (on: boolean) => {
    await api.setConfig(`plugins.${plugin.name}.on`, on);
    await reread();
  };
}

/**
 * A bundled plugin's scanner, as Security lists it: whether it is installed and on, its switch and
 * how to install it. None for one of yours, or a bundled plugin that adds no scanner.
 */
function useScanner(plugin: PluginInfo): ScannerSetting | undefined {
  const { review } = useSettingsRepo();
  const listed = useQuery(securityScannersQuery(review)).data?.scanners;
  return plugin.core ? listed?.find((s) => s.source === "nit" && s.id === plugin.name) : undefined;
}

/** Turns a bundled scanner on or off (`security.<id>.on`); a review's scan starts again with it. */
function useScannerSwitch(scanner: ScannerSetting | undefined) {
  const { review } = useSettingsRepo();
  const security = useService(ISecurityService);
  return async (on: boolean) => {
    if (!scanner?.key) return;
    await api.setConfig(scanner.key, on);
    await queryClient.invalidateQueries({ queryKey: securityScannersQuery(review).queryKey });
    if (getState().security) void security.load();
  };
}

/** The plugins folder in your file manager, made first when there's none. */
function OpenFolder({ tone = "secondary" }: { tone?: "primary" | "secondary" }) {
  const { review } = useSettingsRepo();
  return (
    <Button size="sm" tone={tone} onClick={() => api.openPluginsFolder(review)}>
      <FolderOpen width={14} height={14} />
      Open plugins folder
    </Button>
  );
}

/**
 * Your plugins, a card each: what it's for, how it is doing, the keys it adds, and its switch. A
 * card opens its drawer, where its commands, its log and its files are. The last tile opens the
 * plugins folder, where a new one goes.
 */
export function Plugins() {
  const { review } = useSettingsRepo();
  const q = useQuery(pluginsQuery(review));
  const scanners = useQuery(securityScannersQuery(review));
  const query = use(Find);
  const [tab, setTab] = useState<"all" | PluginKind>("all");
  const listed = q.data?.plugins ?? [];
  const matches = (plugin: PluginInfo) => tab === "all" || plugin.kinds.includes(tab);
  const shown = listed.filter(matches);
  // Yours by name, then those bundled with nit in their own order.
  const yours = shown.filter((p) => !p.core).sort((a, b) => a.label.localeCompare(b.label));
  const core = shown.filter((p) => p.core);
  const countOf = (kind: "all" | PluginKind) =>
    kind === "all" ? listed.length : listed.filter((p) => p.kinds.includes(kind)).length;
  const tabLabel = KIND_TABS.find((t) => t.value === tab)?.label ?? "All";
  const check = <CheckAgain onCheck={() => Promise.all([q.refetch(), scanners.refetch()])} />;
  return (
    <Page title="Plugins" about="Commands, scanners and integrations: yours, and those bundled with nit, marked core.">
      {review === null ? (
        <Section>
          <div data-row={query ? undefined : ""}>
            <EmptyLine>{NO_REVIEW}</EmptyLine>
          </div>
        </Section>
      ) : q.isError ? (
        <Section>
          <Unread label="Plugins" find="plugins" onCheck={() => void q.refetch()} />
        </Section>
      ) : !q.data ? (
        <Section>
          <Pending labels={["Plugins"]} />
        </Section>
      ) : (
        <>
          <div data-row className="mt-6 mb-5 pb-1">
            <BaseTabs.Root value={tab} onValueChange={(value) => setTab(value as "all" | PluginKind)}>
              <BaseTabs.List
                aria-label="Plugin types"
                className="flex flex-wrap items-center gap-1 rounded-control bg-inset/60 p-0.5"
              >
                {KIND_TABS.map((t) => (
                  <BaseTabs.Tab
                    key={t.value}
                    value={t.value}
                    className="flex h-7 items-center gap-1.5 rounded-control px-2.5 text-caption font-medium text-ink-3 outline-none hover:text-ink data-active:bg-surface data-active:text-ink data-active:shadow-raised"
                  >
                    {t.label}
                    <span className="text-micro tabular-nums opacity-70">{countOf(t.value)}</span>
                  </BaseTabs.Tab>
                ))}
              </BaseTabs.List>
            </BaseTabs.Root>
          </div>
          <Section title="Security" about="What findings every scanner shows.">
            <Card>
              <Setting def={SETTINGS.securitySeverity} />
            </Card>
          </Section>
          {tab === "all" && !yours.length ? (
            <Section>
              {/* A search finds the plugins you have, not the lack of them. */}
              <div data-row={query ? undefined : ""}>
                <NoPlugins />
              </div>
            </Section>
          ) : null}
          {yours.length ? (
            <Section action={check}>
              <TileGrid most={2}>
                {[...yours, ...core].map((p) => (
                  <PluginCard key={p.name} plugin={p} />
                ))}
                {tab === "all" ? (
                  <AddTile
                    label="Add a plugin"
                    hint="A folder with a plugin.lua, in the plugins folder"
                    onClick={() => void api.openPluginsFolder(review)}
                  />
                ) : null}
              </TileGrid>
            </Section>
          ) : core.length ? (
            <Section title="Core" about="Bundled with nit" action={check}>
              <TileGrid most={2}>
                {core.map((p) => (
                  <PluginCard key={p.name} plugin={p} />
                ))}
              </TileGrid>
            </Section>
          ) : tab !== "all" ? (
            <Section>
              <div data-row>
                <EmptyLine>No {tabLabel.toLowerCase()} yet.</EmptyLine>
              </div>
            </Section>
          ) : null}
        </>
      )}
    </Page>
  );
}

/** No plugins: what one is, the smallest there is, and where it goes. */
function NoPlugins() {
  return (
    <div className="flex flex-col items-start gap-3 rounded-card bg-canvas p-5 ring ring-line-soft">
      <div className="flex items-center gap-3">
        <span className="flex size-9 items-center justify-center rounded-control bg-accent-tint text-accent-ink">
          <PuzzlePiece aria-hidden width={18} height={18} />
        </span>
        <div>
          <p className="text-body font-medium text-ink">No plugins yet</p>
          <p className="text-caption text-ink-3">
            A plugin is a folder with plugin.lua in it, in nit's plugins folder.
          </p>
        </div>
      </div>
      {/* Drawn like code in a comment: coloured, with its language and Copy. */}
      <div className="md w-full">
        <CodeFrame lang="lua" source={EXAMPLE}>
          <CodeBlock source={EXAMPLE} lang="lua" />
        </CodeFrame>
      </div>
      <OpenFolder tone="primary" />
    </div>
  );
}

/** A plugin's logo, or its initial on its own tint when it has none; red when it can't be read. */
function PluginMark({ plugin, size }: { plugin: PluginInfo; size: "row" | "drawer" }) {
  const logo = plugin.core ? CORE_LOGOS[plugin.name] : undefined;
  const tile = size === "row" ? "size-8" : "size-10";
  if (logo)
    return (
      <span
        aria-hidden
        className={`flex shrink-0 items-center justify-center rounded-control bg-white ring-1 ring-black/5 ${tile} ${
          size === "row" ? "p-1.5" : "p-2"
        } ${plugin.state === "disabled" ? "opacity-55" : ""}`}
      >
        <img src={logo} alt="" className="size-full object-contain" />
      </span>
    );
  // Its name picks one of eight hues round the theme's accent, the same every time.
  const hue = [...plugin.name].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7) % 8;
  const tinted = plugin.state === "on" || plugin.state === "off";
  const style = tinted
    ? {
        background: `color-mix(in oklch, oklch(from var(--color-accent) l c calc(h + ${hue * 45})) 18%, transparent)`,
        color: `oklch(from var(--color-accent-ink) l c calc(h + ${hue * 45}))`,
      }
    : undefined;
  return (
    <span
      aria-hidden
      style={style}
      className={`flex shrink-0 items-center justify-center rounded-control font-semibold ${tile} ${
        size === "row" ? "text-body" : "text-title"
      } ${tinted ? "" : plugin.state === "broken" ? "bg-red-tint text-red-ink" : "bg-inset text-ink-3"}`}
    >
      {(plugin.label[0] ?? "?").toUpperCase()}
    </span>
  );
}

/** The line plugin.lua's error is on: `notes/plugin.lua:2: …` is on 2. */
const errorLine = (error: string | null) => error?.match(/plugin\.lua:(\d+):/)?.[1] ?? null;

/** How a plugin is doing, in a dot and a few words; a bundled scanner, by its program too. */
function healthOf(plugin: PluginInfo, scanner?: ScannerSetting): { health: Health; says: string } {
  if (plugin.state === "broken") {
    const line = errorLine(plugin.error);
    return { health: "bad", says: line ? `Can't be read, line ${line}` : "Can't be read" };
  }
  if (plugin.state === "off")
    return { health: "warn", says: `Stopped by nit${plugin.offAt ? ` at ${timeOfDay(plugin.offAt)}` : ""}` };
  if (scanner && !scanner.installed) return { health: "idle", says: "Not installed" };
  if (plugin.state === "disabled" || scanner?.on === false) return { health: "idle", says: "Off" };
  return { health: "ok", says: "On" };
}

/**
 * One plugin as a card: its mark, name and version, what it's for (or the error that stops it),
 * then how it is doing and the keys it adds. A click anywhere on it opens its drawer; the switch
 * takes its own.
 */
function PluginCard({ plugin }: { plugin: PluginInfo }) {
  const query = use(Find);
  const flip = useSwitch(plugin);
  const scanner = useScanner(plugin);
  const flipScanner = useScannerSwitch(scanner);
  const words = `plugins ${plugin.core ? "core" : ""} ${plugin.kinds.join(" ")} ${plugin.label} ${plugin.name} ${plugin.description} ${plugin.commands.map((c) => c.title).join(" ")}`;
  if (query && !words.toLowerCase().includes(query)) return null;
  const { health, says } = healthOf(plugin, scanner);
  const keyed = plugin.commands.filter((c) => c.keys.length).slice(0, 2);
  return (
    <div data-row className={`${TILE} px-3.5 pt-3 pb-2.5`}>
      <div className="flex items-start gap-3">
        <PluginMark plugin={plugin} size="row" />
        <div className="min-w-0 flex-1">
          <button
            type="button"
            data-tile-open
            onClick={() => openPlugin(plugin.name)}
            aria-label={`${plugin.label} details`}
            className={`${TILE_OPEN} flex flex-wrap items-baseline gap-x-2 gap-y-1`}
          >
            <span className="truncate text-body font-medium text-ink">{plugin.label}</span>
            {plugin.kinds.map((kind) => (
              <span key={kind} className="shrink-0 rounded-chip bg-inset px-1.5 text-micro leading-5 text-ink-2">
                {KIND_LABEL[kind]}
              </span>
            ))}
            {!plugin.core && plugin.version ? (
              <span className="shrink-0 font-mono text-micro text-ink-3">{plugin.version}</span>
            ) : null}
          </button>
          {plugin.state === "broken" ? (
            <p className="mt-0.5 line-clamp-2 min-h-[2lh] font-mono text-micro leading-[18px] text-red-ink wrap-anywhere">
              {plugin.error}
            </p>
          ) : (
            <p className="mt-0.5 line-clamp-2 min-h-[2lh] text-caption text-pretty text-ink-2">
              {plugin.description || "No description."}
            </p>
          )}
        </div>
        {/* A bundled plugin's switch is its scanner's, once installed; GitHub's has none. */}
        {plugin.core ? (
          scanner?.installed && scanner.key ? (
            <span className={`${ABOVE} -mt-0.5 shrink-0`}>
              <SavedSwitch label={`${plugin.label} plugin`} on={scanner.on} save={flipScanner} />
            </span>
          ) : null
        ) : (
          <span className={`${ABOVE} -mt-0.5 shrink-0`}>
            <SavedSwitch label={`${plugin.label} plugin`} on={plugin.state !== "disabled"} save={flip} />
          </span>
        )}
      </div>
      <div className="mt-2.5 flex h-6 items-center gap-2 border-t border-line-soft pt-2.5">
        <HealthLine health={health}>{says}</HealthLine>
        <span className="ml-auto flex min-w-0 items-center gap-2 text-caption text-ink-3">
          {plugin.state === "broken" || (plugin.core && !plugin.commands.length) ? null : (
            <>
              {keyed.map((c) => (
                <Tooltip key={c.id} label={c.title} side="top">
                  <span className={`${ABOVE} flex`}>
                    <CommandKey id={c.id} keys={c.keys} />
                  </span>
                </Tooltip>
              ))}
              <span className="shrink-0 tabular-nums">{commandsOf(plugin.commands.length)}</span>
            </>
          )}
          {plugin.core ? (
            <span className="shrink-0 rounded-chip bg-inset px-1.5 text-micro leading-5 text-ink-2">core</span>
          ) : null}
        </span>
      </div>
    </div>
  );
}

/**
 * One plugin, in a drawer over Settings → Plugins: what it is and why it's off or broken, its
 * commands with where they're offered and their keys, its log; at its foot its files, and the
 * way back for one that is off, broken or turned off.
 */
export function PluginDrawer({ name }: { name: string | null }) {
  const { review } = useSettingsRepo();
  const q = useQuery(pluginsQuery(review));
  // The plugin stays drawn while the drawer leaves.
  const [shown, setShown] = useState(name);
  if (name !== null && name !== shown) setShown(name);
  const plugin = shown ? q.data?.plugins.find((p) => p.name === shown) : undefined;
  return (
    <SidePanel
      open={name !== null}
      onOpenChange={(isOpen) => !isOpen && openPlugin(null)}
      title={plugin?.label ?? shown ?? ""}
      {...(plugin?.version ? { about: plugin.version } : {})}
      width="w-[660px]"
    >
      <SidePanelBody className="px-5 pt-4 pb-6">
        {plugin ? (
          <PluginBody plugin={plugin} />
        ) : review === null ? (
          <EmptyLine>{NO_REVIEW}</EmptyLine>
        ) : q.data ? (
          <EmptyLine>You have no plugin called {shown}.</EmptyLine>
        ) : (
          <Section>
            <Pending labels={["Commands"]} />
          </Section>
        )}
      </SidePanelBody>
      {plugin ? <DrawerActions plugin={plugin} /> : null}
    </SidePanel>
  );
}

function PluginBody({ plugin }: { plugin: PluginInfo }) {
  const { review } = useSettingsRepo();
  const scanner = useScanner(plugin);
  const { health, says } = healthOf(plugin, scanner);
  return (
    <>
      <div className="flex items-start gap-3.5">
        <PluginMark plugin={plugin} size="drawer" />
        <div className="min-w-0 flex-1">
          <p className="text-body text-pretty text-ink">
            {plugin.state === "broken"
              ? "Its commands are unknown until its plugin.lua reads cleanly."
              : plugin.description || "It has no description."}
          </p>
          <div className="mt-1.5 flex flex-wrap items-center gap-2">
            <HealthLine health={health}>{says}</HealthLine>
            {plugin.kinds.map((kind) => (
              <span key={kind} className="rounded-chip bg-inset px-1.5 text-micro leading-5 text-ink-2">
                {KIND_LABEL[kind]}
              </span>
            ))}
            {plugin.core ? (
              <span className="rounded-chip bg-inset px-1.5 text-micro leading-5 text-ink-2">core</span>
            ) : plugin.state === "broken" ? null : (
              <span className="text-caption text-ink-3 tabular-nums">{commandsOf(plugin.commands.length)}</span>
            )}
          </div>
        </div>
      </div>
      <Notice plugin={plugin} />
      <PluginOptions plugin={plugin} />
      {scanner && !scanner.installed ? <Install scanner={scanner} /> : null}
      {plugin.name === "github" ? (
        <>
          <GitHubSettings />
          <GitHubAlerts review={review} />
        </>
      ) : null}
      {plugin.state === "broken" || (plugin.core && !plugin.commands.length) ? null : (
        <Section title="Commands" about="As the palette lists them. Change their keys in Keyboard shortcuts.">
          {plugin.commands.length ? (
            <ul data-row className="overflow-hidden rounded-card bg-surface py-1 inset-ring inset-ring-line-soft">
              {plugin.commands.map((c) => (
                <CommandLine key={c.id} plugin={plugin} command={c} />
              ))}
            </ul>
          ) : (
            <div data-row>
              <EmptyLine>It adds no commands.</EmptyLine>
            </div>
          )}
        </Section>
      )}
      {plugin.problems.length ? (
        <Section title="Left out" about="Commands its plugin.lua has that nit couldn't take, and why.">
          <ul data-row className="flex flex-col gap-1.5 px-1 text-caption text-pretty text-ink-2">
            {plugin.problems.map((p) => (
              <li key={p} className="flex gap-2">
                <WarningCircle aria-hidden width={14} height={14} className="mt-px shrink-0 text-orange" />
                {p}
              </li>
            ))}
          </ul>
        </Section>
      ) : null}
      {plugin.state === "broken" ? null : (
        <Section title="Log" about="What it wrote last, the newest at the bottom.">
          <div data-row>
            <PluginLog plugin={plugin.name} review={review} />
          </div>
        </Section>
      )}
    </>
  );
}

/**
 * A plugin's own options (`nit.options { key = value }`), editable when it is yours. Bundled
 * plugins' options drive what nit holds itself (a sign-in, a scanner), so they aren't offered.
 */
function PluginOptions({ plugin }: { plugin: PluginInfo }) {
  if (plugin.core) return null;
  const keys = Object.keys(plugin.options);
  if (!keys.length) return null;
  return (
    <Section title="Options" about="Over the plugin's own defaults; saved in config.toml.">
      <div data-row>
        {keys.map((name) => (
          <OptionRow key={name} plugin={plugin} name={name} saved={plugin.values[name]} />
        ))}
      </div>
    </Section>
  );
}

/** One option: edited as its default's type (a string, a number, or on/off). */
function OptionRow({ plugin, name, saved }: { plugin: PluginInfo; name: string; saved: unknown }) {
  const reread = useReread();
  const def = plugin.options[name];
  const key = `plugins.${plugin.name}.options.${name}`;
  const value = saved ?? def;
  const save = (next: unknown) => api.setConfig(key, next).then(reread);
  if (typeof def === "boolean") return <SavedSwitch label={name} on={value === true} save={(on) => save(on)} />;
  if (typeof def === "number")
    return (
      <OptionLine name={name} def={def}>
        <Field
          type="text"
          inputMode="numeric"
          defaultValue={String(value)}
          aria-label={`${plugin.label} ${name}`}
          onBlur={(e) => {
            const n = Number(e.currentTarget.value.trim());
            if (Number.isFinite(n) && n !== value) void save(n);
          }}
        />
      </OptionLine>
    );
  if (typeof def === "string")
    return (
      <OptionLine name={name} def={def}>
        <Field
          defaultValue={String(value)}
          aria-label={`${plugin.label} ${name}`}
          onBlur={(e) => {
            const text = e.currentTarget.value;
            if (text !== String(value)) void save(text);
          }}
        />
      </OptionLine>
    );
  // A table default isn't edited here.
  return (
    <OptionLine name={name} def={def}>
      <span className="text-caption text-ink-3">Not editable here</span>
    </OptionLine>
  );
}

function OptionLine({ name, def, children }: { name: string; def: unknown; children: ReactNode }) {
  const find = `plugins option ${name}`;
  return (
    <Row label={name} doc={`Default ${JSON.stringify(def)}`} find={find}>
      {children}
    </Row>
  );
}

/** A bundled scanner that isn't installed: the command that installs it, and its guide. */
function Install({ scanner: s }: { scanner: ScannerSetting }) {
  return (
    <Section
      title="Install"
      about={
        s.install
          ? "Not installed. Run this, then check again."
          : s.link
            ? "Not installed. Its guide says how."
            : "Its command isn't on your PATH."
      }
    >
      <div data-row className="flex items-center gap-1">
        {s.install ? <CopyCommand command={s.install} /> : null}
        {s.link ? (
          <a
            href={s.link}
            target="_blank"
            rel="noreferrer"
            aria-label={`${s.name}'s install guide`}
            className={buttonLook("ghost", "sm")}
          >
            {s.install ? null : "Install guide"}
            <OpenNewWindow width={12} height={12} />
          </a>
        ) : null}
      </div>
    </Section>
  );
}

/** Why a plugin isn't on, in the tone of how much it matters, with the error that says where. */
function Notice({ plugin }: { plugin: PluginInfo }) {
  if (plugin.state === "on") return null;
  const tones = {
    off: "bg-orange-tint text-orange-ink",
    broken: "bg-red-tint text-red-ink",
    disabled: "bg-inset text-ink-2",
  } as const;
  const said: Record<typeof plugin.state, ReactNode> = {
    off: (
      <>
        {plugin.error ?? "nit turned it off: it failed too often."}
        {plugin.offAt ? ` That was at ${timeOfDay(plugin.offAt)}.` : null} Its commands don't run until you turn it back
        on.
      </>
    ),
    broken: "Its plugin.lua can't be read, so its commands are left out. Fix it, then check again.",
    disabled: "You turned it off: its commands aren't offered and its scanners don't run.",
  };
  return (
    <div
      role={plugin.state === "disabled" ? "note" : "alert"}
      className={`mt-4 rounded-control px-3 py-2.5 ${tones[plugin.state]}`}
    >
      <p className="text-caption text-pretty">{said[plugin.state]}</p>
      {plugin.state === "broken" && plugin.error ? (
        <p className="mt-1.5 font-mono text-micro leading-5 whitespace-pre-wrap wrap-anywhere">{plugin.error}</p>
      ) : null}
    </div>
  );
}

/** Where a command is offered, as an icon: the words are its name. */
const PLACES: Record<PluginCommand["when"], { icon: ReactNode; says: string }> = {
  review: { icon: <GitPullRequest width={14} height={14} />, says: "In a review" },
  global: { icon: <AppWindow width={14} height={14} />, says: "Anywhere" },
};

/**
 * A command as the palette lists it: where it is offered, the plugin's name and its title, and its
 * key. In a review, Run tries it from here.
 */
function CommandLine({ plugin, command }: { plugin: PluginInfo; command: PluginCommand }) {
  const plugins = useService(IPluginsService);
  const place = PLACES[command.when];
  return (
    <li className="group/cmd flex h-9 items-center gap-2.5 px-3 hover:bg-hover">
      <Tooltip label={`Offered ${place.says.toLowerCase()}`} side="top">
        <span role="img" aria-label={place.says} className="flex shrink-0 text-ink-3">
          {place.icon}
        </span>
      </Tooltip>
      <span className="min-w-0 flex-1 truncate text-body">
        <span className="text-ink-3">{plugin.label}: </span>
        <span className="text-ink">{command.title}</span>
      </span>
      {pageReview && plugin.state === "on" ? (
        <Button
          size="sm"
          tone="ghost"
          aria-label={`Run ${command.title}`}
          className="opacity-0 group-focus-within/cmd:opacity-100 group-hover/cmd:opacity-100"
          onClick={() => plugins.run(command.id)}
        >
          Run
        </Button>
      ) : null}
      <CommandKey id={command.id} keys={command.keys} />
    </li>
  );
}

/** A command's key: yours in a review, where its command is offered; the one it asks for outside one. */
function CommandKey({ id, keys }: { id: string; keys: string[] }) {
  if (pageReview) return <Kbd action={id} />;
  return keys[0] ? <Kbd k={keys[0]} /> : null;
}

/**
 * At the drawer's foot, always there: the plugin's folder and its plugin.lua, and the way back for
 * one that isn't on: Turn on (you turned it off), Turn back on (nit did), Check again (broken).
 */
function DrawerActions({ plugin }: { plugin: PluginInfo }) {
  const plugins = useService(IPluginsService);
  const { review } = useSettingsRepo();
  const reread = useReread();
  const flip = useSwitch(plugin);
  const scanner = useScanner(plugin);
  const flipScanner = useScannerSwitch(scanner);
  const work = useWork();
  const back: Record<Exclude<PluginInfo["state"], "on">, { label: string; run: () => Promise<unknown> }> = {
    disabled: { label: "Turn on", run: () => flip(true) },
    off: { label: "Turn back on", run: () => plugins.turnOn(plugin.name, review).then(reread) },
    broken: { label: "Check again", run: reread },
  };
  const scannerOff = scanner?.installed && !scanner.on ? { label: "Turn on", run: () => flipScanner(true) } : null;
  const way = plugin.state === "on" ? scannerOff : back[plugin.state];
  const open = (run: () => Promise<unknown>) => work.start(run);
  // A bundled plugin has no folder or file of yours to open.
  if (plugin.core && !way) return null;
  return (
    <SidePanelActions>
      {work.error ? (
        <span role="alert" className="mr-auto min-w-0 truncate px-1.5 text-caption text-red-ink">
          {reasonOf(work.error)}
        </span>
      ) : null}
      {plugin.core ? null : (
        <>
          <Button size="sm" tone="ghost" onClick={() => open(() => api.openPluginFolder(plugin.name, review))}>
            <FolderOpen width={14} height={14} />
            Reveal folder
          </Button>
          <Button
            size="sm"
            tone={way ? "secondary" : "primary"}
            onClick={() => open(() => api.openPluginSource(plugin.name, review))}
          >
            <FileIcon width={14} height={14} />
            Open plugin.lua
          </Button>
        </>
      )}
      {way ? (
        <Button size="sm" tone="primary" loading={work.isSlow} onClick={() => open(way.run)}>
          {way.label}
        </Button>
      ) : null}
    </SidePanelActions>
  );
}
