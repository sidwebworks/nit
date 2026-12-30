// What an agent's run did, read from what its CLI printed: Claude Code's `--output-format
// stream-json` and Codex's `exec --json`. Turns, tool calls by name, tokens, cost and the final
// message, from which the findings are read.

/** What one agent run did. */
export type Usage = {
  turns: number;
  /** Tool calls by the tool's name, as the agent named it (`mcp__nit__diff`, `Read`). */
  tools: Record<string, number>;
  inputTokens: number;
  /** Input read from the prompt cache, counted apart: it costs a tenth. */
  cachedTokens: number;
  outputTokens: number;
  /** In US dollars, when the CLI says; Codex doesn't. */
  costUsd: number | null;
  /** The agent's last message. */
  final: string;
  /** Why the run failed, when the CLI says it did. */
  failed: string | null;
};

const empty = (): Usage => ({
  turns: 0,
  tools: {},
  inputTokens: 0,
  cachedTokens: 0,
  outputTokens: 0,
  costUsd: null,
  final: "",
  failed: null,
});

/** Each line that is a JSON object. */
function* events(out: string): Generator<Record<string, unknown>> {
  for (const line of out.split("\n")) {
    if (!line.startsWith("{")) continue;
    try {
      yield JSON.parse(line);
    } catch {
      // A line the CLI cut: the rest still count.
    }
  }
}

const num = (v: unknown) => (typeof v === "number" ? v : 0);

/** Claude Code's `--print --output-format stream-json --verbose`. */
export function claudeUsage(out: string): Usage {
  const u = empty();
  for (const e of events(out)) {
    if (e["type"] === "assistant") {
      const content = (e["message"] as { content?: { type: string; name?: string }[] })?.content ?? [];
      for (const block of content) {
        if (block.type === "tool_use" && block.name) u.tools[block.name] = (u.tools[block.name] ?? 0) + 1;
      }
    } else if (e["type"] === "result") {
      const usage = (e["usage"] ?? {}) as Record<string, unknown>;
      u.turns = num(e["num_turns"]);
      u.inputTokens = num(usage["input_tokens"]) + num(usage["cache_creation_input_tokens"]);
      u.cachedTokens = num(usage["cache_read_input_tokens"]);
      u.outputTokens = num(usage["output_tokens"]);
      u.costUsd = typeof e["total_cost_usd"] === "number" ? e["total_cost_usd"] : null;
      u.final = typeof e["result"] === "string" ? e["result"] : "";
      if (e["is_error"] === true || (typeof e["subtype"] === "string" && e["subtype"] !== "success"))
        u.failed = typeof e["subtype"] === "string" ? e["subtype"] : "error";
    }
  }
  if (!out.includes('"type":"result"')) u.failed ??= "no result: the run stopped early";
  return u;
}

/** Codex's `exec --json`: items as they complete, and each turn's usage. */
export function codexUsage(out: string): Usage {
  const u = empty();
  for (const e of events(out)) {
    if (e["type"] === "turn.completed") {
      const usage = (e["usage"] ?? {}) as Record<string, unknown>;
      u.turns += 1;
      u.inputTokens += num(usage["input_tokens"]) - num(usage["cached_input_tokens"]);
      u.cachedTokens += num(usage["cached_input_tokens"]);
      u.outputTokens += num(usage["output_tokens"]);
    } else if (e["type"] === "turn.failed" || e["type"] === "error") {
      const error = e["error"] as { message?: string } | undefined;
      u.failed = error?.message ?? (typeof e["message"] === "string" ? e["message"] : "error");
    } else if (e["type"] === "item.completed") {
      const item = (e["item"] ?? {}) as Record<string, unknown>;
      if (item["type"] === "mcp_tool_call") {
        const name = `mcp__${item["server"]}__${item["tool"]}`;
        u.tools[name] = (u.tools[name] ?? 0) + 1;
      } else if (item["type"] === "command_execution") {
        u.tools["shell"] = (u.tools["shell"] ?? 0) + 1;
      } else if (item["type"] === "agent_message" && typeof item["text"] === "string") {
        u.final = item["text"];
      }
    }
  }
  return u;
}

/** One finding a review raised. */
export type Finding = { path: string; line: number; title: string; body: string };

/**
 * The findings in an agent's last message: the last JSON list in it (in a ```json block or
 * not) of objects with a path and a line. None when there is no such list.
 */
export function findingsIn(text: string): Finding[] {
  const blocks = [...text.matchAll(/```(?:json)?\s*\n([\s\S]*?)```/g)].flatMap((m) => {
    const block = m[1];
    return block === undefined ? [] : [block];
  });
  const start = text.lastIndexOf("\n[");
  const tries = [...blocks.reverse(), text.slice(start === -1 ? text.indexOf("[") : start + 1), text];
  for (const candidate of tries) {
    let list: unknown;
    try {
      list = JSON.parse(candidate.trim());
    } catch {
      continue;
    }
    if (!Array.isArray(list)) continue;
    return list.flatMap((f) => {
      const o = f as Record<string, unknown>;
      const line = typeof o["line"] === "number" ? o["line"] : Number.parseInt(String(o["line"] ?? ""), 10);
      const path = o["path"];
      if (typeof path !== "string" || !Number.isFinite(line)) return [];
      return [{ path: path.replace(/^\.\//, ""), line, title: String(o["title"] ?? ""), body: String(o["body"] ?? "") }];
    });
  }
  return [];
}
