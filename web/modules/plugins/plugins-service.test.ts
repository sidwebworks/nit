import { expect, test } from "bun:test";
import { Effect } from "effect";
import { type PluginRun, Refused } from "~/shared/server/answers";
import type { FinishedSpan } from "~/shared/server/api";
import type { PluginInfo } from "~/shared/server/nit";
import { ActionRegistry } from "~/shared/services/action-registry";
import { Store } from "~/shared/state/service";
import { faultCopy, type PluginRuns, type PluginsServer, PluginsService } from "./plugins-service";

const LINEAR: PluginInfo = {
  name: "linear",
  label: "Linear",
  version: "1.0.0",
  description: "",
  state: "on",
  error: null,
  offAt: null,
  problems: [],
  commands: [{ id: "linear.open", title: "Open the issue", keys: ["g l"], when: "review" }],
  kinds: ["command"],
  core: false,
  options: {},
  values: {},
};

const run = (over: Partial<PluginRun> = {}): PluginRun => ({
  id: "r1",
  plugin: "linear",
  label: "Linear",
  command: "linear.open",
  title: "Open the issue",
  state: "running",
  startedAt: 1000,
  traceId: "4bf92f3577b34da6a3ce929d0e0e4736",
  progress: null,
  fault: null,
  ...over,
});

function setUp(answer: Effect.Effect<{ run: PluginRun }, Refused> = Effect.succeed({ run: run() })) {
  const state = new Store<{ pluginRuns: PluginRuns }>({ pluginRuns: {} });
  const registry = new ActionRegistry();
  const asked: string[] = [];
  const traceparents: (string | undefined)[] = [];
  const spans: FinishedSpan[] = [];
  const server = {
    plugins: async () => ({
      plugins: [
        LINEAR,
        { ...LINEAR, name: "broken", state: "broken", commands: [] },
        { ...LINEAR, name: "notes", state: "disabled", commands: [{ ...LINEAR.commands[0], id: "notes.add" }] },
      ],
    }),
    runPlugin: (command: string, traceparent?: string) => {
      asked.push(command);
      traceparents.push(traceparent);
      return answer;
    },
    pluginLog: async () => ({ lines: [] }),
    turnPluginOn: async () => ({ on: true }),
    reportSpans: async (finished: FinishedSpan[]) => {
      spans.push(...finished);
      return { debug: true };
    },
  } as unknown as PluginsServer;
  const plugins = new PluginsService(state, server, registry);
  return { plugins, registry, asked, traceparents, spans, runs: () => state.get().pluginRuns };
}

test("each plugin command becomes an action in the Plugins group, on its keys; one you turned off offers none", async () => {
  const { plugins, registry, asked } = setUp();
  await plugins.load();
  const [action] = registry.actions;
  expect(registry.actions).toHaveLength(1);
  if (!action) throw new Error("expected an action");
  expect([action.id, action.label, action.group, action.keys]).toEqual([
    "linear.open",
    "Linear: Open the issue",
    "Plugins",
    ["g l"],
  ]);
  action.run({} as never);
  expect(asked).toEqual(["linear.open"]);
});

test("loading again replaces the commands instead of repeating them", async () => {
  const { plugins, registry } = setUp();
  await plugins.load();
  await plugins.load();
  expect(registry.actions.map((a) => a.id)).toEqual(["linear.open"]);
});

/** Lets a started run's answer arrive. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test("a run shows while it runs and goes when it's done", async () => {
  const { plugins, runs } = setUp();
  const ran = plugins.run("linear.open");
  await settle();
  expect(runs()["linear"]?.state).toBe("running");
  plugins.handleEvent(run({ state: "done" }));
  await ran;
  expect(runs()).toEqual({});
});

test("a run is one span from the key to its end: the server joins its trace, and progress is on it", async () => {
  const { plugins, traceparents, spans } = setUp();
  const ran = plugins.run("linear.open");
  await settle();
  const [traceparent] = traceparents;
  expect(traceparent).toMatch(/^00-[0-9a-f]{32}-[0-9a-f]{16}-01$/);
  plugins.handleEvent(run({ progress: "Reading the branch" }));
  expect(spans).toEqual([]);
  plugins.handleEvent(run({ state: "failed", fault: { kind: "offline", message: "no answer", retryAt: null } }));
  await ran;
  const [span] = spans;
  if (!span) throw new Error("expected a span");
  expect([span.name, span.traceId, span.spanId]).toEqual([
    "Plugins.run",
    ...(traceparent ?? "").split("-").slice(1, 3),
  ]);
  expect(span.attributes).toMatchObject({
    "plugin.name": "linear",
    "plugin.command": "linear.open",
    "plugin.run": "r1",
    "plugin.state": "failed",
    "plugin.fault": "offline",
  });
  expect(span.failure).toBe("no answer");
});

test("a run's span ends even when a newer run of the plugin is shown", async () => {
  const { plugins, spans } = setUp();
  const ran = plugins.run("linear.open");
  await settle();
  plugins.handleEvent(run({ id: "r2", startedAt: 2000 }));
  plugins.handleEvent(run({ state: "done" }));
  await ran;
  expect(spans.map((s) => s.attributes["plugin.state"])).toEqual(["done"]);
});

test("a fault stays until the next run of the plugin takes its place", () => {
  const { plugins, runs } = setUp();
  plugins.handleEvent(run({ state: "failed", fault: { kind: "offline", message: "no answer", retryAt: null } }));
  expect(runs()["linear"]?.fault?.kind).toBe("offline");
  plugins.handleEvent(run({ id: "r2", startedAt: 2000 }));
  expect(runs()["linear"]?.id).toBe("r2");
});

test("news of an older run, or of a run that already ended, changes nothing", () => {
  const { plugins, runs } = setUp();
  plugins.handleEvent(run({ id: "r2", startedAt: 2000 }));
  plugins.handleEvent(run({ id: "r1", startedAt: 1000, state: "failed" }));
  expect(runs()["linear"]?.id).toBe("r2");
  plugins.handleEvent(run({ id: "r2", startedAt: 2000, state: "done" }));
  plugins.handleEvent(run({ id: "r2", startedAt: 2000 }));
  expect(runs()).toEqual({});
});

test("a cancelled run shows nothing", () => {
  const { plugins, runs } = setUp();
  plugins.handleEvent(run());
  plugins.handleEvent(run({ state: "cancelled" }));
  expect(runs()).toEqual({});
});

test("disposing ends runs waiting for their news as cancelled and takes the commands away", async () => {
  const { plugins, registry, runs, spans } = setUp();
  await plugins.load();
  const ran = plugins.run("linear.open");
  await settle();
  expect(runs()["linear"]?.state).toBe("running");
  plugins.dispose();
  await ran;
  expect(registry.actions).toEqual([]);
  expect(spans.map((s) => s.attributes["plugin.state"])).toEqual(["cancelled"]);
});

test("a run whose answer arrives after disposal ends cancelled", async () => {
  const answer = Promise.withResolvers<{ run: PluginRun }>();
  const { plugins, spans } = setUp(Effect.promise(() => answer.promise));
  const ran = plugins.run("linear.open");
  plugins.dispose();
  answer.resolve({ run: run() });
  await ran;
  expect(spans.map((s) => s.attributes["plugin.state"])).toEqual(["cancelled"]);
});

test("a command the server refuses shows in the plugin's place, with the server's reason", async () => {
  const { plugins, runs } = setUp(Effect.fail(new Refused("there's no plugin command", "POST /api/plugins/run", 404)));
  await plugins.load();
  await plugins.run("linear.open");
  const shown = runs()["linear"];
  expect([shown?.state, shown?.title, shown?.fault?.kind, shown?.fault?.message]).toEqual([
    "failed",
    "Open the issue",
    "failed",
    "there's no plugin command",
  ]);
});

test("retry runs the plugin's last command again; dismiss takes the fault away", () => {
  const { plugins, runs, asked } = setUp();
  plugins.handleEvent(run({ state: "failed", fault: { kind: "offline", message: "", retryAt: null } }));
  plugins.retry("linear");
  expect(asked).toEqual(["linear.open"]);
  plugins.dismiss("linear");
  expect(runs()).toEqual({});
});

test("turning a stopped plugin back on clears its fault", async () => {
  const { plugins, runs } = setUp();
  plugins.handleEvent(run({ state: "failed", fault: { kind: "stopped", message: "", retryAt: null } }));
  await plugins.turnOn("linear");
  expect(runs()).toEqual({});
});

test("each fault kind has its words and its fix", () => {
  const said = (kind: NonNullable<PluginRun["fault"]>["kind"], message = "why") =>
    faultCopy(run({ state: "failed", fault: { kind, message, retryAt: null } }));
  expect(said("offline")).toEqual({ title: "Can't reach Linear", detail: "why", fixes: ["retry"] });
  expect(said("unavailable").title).toBe("Linear isn't available");
  expect(said("forbidden").title).toBe("Linear turned the key down");
  expect(said("not_found", "No issue for this branch")).toEqual({
    title: "No issue for this branch",
    detail: null,
    fixes: ["retry"],
  });
  expect(said("rate_limited")).toEqual({ title: "Linear is busy", detail: "why", fixes: ["retry"] });
  expect(said("too_long").title).toBe("Open the issue took too long");
  expect(said("invalid")).toEqual({ title: "Open the issue failed", detail: "why", fixes: ["log"] });
  expect(said("failed").fixes).toEqual(["log"]);
  expect(said("stopped")).toEqual({ title: "Linear stopped", detail: "why", fixes: ["turn-on", "log"] });
});
