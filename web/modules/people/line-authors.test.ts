import { describe, expect, test } from "bun:test";
import type { LineAuthors } from "~/shared/server/repo";
import {
  authorOf,
  blameLabel,
  isSamePerson,
  linesByPerson,
  MOST_PICKED,
  mentions,
  pickedAt,
  pickedIndexes,
  pickedRuns,
  rowMarks,
  toggled,
} from "./line-authors";

const ada = { name: "Ada", handle: null, email: "ada@acme.io", role: null };
const bob = { name: "Bob", handle: "@bob", email: "1+bob@users.noreply.github.com", role: "you" as const };
const commitOf = (person: number) => {
  const commit = authors.commits.find((c) => c.person === person);
  if (!commit) throw new Error(`no commit for person ${person}`);
  return commit;
};

const authors: LineAuthors = {
  people: [ada, bob],
  commits: [
    { sha: "a".repeat(40), subject: "Ada's", at: 1, person: 0 },
    { sha: "b".repeat(40), subject: "Bob's", at: 2, person: 1 },
  ],
  new: [
    { line: 1, lines: 2, commit: 0 },
    { line: 3, lines: 1, commit: null },
    { line: 4, lines: 3, commit: 1 },
  ],
  old: [{ line: 10, lines: 1, commit: 1 }],
  cut: false,
  slow: false,
};

describe("who wrote which line", () => {
  test("a line's author is found in its side's runs, and none outside them", () => {
    expect(authorOf(authors, "additions", 2)).toEqual({ person: 0, commit: commitOf(0) });
    expect(authorOf(authors, "additions", 3)).toEqual({ uncommitted: true });
    expect(authorOf(authors, "additions", 6)).toMatchObject({ person: 1 });
    expect(authorOf(authors, "additions", 7)).toBeNull();
    expect(authorOf(authors, "deletions", 10)).toMatchObject({ person: 1 });
    expect(authorOf(authors, "deletions", 2)).toBeNull();
  });

  test("the lines on screen are counted by person, the most first, with those not committed apart", () => {
    const rows = [1, 2, 3, 4, 5, 6, 9].map((line) => ({ side: "additions" as const, line }));
    expect(linesByPerson(authors, [...rows, { side: "deletions", line: 10 }])).toEqual({
      people: [
        { person: 1, lines: 4 },
        { person: 0, lines: 2 },
      ],
      uncommitted: 1,
      lines: 7,
    });
  });

  test("a line says who and how long ago, You for you, or that it isn't committed", () => {
    const when = () => "3d ago";
    expect(blameLabel(authors, { person: 0, commit: commitOf(0) }, when)).toBe("Ada · 3d ago");
    expect(blameLabel(authors, { person: 1, commit: commitOf(1) }, when)).toBe("You · 3d ago");
    expect(blameLabel(authors, { uncommitted: true }, when)).toBe("Not committed yet");
  });
});

describe("picking people", () => {
  test("one person is one by login, then email, then name, in any case", () => {
    expect(
      isSamePerson({ name: "Bob B", handle: "@Bob", email: null }, { name: "x", handle: "@bob", email: null }),
    ).toBe(true);
    // Two logins that differ are two people, whatever their names.
    expect(
      isSamePerson({ name: "Bob", handle: "@bob", email: null }, { name: "Bob", handle: "@bob2", email: null }),
    ).toBe(false);
    expect(isSamePerson({ name: "A", handle: null, email: "Ada@Acme.io" }, { ...ada, name: "Ada L" })).toBe(true);
    expect(isSamePerson({ name: " ada ", handle: "@ada", email: null }, ada)).toBe(true);
  });

  test("picking again lets go, and the oldest goes past the most that have colours", () => {
    const one = toggled([], ada);
    expect(pickedAt(one, { ...ada, name: "ADA" })).toBe(0);
    expect(toggled(one, ada)).toEqual([]);
    let many = one;
    for (let i = 0; i < MOST_PICKED; i++) many = toggled(many, { name: `P${i}`, handle: null, email: null });
    expect(many).toHaveLength(MOST_PICKED);
    expect(pickedAt(many, ada)).toBe(-1);
  });

  test("the picked are copied by their logins, or their names", () => {
    expect(mentions([bob, ada, { name: "@acme/web", handle: "@acme/web", email: null }])).toBe("@bob Ada @acme/web");
  });
});

describe("marking the diff", () => {
  const add = (...lines: number[]) => lines.map((line) => ({ side: "additions" as const, line }));
  const when = () => "3d ago";

  test("a picked person's lines take their colour, and the one pointed at a plain one", () => {
    const picked = pickedIndexes(authors, [{ name: "x", handle: "@bob", email: null }]);
    expect(picked).toEqual([-1, 0]);
    const marks = rowMarks(authors, add(1, 3, 4), { picked, pointed: 0, withLabels: false });
    expect(marks.map((m) => m.who)).toEqual(["p", null, "0"]);
    expect(marks.every((m) => m.label === null)).toBe(true);
  });

  test("blame names a run once, at its start, and again after a gap or on the other side", () => {
    const rows = [...add(1, 2, 3, 4, 5), { side: "deletions" as const, line: 10 }, ...add(6)];
    const labels = rowMarks(authors, rows, { picked: [-1, -1], pointed: -1, withLabels: true, when }).map(
      (m) => m.label,
    );
    expect(labels).toEqual(["Ada · 3d ago", null, "Not committed yet", "You · 3d ago", null, "You · 3d ago", null]);
    // Line 6 after a fold above it says who again.
    expect(rowMarks(authors, add(4, 6), { picked: [], pointed: -1, withLabels: true, when })[1]?.label).toBe(
      "You · 3d ago",
    );
  });

  test("the minimap gets each picked person's runs of lines on screen", () => {
    const rows = [...add(1, 2, 4, 5, 6), { side: "deletions" as const, line: 10 }];
    expect(pickedRuns(authors, rows, [1, 0])).toEqual([
      { side: "additions", start: 1, end: 2, at: 1 },
      { side: "additions", start: 4, end: 6, at: 0 },
      { side: "deletions", start: 10, end: 10, at: 0 },
    ]);
  });
});
