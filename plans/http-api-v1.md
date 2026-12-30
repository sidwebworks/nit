# nit's HTTP and WebSocket API, version 1

This is the contract between nit's server (`crates/nit`) and its page (`web/`). It replaces every
`/api/…` and `/r/<id>/api/…` route. Pages stay at `/r/<id>/…`; an agent's tools stay at
`/r/<id>/mcp/<token>`.

## Rules

- Every API path starts with `/api/v1`. A review's resources are under `/api/v1/reviews/{id}`.
- `GET` and `HEAD` change nothing. A `?fresh=1` asks for an answer that is not cached; it is still a read.
- `PUT` replaces one resource and is idempotent. A `null` value in a `PUT` body puts back the default.
- `PATCH` merges the fields sent into a settings resource (prefs, layout, commands). Fields left out keep their values.
- `DELETE` is idempotent and has no body. What to delete is in the path or the query.
- `POST` is an action or a creation. Every `POST` that changes state outside the page carries an
  `Idempotency-Key` header (see below). UI actions that only open something on this machine (an
  editor, a folder, System Settings) do not.
- Request bodies are JSON (`content-type: application/json`), including an empty `{}`.
- There is no NDJSON, no `?progress`, no GET tunnel and no polling.
- Computations the page asks while reading a review go over the WebSocket (`/api/v1/events`) as
  typed requests. They have no HTTP route.

## Errors

Every error is `application/problem+json` (RFC 9457):

```json
{
  "type": "urn:nit:problem:review_changed",
  "title": "Conflict",
  "status": 409,
  "detail": "a.ts changed since the page read it. Reload to see it.",
  "code": "review_changed",
  "isTransient": false
}
```

- `code` is stable and is what code reads. `detail` is for people.
- `isTransient: true` means the same request may succeed later, with the same `Idempotency-Key`.
  `Retry-After` (seconds) is set when the server knows how long.
- Extension members: `locked` on `402 locked` (the licence state), `signedOut: true` on a GitHub
  sign-in refusal.
- Default codes by status: 400 `bad_request`, 401 `signed_out`, 402 `locked`, 403 `forbidden`,
  404 `not_found`, 409 `conflict`, 410 `gone`, 412 `precondition_failed`, 415
  `unsupported_media_type`, 422 `unprocessable`, 428 `precondition_required`, 429 `rate_limited`,
  500 `internal`, 502 `upstream_failed`, 503 `unavailable`, 504 `upstream_timeout`.
- Transient by default: 408, 429, 502, 503, 504.
- Named codes: `review_changed`, `read_only_copy`, `agent_busy`, `no_such_review`,
  `review_unavailable`, `bad_host`, `bad_origin`, `expected_json`, `idempotency_key_required`,
  `idempotency_key_reused`, `idempotency_in_progress`, `outcome_unknown`, `interrupted`.

## Idempotency

A `POST` marked **[key]** below needs an `Idempotency-Key` header: a client-made unique string of
1 to 255 characters (a UUID). The server keeps the outcome in its SQLite store for 24 hours, by key
and route.

| Case | Answer |
| --- | --- |
| No key | `400 idempotency_key_required` |
| New key | The request runs. A success or a refusal that is not transient is kept. A transient failure is not kept, so a retry runs again. |
| Same key, same body, still running | `409 idempotency_in_progress`, `isTransient: true`, `Retry-After: 1` |
| Same key, same body, done | The kept answer, with `Idempotent-Replayed: true` |
| Same key, other body | `422 idempotency_key_reused` |
| Same key, nit stopped while it ran | `500 outcome_unknown`, not transient: check before sending a new key |

The page makes one key per action, and retries a transient failure or a lost answer with the same
key, at most three times, with capped exponential backoff and jitter.

## Operations

Work that takes a while and must survive a closed page is an operation, kept in the store:

```json
{
  "id": "op_…",
  "kind": "open-review",
  "state": "running",
  "steps": [{ "start": "Fetching the pull request" }],
  "result": null,
  "problem": null,
  "createdAt": 1767052800000,
  "updatedAt": 1767052800000
}
```

- `state` is `running`, `succeeded` or `failed`. `result` is set on success, `problem` on failure.
- `POST` that starts one answers `202 Accepted` with `{ "operation": Operation }` and a `Location`.
- `GET /api/v1/operations/{id}` reads it. Its changes arrive on the `operation:{id}` topic.
- An operation still `running` when nit starts again becomes `failed` with `interrupted`.
- Kinds: `open-review` (`result: { id }`), `open-link` (`result: { id, at }`).

## WebSocket `/api/v1/events`

One connection per page. The host, origin and sign-in checks apply before the upgrade. Frames are
JSON text, tagged by `type`.

Client frames:

| Frame | Meaning |
| --- | --- |
| `{ type: "subscribe", topic, after? }` | Hear a topic. `after` is the last cursor heard, to resume. |
| `{ type: "unsubscribe", topic }` | Stop hearing it. |
| `{ type: "request", id, op, review?, input }` | Ask a typed operation. `id` is a number the page picks. `review` names the review for review operations. |
| `{ type: "cancel", id }` | Drop a request: its work stops on the server. |
| `{ type: "presence", visible, focused }` | Whether the page is visible and is the window in front. |
| `{ type: "writing", review, drafts }` | The drafts being written in the page, for your coding agent. `drafts: []` says none is. Only for a review the connection is subscribed to. |
| `{ type: "ping" }` | Answered with `pong`. |

Server frames:

| Frame | Meaning |
| --- | --- |
| `{ type: "subscribed", topic, resumed }` | The topic is heard. Sent for every `subscribe`, a second one after `ended` too. `resumed: false` means events were missed (no `after`, or one from an earlier connection to a review that was since reopened or fell behind): the page reads its state again. |
| `{ type: "event", topic, cursor, event }` | One event. `cursor` is opaque; send the last one as `after`. |
| `{ type: "ended", topic, problem? }` | The topic stopped (the review closed or was refreshed). Subscribe again to reopen it. |
| `{ type: "progress", id, step }` | A step of a request that reports them (`review.load`). `step` is a `LoadEvent`. |
| `{ type: "result", id, output }` | A request's answer. |
| `{ type: "problem", id, problem }` | A request's refusal, as a problem body. |
| `{ type: "pong" }` | |

Topics:

- `nit`: `hello` first, then the update on offer when there is one, then updates found
  (`update`, `update-progress`, `update-failed`) and notifications (`notify`). Not resumable:
  every `subscribe` starts with `hello`.
- `review:{id}`: the review's live events (`LiveEvent` less `hello` and updates). Subscribing opens
  the review when it is closed. While subscribed and visible, the review counts as watched.
- `operation:{id}`: `{ type: "operation", operation }`, the current record first.

Requests in flight are dropped when the connection closes. The page sends them again after it
reconnects: they read and change nothing.

## Requests over the WebSocket

All take `review`, except `languageServer.check`, which reads config.toml only and may leave it
out. Inputs and outputs are generated into `web/shared/server/nit.ts` (`Ops`).

| `op` | Input | Was |
| --- | --- | --- |
| `review.load` | `{ hide: string[], have?: string }`, reports progress | `GET /api/review` |
| `review.parts` | `{ rev, at: number[] }` | `GET /api/review/parts` |
| `file.read` | `{ path, prev? }` | `GET /api/file` |
| `file.sizes` | `{ path, prev? }` | `GET /api/sizes` |
| `file.lockfile` | `{ path, prev? }` | `GET /api/lockfile` |
| `file.viewedText` | `{ path }` | `GET /api/viewed-text` |
| `file.symbols` | `{ path, prev?, old? }` | `GET /api/symbols` |
| `file.tokenDiff` | `{ path }` | `GET /api/token-diff` |
| `file.blame` | `{ path }` | `GET /api/blame` |
| `file.owners` | `{ path }` | `GET /api/owners` |
| `file.people` | `{ path }` | `GET /api/people/file` |
| `file.lineAuthors` | `{ path }` | `GET /api/people/lines` |
| `files.all` | `{}` | `GET /api/files/all` |
| `files.find` | `{ q }` | `GET /api/files` |
| `commits.list` | `{}` | `GET /api/commits` |
| `commits.sizes` | `{}` | `GET /api/commits/sizes` |
| `commit.get` | `{ sha }` | `GET /api/commit` |
| `commit.patch` | `{ sha }` | `GET /api/commits/patch` |
| `people.suggested` | `{}` | `GET /api/people` |
| `search.text` | `{ q, regex?, case?, after? }` | `GET /api/search` |
| `search.removed` | `{ q, regex?, case? }` | `GET /api/search/removed` |
| `change.impact` | `{}` | `GET /api/impact` |
| `change.rating` | `{}` | `GET /api/rating` |
| `change.introduced` | `{}` | `GET /api/introduced` |
| `change.merge` | `{}` | `GET /api/merge` |
| `conflict.staged` | `{ path }` | `GET /api/conflicts/staged` |
| `conflict.file` | `{ path }` | `GET /api/conflicts/file` |
| `conflict.check` | `{ path, text }` | `POST /api/conflicts/check` |
| `code.identifiers` | `{ path, side, line }` | `GET /api/identifiers` |
| `code.definition` | `{ path, side, line, name?, col? }` | `GET /api/definition` |
| `code.typeDefinition` | `{ path, side, line, col }` | `GET /api/type-definition` |
| `code.implementations` | `{ path, side, line, col }` | `GET /api/implementations` |
| `code.callers` | `{ path, side, line, col }` | `GET /api/callers` |
| `code.hover` | `{ path, side, line, col }` | `GET /api/hover` |
| `code.references` | `{ name, path, side, line, col? }` | `GET /api/references` |
| `code.outside` | `{ id }` | `GET /api/outside` |
| `package.info` | `{ eco, name, spec? }` | `GET /api/package` |
| `checks.run` | `{ paths?: string[] }` | `POST /api/checks/run` |
| `languageServer.check` | `{ entry, was }`; `review` optional | `POST /api/language-servers/check` |

## HTTP routes

`R` is `/api/v1/reviews/{id}`. The same settings routes (marked **S**) are served at `/api/v1/…`
with no review, and at `R/…` for a review's repository.

### nit itself

| Method and path | Was |
| --- | --- |
| `GET /api/v1/boot.js` | `GET /api/boot.js` |
| `GET /api/v1/editor-theme?name=` | `GET /api/editor-theme` (also the review's) |
| `GET /api/v1/launchpad` | same |
| `GET /api/v1/launchpad/waiting?fresh=1` | same |
| `GET /api/v1/launchpad/{id}/map` | same |
| `PUT /api/v1/launchpad/{id}/archived` `{ archived }` | `POST …/archive` |
| `POST /api/v1/launchpad/{id}/read` | same |
| `POST /api/v1/opens` `{ clone, target }` **[key]** → 202 operation `open-review` | `POST /api/open?progress` |
| `POST /api/v1/opens/ahead` `{ clone, target }` | `POST /api/open/ahead` |
| `POST /api/v1/link-opens` `{ link }` **[key]** → 202 operation `open-link` | `POST /api/open-link?progress` |
| `GET /api/v1/operations/{id}` | new |
| `POST /api/v1/updates` **[key]** | `POST /api/update` |
| `GET /api/v1/about?fresh=1` | `GET /api/about?check` |
| `GET /api/v1/log` | same |
| `GET /api/v1/changes`, `GET /api/v1/changes/{version}` | same |
| `PUT /api/v1/changes/seen` | `POST` |
| `GET /api/v1/notifications` | same |
| `POST /api/v1/notifications/ask`, `/test`, `/system` | same |
| `GET /api/v1/services-menu` | same |
| `PUT /api/v1/services-menu/shortcut` | `POST` |
| `POST /api/v1/services-menu/system` | same |
| `PUT /api/v1/login-service` `{ on }` | `POST /api/service` |
| `PUT /api/v1/login-service/declined` | `POST /api/service/declined` |
| `GET /api/v1/license?fresh=1` | `GET /api/license?check` |
| `PUT /api/v1/license` `{ key }` | `POST /api/license/activate` |
| `DELETE /api/v1/license` | `POST /api/license/deactivate` |
| — | `POST /api/focus` is now the `presence` frame |

### Reviews, served by the daemon

| Method and path | Was |
| --- | --- |
| `POST R/refresh` **[key]** | `POST /r/<id>/api/refresh` |
| `POST R/opens` `{ target }` **[key]** | `POST /r/<id>/api/open` |
| `GET R/bases` | same |
| `POST R/bases` `{ base }` **[key]** | `POST /r/<id>/api/base` |

### A review's resources

| Method and path | Was |
| --- | --- |
| `GET R/desk` | same |
| `GET R/agent`, `GET R/agent/job` | same (were asked over the live connection) |
| `GET R/agent/changes` (text) | same |
| `POST R/agent/stop` | same |
| `POST R/agent/apply` **[key]**, `POST R/agent/undo` **[key]** | same |
| `POST R/guide`, `R/coreview`, `R/ask`, `R/learn` **[key]** | same |
| `GET R/asks`, `DELETE R/asks/{id}` | same |
| `PUT R/drafts/{id}` | `PUT /api/drafts` |
| `DELETE R/drafts/{id}` | same, without a body |
| `POST R/drafts/{id}/replies` **[key]** | `POST …/reply` |
| `GET R/drafts/{id}/changes?at=` (text) | same |
| `POST R/drafts/{id}/apply` **[key]** | same |
| `POST R/reverts` **[key]** | `POST /api/revert` |
| `PUT R/viewed` `{ paths, viewed }`, `If-Match: "<rev>"` | `POST /api/viewed` with `rev` in the body |
| `GET R/image`, `GET R/image-diff` | same |
| `GET R/github?fresh=1` | same |
| `POST R/github/reviews` **[key]** | `POST /api/github/review` |
| `PUT R/github/threads/{id}/resolved` `{ resolved }` | `POST …/resolve` |
| `GET R/learned`, `DELETE R/learned` | same |
| `DELETE R/learned/dismissals?label=&severity=&fileKind=` | `DELETE /api/learned` with `{ group }` |
| `GET R/context`, `DELETE R/context/{answers\|programs}` | `DELETE /api/context` with `{ what }` |
| `POST R/open-in-editor`, `POST R/reveal` | same |
| `GET R/intel/status` **S** | same |
| `PUT R/intel/servers/{id}/enabled` `{ on }` | `POST /api/intel/switch` |
| `POST R/intel/servers/{id}/install` | `POST /api/intel/install` |
| `POST R/packages/install` **[key]** | same |
| `GET R/conflicts` | same (was asked over the live connection) |
| `GET R/conflicts/picture` | same |
| `POST R/conflicts/resolve`, `/start-over`, `/generated`, `/stage`, `/merge`, `/abort` **[key]** | same |
| `GET R/plugins` **S** | same |
| `POST R/plugins/runs` **[key]** | `POST /api/plugins/run` |
| `POST R/plugins/spans` | same |
| `GET R/plugins/{name}/log` | same |
| `PUT R/plugins/{name}/on` | `POST` |
| `POST R/plugins/folder`, `R/plugins/{name}/folder`, `R/plugins/{name}/source` | same |
| `POST R/security/scans` `{ again, download }` **[key]** | `POST /api/security/scan` |
| `GET R/security/scanners` **S** | same |

### Settings (**S**: at `/api/v1/…` and at `R/…`)

| Method and path | Was |
| --- | --- |
| `GET /config` | same |
| `PUT /config/{key}` `{ value }` (`null` puts back the default) | `PUT /api/config` with `{ key, value }` |
| `POST /config/open` | same |
| `PUT /settings/theme` `{ theme }` | `PUT /api/settings` with `{ theme }` |
| `PATCH /settings/layout` | `PUT /api/settings` with `{ layout }` |
| `PATCH /settings/prefs` | `PUT /api/settings/prefs` |
| `PUT /settings/codex-key`, `/claude-key`, `/compatible-key` `{ key }` | same |
| `GET /settings/compatible-key` | same |
| `GET /settings/github?repo=`, `PUT /settings/github?repo=` `{ token }` | same |
| `GET /settings/commands`, `PATCH /settings/commands` | `PUT` |
| `GET /agents/choices`, `GET /ai/models`, `GET /ai/runs` | same |
| `GET /auth`, `GET /auth/codex`, `GET /agents` | same |
| `GET /language-servers` | same |
| `PUT /language-servers/languages/{language}/server` `{ server }` | `POST …/choose` |
| `PUT /language-servers/servers/{id}` `{ entry, was, language, role }` | `POST …/save` |
| `DELETE /language-servers/servers/{id}` | `POST …/remove` |
| `PUT /language-servers/languages/{language}/linters/{id}` `{ on }` | `POST …/lint` |
