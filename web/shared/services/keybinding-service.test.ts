import { expect, test } from "bun:test";
import type { ConfigSetting } from "../server/nit";
import { type KeybindingApi, KeybindingService } from "./keybinding-service";

const comment = { id: "comment", keys: ["c"] };
const reload = { id: "reload", keys: ["r"] };
const reply = { id: "reply", keys: ["r"] };

function setUp(answer: (key: string, value: unknown) => Promise<unknown>) {
  const sent: [string, unknown][] = [];
  const api = {
    configListing: async () => ({ entries: [], problems: [] }),
    setConfig: async (key: string, value: unknown) => {
      sent.push([key, value]);
      return answer(key, value) as Promise<ConfigSetting>;
    },
  } as unknown as KeybindingApi;
  const keybindings = new KeybindingService(api, { actions: [comment, reload, reply] });
  return { keybindings, sent };
}

test("a binding set back to its default uses the action's own key again", async () => {
  const { keybindings, sent } = setUp(async (key, value) =>
    value ? { key, value, from: "user" } : { key, value: null },
  );
  await keybindings.setKeys("comment", ["h"]);
  expect(keybindings.getKeys(comment)).toEqual(["h"]);
  expect(keybindings.keysOf("comment")).toEqual(["h"]);
  // A removed [keys] entry isn't listed any more, so nit answers it with a null value.
  await keybindings.setKeys("comment", null);
  expect(keybindings.getKeys(comment)).toEqual(["c"]);
  expect(sent.at(-1)).toEqual(["keys.comment", null]);
});

test("a hint names its action, so two actions on one key each show their own after a rebind", async () => {
  const { keybindings } = setUp(async (key, value) => ({ key, value, from: "user" }));
  await keybindings.setKeys("reload", ["Mod+r"]);
  expect(keybindings.keysOf("reload")).toEqual(["Mod+r"]);
  expect(keybindings.keysOf("reply")).toEqual(["r"]);
  expect(keybindings.keysOf("no-such-action")).toEqual([]);
});

test("a refused binding keeps the keys before it, and the reason without the key's name", async () => {
  const { keybindings } = setUp(async () => {
    throw new Error("keys.comment: there's no such key");
  });
  await keybindings.setKeys("comment", ["x"]);
  expect(keybindings.getKeys(comment)).toEqual(["c"]);
  expect(keybindings.bindingErrors["comment"]).toBe("there's no such key");
});
