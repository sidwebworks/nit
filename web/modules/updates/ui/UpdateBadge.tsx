import { Popover } from "@base-ui/react/popover";
import { type ReactNode, useEffect, useState } from "react";
import { disposableInterval } from "~/shared/lib/async";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { ArrowUpCircle, WarningCircle } from "~/ui/icons";
import { Spinner } from "~/ui/marks";
import { PopupActions, PopupDetail, PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import { Tooltip } from "~/ui/Tooltip";
import { FROM_SOURCE, installsItself } from "../offer";
import { IUpdateService, stepLabel, useOffer } from "../update-service";

/** How long an update has run, in a word or two. */
function running(sinceMs: number, nowMs: number) {
  const seconds = Math.max(0, Math.round((nowMs - sinceMs) / 1000));
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

/**
 * A newer nit is out, nit is updating itself, or an update failed: a badge in the page's own bar,
 * so it covers nothing, there until nit is updated. Pressed, it says more and has the buttons; an
 * update started there, or in the palette, goes on in the same place.
 */
export function UpdateBadge() {
  const update = useOffer();
  const updating = useStore((s) => s.updating);
  const failed = useStore((s) => s.updateFailed);
  const open = useStore((s) => s.updateOpen);
  if (!update && !updating && !failed) return null;
  const latest = update?.latest ?? "";
  const label = updating
    ? stepLabel(updating, latest).replace(/…$/, "")
    : failed
      ? "nit didn't update"
      : `nit ${latest} is out`;
  return (
    <Popover.Root open={open} onOpenChange={(updateOpen) => setState({ updateOpen })}>
      <Tooltip label={label} side="top">
        <Popover.Trigger
          className={`flex h-5 shrink-0 items-center gap-1 rounded-chip px-1.5 text-micro font-medium outline-none focus-visible:shadow-focus-field ${
            failed && !updating ? "text-red-ink hover:bg-hover" : "text-accent-ink hover:bg-hover"
          }`}
        >
          {updating ? (
            <Spinner className="size-3" />
          ) : failed ? (
            <WarningCircle width={12} height={12} />
          ) : (
            <ArrowUpCircle width={12} height={12} />
          )}
          <span className="@max-lg/status:sr-only">{updating ? "Updating" : "Update"}</span>
        </Popover.Trigger>
      </Tooltip>
      <StatusPopup className="w-[min(300px,calc(100vw-16px))] p-3">
        {updating ? <Progress /> : failed ? <Failed reason={failed} /> : <Offer />}
      </StatusPopup>
    </Popover.Root>
  );
}

function Offer() {
  const update = useOffer();
  const updates = useService(IUpdateService);
  if (!update) return null;
  const { current, latest, install } = update;
  return (
    <>
      <Title>nit {latest} is out</Title>
      <PopupDetail>
        {install === "source"
          ? `This nit is built from source: ${FROM_SOURCE}`
          : installsItself(update)
            ? "It installs itself when no AI job is running."
            : `You have ${current}.`}
      </PopupDetail>
      <PopupActions>
        <Button
          tone="ghost"
          onClick={() => {
            setState({ updateOpen: false });
            updates.showNotes(current, latest, true);
          }}
        >
          What's new
        </Button>
        {install === "source" ? null : (
          <Button tone="primary" onClick={() => updates.startUpdate()}>
            Update and restart
          </Button>
        )}
      </PopupActions>
    </>
  );
}

function Progress() {
  const updating = useStore((s) => s.updating);
  const latest = useOffer()?.latest ?? "";
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const tick = disposableInterval(() => {
      if (document.visibilityState === "visible") setNow(Date.now());
    }, 1000);
    return () => tick.dispose();
  }, []);
  if (!updating) return null;
  const { stage, done, total, since } = updating;
  return (
    <>
      <div className="flex items-baseline justify-between gap-3">
        <Title>{stepLabel(updating, latest)}</Title>
        <span className="shrink-0 text-caption text-ink-3 tabular-nums">{running(since, now)}</span>
      </div>
      {stage === "download" && total ? (
        <span aria-hidden className="mt-2.5 mb-2 block h-1 overflow-hidden bg-field">
          <span
            className="block h-full origin-left bg-accent transition-transform duration-150"
            style={{ scale: `${Math.min(1, done / total)} 1` }}
          />
        </span>
      ) : null}
      <PopupDetail>This page reloads when it's done.</PopupDetail>
    </>
  );
}

function Failed({ reason }: { reason: string }) {
  const updates = useService(IUpdateService);
  return (
    <>
      <Title>nit didn't update</Title>
      <PopupDetail>{reason}</PopupDetail>
      <PopupActions>
        <Button onClick={() => updates.startUpdate()}>Try again</Button>
      </PopupActions>
    </>
  );
}

/** Version numbers line up in figures of one width. */
const Title = ({ children }: { children: ReactNode }) => (
  <PopupTitle className="min-w-0 tabular-nums">{children}</PopupTitle>
);

const PROGRESS_EVERY_MS = 2000;

/** While nit updates, asks how it goes: a page with no live connection hears of it no other way. */
export function useUpdateProgress() {
  const updates = useService(IUpdateService);
  const updating = useStore((s) => s.updating !== null);
  useEffect(() => {
    if (!updating) return;
    void updates.loadStatus();
    const asking = disposableInterval(() => void updates.loadStatus(), PROGRESS_EVERY_MS);
    return () => asking.dispose();
  }, [updating, updates]);
}
