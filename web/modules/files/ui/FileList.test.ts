import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import type { State } from "~/shared/state/state";
import { getState } from "~/shared/state/state";
import { filesOf } from "./FileList";

const file = (name: string) => ({ name, type: "change", hunks: [] });

test("the files by filter stay put for a new state with the same inputs", () => {
  const base = {
    ...getState(),
    files: [file("a.ts"), file("b.ts")] as unknown as FileDiffMetadata[],
    viewed: new Set(["a.ts"]),
    drafts: [],
    github: null,
    security: null,
  } as State;
  const first = filesOf(base);
  const moved = { ...base, current: 1, cursor: { side: "additions", line: 4 } } as State;
  expect(moved).not.toBe(base);
  expect(filesOf(moved)).toBe(first);
  expect(filesOf(moved).unviewed).toEqual(["b.ts"]);
});

test("the files by filter are read again when an input changes", () => {
  const base = {
    ...getState(),
    files: [file("a.ts"), file("b.ts")] as unknown as FileDiffMetadata[],
    viewed: new Set(["a.ts"]),
    drafts: [],
    github: null,
    security: null,
  } as State;
  const first = filesOf(base);
  const changed = filesOf({ ...base, viewed: new Set(["a.ts", "b.ts"]) });
  expect(changed).not.toBe(first);
  expect(changed.unviewed).toEqual([]);
});
