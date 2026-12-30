import { Popover } from "@base-ui/react/popover";
import { useState } from "react";
import { isYours } from "~/modules/comments/drafts";
import { counted } from "~/shared/lib/words";
import type { Draft } from "~/shared/server/wire";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { type State, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Copy, Plugs, PlugsConnected } from "~/ui/icons";
import { statusItem } from "~/ui/marks";
import { PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import { Tooltip } from "~/ui/Tooltip";
import { ILicenseService, useIsAiLocked } from "../license-service";

/** What to tell an agent with nit's tools: its `comments` tool answers it. */
const ASK_AGENT = "Work through my comments in nit";
const ADD_NIT = "claude mcp add nit -- nit mcp";

/** Waits on your coding agent: as the server's `Draft::for_agent` reads it. */
const isForAgent = (d: Draft) => isYours(d) && !d.replyTo && d.replies?.at(-1)?.from !== "agent";

/** The one you are writing isn't its yet. */
const leftFor = (s: Pick<State, "drafts" | "editing">) =>
  s.drafts.filter((d) => isForAgent(d) && d.id !== s.editing).length;

/**
 * Your coding agent in the file list's foot, on a review of your own branch: how many comments it
 * has left, and how to hand them over. Only a count, so the foot keeps one row.
 */
export function AgentDesk() {
  const listening = useStore((s) => s.desk.listening);
  const left = useStore(leftFor);
  const [open, setOpen] = useState(false);
  const label = listening
    ? left
      ? `Your agent is listening: ${counted(left, "comment")} left`
      : "Your agent is listening"
    : "Hand your comments to your coding agent";
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tooltip label={label} side="top">
        <Popover.Trigger aria-label={label} className={statusItem(listening ? "text-accent-ink" : undefined)}>
          {listening ? <PlugsConnected width={14} height={14} /> : <Plugs width={14} height={14} />}
          <span className="@max-lg/status:sr-only">
            {listening ? (left ? `${left} left` : "Agent listening") : "Agent"}
          </span>
        </Popover.Trigger>
      </Tooltip>
      <StatusPopup className="w-[min(340px,calc(100vw-16px))] p-3">
        <Connect listening={listening} left={left} />
      </StatusPopup>
    </Popover.Root>
  );
}

function Connect({ listening, left }: { listening: boolean; left: number }) {
  const clipboard = useService(IClipboardService);
  const license = useService(ILicenseService);
  const locked = useIsAiLocked();
  return (
    <>
      <PopupTitle>{listening ? "Your agent is listening" : "Hand your comments to your agent"}</PopupTitle>
      <Popover.Description className="mt-1 text-caption text-ink-3">
        {listening
          ? left
            ? `${counted(left, "comment")} left. It answers under each one: resolve it, or reply and it goes back.`
            : "New comments go to it once you're done writing them. It answers under each one."
          : "Paste this into Claude Code, Codex or Cursor, open in this folder:"}
      </Popover.Description>
      {listening ? null : (
        <>
          <Line text={ASK_AGENT} onCopy={() => clipboard.copy(ASK_AGENT, "the line for your agent")} />
          <p className="mt-3 text-caption text-ink-3">It needs nit's tools. In Claude Code, add them once:</p>
          <Line text={ADD_NIT} mono onCopy={() => clipboard.copy(ADD_NIT, "the command")} />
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

function Line({ text, mono = false, onCopy }: { text: string; mono?: boolean; onCopy: () => void }) {
  return (
    <div className="mt-2 flex items-center gap-2 rounded-control bg-inset py-1 pr-1 pl-2.5">
      <span className={`min-w-0 flex-1 truncate text-body text-ink ${mono ? "font-mono text-caption" : ""}`}>
        {text}
      </span>
      <Button tone="ghost" size="sm" onClick={onCopy}>
        <Copy width={14} height={14} /> Copy
      </Button>
    </div>
  );
}
