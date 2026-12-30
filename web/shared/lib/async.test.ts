import { expect, test } from "bun:test";
import { eachOf, settledWithin } from "./async";
import { noop } from "./lifecycle";

const after = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test("waiting for work ends when all of it is done, one that failed included", async () => {
  let isDone = false;
  const slow = after(20).then(() => {
    isDone = true;
  });
  await settledWithin([slow, Promise.reject(new Error("no answer"))], 5_000);
  expect(isDone).toBe(true);
});

test("work that never ends is waited for no longer than it's given", async () => {
  const startedAt = performance.now();
  await settledWithin([new Promise(noop)], 20);
  expect(performance.now() - startedAt).toBeLessThan(1_000);
});

test("each item runs once, in order, with at most the given number at a time", async () => {
  const started: number[] = [];
  const finished: number[] = [];
  let active = 0;
  let mostActive = 0;
  await eachOf([0, 1, 2, 3, 4, 5], 2, async (item) => {
    started.push(item);
    active++;
    mostActive = Math.max(mostActive, active);
    await after(item % 2 === 0 ? 10 : 1);
    active--;
    finished.push(item);
  });
  expect(started).toEqual([0, 1, 2, 3, 4, 5]);
  expect([...finished].sort()).toEqual([0, 1, 2, 3, 4, 5]);
  expect(mostActive).toBe(2);
});

test("eachOf does nothing for no items or no workers", async () => {
  let calls = 0;
  await eachOf([], 3, async () => {
    calls++;
  });
  await eachOf([1, 2], 0, async () => {
    calls++;
  });
  expect(calls).toBe(0);
});
