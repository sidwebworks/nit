import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { clockOf, timeOfDay } from "~/shared/lib/date";
import type { PluginRun } from "~/shared/server/answers";
import type { PluginLogLine } from "~/shared/server/nit";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { WarningCircle, Xmark } from "~/ui/icons";
import { LogViewer } from "~/ui/LogViewer";
import { Spinner, statusItem, useAfter } from "~/ui/marks";
import { PopupActions, PopupDetail, PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import { faultCopy, IPluginsService } from "../plugins-service";

/** A command quicker than this shows nothing while it runs: a flash would only distract. */
const SHOW_RUNNING_AFTER_MS = 400;

/**
 * Each plugin's command in the status bar: what it's doing while it runs, then why it couldn't, in
 * the warning tone until it's dealt with. One place per plugin; its next run takes it over.
 */
export function PluginStatus() {
  const runs = useStore((s) => s.pluginRuns);
  return Object.values(runs).map((run) =>
    run.state === "running" ? <Running key={run.plugin} run={run} /> : <Fault key={run.plugin} run={run} />,
  );
}

function Running({ run }: { run: PluginRun }) {
  const shown = useAfter(run.startedAt + SHOW_RUNNING_AFTER_MS);
  if (!shown) return null;
  return (
    <span className="flex h-6 min-w-0 shrink-0 items-center gap-1.5 px-2 text-caption text-ink-2">
      <Spinner className="size-3" />
      <span className="truncate @max-lg/status:sr-only">{run.progress || run.title}</span>
    </span>
  );
}

function Fault({ run }: { run: PluginRun }) {
  const plugins = useService(IPluginsService);
  const [open, setOpen] = useState(false);
  const [showLog, setShowLog] = useState(false);
  const { title, detail, fixes } = faultCopy(run);
  const retryAt = run.fault?.retryAt ?? 0;
  const canRetry = useAfter(retryAt);
  return (
    <Popover.Root
      open={open}
      onOpenChange={(isOpen) => {
        setOpen(isOpen);
        if (!isOpen) setShowLog(false);
      }}
    >
      <Popover.Trigger aria-label={run.title} className={statusItem("text-orange-ink")}>
        <WarningCircle width={12} height={12} />
        <span className="truncate @max-lg/status:sr-only">{run.title}</span>
      </Popover.Trigger>
      <StatusPopup className="w-[min(320px,calc(100vw-16px))] p-3">
        <div className="flex items-start gap-2">
          <div className="min-w-0 flex-1">
            <PopupTitle>{title}</PopupTitle>
            {detail ? <PopupDetail>{detail}</PopupDetail> : null}
          </div>
          <IconButton label="Dismiss" size="sm" onClick={() => plugins.dismiss(run.plugin)}>
            <Xmark width={14} height={14} />
          </IconButton>
        </div>
        {showLog ? <PluginLog plugin={run.plugin} compact /> : null}
        <PopupActions>
          {fixes.includes("log") && !showLog ? (
            <Button tone="ghost" onClick={() => setShowLog(true)}>
              Show the log
            </Button>
          ) : null}
          {fixes.includes("retry") ? (
            <Button
              disabled={!canRetry}
              explained={!canRetry}
              onClick={() => {
                setOpen(false);
                plugins.retry(run.plugin);
              }}
            >
              {canRetry ? "Try again" : `Try again at ${timeOfDay(retryAt)}`}
            </Button>
          ) : null}
          {fixes.includes("turn-on") ? (
            <Button tone="primary" onClick={() => plugins.turnOn(run.plugin)}>
              Turn back on
            </Button>
          ) : null}
        </PopupActions>
      </StatusPopup>
    </Popover.Root>
  );
}

/** A plugin's log, in the shared terminal: here and in its drawer in Settings. */
export function PluginLog({
  plugin,
  review,
  compact = false,
}: {
  plugin: string;
  review?: string | null;
  /** In a popover: shorter, and without the larger view. */
  compact?: boolean;
}) {
  const plugins = useService(IPluginsService);
  const clipboard = useService(IClipboardService);
  const { data: lines, error } = useQuery({
    queryKey: ["plugin-log", plugin],
    queryFn: () => plugins.log(plugin, review),
    staleTime: 0,
  });
  if (error) return <p className="mt-2 text-caption text-ink-3">The log couldn't be read: {error.message}</p>;
  if (!lines) return <Spinner className="mt-2 size-3" />;
  return (
    <LogViewer
      lines={lines.map(pluginLogLine)}
      status="done"
      title={`${plugin} log`}
      emptyLabel="What its commands write shows here as they run."
      expandable={!compact}
      className={compact ? "mt-2 h-40" : "mt-2 h-56"}
      copy={(text) => clipboard.write(text)}
    />
  );
}

/** Each level's colour in the terminal: what is wrong stands out, chatter stays quiet. */
const LEVEL_COLOR: Record<PluginLogLine["level"], string> = {
  debug: "90",
  info: "34",
  warn: "33",
  error: "31",
};
const RESET = "\x1b[0m";
const pluginLogLine = (l: PluginLogLine) => {
  const time = `\x1b[90m${clockOf(l.at)}${RESET}`;
  const level = `\x1b[${LEVEL_COLOR[l.level]}m${l.level.padEnd(5)}${RESET}`;
  const command = l.command ? ` \x1b[36m${l.command}${RESET}` : "";
  return `${time} ${level}${command} ${l.text}`;
};
