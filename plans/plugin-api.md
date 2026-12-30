# Plugin API, version 1

The plugin API is what a `plugin.lua` registers and what its callbacks are handed. This plan
settles version 1 (`nit.plugin { api = 1 }`) and the changes that make it one API instead of
four. `plans/http-api-v1.md` is the model: typed contracts, typed failures, no guessing from
strings.

## What stays

- A plugin is a folder with `plugin.lua`, run by Luau. It registers with `nit.plugin`,
  `nit.options`, `nit.command`, `nit.check`, `nit.scanner` and `nit.forge`. Registration runs in a
  restricted VM that can only record what is declared; callbacks run in the plugin's worker.
- `api = 1` is this version. Leaving it out means 1. Any other number refuses the plugin with
  "this nit reads API version 1".
- Older plugins that return a table from `nit.plugin` still load. Nothing new is added to that
  style.
- Scanners print SARIF 2.1.0 and nothing else.
- GitHub is a bundled core plugin. GitLab, Gitea and Forgejo come later, as plugins on the same
  forge contract.
- Permissions: `process` for `ctx:exec`, `http` for `ctx:http`. Without one, the call throws.

## What changes

### 1. One context

Today a command, a check, a scanner's `args` and a forge method each get a different `ctx`: a
forge method has `http` but no `exec`, a check has neither. What a callback may do is decided by
the plugin's permissions, not by which kind of callback it is.

Every callback gets the same base:

| Field | |
| --- | --- |
| `ctx.plugin` | The plugin's name. |
| `ctx.options` | Its options: your values over its defaults. |
| `ctx.review` | `repo`, `branch`, `base`, `merge_base`, `files`; nil outside a review. |
| `ctx:log(level, text)` | Into the plugin's log. |
| `ctx:read`, `ctx:files`, `ctx:search`, `ctx:remote` | The review's checkout, read-only. |
| `ctx:json_encode`, `ctx:json_decode` | |
| `ctx:http(url, opts)` | Needs `http`. |
| `ctx:exec(program, args, opts)` | Needs `process`. |

Then each kind adds its own: a command `ctx:progress` and `ctx:open_url`; a check `ctx.file`,
`ctx:find`, `ctx:line`, `ctx:text` and `ctx:report`.

### 2. Failures keep their kind

`error(nit.error(kind, message, { retry_after }))` names what went wrong. The kinds are
`PluginFaultKind`, and this version adds `signed_out`: the forge needs a sign-in it doesn't have.

| Kind | Meaning | As a problem over the HTTP API |
| --- | --- | --- |
| `signed_out` | No sign-in, or the forge refused it (401). | 401 `signed_out` |
| `forbidden` | Signed in, not allowed (403). | 403 `forbidden` |
| `not_found` | 404. | 404 `not_found` |
| `rate_limited` | Try again after `retry_after` seconds. | 429 `rate_limited`, transient, `Retry-After` |
| `offline` | The service couldn't be reached. | 503 `offline`, transient |
| `unavailable` | It answered with a server error. | 503 `unavailable`, transient |
| `invalid` | The plugin asked for something nit refuses. | 502 `plugin_failed` |
| `failed` | Anything else the plugin says failed. | 502 `plugin_failed` |

A raised kind is the plugin saying what happened. It never counts towards the three crashes in a
minute that turn a plugin off. Only a Lua error (the plugin's bug) does. This is already the rule
for commands; forge methods, checks and scanner `args` follow it too. Today a forge method that
raises `rate_limited` three times in a minute turns the bundled GitHub plugin off.

### 3. A typed forge contract

Today the server calls a forge method with a JSON object, reads the answer as JSON with silent
defaults, and decides whether to fall back to nit's own GitHub code by searching the error for
"has no forge method" or "Not signed in", and for " 401" to tell a refusal.

Each method now has a Rust input and output type in `nit-plugins/src/forge.rs`, and is called with
`Plugins::forge::<Method>(host, &input, context)`, which answers the output type or a
`ForgeError`:

| `ForgeError` | When | The server |
| --- | --- | --- |
| `NotProvided` | No forge for the host, or it doesn't provide the method. | Uses nit's own code, where there is some. |
| `Fault(PluginFault)` | The plugin raised a kind. | Answers the problem in the table above. `signed_out` also falls back to nit's own code, whose sign-in may be newer. |
| `BadAnswer(String)` | The answer isn't the method's output type. | 502 `plugin_failed`. |
| `Failed(String)` | A Lua error, too long, cancelled, or the plugin is off. | 502 `plugin_failed`. |

Methods and their types:

| Method | Input | Output |
| --- | --- | --- |
| `resolve_thread` | `{ thread_id, resolved }` | anything (ignored) |
| `viewed_marks` read | `{ action = "read", owner, name, number, pr, viewer }` | `{ head, files = { [path] = "VIEWED" \| "UNVIEWED" \| "DISMISSED" } }` |
| `viewed_marks` set | `{ action = "set", pr, paths, viewed }` | anything (ignored) |
| `security_alerts` | `{ owner, name, number }` | `{ settings, dependabot = Run, code_scanning = Run }`, where `Run` is `{ state = "found", alerts }`, or `{ state = "no_access" \| "disabled" \| "failed", message }` |
| `pull_request`, `post_review`, `reply_thread` | | In the contract, not yet called: GitHub's stay in nit's own code until a second forge needs them. |

Credentials and endpoints are options (`ctx.options.token`, `api`, `rest`), filled by nit for the
GitHub plugin. They are never method arguments.

### 4. A forge provides what it implements

`nit.forge(id, opts, callbacks)`: the methods are the callbacks given. A name in `opts.methods`
without a callback is reported among the plugin's problems and left out, so a forge never claims a
method it can't answer. Today the GitHub plugin declares six and implements three.

## Not in this version

- Moving GitHub's pull request read, review posting and replies into the plugin.
- GitLab, Gitea and Forgejo plugins.
- Panels, viewers, tools and the other fields `nit.plugin` accepts for later.

## Done when

- `nit-plugins` tests cover the one context, kept fault kinds, raised faults not counted as
  crashes, a declared method without a callback, and a typed answer that doesn't match.
- The server's forge callers use `Plugins::forge` and match on `ForgeError`; no error string is
  searched.
- The GitHub plugin raises typed faults from GitHub's statuses and reads credentials from options.
- `docs/pages/settings.md` says the same as this file.
- `mise check` and `mise e2e` pass.
