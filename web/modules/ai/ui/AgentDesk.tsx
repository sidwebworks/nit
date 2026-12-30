import { Popover } from "@base-ui/react/popover";
import { useState } from "react";
import { isYours } from "~/modules/comments/drafts";
import { MCP_AGENTS, suggestedMcpAgent } from "~/shared/lib/mcp-agents";
import { counted } from "~/shared/lib/words";
import type { Draft } from "~/shared/server/wire";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { type State, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Copy, Plugs, PlugsConnected } from "~/ui/icons";
import { statusItem } from "~/ui/marks";
import { Select } from "~/ui/Select";
import { PopupTitle, StatusPopup } from "~/ui/StatusPopover";
import { Tooltip } from "~/ui/Tooltip";
import { ILicenseService, useIsAiLocked } from "../license-service";

/** What to tell an agent with nit's tools: its `comments` tool answers it. */
const ASK_AGENT =
  "Work through my open comments in nit. Change the code, then reply under each comment with what you changed.";

/** Waits on your coding agent: as the server's `Draft::for_agent` reads it. */
const isForAgent = (d: Draft) => isYours(d) && !d.replyTo && d.replies?.at(-1)?.from !== "agent";

/** The one you are writing isn't its yet. */
const leftFor = (s: Pick<State, "drafts" | "editing">) =>
  s.drafts.filter((d) => isForAgent(d) && d.id !== s.editing).length;

/**
 * Your coding agent in the review's footer: how many comments it has left, and how to hand them
 * over. Only a count, so the footer keeps one row.
 */
export function AgentDesk() {
  const listening = useStore((s) => s.desk.listening);
  const left = useStore(leftFor);
  const prefs = useStore((s) => s.prefs);
  const [open, setOpen] = useState(false);
  const [agent, setAgent] = useState(() => suggestedMcpAgent(prefs));
  const label = listening
    ? left
      ? `Your agent is working through comments: ${counted(left, "comment")} left`
      : "Your agent is working through comments"
    : "Let your coding agent work through comments";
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
      <StatusPopup className="w-[min(380px,calc(100vw-16px))] p-3">
        <Connect listening={listening} left={left} agent={agent} setAgent={setAgent} />
      </StatusPopup>
    </Popover.Root>
  );
}

function Connect({
  listening,
  left,
  agent,
  setAgent,
}: {
  listening: boolean;
  left: number;
  agent: string;
  setAgent: (agent: string) => void;
}) {
  const clipboard = useService(IClipboardService);
  const license = useService(ILicenseService);
  const locked = useIsAiLocked();
  const picked = MCP_AGENTS.find((a) => a.value === agent) ?? MCP_AGENTS[0];
  return (
    <>
      <PopupTitle>
        {listening ? "Your agent is working through comments" : "Work through comments with your agent"}
      </PopupTitle>
      <Popover.Description className="mt-1 text-caption text-pretty text-ink-3">
        {listening
          ? left
            ? `${counted(left, "comment")} left. It replies under each one: resolve a comment when done, or reply to send it back.`
            : "It replies under each comment. New comments reach it once you're done writing them."
          : left
            ? `${counted(left, "open comment")} ready for your agent. It reads them here, changes the code, and replies under each one.`
            : "Write a comment first. Your agent can then read it here, change the code, and reply under it."}
      </Popover.Description>
      {listening || !picked ? null : (
        <>
          <div className="mt-3 flex items-center gap-2">
            <span className="text-caption text-ink-3">Your agent</span>
            <Select label="Your agent" value={agent} options={MCP_AGENTS} onChange={setAgent} />
          </div>
          <p className="mt-3 text-caption text-ink-3">
            1. Add nit's tools to {picked.label}, once:
            <span className="ml-1 text-ink-2">
              {picked.byHand ? "add this as an MCP server." : "run this in a terminal."}
            </span>
          </p>
          <Line text={picked.add} mono onCopy={() => clipboard.copy(picked.add, "the command")} />
          <p className="mt-3 text-caption text-pretty text-ink-3">2. Paste this into {picked.label}:</p>
          <Line text={ASK_AGENT} onCopy={() => clipboard.copy(ASK_AGENT, "the prompt for your agent")} />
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
      <span
        className={`min-w-0 flex-1 text-body leading-snug wrap-anywhere text-ink ${mono ? "font-mono text-caption" : ""}`}
      >
        {text}
      </span>
      <Button tone="ghost" size="sm" className="shrink-0" onClick={onCopy}>
        <Copy width={14} height={14} /> Copy
      </Button>
    </div>
  );
}
