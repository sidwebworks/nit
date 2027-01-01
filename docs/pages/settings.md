# Settings and the repository's file

Make nit look and work the way you like, for every review or for one repository.

`key:settings` opens Settings from a review, and so does Settings at the foot of the Launchpad's sidebar. A change applies at once and is kept for every review. Type in its search to find a setting on any page.

## Where they're kept

Your settings are in `~/.config/nit/config.toml`. You can edit it by hand: nit reads it again when Settings opens. A repository can override them with `nit.toml` at its root, or `.nit/config.toml`. A file git tracks may set file categories only: a pull request can't ship commands or AI choices that run on your machine. **Repository file** in Bindings says which one nit reads, whether it is committed, and what is wrong in it, with the line. nit no longer reads `.nit.toml` and `.nit.local.toml`: move what they hold to one of the two.

## What's in it

- Appearance: a theme for light and one for dark, the code's size, colours for your vision, less motion, the two panes, and whether reviews open in focus mode.
- Diff: split or unified, how a change is marked, the minimap and sticky scroll, what is left out and what is set aside.
- Notifications: when nit tells you something, like someone asking for your review.
- AI & MCP: the AI nit runs to review (subscription or key, model), the same choices for one repository, and nit's tools in the agent you run, with what those tools may do.
- Languages: every language nit reads, the server that answers for it and its linters. For every repository, a switch starts a language's server everywhere; for one repository, it turns the server on or off over that. A language's Settings opens it in a drawer, which chooses its server, where it starts, adds your own, and adds linters.
- Plugins: your plugins, from the `plugins` folder beside config.toml, each with a switch. Off (`on = false` under `[plugins.<name>]`), its commands aren't offered and its scanners don't run. A plugin opens in a drawer with its commands, where each is offered and its key, its log, and its folder and `plugin.lua` a click away. New plugins register with `nit.plugin`, `nit.command`, `nit.check` and `nit.scanner` in `plugin.lua`. Older plugins return a table from `nit.plugin` and still load. One nit turned off for failing too often is turned back on there. One whose manifest can't be read shows its error, opens at that line, and Check again reads it once you've fixed it. The last tile, **Add a plugin**, opens the plugins folder. The plugins bundled with nit, the six scanners and GitHub, follow yours, marked core: a scanner's card has its switch once it is installed, and its drawer the command that installs it. They have no folder of yours to open. The GitHub plugin's drawer has your GitHub account and token, how often nit checks it, viewed marks in step with the pull request, GitHub's alerts, the Open in nit bookmark and the Services shortcut. Plugins also sets the least severe finding shown.
- Plugins from Git: `nit plugin add <url>[#ref]` clones a repository, reads its `plugin.lua`, and copies the plugin into the plugins folder without `.git`. `--path` installs a plugin from a subfolder. The branch, tag or full commit after `#` is what `nit plugin update` tracks later. The lock file `plugins.lock.toml` beside the plugins folder records the URL, path, ref and commit. `nit plugin list` shows installed plugins and where they came from, and `nit plugin remove <name>` removes one. Plugins in the folder without a lock entry are local: they show in the list and stay where they are.
- Plugin options: a plugin declares defaults with `nit.options { key = value }`. Your values override them under `[plugins.<name>.options]` in config.toml, keeping the default's type. Commands read the merged values as `ctx.options` or from the table `nit.options` returned.
- Plugin process permission: `ctx:exec(program, args?, opts?)` runs a program without a shell in the review's checkout (or a `cwd` folder inside it), with a timeout and capped output, returning `{ ok, code, stdout, stderr, error }`. A plugin must ask for it with `permissions = { "process" }` in `nit.plugin`; without it, `ctx:exec` throws. Unknown permissions are reported with the plugin's problems.
- Plugin HTTP permission: `ctx:http(url, { method, headers, body, timeout })` makes one http or https request and returns `{ ok, status, headers, body, error }`. Responses over 4 MiB are cut off, requests time out, and network failures come back in `error`. A plugin must ask for it with `permissions = { "http" }`. `ctx:remote()` returns the origin remote as `{ host, owner, name, url, web }`, or nil.
- Plugin forges: `nit.forge("name", { title, hosts, events, viewed }, callbacks)` declares a forge provider for repository hosts. `hosts` are host names or `*.host` patterns. Its methods are its callbacks, from the contract: `pull_request`, `post_review`, `resolve_thread`, `reply_thread`, `viewed_marks`, `security_alerts`. A name in `methods` with no callback is left out and listed among the plugin's problems. `events` are `comment`, `approve`, `request_changes`, and `viewed` is `none`, `graphql` or `full`. A callback gets the plugin's context and the method's input, and returns its output: `resolve_thread` gets `{ thread_id, resolved }`; `viewed_marks` gets `{ action = "read", owner, name, number, pr, viewer }` and returns `{ head, files = { [path] = "VIEWED" | "UNVIEWED" | "DISMISSED" } }`, or `{ action = "set", pr, paths, viewed }`; `security_alerts` gets `{ owner, name, number }` and returns `{ settings, dependabot, code_scanning }`, each `{ state = "found", alerts }` or `{ state = "no_access" | "disabled" | "failed", message }`. An answer that isn't the method's output is refused. Sign-ins and addresses are options (`ctx.options.token`), never a method's input. GitHub is a bundled core forge plugin: it resolves review threads, reads and sends viewed marks, and reads security alerts; reading the pull request, posting reviews and replying stay in nit's own GitHub code. When no forge provides a method, or the plugin isn't signed in, nit uses its own GitHub code.
- Plugin context: every callback (a command, a check, a scanner's `args`, a forge method) gets the same `ctx`: `ctx.plugin`, `ctx.options`, `ctx.review`, `ctx:log(level, text)`, the checkout reads, `ctx:json_encode` and `ctx:json_decode`, and `ctx:http` and `ctx:exec` as its permissions allow. A command adds `ctx:progress` and `ctx:open_url`; a check adds what is below.
- Plugin errors: `error(nit.error(kind, message, { retry_after = seconds }))` says what went wrong. The kinds are `signed_out`, `forbidden`, `not_found`, `rate_limited`, `offline`, `unavailable`, `invalid` and `failed`. Over the HTTP API a forge's kind is the problem of the same name (`rate_limited` is 429 with `Retry-After`; `offline` and `unavailable` are 503 and worth retrying), and `invalid`, `failed`, a Lua error or an answer nit can't read is 502 `plugin_failed`. A raised kind never counts as a crash: only a Lua error does, and three in a minute turn the plugin off.
- Plugin scanners: `nit.scanner("id", { title, program, args, about, install, link, nothing_to_scan })` adds a scanner whose output must be SARIF 2.1.0. `args` is a list of words or a function returning one, called with the plugin's context when a scan starts. `about` is shown in Settings, `install` can be text or `{ macos = ..., linux = ... }`, and `nothing_to_scan` lists exit codes that mean no findings when nothing was printed. nit's built-in scanners are bundled core plugins registered the same way.
- Plugin review context: a command's `ctx.review` has `repo`, `branch`, `base`, `merge_base`, and `files`, the paths the change touches. `ctx:read(path)` reads a text file inside the checkout and returns `text, err`; `ctx:files(prefix?)` lists tracked paths; `ctx:search(pattern, { paths, languages, limit })` searches tracked files with a Rust regex and returns `{ path, line, text }` hits. Paths that leave the checkout are refused, and large files are skipped.
- Plugin checks: `nit.check("name", { paths = { "src/**" }, languages = { "rust" } }, function(ctx) ... end)` runs its callback once for each changed file matching the filters, in Rust before Lua sees it. `ctx.file` has `path` and the changed `lines`. `ctx:find(pattern, { all = true, limit = 500 })` searches changed lines with a Rust regex and returns `{ line, text }` hits; `ctx:line(n)` and `ctx:text()` read the file. Report a finding with `ctx:report(line, message)`.
- Bindings: your keys, your editor (which `key:open-in-editor` opens), and how pull requests are checked out.
- About: your version, updates and every release's notes.

## Security scanners

nit scans each review with the scanners you have installed: Trivy, Semgrep, OSV-Scanner, Gitleaks, Grype and Snyk. They run in the review's own checkout, so your repository's own config for each applies, like Trivy's `trivy.yaml` and `.trivyignore`. What they find in the changed files shows in the bottom bar and under the lines, each with the scanner's name.

- Settings → Plugins lists each scanner as a core plugin. Turn one off with its switch. One you don't have says so, and its drawer shows the command that installs it.
- Before Trivy downloads its vulnerability database the first time, about 2 GB, nit asks.
- On a review with a pull request, GitHub's Dependabot and code scanning alerts show too. See [The pull request](#pull-request).
- In the file it's `[security]`: `severity` (`low`, `medium`, `high` or `critical`), `github`, and `on` under each scanner's own table, like `[security.semgrep]`. Trivy's table also takes `scanners`: `vuln`, `secret` and `misconfig`.
- A scanner nit doesn't know comes from a plugin of yours: one that prints SARIF. A repository's files can't add one.
- Updated plugins keep the old copy when the new source fails to read. Saved plugins are off or on with `nit plugin enable <name>` and `nit plugin disable <name>`, or with the switch in Settings.

```toml
[security]
severity = "medium"

[security.snyk]
on = false
```

## Themes from your editor

Themes you have installed in VS Code, Cursor or Windsurf are in the theme lists too, beside nit's own.

## Easier to see

Both are in Settings → Appearance, and work with any theme:

- Colour vision: pick Red–green or Blue–yellow for added lines, removed lines and warnings in colours you can tell apart. In the file it's `color-vision` under `[appearance]`: `standard`, `red-green` or `blue-yellow`.
- Reduce motion: nothing slides, fades or spins. It's always on when your system asks for less motion. In the file it's `reduce-motion` under `[appearance]`.

## Shortcuts

Keyboard shortcuts, at the foot of the list, are on their own page: see [Keyboard](#keyboard).
