import { expect, test } from "bun:test";
import { isNewer, notesBetween, releasesOf } from "./WhatsNew";

const CHANGES = `# What's new in nit

Each release, newest first.

## 1.10.0

- Ten.

### nit Pro

- Pro ten.

## 1.9.2

- Nine two.

## 1.9.0

- Nine.
`;

test("a release's notes are its section, sub-headings and all, newest first", () => {
  const all = releasesOf(CHANGES);
  expect(all.map((r) => r.version)).toEqual(["1.10.0", "1.9.2", "1.9.0"]);
  expect(all[0]?.notes).toBe("- Ten.\n\n### nit Pro\n\n- Pro ten.");
});

test("what an update brings is every release after the one you have, up to it", () => {
  const all = releasesOf(CHANGES);
  expect(isNewer("1.10.0", "1.9.2")).toBe(true);
  expect(isNewer("1.9.2", "1.9.2")).toBe(false);
  expect(notesBetween(all, "1.9.0", "1.10.0").map((r) => r.version)).toEqual(["1.10.0", "1.9.2"]);
  expect(notesBetween(all, "1.9.2", "1.9.2")).toEqual([]);
  expect(notesBetween(all, null, "1.9.2").map((r) => r.version)).toEqual(["1.9.2", "1.9.0"]);
});
