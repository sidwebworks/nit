import { useIsAiLocked } from "~/modules/ai/license-service";
import { available } from "~/modules/commands/actions";
import { IActionRegistry } from "~/shared/services/action-registry";
import { useService, useServices } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Tooltip } from "~/ui/Tooltip";

/** What the bar offers, in order: an action's id and its word here. */
const ACTIONS = [
  { id: "comment", word: "Comment" },
  { id: "suggest", word: "Suggest" },
  { id: "ask", word: "Ask AI" },
] as const;

/**
 * With more than one line selected, a bar at the foot of the diff
 * says how many and offers what to do with them. Each is the palette's action, with its key.
 */
export function SelectionBar() {
  const services = useServices();
  const registry = useService(IActionRegistry);
  const lines = useStore((s) => {
    if (!s.anchor || !s.cursor || s.editing || s.asking || s.suggesting) return 0;
    if (s.anchor.side !== s.cursor.side) return 2;
    return Math.abs(s.cursor.line - s.anchor.line) + 1;
  });
  const locked = useIsAiLocked();
  if (lines < 2) return null;
  const actions = ACTIONS.flatMap(({ id, word }) => {
    const action = registry.actions.find((a) => a.id === id);
    return action && available(action, services) ? [{ action, word }] : [];
  });
  if (!actions.length) return null;
  return (
    // About the selected lines: pressing it mustn't let them go (useQuietingClicks), or the bar is
    // gone before its click lands.
    <div
      data-about-cursor=""
      className="pointer-events-none absolute inset-x-0 bottom-[calc(1rem+var(--standing-room,0px))] z-20 flex justify-center"
    >
      <div className="pop pointer-events-auto starting:scale-97 starting:opacity-0 flex h-8 items-center gap-0.5 rounded-card bg-overlay py-1 pr-1 pl-3 shadow-pop">
        <span className="mr-1.5 text-caption text-ink-3 tabular-nums">{lines} lines</span>
        {actions.map(({ action, word }) => (
          <Tooltip key={action.id} label={action.label} action={action.id} side="top">
            <button
              type="button"
              onClick={() => action.run(services)}
              className="flex h-6 items-center gap-1.5 rounded-control px-2 text-caption font-medium text-ink-2 hover:bg-hover hover:text-ink active:scale-97 [&_svg]:size-3.5"
            >
              {action.icon}
              {word}
              {action.id === "ask" && locked ? <span className="text-ink-3">· Pro</span> : null}
            </button>
          </Tooltip>
        ))}
      </div>
    </div>
  );
}
