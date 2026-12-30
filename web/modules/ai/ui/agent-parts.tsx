import type { AgentOutcome } from "~/shared/server/wire";
import { useEvent, useService } from "~/shared/state/service";
import { runningIdOf, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { IAgentService } from "../agent-service";

export const OUTCOME: Record<AgentOutcome["status"], { label: string; tone: string }> = {
  done: { label: "Applied", tone: "text-green-ink inset-ring inset-ring-green/45" },
  skipped: { label: "Skipped", tone: "bg-selected text-ink-2" },
  question: { label: "Answered", tone: "text-accent-ink inset-ring inset-ring-accent/45" },
};

/** Claude's note, with its `code` spans shown as code. */
export function Note({ text }: { text: string }) {
  return (
    <>
      {text.split(/(`[^`]+`)/).map((part, i) =>
        part.startsWith("`") && part.endsWith("`") && part.length > 2 ? (
          // biome-ignore lint/suspicious/noArrayIndexKey: pieces of one fixed string
          <code key={i} className="rounded-chip bg-selected px-1 font-mono text-caption text-ink">
            {part.slice(1, -1)}
          </code>
        ) : (
          part
        ),
      )}
    </>
  );
}

export function OutcomeChip({ status }: { status: AgentOutcome["status"] }) {
  const o = OUTCOME[status];
  return (
    <span className={`flex h-5 shrink-0 items-center rounded-chip px-1.5 text-micro font-medium ${o.tone}`}>
      {o.label}
    </span>
  );
}

/** Whether a stop was asked for what AI is doing now. */
function useStopping() {
  const agentService = useService(IAgentService);
  const running = useStore(runningIdOf);
  const stopping = useEvent(agentService.onDidChangeStopping, () => agentService.stopping);
  return !!running && stopping === running;
}

/** Stops what AI is doing; once asked, it says "Stopping…" until that has ended. */
export function StopButton({ tone, size }: { tone: "secondary" | "ghost"; size?: "md" | "sm" }) {
  const agentService = useService(IAgentService);
  const stopping = useStopping();
  return (
    <Button tone={tone} {...(size ? { size } : {})} disabled={stopping} onClick={agentService.stop}>
      {stopping ? "Stopping…" : "Stop"}
    </Button>
  );
}
