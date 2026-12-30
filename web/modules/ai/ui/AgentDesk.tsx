import { Popover } from "@base-ui/react/popover";
import { useState } from "react";
import { isYours } from "~/modules/comments/drafts";
import { counted } from "~/shared/lib/words";
import type { Draft } from "~/shared/server/wire";
import { IClipboardService } from "~/shared/services/notification-service";
import { openSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { type State, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Copy, Plugs, PlugsConnected } from "~/ui/icons";
import { statusItem } from "~/ui/marks";
import { PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import { Tooltip } from "~/ui/Tooltip";
import { ILicenseService, useIsAiLocked } from "../license-service";

/** What to tell an agent with nit's tools: its `comments` tool answers it. */
const ASK_AGENT = "Work through my open comments in nit";

/** Waits on your coding agent: as the server's `Draft::for_agent` reads it. */
const isForAgent = (d: Draft) => isYours(d) && !d.replyTo && d.replies?.at(-1)?.from !== "agent";

/** The one you are writing isn't its yet. */
const leftFor = (s: Pick<State, "drafts" | "editing">) =>
  s.drafts.filter((d) => isForAgent(d) && d.id !== s.editing).length;

/**
 * Your coding agent in the review's footer: only shown while it has comments to work through, or
 * while it is already working through them.
 */
export function AgentDesk() {
  const listening = useStore((s) => s.desk.listening);
  const left = useStore(leftFor);
  const [open, setOpen] = useState(false);
  if (!listening && left === 0) return null;
  const label = listening
    ? left
      ? `Your agent is working through comments: ${counted(left, "comment")} left`
      : "Your agent is working through comments"
    : `Hand ${counted(left, "comment")} to your coding agent`;
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tooltip label={label} side="top">
        <Popover.Trigger aria-label={label} className={statusItem(listening ? "text-accent-ink" : undefined)}>
          {listening ? <PlugsConnected width={14} height={14} /> : <Plugs width={14} height={14} />}
          <span className="@max-lg/status:sr-only">
            {listening ? (left ? `${left} left` : "Agent active") : "Agent"}
          </span>
        </Popover.Trigger>
      </Tooltip>
      <StatusPopup className="w-[min(330px,calc(100vw-16px))] p-3">
        <Connect
          listening={listening}
          left={left}
          onSetup={() => {
            setOpen(false);
            openSettings("mcp");
          }}
        />
      </StatusPopup>
    </Popover.Root>
  );
}

function Connect({ listening, left, onSetup }: { listening: boolean; left: number; onSetup: () => void }) {
  const clipboard = useService(IClipboardService);
  const license = useService(ILicenseService);
  const locked = useIsAiLocked();
  return (
    <>
      <PopupTitle>{listening ? "Your agent is working through comments" : "Work through comments"}</PopupTitle>
      <Popover.Description className="mt-1 text-caption text-pretty text-ink-3">
        {listening
          ? left
            ? `${counted(left, "comment")} left. It replies under each one: resolve a comment when done, or reply to send it back.`
            : "It replies under each comment. New comments reach it once you're done writing them."
          : `Copy this into your coding agent, open in this folder. It reads your ${counted(left, "open comment")}, changes the code, and replies under each one.`}
      </Popover.Description>
      {listening ? null : (
        <>
          <div className="mt-2.5 flex items-center gap-2 rounded-control bg-inset py-1.5 pr-1 pl-2.5">
            <code className="min-w-0 flex-1 font-mono text-caption text-ink">{ASK_AGENT}</code>
            <Button
              tone="secondary"
              size="sm"
              className="shrink-0"
              onClick={() => clipboard.copy(ASK_AGENT, "the prompt for your agent")}
            >
              <Copy width={14} height={14} /> Copy
            </Button>
          </div>
          <button
            type="button"
            onClick={onSetup}
            className="mt-2.5 text-caption text-ink-3 underline-offset-2 hover:text-ink hover:underline"
          >
            Set up nit's tools in your agent
          </button>
        </>
      )}
      {locked ? (
        <div className="mt-3 flex items-center gap-2 border-t border-line pt-3">
          <span className="min-w-0 flex-1 text-caption text-ink-3">
            nit's tools for your agent are part of nit Pro.
          </span>
          <Button tone="secondary" size="sm" onClick={() => license.openProSettings()}>
            nit Pro
          </Button>
        </div>
      ) : null}
    </>
  );
}
