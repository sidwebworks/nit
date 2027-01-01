# The pull request

Read the pull request beside the code: its description, its checks, and where your review stands.

`key:pull-request` opens it: the description, the checks and the lines CI flagged, and where your last review stands.

## What to read, in order

The Overview lists the changed files in the order to read them, and **Start reading** opens the first one you haven't viewed.

![The Overview: the description, then the files to look at closely, the code, and what to skim](/shots/pull-request.webp)

- **Look closely**: what can break. Each file says why: how many places outside the change use it, and how much of it no test uses.
- **Code**: the rest of the code, by part of the codebase. Open a part to see its files.
- **Skim**: tests, docs, and what was only moved, reformatted or generated.

Tick a file or a whole part to mark it viewed.

## Threads

Comments already on the pull request show in the diff, on their lines. `key:next-comment` and `key:prev-comment` move between them, `key:reply` replies, and `key:resolve` resolves a thread or opens it again.

## GitHub security alerts

GitHub's Dependabot alerts and code scanning alerts for the changed files show beside what your own scanners find, marked as GitHub's. nit only reads them.

- Code scanning needs your sign-in's `security_events` scope. Without it, nit shows the command that adds it: `gh auth refresh -s security_events`.
- If the alerts are off for the repository, nit says so, with a link to the repository's security settings.
- Turn them off in Settings → Plugins → GitHub.

## New commits

When the branch gets new commits, a card at the foot of the window says the review is out of date. Refresh in that card, or `key:reload`, reads them.

## Compare with something else

`key:change-base` compares with another branch, a commit, or what isn't committed yet.
