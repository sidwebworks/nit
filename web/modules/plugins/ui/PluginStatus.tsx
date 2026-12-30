import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { clockOf, timeOfDay } from "~/shared/lib/date";
import { counted } from "~/shared/lib/words";
import type { PluginRun } from "~/shared/server/answers";
import type { PluginLogLine } from "~/shared/server/nit";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { Check, Copy, Terminal, WarningCircle, Xmark } from "~/ui/icons";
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
        {showLog ? <PluginLog plugin={run.plugin} /> : null}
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

/** The plugin's last lines, newest last: here and in its drawer in Settings. Copy takes them all. */
export function PluginLog({ plugin, review }: { plugin: string; review?: string | null }) {
  const plugins = useService(IPluginsService);
  const clipboard = useService(IClipboardService);
  const [copied, setCopied] = useState(false);
  const { data: lines, error } = useQuery({
    queryKey: ["plugin-log", plugin],
    queryFn: () => plugins.log(plugin, review),
    staleTime: 0,
  });
  if (error) return <p className="mt-2 text-caption text-ink-3">The log couldn't be read: {error.message}</p>;
  if (!lines) return <Spinner className="mt-2 size-3" />;
  const shown = lines.slice(-LOG_LINES);
  return (
    <div className="mt-2 overflow-hidden rounded-card bg-inset inset-ring inset-ring-line-soft">
      <div className="flex h-8 items-center gap-2 pr-1 pl-3 shadow-hairline-b">
        <Terminal aria-hidden width={14} height={14} className="shrink-0 text-ink-3" />
        <span className="flex-1 text-caption text-ink-2">
          {lines.length ? `Last ${counted(shown.length, "line")}` : "Nothing yet"}
        </span>
        {lines.length ? (
          <IconButton
            label={copied ? "Copied" : "Copy the log"}
            size="sm"
            side="top"
            onClick={async () => setCopied(await clipboard.write(lines.map(line).join("\n")))}
          >
            {copied ? <Check width={14} height={14} /> : <Copy width={14} height={14} />}
          </IconButton>
        ) : null}
      </div>
      {lines.length ? (
        <ol className="max-h-56 overflow-auto overscroll-none py-1 font-mono text-micro leading-5">
          {shown.map((l, i) => (
            // The parts are spaced in the text too, so a line reads and copies as one.
            <li
              key={`${i}:${l.at}`}
              className={`flex gap-2.5 border-l-2 py-px pr-3 pl-2.5 hover:bg-hover ${LEVELS[l.level].edge}`}
            >
              <time className="shrink-0 text-ink-3 tabular-nums">{clockOf(l.at)}</time>{" "}
              <span className={`w-10 shrink-0 ${LEVELS[l.level].ink}`}>{l.level}</span>{" "}
              {l.command ? <span className="shrink-0 text-ink-3">{l.command}</span> : null}{" "}
              <span className="min-w-0 flex-1 wrap-anywhere text-ink-2">{l.text}</span>
            </li>
          ))}
        </ol>
      ) : (
        <p className="px-3 py-3 text-caption text-pretty text-ink-3">What its commands write shows here as they run.</p>
      )}
    </div>
  );
}

const LOG_LINES = 20;
/** Each level's colour, on its word and the line's edge: what is wrong stands out, chatter doesn't. */
const LEVELS: Record<PluginLogLine["level"], { ink: string; edge: string }> = {
  debug: { ink: "text-ink-3", edge: "border-transparent" },
  info: { ink: "text-blue-ink", edge: "border-transparent" },
  warn: { ink: "text-orange-ink", edge: "border-orange" },
  error: { ink: "text-red-ink", edge: "border-red" },
};
const line = (l: PluginLogLine) => `${clockOf(l.at)} ${l.level} ${l.command ?? ""} ${l.text}`.replace(/ {2,}/g, " ");
