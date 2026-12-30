import { expect, test } from "bun:test";
import { fakeToasts } from "./fake-toasts";
import { ClipboardService, createToasts, NotificationService } from "./notification-service";

test("an undoable toast can be undone once, from the toast or after it, and closes when undone", () => {
  const { manager, toasts: added, closed } = fakeToasts();
  const notifications = new NotificationService(manager);
  let undone = 0;
  expect(notifications.canUndo).toBe(false);
  notifications.info("Comment deleted", () => undone++);
  expect(notifications.canUndo).toBe(true);
  notifications.undoLast();
  notifications.undoLast();
  expect(undone).toBe(1);
  expect(closed).toEqual(["toast-1"]);
  expect(notifications.canUndo).toBe(false);
  expect(added[0]).toMatchObject({ title: "Comment deleted", timeout: 4000, data: { kind: "undo" } });
});

test("Try again closes its error and runs, and the same failure is news again", () => {
  const { manager, toasts: added, closed } = fakeToasts();
  const notifications = new NotificationService(manager);
  const fail = () => notifications.error("#31 didn't open", { why: "No network", again: fail });
  fail();
  fail(); // still on screen
  expect(added).toHaveLength(1);
  expect(added[0]).toMatchObject({ description: "No network", actionProps: { children: "Try again" } });
  added[0]?.actionProps?.onClick?.();
  expect(closed).toEqual(["toast-1"]);
  expect(added).toHaveLength(2);
});

test("an error stays longer and is marked; a notice carries its button", () => {
  const { manager, toasts: added } = fakeToasts();
  const notifications = new NotificationService(manager);
  let opened = false;
  notifications.error("nit isn't running");
  notifications.notify("Review posted", {
    label: "Open",
    run: () => {
      opened = true;
    },
  });
  expect(added[0]).toMatchObject({ timeout: 8000, data: { kind: "error" } });
  added[1]?.actionProps?.onClick?.();
  expect(added[1]).toMatchObject({ timeout: 6000 });
  expect(opened).toBe(true);
});

function setUp(writeText: () => Promise<void>, isCommandCopied: boolean) {
  const { manager, titles: toasts } = fakeToasts();
  const clipboard = new ClipboardService(new NotificationService(manager), {
    writeText,
    copyByCommand: () => isCommandCopied,
  });
  return { clipboard, toasts };
}

test("a copy says so; a refused one falls back to the older way, and says when that fails too", async () => {
  const first = setUp(async () => {}, false);
  first.clipboard.copy("x", "the path");
  const refused = async () => {
    throw new Error("no permission");
  };
  const second = setUp(refused, true);
  second.clipboard.copy("x", "the name");
  const third = setUp(refused, false);
  third.clipboard.copy("x", "the name");
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect([...first.toasts, ...second.toasts, ...third.toasts]).toEqual([
    "Copied the path",
    "Copied the name",
    "Couldn't copy to the clipboard.",
  ]);
});

test("a quiet write says nothing, and answers whether it copied", async () => {
  const refused = async () => {
    throw new Error("no permission");
  };
  const copied = setUp(async () => {}, false);
  const byCommand = setUp(refused, true);
  const failed = setUp(refused, false);
  expect(await copied.clipboard.write("x")).toBe(true);
  expect(await byCommand.clipboard.write("x")).toBe(true);
  expect(await failed.clipboard.write("x")).toBe(false);
  expect([...copied.toasts, ...byCommand.toasts, ...failed.toasts]).toEqual([]);
});

test("what is said before the toasts are on the page shows once they are, unless it was taken back", () => {
  const toasts = createToasts();
  const notifications = new NotificationService(toasts);
  notifications.notify("The keychain waits");
  notifications.error("Couldn't save");
  notifications.retractError("Couldn't save");
  const shown: unknown[] = [];
  const draw = () => toasts[" subscribe"](({ options }) => shown.push(options.title));
  const stop = draw();
  expect(shown).toEqual(["The keychain waits"]);
  notifications.notify("Copied");
  expect(shown).toEqual(["The keychain waits", "Copied"]);
  // Drawn again: nothing is said twice.
  stop();
  draw();
  expect(shown).toHaveLength(2);
});
