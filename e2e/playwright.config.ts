import { defineConfig } from "@playwright/test";

// Each worker starts its own nit on a free port (test.ts): a test opens the sign-in link that nit
// gives for each review, so there is no address here.
const { CI } = process.env;

export default defineConfig({
  testMatch: "**/*.e2e.ts",
  timeout: 60_000,
  forbidOnly: !!CI,
  use: {
    viewport: { width: 1400, height: 900 },
    // A test reads what nit copied, as a paste would.
    permissions: ["clipboard-read", "clipboard-write"],
    trace: "retain-on-failure",
    // What a test waits for often comes from nit itself (a commit it saw, an answer it sent), not
    // from anything the page is doing.
    failFastWhenIdle: false,
  },
});
