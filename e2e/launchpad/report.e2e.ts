import { expect, test } from "../test.ts";

test("an error keeps its details shut until asked, and a report of it opens GitHub's form filled in", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "total.ts": "a\n" }, { "total.ts": "b\n" });
  await page.goto(`${nit.url}/github.com/acme/elsewhere/pull/9`);
  await expect(page.getByText("acme/elsewhere #9 didn't open")).toBeVisible();

  const details = page.getByRole("button", { name: "Error details" });
  const request = page.getByText(/^POST \/api\/\S+ → \d+$/);
  await expect(request).toBeHidden();
  await details.click();
  await expect(request).toBeVisible();
  await expect(page.getByText("Pull request link")).toBeVisible();

  await page.getByRole("button", { name: "Report a problem" }).click();
  const report = page.getByRole("dialog", { name: "Report a problem" });
  await expect(report.getByRole("textbox", { name: "What happened" })).toBeFocused();
  await report.getByRole("textbox", { name: "What happened" }).fill("The link opens nothing");
  const link = report.getByRole("link", { name: "Open on GitHub" });
  const field = async (name: string) => new URL((await link.getAttribute("href")) ?? "").searchParams.get(name);
  await expect.poll(() => field("title")).toBe("The link opens nothing");
  expect(await field("template")).toBe("bug.yml");
  expect(await field("log")).toContain("Pull request link");

  // nit's log names your repositories: it goes in only once you say so.
  expect(await field("log")).not.toContain("\nLog\n");
  await report.getByRole("switch", { name: "Add nit's recent log" }).click();
  await expect.poll(() => field("log")).toContain("\nLog\n");
  await expect(report.getByRole("group", { name: "nit's log" })).toBeVisible();
});

test("a problem with no error is reported from the list's own menu", async ({ shop, nit, page }) => {
  await shop.open({ "total.ts": "a\n" }, { "total.ts": "b\n" });
  await page.goto(nit.url);
  await page.getByRole("button", { name: "Report a problem" }).click();
  const report = page.getByRole("dialog", { name: "Report a problem" });
  await expect(report.getByText(/^(macOS|\S+) .*\((arm64|x64)\)$/)).toBeVisible();
  await expect(report.getByText("Page")).toBeHidden();
});
