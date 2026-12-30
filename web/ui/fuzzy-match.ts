import { byLengthAsc, Fzf } from "fzf";

/**
 * Whether what matched reads as what was typed: each stretch of it starts a word ("ap" in
 * AgentPanel), or it is all one stretch ("anel"). Letters picked from the middle of words are not:
 * "store" is in "review.ts" that way, and in most other names.
 */
export function isClear(text: string, positions: readonly number[]) {
  const at = positions.toSorted((a, b) => a - b);
  const starts = at.filter((p, i) => {
    const previous = at[i - 1];
    return i === 0 || previous === undefined || p !== previous + 1;
  });
  if (starts.length <= 1) return true;
  return starts.every((p) => {
    const [before, here] = [text[p - 1] ?? " ", text[p] ?? ""];
    return (
      /[^\p{L}\p{N}]/u.test(before) || /[^\p{L}\p{N}]/u.test(here) || (/\p{Ll}/u.test(before) && /\p{Lu}/u.test(here))
    );
  });
}

/**
 * fzf's own algorithm (camelCase and word-boundary bonuses), best first, with the matched
 * character positions for highlighting. Clear matches alone when there are any; scattered letters
 * still find what a slip of the finger would otherwise lose.
 */
export function fuzzyMatch<T>(list: readonly T[], query: string, text: (t: T) => string, limit = Infinity) {
  if (!query) return list.map((item) => ({ item, positions: [] as number[] }));
  // fzf's option types are conditional on the item type and can't resolve for a generic T.
  const fzf = new Fzf(list as readonly unknown[], {
    selector: text as (v: unknown) => string,
    tiebreakers: [byLengthAsc],
  });
  const found = fzf.find(query).map((r) => ({ item: r.item as T, positions: [...r.positions] }));
  const clear = found.filter((r) => isClear(text(r.item), r.positions));
  return (clear.length ? clear : found).slice(0, limit);
}

/**
 * Paints matched characters with the CSS Custom Highlight API: no wrapper elements, no
 * re-render. Each `[data-hl=key]` element's text gets the positions `marks` holds for it.
 */
export function paintMatches(name: string, root: ParentNode | null, marks: Map<string, number[]>) {
  if (typeof CSS === "undefined" || !("highlights" in CSS)) return;
  const ranges: Range[] = [];
  for (const el of root?.querySelectorAll<HTMLElement>("[data-hl]") ?? []) {
    const text = el.firstChild;
    const pos = marks.get(el.dataset["hl"] ?? "");
    if (!pos?.length || text?.nodeType !== Node.TEXT_NODE) continue;
    const len = (text as Text).length;
    const sorted = pos.filter((p) => p < len).sort((a, b) => a - b);
    for (let i = 0; i < sorted.length; ) {
      const start = sorted[i];
      if (start === undefined) break;
      let j = i;
      let end = start;
      while (j + 1 < sorted.length) {
        const next = sorted[j + 1];
        if (next !== end + 1) break;
        j++;
        end = next;
      }
      const r = new Range();
      r.setStart(text, start);
      r.setEnd(text, end + 1);
      ranges.push(r);
      i = j + 1;
    }
  }
  if (ranges.length) CSS.highlights.set(name, new Highlight(...ranges));
  else CSS.highlights.delete(name);
}
