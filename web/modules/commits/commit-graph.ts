import type { Commit, CommitFile } from "~/shared/server/repo";

/**
 * One row of the graph. Lanes are counted from the left. `past` go straight by, `into` come down
 * and end at this commit, and `out` leave it for the commits it was made on.
 */
export type GraphRow = { lane: number; past: number[]; into: number[]; out: number[] };
export type Graph = { rows: GraphRow[]; lanes: number /** The lanes still open under the last row. */; open: number[] };

/**
 * Which lane each commit is on, the newest first. A commit's first parent keeps its lane, so the
 * branch's own work is one straight line and what was merged into it runs beside. Commits that
 * aren't listed are all one place, below the last row: the base.
 */
export function commitGraph(commits: readonly Pick<Commit, "sha" | "parents">[]): Graph {
  const listed = new Set(commits.map((c) => c.sha));
  /** For each lane, the commit it is on its way to. */
  const lanes: (string | null)[] = [];
  /** The lanes on their way to each commit, lowest first: found without going over every lane. */
  const waiting = new Map<string, number[]>();
  /** Lanes that came free, lowest on top; one taken again since is passed over when it comes up. */
  const freed = new LowestFirst();
  const free = () => {
    for (let at = freed.take(); at !== undefined; at = freed.take()) if (lanes[at] === null) return at;
    return lanes.push(null) - 1;
  };
  const sendOn = (at: number, to: string) => {
    lanes[at] = to;
    const on = waiting.get(to);
    if (!on) waiting.set(to, [at]);
    else on.splice(insertionPoint(on, at), 0, at);
  };
  let most = 1;
  const rows = commits.map(({ sha, parents }): GraphRow => {
    const into = waiting.get(sha) ?? [];
    waiting.delete(sha);
    const lane = into[0] ?? free();
    const past: number[] = [];
    for (let i = 0; i < lanes.length; i++) if (lanes[i] !== null && lanes[i] !== sha) past.push(i);
    for (const i of into) {
      lanes[i] = null;
      freed.add(i);
    }
    const out = parents.map((parent, i) => {
      const to = listed.has(parent) ? parent : "base";
      // The first parent always goes on in its own lane, though another may be on its way there too.
      const going = i === 0 ? undefined : waiting.get(to)?.[0];
      if (going !== undefined) return going;
      const at = i === 0 ? lane : free();
      sendOn(at, to);
      return at;
    });
    most = Math.max(most, lane + 1, lanes.length);
    return { lane, past, into, out: [...new Set(out)] };
  });
  return { rows, lanes: most, open: lanes.flatMap((to, i) => (to !== null ? [i] : [])) };
}

/** Where `n` goes in the ascending `sorted`. */
function insertionPoint(sorted: readonly number[], n: number) {
  let [lo, hi] = [0, sorted.length];
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    const at = sorted[mid];
    if (at !== undefined && at < n) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** Numbers taken lowest first (a binary heap). */
class LowestFirst {
  private readonly heap: number[] = [];

  add(n: number) {
    const heap = this.heap;
    let at = heap.push(n) - 1;
    while (at > 0) {
      const up = (at - 1) >> 1;
      const parent = heap[up];
      const node = heap[at];
      if (parent === undefined || node === undefined || parent <= node) break;
      heap[up] = node;
      heap[at] = parent;
      at = up;
    }
  }

  take(): number | undefined {
    const heap = this.heap;
    const top = heap[0];
    const last = heap.pop();
    if (!heap.length || last === undefined) return top;
    heap[0] = last;
    for (let at = 0; ; ) {
      const [l, r] = [2 * at + 1, 2 * at + 2];
      let low = at;
      let lowValue = heap[low];
      if (lowValue === undefined) break;
      const left = heap[l];
      if (l < heap.length && left !== undefined && left < lowValue) {
        low = l;
        lowValue = left;
      }
      const right = heap[r];
      if (r < heap.length && right !== undefined && right < lowValue) {
        low = r;
        lowValue = right;
      }
      if (low === at) break;
      const top = heap[at];
      if (top === undefined) break;
      heap[low] = top;
      heap[at] = lowValue;
      at = low;
    }
    return top;
  }
}

/** Changed lines after which a file isn't drawn inside its commit. */
export const TOO_LONG = 3000;
/** How many changed lines a commit shows before you ask for more. */
const READABLE = 400;

/** The files that are open when a commit is: from the first, as many as can be read without a wait. */
export function openAtFirst(files: readonly CommitFile[]): Set<string> {
  const open = new Set<string>();
  let lines = 0;
  for (const f of files) {
    lines += f.add + f.del;
    if (lines > READABLE) break;
    open.add(f.path);
  }
  return open;
}
