import { afterEach, expect, test } from "bun:test";
import { Effect, Result } from "effect";
import { onTestClock, wait } from "../lib/test-clock";
import { api, backoffMs, MAX_RETRIES } from "./api";

onTestClock();

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** A request as the page sent it. */
type Sent = { url: string; method: string; headers: Record<string, string>; body: unknown };

/** Answers each request with the next of `answers` (the last one again once they run out), noting what was sent. */
function answering(...answers: (() => Promise<Response>)[]) {
  const sent: Sent[] = [];
  globalThis.fetch = (async (url: string, init: RequestInit = {}) => {
    sent.push({
      url,
      method: init.method ?? "GET",
      headers: { ...(init.headers as Record<string, string>) },
      body: typeof init.body === "string" ? JSON.parse(init.body) : init.body,
    });
    return (answers[sent.length - 1] ?? answers.at(-1))?.();
  }) as unknown as typeof fetch;
  return sent;
}

const problem = (status: number, fields: Record<string, unknown>, headers: Record<string, string> = {}) =>
  Response.json(
    { type: `urn:nit:problem:${fields["code"] ?? "x"}`, title: "Refused", status, ...fields },
    { status, headers: { "content-type": "application/problem+json", ...headers } },
  );

/** How posting a review ends; the clock is moved on far enough for every retry. */
const posting = async () => {
  const done = Effect.runPromise(Effect.result(api.postReview("COMMENT", "", ["a"])));
  await wait(20_000);
  return done;
};
const posted = { url: null, posted: ["a"], asFileComments: [], failed: [], unchecked: [] };

test("a posted review's answer is read, and a refusal comes with the problem's detail and code", async () => {
  const sent = answering(async () => Response.json(posted));
  expect(await posting()).toEqual(Result.succeed(posted));
  // A test's page has no review: what is the review's is asked at nit's own address.
  expect(sent[0]).toMatchObject({ url: "/api/v1/github/reviews", method: "POST" });
  answering(async () => problem(502, { detail: "Not your pull request", code: "upstream_failed", isTransient: false }));
  expect(await posting()).toMatchObject({
    failure: {
      _tag: "Refused",
      message: "Not your pull request",
      status: 502,
      code: "upstream_failed",
      isTransient: false,
    },
  });
});

test("a posted review whose answer makes no sense may have posted: it is never a refusal, nor sent again", async () => {
  for (const answer of [async () => new Response('{"posted": ["a"'), async () => Response.json({ posted: "a" })]) {
    const sent = answering(answer);
    expect(await posting()).toMatchObject({ failure: { _tag: "Unsure" } });
    expect(sent.length).toBe(1);
  }
});

test("a keyed change lost on the way is sent again with the same key, at most three more times", async () => {
  const sent = answering(() => Promise.reject(new TypeError("Failed to fetch")));
  expect(await posting()).toMatchObject({ failure: { _tag: "Unsure" } });
  expect(sent.length).toBe(1 + MAX_RETRIES);
  const [key] = new Set(sent.map((s) => s.headers["idempotency-key"]));
  expect(key).toMatch(/^[0-9a-f-]{36}$/);
  expect(new Set(sent.map((s) => s.headers["idempotency-key"])).size).toBe(1);

  // The next action has a key of its own.
  const next = answering(async () => Response.json(posted));
  await posting();
  expect(next[0]?.headers["idempotency-key"]).not.toBe(key);
});

test("a transient refusal is retried with the same key, waiting as Retry-After says, until it passes", async () => {
  const sent = answering(
    async () => problem(409, { code: "idempotency_in_progress", isTransient: true }, { "retry-after": "1" }),
    async () => problem(503, { code: "unavailable", isTransient: true }),
    async () => Response.json(posted, { headers: { "idempotent-replayed": "true" } }),
  );
  const done = Effect.runPromise(Effect.result(api.postReview("COMMENT", "", ["a"])));
  await wait(900);
  expect(sent.length).toBe(1); // Retry-After: 1 second
  await wait(5000);
  expect(await done).toEqual(Result.succeed(posted));
  expect(sent.length).toBe(3);
  expect(new Set(sent.map((s) => s.headers["idempotency-key"])).size).toBe(1);
});

test("a refusal that won't pass is not sent again", async () => {
  const sent = answering(async () =>
    problem(409, { code: "review_changed", isTransient: false, detail: "a.ts changed" }),
  );
  expect(await posting()).toMatchObject({ failure: { _tag: "Refused", code: "review_changed" } });
  expect(sent.length).toBe(1);
});

test("a change that takes no key sends none, and is never sent again", async () => {
  const sent = answering(async () => problem(503, { code: "unavailable", isTransient: true }));
  await expect(api.saveTheme("dark")).rejects.toMatchObject({ _tag: "Refused", isTransient: true });
  expect(sent).toEqual([
    {
      url: "/api/v1/settings/theme",
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: { theme: "dark" },
    },
  ]);
});

test("each change goes to its route, with its method: a body of JSON, none for a delete, the patch's version as If-Match", async () => {
  const sent = answering(async () => Response.json({}));
  await api.setViewed(["a.ts"], true, "rev1");
  await api.deleteDraft("d1");
  await api.setConfig("ui.theme", null);
  await api.forgetLearned("r2", { label: "Issues", severity: "minor", fileKind: "code" });
  await api.archiveReview("r2", true);
  await api.declineLogin();
  expect(sent.map((s) => `${s.method} ${s.url}`)).toEqual([
    "PUT /api/v1/viewed",
    "DELETE /api/v1/drafts/d1",
    "PUT /api/v1/config/ui.theme",
    "DELETE /api/v1/reviews/r2/learned/dismissals?label=Issues&severity=minor&fileKind=code",
    "PUT /api/v1/launchpad/r2/archived",
    "PUT /api/v1/login-service/declined",
  ]);
  expect(sent[0]).toMatchObject({ headers: { "if-match": '"rev1"' }, body: { paths: ["a.ts"], viewed: true } });
  expect(sent[1]?.body).toBeUndefined();
  expect(sent[2]?.body).toEqual({ value: null });
  expect(sent[5]?.body).toEqual({});
});

test("AI that didn't start says which way: locked, signed out of GitHub, refused, or no answer to say", async () => {
  const learning = async (response: () => Promise<Response>) => {
    answering(response);
    const done = Effect.runPromise(Effect.result(api.learn()));
    await wait(20_000);
    return done;
  };
  const locked = { detail: "AI features are part of nit Pro.", code: "locked", locked: "no-key" };
  expect(await learning(async () => problem(402, locked))).toMatchObject({
    failure: { _tag: "Locked", reason: "no-key" },
  });
  const signedOut = { detail: "Not signed in to GitHub.", code: "signed_out", signedOut: true };
  expect(await learning(async () => problem(409, signedOut))).toMatchObject({ failure: { _tag: "NeedsGitHub" } });
  expect(await learning(async () => problem(409, { detail: "AI is busy", code: "agent_busy" }))).toMatchObject({
    failure: { _tag: "Refused", code: "agent_busy" },
  });
  expect(await learning(async () => Response.json({ job: null }))).toMatchObject({ failure: { _tag: "Unsure" } });
  const job = { id: "j1", kind: "learn", state: "running" };
  expect(await learning(async () => Response.json({ job }))).toMatchObject({ success: { job } });
});

test("the theme is read from the boot script, never from the error in its place", async () => {
  answering(async () => new Response("theme()"));
  expect(await api.bootScript()).toBe("theme()");
  answering(async () => new Response("nit is starting", { status: 503 }));
  await expect(api.bootScript()).rejects.toThrow("HTTP 503");
});

test("the wait before a retry doubles up to a cap, at a random point in its upper half, unless the server says", () => {
  expect([0, 1, 2, 3, 9].map((n) => backoffMs(n, null, 0))).toEqual([125, 250, 500, 1000, 2000]);
  expect([0, 1, 2, 3, 9].map((n) => backoffMs(n, null, 1))).toEqual([250, 500, 1000, 2000, 4000]);
  expect(backoffMs(0, "3")).toBe(3000);
  expect(backoffMs(1, "soon", 1)).toBe(500);
});
