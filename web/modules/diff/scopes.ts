import type { Symbol as Sym } from "~/shared/server/code";

/**
 * A file's scopes, outermost first (by first line, the longer first), indexed by how far down each
 * range of them reaches: the scope a line is in is found by halving, not by going over every
 * function of a long file at each scroll. A scope's first line is never below its name's line.
 */
export class Scopes {
  readonly sorted: readonly Sym[];
  /** A segment tree over `sorted`: for each node, the furthest line its scopes reach. */
  private readonly reach: number[];
  private readonly leaves: number;

  constructor(symbols: readonly Sym[]) {
    this.sorted = symbols.toSorted((a, b) => a.line - b.line || b.endLine - a.endLine);
    let leaves = 1;
    while (leaves < this.sorted.length) leaves *= 2;
    this.leaves = leaves;
    this.reach = new Array<number>(2 * leaves).fill(Number.NEGATIVE_INFINITY);
    for (const [i, s] of this.sorted.entries()) this.reach[leaves + i] = s.endLine;
    for (let i = leaves - 1; i > 0; i--)
      this.reach[i] = Math.max(
        this.reach[2 * i] ?? Number.NEGATIVE_INFINITY,
        this.reach[2 * i + 1] ?? Number.NEGATIVE_INFINITY,
      );
  }

  /** The outermost scope that starts below line `after` and holds `line`, of those that `fit`. */
  first(after: number, line: number, fits: (s: Sym) => boolean): Sym | undefined {
    const to = this.startingBy(line);
    for (let i = this.find(this.startingBy(after), to, line, true); i !== -1; i = this.find(i + 1, to, line, true)) {
      const scope = this.sorted[i];
      if (scope && fits(scope)) return scope;
    }
    return undefined;
  }

  /** The innermost scope that holds `line`, of those that `fit`. */
  last(line: number, fits: (s: Sym) => boolean): Sym | undefined {
    for (let i = this.find(0, this.startingBy(line), line, false); i !== -1; i = this.find(0, i, line, false)) {
      const scope = this.sorted[i];
      if (scope && fits(scope)) return scope;
    }
    return undefined;
  }

  /** How many scopes start at or above `line`. */
  private startingBy(line: number) {
    let [lo, hi] = [0, this.sorted.length];
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      const scope = this.sorted[mid];
      if (scope && scope.line <= line) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  /** The first (or with `forward` false, the last) index in [from, to) whose scope reaches `line`; -1 for none. */
  private find(from: number, to: number, line: number, forward: boolean, node = 1, lo = 0, hi = this.leaves): number {
    if (hi <= from || to <= lo || (this.reach[node] ?? Number.NEGATIVE_INFINITY) < line) return -1;
    if (hi - lo === 1) return lo;
    const mid = (lo + hi) >>> 1;
    const left = () => this.find(from, to, line, forward, 2 * node, lo, mid);
    const right = () => this.find(from, to, line, forward, 2 * node + 1, mid, hi);
    if (forward) {
      const found = left();
      return found !== -1 ? found : right();
    }
    const found = right();
    return found !== -1 ? found : left();
  }
}
