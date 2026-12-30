import { expect, test } from "bun:test";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { ServiceAccessor } from "~/shared/state/service";
import { setState } from "~/shared/state/state";
import { actions, available } from "./actions";

const services = { get: () => ({}) } as unknown as ServiceAccessor;
const runs = (id: string) => {
  const action = actions.find((a) => a.id === id);
  if (!action) throw new Error(`no action ${id}`);
  return available(action, services);
};

test("the merge view offers Docs (F1) and Report a problem beside its own actions, and none of the review's", () => {
  setState({ view: "conflicts", browse: null });
  expect([runs("docs"), runs("report"), runs("settings")]).toEqual([true, true, true]);
  expect([runs("files"), runs("next-change")]).toEqual([false, false]);
});

test("a review with nothing in it offers Docs and Report a problem, and nothing that needs a file", () => {
  setState({ view: "review", data: {} as never, files: [], browse: null, cursor: null });
  expect([runs("docs"), runs("report"), runs("search")]).toEqual([true, true, true]);
  expect([runs("viewed"), runs("line-down")]).toEqual([false, false]);
});

test("actions.json lists every action and its keys, as the list has them", () => {
  const path = join(import.meta.dir, "actions.json");
  const lines = actions.map((a) => `  ${JSON.stringify(a.id)}: [${a.keys.map((k) => JSON.stringify(k)).join(", ")}]`);
  const now = `{\n${lines.join(",\n")}\n}\n`;
  const before = readFileSync(path, { encoding: "utf8", flag: "a+" });
  if (before !== now) writeFileSync(path, now);
  expect(before === now, "actions.json was out of date, and is written now: look it over and run the test again").toBe(
    true,
  );
});

// A hint whose id names no action shows no key, and says nothing.
test("every hint that names an action by its id names one of the list's", () => {
  const web = join(import.meta.dir, "../..");
  const ids = new Set(actions.map((a) => a.id));
  const unknown = [...new Bun.Glob("**/*.{ts,tsx}").scanSync(web)]
    .filter((file) => !file.includes(".test."))
    .flatMap((file) =>
      [...readFileSync(join(web, file), "utf8").matchAll(/\baction(?:=|: )"([a-z0-9-]+)"/g)].flatMap(([, id]) =>
        id !== undefined && !ids.has(id) ? [`${file}: ${id}`] : [],
      ),
    );
  expect(unknown).toEqual([]);
});
