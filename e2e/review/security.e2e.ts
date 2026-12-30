import { chmodSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Nit } from "../nit.ts";
import { expect, test } from "../test.ts";

/** One result of a stand-in scanner's SARIF, tagged with its severity as Trivy tags its rules. */
type Result = { rule: string; title: string; severity: string; path: string; line: number; end?: number };

/**
 * A stand-in scanner first on nit's PATH for one test, by the program's name nit knows (`trivy`,
 * `gitleaks`): it prints these results as SARIF and counts its scans; as `trivy`, it says whether it
 * has its database when asked its version. Each test puts its own and takes it away, as one nit
 * serves them all.
 */
function fakeScanner(
  nit: Nit,
  name: string,
  results: Result[],
  { fail, database = true }: { fail?: string; database?: boolean } = {},
) {
  const program = join(nit.binDir, name);
  const runs = join(nit.home, `${name}-runs`);
  const sarif = JSON.stringify({
    version: "2.1.0",
    runs: [
      {
        tool: {
          driver: {
            name,
            rules: results.map((r) => ({
              id: r.rule,
              shortDescription: { text: r.title },
              properties: { tags: ["security", r.severity] },
            })),
          },
        },
        results: results.map((r, i) => ({
          ruleId: r.rule,
          ruleIndex: i,
          locations: [
            {
              physicalLocation: {
                artifactLocation: { uri: r.path },
                region: { startLine: r.line, endLine: r.end ?? r.line },
              },
            },
          ],
        })),
      },
    ],
  });
  writeFileSync(join(nit.home, `${name}.sarif`), sarif);
  const answer = fail ? `echo "${fail}" >&2; exit 2` : `cat "${join(nit.home, `${name}.sarif`)}"`;
  const version = JSON.stringify({ Version: "0.77.0", ...(database ? { VulnerabilityDB: { Version: 2 } } : {}) });
  writeFileSync(
    program,
    `#!/bin/sh\nif [ "$1" = version ]; then echo '${version}'; exit 0; fi\necho run >> "${runs}"\n${answer}\n`,
  );
  chmodSync(program, 0o755);
  return {
    runs: () => (existsSync(runs) ? readFileSync(runs, "utf8").trim().split("\n").length : 0),
    remove: () => {
      rmSync(program, { force: true });
      rmSync(runs, { force: true });
    },
  };
}

const palette = async (page: import("@playwright/test").Page, command: string) => {
  await page.keyboard.press("ControlOrMeta+k");
  await expect(page.getByPlaceholder("Search files and commands…")).toBeFocused();
  await page.keyboard.type(command);
  // Offered once it can run: a scan is not offered again while one of its scanners still runs.
  await expect(page.getByRole("option", { name: command, exact: true })).toBeVisible();
  await page.keyboard.press("Enter");
};

test("the scanners' findings show in the status bar, worst first, and under the lines they're on", async ({
  nit,
  shop,
  page,
}) => {
  const trivy = fakeScanner(nit, "trivy", [
    { rule: "DS-0026", title: "No HEALTHCHECK defined", severity: "LOW", path: "Dockerfile", line: 1 },
    { rule: "aws-access-key-id", title: "AWS Access Key ID", severity: "CRITICAL", path: "config.env", line: 2 },
    { rule: "CVE-2021-23337", title: "lodash: command injection", severity: "HIGH", path: "untouched.json", line: 3 },
  ]);
  try {
    await shop.open(
      { "config.env": "A=1\n", Dockerfile: "FROM node\n", "untouched.json": "{}\n" },
      { "config.env": "A=1\nKEY=AKIA\n", Dockerfile: "FROM node:22\n", "untouched.json": "{}\n" },
    );
    // Said aloud when the scan ends.
    await expect(page.locator("[data-foot-bar]").getByRole("status")).toHaveText("Security: 2 findings");
    await page.getByRole("button", { name: "Security: 2 findings" }).click();
    const list = page.getByRole("dialog", { name: "2 findings: 1 critical, 1 low" });
    await expect(list.getByText("1 more in files this change leaves alone")).toBeVisible();
    const rows = list.getByRole("button", { name: /config\.env:2|Dockerfile:1/ });
    await expect(rows.first()).toContainText("AWS Access Key ID");
    await expect(rows.first()).toContainText("Trivy");
    await expect(rows.nth(1)).toContainText("No HEALTHCHECK defined");

    await rows.first().click();
    await expect(list).toBeHidden();
    await page.getByRole("button", { name: /Trivy.*Critical · AWS Access Key ID/ }).click();
    await expect(page.getByText("aws-access-key-id · Trivy")).toBeVisible();
    expect(trivy.runs()).toBe(1);
  } finally {
    trivy.remove();
  }
});

test("a scan that ends before the page's live connection opens still shows what it found", async ({
  nit,
  shop,
  page,
}) => {
  const trivy = fakeScanner(nit, "trivy", [{ rule: "S1", title: "A secret", severity: "HIGH", path: "a.ts", line: 1 }]);
  // As on a fast machine: the scan's end is told before the page is listening to its review.
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage(async (message) => {
      const frame = JSON.parse(String(message));
      if (frame.type === "subscribe" && String(frame.topic).startsWith("review:"))
        await new Promise((resolve) => setTimeout(resolve, 1_500));
      server.send(message);
    });
  });
  try {
    await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
    await expect(page.getByRole("button", { name: "Security: 1 finding" })).toBeVisible();
  } finally {
    trivy.remove();
  }
});

test("scanning again scans the same change again, and a scanner that fails says why", async ({ nit, shop, page }) => {
  const trivy = fakeScanner(nit, "trivy", [{ rule: "S1", title: "A secret", severity: "HIGH", path: "a.ts", line: 1 }]);
  try {
    await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
    await expect(page.getByRole("button", { name: "Security: 1 finding" })).toBeVisible();

    const broken = fakeScanner(nit, "trivy", [], { fail: "FATAL unable to initialize the vulnerability database" });
    await palette(page, "Scan for security problems");
    const failed = page.getByRole("dialog", { name: "Trivy failed" });
    await expect(
      failed.getByText("Trivy stopped with code 2: FATAL unable to initialize the vulnerability database"),
    ).toBeVisible();
    await expect(failed.getByRole("link", { name: "Install" })).toHaveCount(0);
    expect(broken.runs()).toBe(2);

    fakeScanner(nit, "trivy", [{ rule: "S1", title: "A secret", severity: "HIGH", path: "a.ts", line: 1 }]);
    await failed.getByRole("button", { name: "Scan again" }).click();
    await expect(page.getByRole("dialog", { name: "1 finding: 1 high" })).toBeVisible();
  } finally {
    trivy.remove();
  }
});

test("with no scanner installed nothing shows until you ask, then Settings shows how to install one", async ({
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
  await expect(page.getByText("two")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Security/ })).toBeHidden();

  await palette(page, "Scan for security problems");
  const none = page.getByRole("dialog", { name: "No scanner installed" });
  await none.getByRole("button", { name: "Open Settings" }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  // The scanners are bundled plugins: each says it isn't installed, and its drawer how to.
  await expect(settings.getByRole("heading", { level: 2, name: "Plugins" })).toBeVisible();
  await settings.getByRole("button", { name: "Trivy details" }).click();
  const trivy = page.getByRole("dialog", { name: "Trivy" });
  // Homebrew's on a Mac; Trivy's own script elsewhere, where Homebrew is rare.
  const install =
    process.platform === "darwin"
      ? "brew install trivy"
      : "curl -sfL https://raw.githubusercontent.com/aquasecurity/trivy/main/contrib/install.sh | sudo sh -s -- -b /usr/local/bin";
  await expect(trivy.getByText(install)).toBeVisible();
  await expect(trivy.getByRole("link", { name: "Trivy's install guide" })).toHaveAttribute(
    "href",
    "https://trivy.dev/docs/latest/getting-started/installation/",
  );
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: /^Security/ })).toBeHidden();
});

test("before Trivy has its database nit asks, and scans only once you say yes", async ({ nit, shop, page }) => {
  const trivy = fakeScanner(
    nit,
    "trivy",
    [{ rule: "S1", title: "A secret", severity: "HIGH", path: "a.ts", line: 1 }],
    {
      database: false,
    },
  );
  try {
    await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
    await page.getByRole("button", { name: "Security: Trivy needs its database" }).click();
    const ask = page.getByRole("dialog", { name: "Download Trivy's database?" });
    await expect(ask.getByRole("button", { name: "Not now" })).toBeVisible();
    expect(trivy.runs()).toBe(0);

    await ask.getByRole("button", { name: "Download and scan" }).click();
    await expect(page.getByRole("dialog", { name: "1 finding: 1 high" })).toBeVisible();
    expect(trivy.runs()).toBe(1);
  } finally {
    trivy.remove();
  }
});

test("another scanner on your PATH finds what it finds, named, and turned off in Settings it stops", async ({
  nit,
  shop,
  page,
}) => {
  const gitleaks = fakeScanner(nit, "gitleaks", [
    { rule: "generic-api-key", title: "Generic API Key", severity: "HIGH", path: "a.ts", line: 1 },
  ]);
  try {
    await shop.open({ "a.ts": "one\n" }, { "a.ts": "key = 'abc'\n" });
    const item = page.getByRole("button", { name: "Security: 1 finding" });
    await expect(page.getByRole("button", { name: /Gitleaks.*High · Generic API Key/ })).toBeVisible();

    await item.click();
    const list = page.getByRole("dialog", { name: "1 finding: 1 high" });
    await expect(list.getByRole("button", { name: /a\.ts:1/ })).toContainText("Gitleaks");
    await list.getByRole("button", { name: /not installed$/ }).click();
    const settings = page.getByRole("dialog", { name: "Settings" });
    const on = settings.getByRole("switch", { name: "Gitleaks" });
    await expect(on).toBeChecked();
    await on.click();
    await expect(on).not.toBeChecked();
    await page.keyboard.press("Escape");
    await expect(item).toBeHidden();
    await expect(page.getByRole("button", { name: /Gitleaks.*Generic API Key/ })).toBeHidden();
    expect(gitleaks.runs()).toBe(1);

    await palette(page, "Show security findings");
    await page
      .getByRole("dialog", { name: "Your scanners are off" })
      .getByRole("button", { name: "Open Settings" })
      .click();
    await settings.getByRole("switch", { name: "Gitleaks" }).click();
    await expect(settings.getByRole("switch", { name: "Gitleaks" })).toBeChecked();
    await page.keyboard.press("Escape");
    await expect(item).toBeVisible();
    // The scan kept for these settings shows again, without scanning.
    expect(gitleaks.runs()).toBe(1);
  } finally {
    gitleaks.remove();
  }
});
