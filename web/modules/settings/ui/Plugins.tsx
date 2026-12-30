import { useQuery } from "@tanstack/react-query";
import { type ReactNode, use, useState } from "react";
import { CodeBlock } from "~/modules/highlight/ui/CodeBlock";
import { CodeFrame } from "~/modules/markdown/ui/CodeFrame";
import { IPluginsService } from "~/modules/plugins/plugins-service";
import { PluginLog } from "~/modules/plugins/ui/PluginStatus";
import { timeOfDay } from "~/shared/lib/date";
import { reasonOf } from "~/shared/server/answers";
import { api, pageReview } from "~/shared/server/api";
import type { PluginCommand, PluginInfo } from "~/shared/server/nit";
import { pluginsQuery, queryClient } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { setState } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import { AppWindow, Page as FileIcon, FolderOpen, GitPullRequest, PuzzlePiece, WarningCircle } from "~/ui/icons";
import { SidePanel, SidePanelActions, SidePanelBody } from "~/ui/SidePanel";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { useWork } from "~/ui/use-work";
import { Unread } from "./controls/CheckAgain";
import { Find, Page, Pending, Section, useSettingsRepo } from "./controls/layout";
import { SavedSwitch } from "./controls/Setting";
import { ABOVE, AddTile, type Health, HealthLine, TILE, TILE_OPEN, TileGrid } from "./controls/tiles";

/** Opens a plugin in its drawer over Plugins; null closes it. */
export const openPlugin = (name: string | null) => setState({ settingsPage: "plugins", settingsDrawer: name });

/** Every review has your plugins: with none, there is nothing to ask. */
const NO_REVIEW = "Run nit in a repository to see your plugins.";

const commandsOf = (n: number) => `${n} command${n === 1 ? "" : "s"}`;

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
  const query = use(Find);
  const plugins = [...(q.data?.plugins ?? [])].sort((a, b) => a.label.localeCompare(b.label));
  return (
    <Page title="Plugins" about="Commands of your own, in the palette and on your keys.">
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
      ) : plugins.length ? (
        <Section>
          <TileGrid most={2}>
            {plugins.map((p) => (
              <PluginCard key={p.name} plugin={p} />
            ))}
            <AddTile
              label="Add a plugin"
              hint="A folder with a plugin.lua, in the plugins folder"
              onClick={() => void api.openPluginsFolder(review)}
            />
          </TileGrid>
        </Section>
      ) : (
        <Section>
          {/* A search finds the plugins you have, not the lack of them. */}
          <div data-row={query ? undefined : ""}>
            <NoPlugins />
          </div>
        </Section>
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

/** A plugin's initial on its own tint, so rows tell apart at a glance; red when it can't be read. */
function PluginMark({ plugin, size }: { plugin: PluginInfo; size: "row" | "drawer" }) {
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
      className={`flex shrink-0 items-center justify-center rounded-control font-semibold ${
        size === "row" ? "size-8 text-body" : "size-10 text-title"
      } ${tinted ? "" : plugin.state === "broken" ? "bg-red-tint text-red-ink" : "bg-inset text-ink-3"}`}
    >
      {(plugin.label[0] ?? "?").toUpperCase()}
    </span>
  );
}

/** The line plugin.lua's error is on: `notes/plugin.lua:2: …` is on 2. */
const errorLine = (error: string | null) => error?.match(/plugin\.lua:(\d+):/)?.[1] ?? null;

/** How a plugin is doing, in a dot and a few words. */
function healthOf(plugin: PluginInfo): { health: Health; says: string } {
  if (plugin.state === "broken") {
    const line = errorLine(plugin.error);
    return { health: "bad", says: line ? `Can't be read, line ${line}` : "Can't be read" };
  }
  if (plugin.state === "off")
    return { health: "warn", says: `Stopped by nit${plugin.offAt ? ` at ${timeOfDay(plugin.offAt)}` : ""}` };
  if (plugin.state === "disabled") return { health: "idle", says: "Off" };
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
  const words = `plugins ${plugin.label} ${plugin.name} ${plugin.description} ${plugin.commands.map((c) => c.title).join(" ")}`;
  if (query && !words.toLowerCase().includes(query)) return null;
  const { health, says } = healthOf(plugin);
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
            className={`${TILE_OPEN} flex items-baseline gap-2`}
          >
            <span className="truncate text-body font-medium text-ink">{plugin.label}</span>
            {plugin.version ? <span className="shrink-0 font-mono text-micro text-ink-3">{plugin.version}</span> : null}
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
        <span className={`${ABOVE} -mt-0.5 shrink-0`}>
          <SavedSwitch label={`${plugin.label} plugin`} on={plugin.state !== "disabled"} save={flip} />
        </span>
      </div>
      <div className="mt-2.5 flex h-6 items-center gap-2 border-t border-line-soft pt-2.5">
        <HealthLine health={health}>{says}</HealthLine>
        <span className="ml-auto flex min-w-0 items-center gap-2 text-caption text-ink-3">
          {plugin.state === "broken" ? null : (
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
      width="w-[560px]"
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
  const { health, says } = healthOf(plugin);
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
          <div className="mt-1.5 flex items-center gap-3">
            <HealthLine health={health}>{says}</HealthLine>
            {plugin.state === "broken" ? null : (
              <span className="text-caption text-ink-3 tabular-nums">{commandsOf(plugin.commands.length)}</span>
            )}
          </div>
        </div>
      </div>
      <Notice plugin={plugin} />
      {plugin.state === "broken" ? null : (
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
  const work = useWork();
  const back: Record<Exclude<PluginInfo["state"], "on">, { label: string; run: () => Promise<unknown> }> = {
    disabled: { label: "Turn on", run: () => flip(true) },
    off: { label: "Turn back on", run: () => plugins.turnOn(plugin.name, review).then(reread) },
    broken: { label: "Check again", run: reread },
  };
  const way = plugin.state === "on" ? null : back[plugin.state];
  const open = (run: () => Promise<unknown>) => work.start(run);
  return (
    <SidePanelActions>
      {work.error ? (
        <span role="alert" className="mr-auto min-w-0 truncate px-1.5 text-caption text-red-ink">
          {reasonOf(work.error)}
        </span>
      ) : null}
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
      {way ? (
        <Button size="sm" tone="primary" loading={work.isSlow} onClick={() => open(way.run)}>
          {way.label}
        </Button>
      ) : null}
    </SidePanelActions>
  );
}
