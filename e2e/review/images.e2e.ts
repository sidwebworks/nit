import { expect, onRequest, test } from "../test.ts";

const square = (color: string) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="${color}"/></svg>\n`;

test("a changed picture shows both sides, though nit's first answer about one was lost", async ({ shop, page }) => {
  let lost = 0;
  await onRequest(page, "HEAD", /\/api\/v1\/reviews\/[^/]+\/image\?side=new/, async (route) => {
    if (lost++ === 0) await route.abort();
    else await route.continue();
  });
  await shop.open({ "logo.svg": square("red") }, { "logo.svg": square("green") });
  await expect(page.getByRole("img", { name: "Before" })).toBeVisible();
  await expect(page.getByRole("img", { name: "After" })).toBeVisible();
  expect(lost).toBeGreaterThan(1);
});
