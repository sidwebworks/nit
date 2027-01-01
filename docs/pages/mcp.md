# nit for your agent

Give your own coding agent the code tools nit's AI uses, over MCP. It's part of nit Pro.

## Add it

```sh
claude mcp add nit -- nit mcp
```

`nit mcp add claude-desktop` or `nit mcp add opencode` adds it to those apps. Started outside a repository, the tools follow the review open in nit.

`nit mcp` uses the nit already running, even one of another version, and starts nit only when none is running. After `nit update`, nit restarts itself. After a build of your own, run `nit restart`.

## The tools

Each tool does one job: `review`, `impact`, `diff`, `read`, `symbol`, `search`, `checks`, `source` and `execute`. Together they tell your agent what a change can break, which checks failed, the diff by syntax with reformatting set aside, and a dependency's own source at the version you use.

With a folder or `"here"`, `review` takes an optional `base` to compare the checked-out branch against (for example `"origin/develop"`), and an optional `branch` that fails without switching when another branch is checked out.

The `comment` tool leaves the agent's comments in nit as drafts, for you to keep or drop.

### Code mode

With `execute`, an agent writes one JavaScript or TypeScript program that calls the tools, in place of a call for each, and only what the program returns goes into its context. The callers of every changed function, each one read, is one call. Programs run in a sandbox inside nit, with no files, network or timers, and can call only the tools that read: not `comment`, `reply` or `review`. Each one gets at most 60 tool calls, 4 at once, 2 minutes, 20 seconds of its own work and 64 MB. When one fails, nit says the line, why, and the calls it had made. Turn it off in Settings → MCP → Run a program over the tools.

### What the tools keep

The answers of `impact`, `diff` and `symbol` are kept in nit's store on this machine, under everything they rest on: the change, the input, the base, nit's version and the language servers running. The same question about the same code is answered again without the work, byte for byte as before. An answer with a note, like a server still loading, isn't kept. The programs agents ran are kept too, with what each called and how it ended. Settings → MCP shows both, and forgets either.

## Your comments, worked through

On a review of your own branch, your agent can work through your comments. The Agent button in the review's footer has the setup command for your agent and the prompt to paste. Its `comments` tool hands over the open comments, it changes the code, and its `reply` tool answers under each comment with the files it changed. The review takes those changes in as the answer arrives, or once you're done writing; the bar over the code counts them, a dot marks each file, and Show (`r`) opens just those changes. Resolve (`x`) and the comment goes; reply (`r`) and it goes back to the agent. While it waits for more, new comments reach it once you're done writing them.

`comment` and `reply` are the only tools that write, and only to nit. Nothing posts to GitHub.

## Skills

`nit mcp skill` installs five skills that teach an agent when to use the tools: `nit-review-pr`, `nit-what-breaks`, `nit-ci-to-diff`, `nit-library-source` and `nit-pr-body`. They go in `~/.agents/skills`, where Codex, Cursor, Gemini CLI and opencode read them, and are linked into Claude Code's.

Settings → MCP says what the tools may do, like fetch a dependency's source that isn't installed.
