import { expect, onRequest, test } from "../test.ts";

test("opening a pull request says what is being done, Esc goes back to the list, and its review takes over", async ({
  shop,
  nit,
  github,
  page,
}) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = new URL(page.url()).pathname.split("/")[2];
  github.waiting.push({ number: 23, title: "Totals round to cents", repo: repo.name });

  // The first time it gets no further than its first step; the next, it opens.
  const finding = { start: "Finding pull request #23" };
  const found = { done: "Finding pull request #23", detail: "feat → main", ms: 600 };
  const operation = (id: string, o: object) => ({
    id,
    kind: "open-review",
    state: "running",
    steps: [finding],
    result: null,
    problem: null,
    createdAt: 0,
    updatedAt: 0,
    ...o,
  });
  const opened = [
    operation("op_1", {}),
    operation("op_2", { state: "succeeded", steps: [finding, found], result: { id: review } }),
  ];
  let opens = 0;
  await onRequest(page, "POST", "**/api/v1/opens", async (route) => {
    await route.fulfill({ status: 202, json: { operation: operation(`op_${++opens}`, {}) } });
  });
  // How each goes, told on its topic as nit tells it.
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((message) => {
      const frame = JSON.parse(String(message));
      const told = frame.type === "subscribe" && opened.find((o) => frame.topic === `operation:${o.id}`);
      if (!told) return server.send(message);
      ws.send(JSON.stringify({ type: "subscribed", topic: frame.topic, resumed: false }));
      ws.send(
        JSON.stringify({
          type: "event",
          topic: frame.topic,
          cursor: "1",
          event: { type: "operation", operation: told },
        }),
      );
    });
  });

  await page.goto(nit.url);
  // nit keeps what it read for 30 seconds, and a test before this one may have opened the Launchpad.
  await page.getByRole("button", { name: /^Refresh/ }).click();
  const title = page.locator("[data-row] button[data-open]").filter({ hasText: "Totals round to cents#23" });

  await title.click();
  await expect(page.locator(".loader")).toContainText("Finding pull request #23");
  await page.keyboard.press("Escape");
  await expect(page.locator(".loader")).toHaveCount(0);

  await title.click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("a.ts");
  await expect(page.locator(".loader")).toHaveCount(0);
  // Its page took the steps it was opened with, so a reload doesn't show them again.
  expect(await page.evaluate(() => sessionStorage.getItem("nit.opened"))).toBeNull();
});
