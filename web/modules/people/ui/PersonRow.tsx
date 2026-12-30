import type { ReactNode } from "react";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { getState, setState, useStore, type Who } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Chip } from "~/ui/marks";
import { mentions, pickedAt, toggled } from "../line-authors";

/** A picked person's colour (tokens.css): their mark here, and their lines in the diff. */
export const whoColour = (at: number) => `var(--who-${at})`;

/** Picks a person, or lets them go. */
const toggle = (who: Who) => setState({ picked: toggled(getState().picked, who) });

/**
 * One person or team in People: a click picks them (their lines are marked in the diff in their
 * colour, and their @-name is copied with the others'), and the pointer on them marks their lines
 * while it is there. `share` is their part of the lines on screen, drawn as a bar; `after` sits
 * beside the row (a way to open it), and `children` under it.
 */
export function PersonRow({
  who,
  handle,
  tag,
  why,
  share,
  after,
  children,
}: {
  who: Who;
  handle: string | null;
  tag?: string | undefined;
  why: ReactNode;
  share?: number;
  after?: ReactNode;
  children?: ReactNode;
}) {
  const at = useStore((s) => pickedAt(s.picked, who));
  const isPicked = at >= 0;
  return (
    <li onPointerEnter={() => setState({ pointedAt: who })} onPointerLeave={() => setState({ pointedAt: null })}>
      <div className="flex items-start">
        <button
          type="button"
          aria-pressed={isPicked}
          aria-label={who.name}
          onClick={() => toggle(who)}
          className="flex min-w-0 flex-1 items-start gap-2 rounded-chip px-2 py-1 text-left text-caption leading-5 hover:bg-hover"
        >
          <span
            aria-hidden
            className={`mt-1.5 size-2 shrink-0 rounded-full ${isPicked ? "" : "ring-1 ring-line-strong ring-inset"}`}
            style={isPicked ? { background: whoColour(at) } : undefined}
          />
          <span className="min-w-0 flex-1">
            <span className="flex min-w-0 items-center gap-1.5">
              <span className="truncate font-medium text-ink">{who.name}</span>
              {handle ? <span className="truncate text-ink-3">{handle}</span> : null}
              {tag ? <Chip className="ml-auto">{tag}</Chip> : null}
            </span>
            <span className="block text-ink-2">{why}</span>
            {share !== undefined ? <ShareBar share={share} colour={isPicked ? whoColour(at) : null} /> : null}
          </span>
        </button>
        {after}
      </div>
      {children}
    </li>
  );
}

/** A part of the whole, as a bar under the row: in the person's colour once picked. */
function ShareBar({ share, colour }: { share: number; colour: string | null }) {
  return (
    <span aria-hidden className="mt-1 mb-0.5 block h-1 overflow-hidden rounded-full bg-line">
      <span
        className={`block h-full rounded-full ${colour ? "" : "bg-ink-3"}`}
        style={{ width: `${Math.max(2, Math.round(share * 100))}%`, ...(colour ? { background: colour } : {}) }}
      />
    </span>
  );
}

/** Under the pane while anyone is picked: how many, their @-names to copy, and letting them all go. */
export function PickedBar() {
  const picked = useStore((s) => s.picked);
  const clipboard = useService(IClipboardService);
  const first = picked[0];
  if (!first) return null;
  return (
    <div className="flex items-center gap-1.5 shadow-hairline-t px-3 py-2 text-caption text-ink-2">
      <span className="min-w-0 flex-1 truncate">
        {picked.length === 1 ? first.name : `${picked.length} people`} picked
      </span>
      <Button tone="secondary" size="sm" onClick={() => clipboard.copy(mentions(picked), "the @-names")}>
        Copy @-names
      </Button>
      <Button tone="ghost" size="sm" onClick={() => setState({ picked: [], pointedAt: null })}>
        Clear
      </Button>
    </div>
  );
}
