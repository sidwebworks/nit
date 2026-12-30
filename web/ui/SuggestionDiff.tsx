/** How much two lines share at the start and at the end, so only the changed middle is marked. */
function measureSharedEnds(a: string, b: string) {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  return { start, end };
}

/** One line of the diff; `mark` is the changed middle, drawn stronger, as GitHub does. */
function Row({ text, kind, mark }: { text: string; kind: "old" | "new"; mark?: { start: number; end: number } }) {
  const old = kind === "old";
  const changed = mark && mark.start < text.length - mark.end;
  return (
    <div className={`flex pr-3 whitespace-pre ${old ? "bg-red-tint text-ink-2" : "bg-green-tint text-ink"}`}>
      <span className={`w-7 shrink-0 select-none pl-3 ${old ? "text-red" : "text-green"}`}>{old ? "−" : "+"}</span>
      {changed ? (
        <span>
          {text.slice(0, mark.start)}
          <span
            className={`rounded-chip ${old ? "bg-[color-mix(in_oklch,var(--red)_28%,transparent)]" : "bg-[color-mix(in_oklch,var(--green)_28%,transparent)]"}`}
          >
            {text.slice(mark.start, text.length - mark.end)}
          </span>
          {text.slice(text.length - mark.end)}
        </span>
      ) : (
        text || " "
      )}
    </div>
  );
}

/**
 * The lines a suggestion replaces in red, the new ones in green, as wide as what holds them.
 * When old and new have the same number of lines, each pair marks just what changed.
 */
export function SuggestionLines({ before, after }: { before: string[]; after: string[] }) {
  const paired = before.length === after.length;
  const marks = paired
    ? before.map((b, i) => {
        const next = after[i];
        return next === undefined ? undefined : measureSharedEnds(b, next);
      })
    : [];
  return (
    <div className="overflow-x-auto overscroll-x-none font-mono text-body leading-5">
      {/* As wide as the longest line, so each line's wash goes on when you scroll sideways. */}
      <div className="w-max min-w-full">
        {before.map((l, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: a fixed list of lines; position is the identity
          <Row key={`b${i}`} text={l} kind="old" {...(marks[i] ? { mark: marks[i] } : {})} />
        ))}
        {after.map((l, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: a fixed list of lines; position is the identity
          <Row key={`a${i}`} text={l} kind="new" {...(marks[i] ? { mark: marks[i] } : {})} />
        ))}
      </div>
    </div>
  );
}

/** A suggested change inside a message's text, as GitHub draws it: a box of its own. */
export function SuggestionDiff({ before, after }: { before: string[]; after: string[] }) {
  return (
    <div className="mt-2.5 overflow-hidden rounded-control bg-inset">
      <div className="bg-inset px-2.5 py-1 font-sans text-caption font-medium text-ink-3 shadow-hairline-b">
        Suggested change
      </div>
      <SuggestionLines before={before} after={after} />
    </div>
  );
}
