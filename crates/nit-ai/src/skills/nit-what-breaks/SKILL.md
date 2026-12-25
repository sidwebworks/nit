---
name: nit-what-breaks
description: Find what a code change can break with nit's impact and symbol tools, and read their answers correctly (exact, by-name, by-string and removed rows, SQL functions, backdated migrations). Use before changing a function other code calls, after a refactor, when reviewing a change's reach, or when asked "what does this break", "who calls this", "is this safe to change", "what depends on this".
---

# What a change can break

nit's MCP server answers it with `impact`, and settles each use with `symbol` (a name's declaration, uses, callers and type). Places are `path:line` in every answer and every input. `examples.md` beside this file walks through resolving each kind of row with real answers: read it the first time, or when a row's uses don't look like calls.

## The order

1. **`impact`** (also in `review`'s first answer). One call: every declaration the change alters or removes that untouched code still uses, most used first, as CSV `name,kind,at,uses,files,change,note`, then the uses (or readers) of the first few as `path:line  text`, then "Also changed, used nowhere outside the change: …".
   - A first line "Dated before main's newest: …" is a new migration (or other dated file) that sorts before the newest on the base. It runs out of order, or never on a database already past it. Report it before anything else.
   - `uses` and `files` count lines the change didn't touch, import lines included. A file's import line is listed only when the file has no other use: it is not a call site. Read the file to find what it does with the name.
2. **Read each row's `change` first: it says what question the row answers.**
   - `signature`, `returns`: its listed uses are what can break. Settle them by the note below.
   - `throws`: it throws or rejects something else (a status, a body, a message, a class). Its callers aren't what breaks, and aren't listed: what reads that value is, listed under each value (`status 429`, `"Rate limit exceeded"`, `a thrown Response`, `text/plain`): lines that check the status, match the message or catch the class, and the specs (OpenAPI, JSON schema) that declare it. A spec that still says the old status, body or content type is a finding.
   - `literal`: a string others may match changed. Where it is matched, in code, tests and specs, is listed.
   - `body`: only its body changed (not its signature, a thrown or returned value, or a string). Its uses are counted, not listed; check callers only if what it computes changed.
   - Narrow the table to the kinds you're after with `kinds` (`{"kinds": ["throws", "literal"]}`), to files with `scope`, and page with `limit` and `offset`.
3. **Settle each listed use by its note.**
   - `exact`: a language server found the uses. Trust them.
   - `by-name`: another declaration shares the name and no import settled which one a use means. These are candidates, not callers. Run `symbol` with the name, the use's `path:line` as `at` and `"show": ["definition"]`: it follows the caller's imports to the declaration it really reaches. Keep only those that reach the changed one, and say how many of how many did.
   - `by-string`: a SQL function or view the change alters or a migration restates. Its uses are SQL lines that name it (where a later migration restates a caller, only the later one counts) and JavaScript or TypeScript string literals that are exactly its name (`.rpc("name")`). Read each: an event name or a log message that happens to match is not a call.
   - `removed`: the declaration is gone. Every use listed breaks unless the change replaces it under the same name.
   - A parameter or local variable of the same name is not a use: drop it.
4. **Wait for the language server when it is loading.** nit starts the server installed for the files you ask about, unless it runs the branch's build files (Rust, Ruby, C#, Zig) or was added in config.toml. While it loads, answers are nit's own reading and end with a line saying so: take their counts as nit's reading, not the server's.
5. **`symbol` with `"show": ["callers"]` on every function whose behaviour changed** (`at` its declaration), even with the same signature: a body that now returns something else, throws in a new case or has a new side effect breaks callers silently. `read` each call (`"path:start-end"`) and check it still gets what it expects. Without a language server, callers are answered with the name's uses by nit's reading, calls first: settle them as you would a by-name row.
6. **`symbol` with `"show": ["uses"]`** before changing what a function takes, returns or throws, and to follow a name across languages (a C++ symbol bound into Rust and called from TypeScript): once per name as each language spells it. Its lines are code only, split into lines the change touches and lines it doesn't.

## Mistakes to avoid

- Reading a `throws` row's callers: 252 functions call `requirePermissions`, but only the code that reads the Response it throws (a status check, a message match, a catch, the OpenAPI spec) can break when its body changes.
- Counting a by-name row's uses as callers. A route's `loader` "used" 17 times is 17 routes using their own `loader`.
- Counting a file that imports the name as one that calls it.
- Counting `queue.run()` as a call of a changed `Scheduler.run` because the names match: `symbol` with `show: ["definition"]` says which `run` it is.
- Leaving out SQL: a `by-string` row is often the change's heart.
- Switching to shell grep when a row looks wrong. `symbol` answers the question exactly; grep can't follow an import.
- Reporting numbers from an answer that said the server was loading.

## Report

```markdown
**Can break**
- `name` (`path:line`, note): <n> of <m> uses break.
  - `path:line` why it breaks (the call, and what it now gets)

**Checked and safe**
- `name`: <how settled, e.g. "by-name: definition on all 17, none reach it">

**Not settled**
- <rows read only by nit's reading, uses you couldn't open>
```
