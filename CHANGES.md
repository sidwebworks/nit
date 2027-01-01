# What's new in nit

What each release brings, newest first. nit shows it after it updates, and before, for the release it offers. A release adds its section here with its version bump; the release takes its notes from it.

## 1.23.0

- Settings → AI & MCP → **Accounts** is the one list of everything that can run AI: your own sign-ins, accounts with their own login folder, API keys with their provider, address and model, and other agents. Pick an account for everywhere, or for a repository, organization or folder under **For**; a review can pick another from its AI pane or Ask box, and keeps it. An account's folder signed in to someone else blocks AI there (Claude Code; Codex doesn't say who is signed in). A repository naming an account nit doesn't have has AI off, never a fallback.
- Per-repository settings for AI, languages and language servers, in `config.toml` under `[repo."…"]`, or in Settings with the **For** picker: an exact repository origin, a GitHub organization, or a folder. The most specific scope wins, and linked worktrees follow their main repository.
- A repository can have one settings file, `nit.toml` or `.nit/config.toml`. One git tracks may set file categories only: a pull request can't ship commands, AI choices or servers that run on your machine. **Bindings** says which file nit reads, whether it is committed, and what is wrong in it. `.nit.toml` and `.nit.local.toml` are no longer read.
- Plugins have one typed Lua API: commands, checks, scanners, forges and options (`nit.options`), with declared permissions for running a program and making HTTP requests. `nit plugin add`, `list`, `update` and `remove` install plugins from Git and track them in `plugins.lock.toml`. The bundled scanners and GitHub are core plugins. Settings → Plugins lists every plugin with its type, logo, status and switch; a drawer holds its commands, log and settings, and GitHub's connections, security alerts and other settings live in its own drawer.
- Appearance → **Code font** picks a monospaced font installed on this machine for code, kept in `config.toml`. Default is nit's own stack.
- The status bar's rating no longer lists risks in words or counts "untested". Its popover names each part of the bar with its lines and says each risk once, in a sentence. A rating kept for the same patch, base and nit is reused on Refresh.
- A commit opens in a popover from a blame line or the status bar's line history, with its summary and totals.
- The file list filters to unviewed, commented or finding files.
- The palette opens with the actions that fit the selected code or file.
- A Launchpad group can be closed, and stays closed.
- Logs open in a terminal viewer with colours by level.
- Provider presets and model lists fall back to the models.dev catalog when no key is saved.
- `review` for a folder now takes `base` (for example `origin/develop`) and `branch` (which must already be checked out; it never switches). `nit mcp` uses the nit already running instead of replacing it.
- Fix: Antigravity co-review stopped after a few seconds with an answer that wasn't JSON. Antigravity asks before it calls any MCP tool, nit refused that as a command, and Antigravity ended its turn there. nit now allows its own tools, and asks an agent that ends its turn at a refusal to go on without what was refused.
- Fix: Codex co-review failed when nit was already registered with `nit mcp`, because the session's tools server shared the name `nit`. It is now `nit-review`.
- Fix: comments on expanded lines outside the diff's hunks were lost.
- Fix: a security scanner that crashed showed its stack instead of why it crashed.
- Fix: collapsed lines can be opened from the keyboard.

## 1.22.0

- Open in nit, in every app's Services menu on a Mac. Select a link to a pull request in Slack, a mail or a page, right-click, and choose Services → Open in nit to open its review. nit starts first if it isn't running. Where you selected no link, it opens the one you copied, which is how a Slack link shown as words opens. Settings → Connections gives it the shortcut ⌃⌥⌘O, or opens System Settings for another.
- Fix: nit didn't let go of its caches when the Mac ran low on memory. The watch for it never started.

## 1.21.0

- People shows who last changed each line of the open file, on both sides of the diff, and each person's share of the lines on screen. Click a name to mark their lines in the diff and on the minimap, in a colour of their own; point at a name to mark theirs while you do. **Copy @-names** copies the people you picked, and Esc lets them go.
- A suggested reviewer opens to the files that make them one: those they own, and those they changed lately, with when. Click one to open it.
- Inline blame: who last changed a run of lines, and when, after its code. Point at it for the commit, and click to open it. Turn it on with the button in the file's header, or in Settings → Diff.
- Co-review learns from what you do with its findings, not only from what you dismiss. Accepting one, as it is or edited, counts for findings like it. A dismissed finding asks **Why?**: Wrong, Not worth raising or Already handled. Already handled teaches nothing.
- Co-review is told about a kind of finding only once you've dismissed two as wrong, or three in all, and more than you accepted, in the last 90 days. One dismissal used to quiet every finding of its label across the repository. Minor kinds are raised less. An important kind is checked harder, never dropped.
- A kind of finding is now its label, its severity and its file type, so dismissing a nitpick in a `.ts` file doesn't quiet nitpicks in `.rs` files.
- Settings → Review Style shows each kind of finding you dismissed with its counts, whether co-review is told about it, what you did with proposals in the last 30 days, and the exact words co-review is told. Forget one kind, or everything. Nitpicks in co-review, Follow the reading order and Project guidelines live there too.
- Code mode: `nit mcp` has an `execute` tool. Your agent writes one JavaScript or TypeScript program that calls nit's tools, and only what it returns goes into its context, in place of a call for each. Programs run sandboxed inside nit, can't write, and have limits on calls, time and memory. Turn it off in Settings → MCP.
- The answers of `impact`, `diff` and `symbol` are kept, under everything they rest on, so the same question about the same code is answered again without the work. Settings → MCP shows how much is kept and the programs agents ran, with what each called, and forgets either.
- Hover over a name the language server can't see into says why: the package isn't installed, or the file is outside every tsconfig, and what would help.
- nit uses less memory, CPU and disk: smaller caches, language and MCP servers that stop when idle, and memory given back when the system runs low.
- Fix: a security scanner that was scanning, or waiting for its database, offered to install it. Only one that isn't installed does.
- Fix: Comment, Suggest and Ask AI on the bar under selected lines did nothing.
- Fix: two notes under the same line drew a doubled line between them.
- Fix: a one-line message under the code could cut its words off before the code's edge. It runs the code's whole width.

## 1.20.0

- Settings → Languages is now Language servers. Each language's Settings opens it in a drawer, where you choose the server that answers for it: nit's choice, another one nit knows, or your own. Back to nit's choice puts it back. Want `tsrs` instead of `tsc` for TypeScript? Choose it there.
- Add your own server from a language's drawer, with its command, its file types and its options. nit says what's wrong with it before you save, and you can edit or remove it later.
- Linters: add a server such as oxc to a language, and its problems show beside its server's. A linter answers nothing else.
- The language's name in the bottom bar opens its drawer.
- What you choose is yours, in `config.toml` under `[languages.<id>]`. A repository's `.nit.toml` can't choose a server or add one.
- `nit mcp` no longer has the old `code` tool, which took an `op` and did everything. Its own tools do the same, one job each: `review` to choose a review, `impact` for what a change can break, `diff` for what changed, `read` for a file, `symbol` for a name's definition, uses and callers, `search` for text or code by its shape, `checks` for CI and `source` for a dependency's code. Use those instead.
- Security scanners: each review is scanned with the ones you have installed, among Trivy, Semgrep, OSV-Scanner, Gitleaks, Grype and Snyk. What they find shows in the bottom bar and under the changed lines, each with the scanner's name. A plugin can add a scanner of its own. Turn each on or off in Settings → Security, which also shows how to install one you don't have.
- On a review with a pull request, GitHub's Dependabot and code scanning alerts for the changed files show beside them. If GitHub won't give them, nit says why and how to fix it.
- A co-review decides whether the code reaches each scanner's finding, one finding at a time.
- nit's own Zinc Dark and Zinc Light are the default themes. A theme you chose stays.
- The peek of a name's references resizes from its bottom edge and keeps that height, and Enlarge makes it as tall as it goes.
- A pull request's checks fold into one line, open on their own when one fails or is running.
- A file with no owner in CODEOWNERS shows who changed its lines lately in its header.
- On the home page, a review's repository links to its page, and its size shows as bars.
- Fix: the home page showed "Migration out of order" once per migration. It shows it once, with how many.
- Fix: after Show the whole file, the name of the code you'd scrolled into could stay drawn over the file's first line.
- Settings shows one page at a time, each from its top; a search still looks through every page.
- Toasts are wider, say a second fact on a line of its own under the first, and keep their × inside, at the end of the row.
- Settings has a Plugins page: each of your plugins with what it's for and a switch, and a drawer with its commands, where they're offered and their keys, its log, and its folder and plugin.lua a click away. One nit turned off for failing too often is turned back on there; one that can't be read shows why and opens at that line.
- Add a server for a language nit has none for, like Nix, from the **Add a server** tile in Settings → Language servers. Once saved, the language has a tile of its own.
- Settings → Language servers shows each language as a tile: its server, a dot for how it is doing, its switch, and its install in a popover from its tile. A language's drawer picks its server from cards.
- Settings → Plugins shows each plugin as a card with how it is doing and the keys it adds; its drawer lists the commands as the palette does, and its log colours each level.
- TypeScript's servers: tsrs takes vtsls's place. It is found in the project, as its tsc is, or on your PATH; install it with `npm i -g tsrs`.
- Refresh, on the Out of date strip, is amber: the code changed and waits on you.
- A review whose folder is gone opens in nit's window, with its name in the title bar, why it can't be read, and All reviews. It was a bare page of its own.
- A drawer over Settings closes when you click beside it, like every other drawer.
- The foot of Settings' sidebar is one quiet row: About, Keyboard shortcuts, Docs and config.toml as icons, and your plan at its end.
- "Out of date" is a strip across the window under the title bar, what changed on the left and Refresh at its right end. Your agent's notices show there too.
- A review's size bars are coloured by how much there is to read: green, orange or red.
- Settings sections are divided by a hairline and more room, each with its line under its title.
- Fix: a co-review could propose what a comment on the pull request already said on those lines. It is told what's been said there, and leaves those lines alone.
- Fix: a security scanner that failed showed only the last line it printed, often not why, and offered to install it. It shows its last few lines, and no Install.
- `nit --attach` comes back after your terminal restarts, in a terminal that supports the Program Resume Protocol, once you trust nit there. Leave with q and it doesn't.
- Fix: a comment on lines could land on another line when the pull request moved and nit couldn't fetch its new commit. Now it isn't sent: it stays pending, saying why, with Fetch and try again. File comments and replies still post.
- Fix: a co-review with an Agent Client Protocol agent no longer stops when the agent asks to run a command. nit says no, and the agent goes on with the review.

## 1.19.1

If you run nit on Linux, update to this one.

- Fix: on Ubuntu 24.04, stopping an AI agent or a language server could close every program you had open, or leave the agent running. It now stops only what nit started.
- Fix: on Linux, nit could keep a processor busy for as long as a review was open.
- Fix: two nits started at the same moment on a new machine no longer fail with "database is locked".
- Fix: going through a co-review's comments no longer stops on a file the review doesn't show any more. The comment comes back if its file does.

## 1.19.0

- Your coding agent can work through your comments. On a review of your own branch, press the plug button under the file list and paste its line into Claude Code, Codex or Cursor. The agent takes each comment, changes the code and answers in the thread. Resolve it with x, or reply with r and it goes back. Part of nit Pro.
- Its changes come in when it answers. Show (R) opens only what it changed, with each answer under your comment. If you're writing at the time, the code stays where it is until you're done.
- Your agent gets a comment once you're done writing it, and what you edit before it starts on one isn't shown as its change.
- Focus mode, on z: only the code, with a strip of the files beside it and the keys that move you on under it. z or Esc brings the review back.
- The file list shows your progress as a bar and the review's risks in words. An orange mark shows which files the risks are in: how many other places a change reaches, or that no test uses it.
- The diff header says which change you're on, with buttons for the previous and the next. Actions you need less often are in its … menu.
- The outline opens on the symbols the change touches. All is one click away.
- The AI panel, co-review comments and Ask have a new look. A co-review comment shows how sure it is and what it rests on, Accept all lets you leave some out, and Ask takes @ to name a changed file and suggests what to ask next.
- Select several lines to comment, suggest a change or ask AI from a bar under the code.
- A key saved for the wrong AI provider is noticed, with a button that puts it in the right place.
- Typing a comment in a big review is quicker, and the Launchpad loads less.
- Fix: a refresh leaves you where you were reading.
- Fix: names with underscores keep them in the bar under a co-review.

## 1.18.4

- Fix: a review whose pull request was merged or closed says so. It no longer warns that main would conflict, or offers to merge main in.

## 1.18.3

- An update is offered by a badge in the page's bar instead of a toast over the page. Press it for What's new and Update and restart; how the update goes, and why it failed, show in the same place.
- Fix: Update and restart, and Try again, work on the first click.
- Fix: Settings → About says how an update is going, and why it failed.
- Fix: toasts no longer cover the Launchpad's key hints.
- Fix: the file list's search button stays inside the list while an update is waiting.

## 1.18.2

- Fix: a file clicked while the file list is still scrolling opens on the first click.
- Fix: in a big review, files kept getting slower to open until nit was restarted. They open at once now, whatever nit is still working out.
- Fix: Copy lines copies straight away.
- Fix: after you merge main into your branch, its review shows only your branch's changes, not main's files too.
- Fix: Refresh goes away once the review is up to date.
- Coming back to a review that hasn't changed no longer loads it all again.
- nit's log names any answer that takes more than ten seconds.

## 1.18.1

- Every key and button shows that it did something. A button that starts work spins until it's under way, one that can't act says why, and a key that can't act is off and left out of the palette.
- Update to in Settings works before nit has heard there's an update.
- Look for hidden risks, and any co-review you start, opens the AI panel so you can watch it run.
- Esc hides the cursor line but keeps its place, so c, g d and Shift+F10 still act on it.
- n and p go on to the next file's changes, and n, p, j, k, ] and [ go round at the ends of the review.
- Approve… and Request changes… in the palette open the pull request panel at your review.
- Fix: a toast or popover no longer stops the review's keys, and ⌘[ with nowhere to go back no longer leaves nit.

## 1.18.0

- nit rates how much a review asks: an effort level from the lines there are to read, with the risks beside it. The review's header, the pull request panel and the Launchpad show it, with why. Look for hidden risks starts a co-review aimed at what the counts can't see.
- Right-click a name or a line anywhere nit draws code for nit's own menu: the name's lookups first, then Open in editor and the copy actions.
- A pull request's review shows the picture of the organisation or person it belongs to at the top left, where nit's logo was.
- The docs are at nit.sidwebworks.com/docs. F1, or the ? in a panel, opens the page for what you're doing.
- Keys are drawn as keys, and a sequence as one key then the next.
- Fewer toasts. A setting that didn't save says so on its own row, and a review that didn't post says why in the review box, each with Try again. When nit stops answering, a bar at the top says so. Abort the merge asks on its own palette row.
- The Ask box says when there's no AI to ask yet, with Set up AI.
- The pull request panel reads like a document: the description first, code blocks in the text's column, long lines wrapped, and diff blocks coloured like the diff.
- Fix: the file list header keeps the branch name readable, the conflict view fits a narrow list, and the language servers popover stays inside the outline.

## 1.17.1

- Fix: the update offer keeps its title on one line, with What's new and Update and restart in a row under it.

## 1.17.0

- The AI co-review reads each part of a change from three angles at once, a reviewer each: what fails and what it leaves behind, data and concurrency, and every other path that needs the same rule. It finds more of what a review bot would raise in a later round. Two reviewers on one line make one comment.
- Learn from past reviews: nit reads the review threads of your repository's last 50 merged pull requests and adds the problems reviewers raised in more than one to REVIEW.md, each with its pull requests. Keep, edit or discard them in the diff like any other change. In the command palette; it needs a GitHub sign-in.
- With those rules in REVIEW.md, the co-review checks every changed function against each one.

## 1.16.1

- Read through code from the keyboard: Space and Page Down scroll a page, Shift+Space and Page Up go back. On a Mac, Ctrl+F and Ctrl+B do the same, and Ctrl+D and Ctrl+U scroll half a page.
- The cursor line moves with the code, so the down arrow or c carries on from what you see.

## 1.16.0

- nit says what an update brings before you install it: What's new on the update offer and in Settings → About shows the newer release's notes, with the update a click away.
- After it updates, however you updated, nit says so once, with What's new for every release since the one you had.
- Settings → About and the command palette show the notes of every release.

## 1.15.1

- The AI co-review checks what it used to leave as "couldn't check". When it skips a type, a caller, CI or a changed file, nit sends it back to check, so "Couldn't check" now holds only what no tool can reach.
- Changed code that no test covers has its own "Tests" section in the co-review, instead of sitting under "Couldn't check".
- Fix: with viewed files hidden, Previous file (k) goes back to a viewed file again, such as the one you just marked.

## 1.15.0

- Open a pull request in nit without the terminal: nit://github.com/acme/shop/pull/7 (the pull request's address after nit://) opens its review in a new tab, in the folder you last reviewed that repository in. On a Mac.
- An Open in nit bookmark for your bookmarks bar opens the pull request you're looking at on GitHub. It's in Settings → Connections.
- The pull request panel copies a nit link, so a teammate's nit opens the same pull request.
- Fix: after a commit, Refresh puts GitHub's comments back on their lines straight away.

## 1.14.2

- On a Mac, the keychain stops asking for your password after every update. It may ask one last time.
- An update through Homebrew says what it's doing: updating, downloading or installing.
- Fix: GitHub comments show on their own lines when your checkout is behind the pull request or has edits of its own, and comments you post land on the right lines.
- Fix: copying lines you dragged past the edge of the screen copies all of them.
- Fix: nit's app keeps a valid signature, so macOS remembers what you allowed it.

## 1.14.1

- The Launchpad has a refresh button (R) that asks GitHub again right away. If GitHub doesn't answer, your pull requests stay listed and nit says so.
- The menu bar icon stays in sight: it no longer ends up hidden behind the notch, and keeps the place you drag it to.
- Folders you close in the file list stay closed after a new commit.
- A viewed file stays viewed when a commit only changes what you hide, such as a reflowed line or imports in a new order.
- Fix: picking a comment in the review panel shows it, and its rows show the whole comment with its line numbers.
- Fix: replies and comments come into view when you go to them, and nothing you write while a review posts is lost.
- Fix: one Esc closes a panel, Enter does what has the focus, and keys act on what you see.
- Fix: a jump goes where it says, and Back returns from it.
- Fix: a comment you leave empty is removed, and a suggestion you were typing stays.
- Fix: the conflict view's keys go to the conflict they name.
- Fix: what GitHub refuses is said in GitHub's own words.
- Fix: Settings opens with all its pages after you close it with Back.

## 1.14.0

- nit stays running when the last review closes, so its menu bar icon and notifications stay too. Settings → About turns that off.
- On a Mac, nit is an app in your Applications folder: open it from Spotlight to start nit.
- A page says when nit has stopped, with how to start it, and picks up where it was once nit is back.
- Start at login is offered once, and takes effect straight away.
- A right click on selected lines keeps them, and the menu acts on all of them. Line numbers have the menu too.
- Fix: clicking a line number selects that line the first time.
- Fix: nit always stops when told to, and a review no longer misses changes because watching its files got stuck.

### nit Pro

- Your own agent can leave comments in nit, with suggested changes. You accept, edit or dismiss each one, and nothing is posted.
- Fix: an AI job cut off by an update or a restart no longer says nit hit a problem.

## 1.13.0

- Files you mark as viewed are marked on the GitHub pull request too, and the other way round. On by default; Settings → Connections turns it off.
- Viewed marks survive a rebase, and a file that changed since you viewed it says so. V marks every shown file, J opens the next unviewed one, g v the next one that changed.
- Choose what a review is compared with: click the base in the file list, or press g b. Your comments and viewed marks come along.
- Moving between files no longer flashes: the file, its outline and its header appear together.
- Fix: a file with hidden changes opens again instead of taking the review down.

### nit Pro

- A finding stays the AI's until you change or accept it, and undo gives it back.
- Fix: nit's tools connect in newer AI clients that start outside a repository.

## 1.12.1

- A new review request shows on the Launchpad by itself within a minute, and its notification comes as fast.
- The Launchpad lists the pull requests that changed since your review, with how you reviewed each.
- Inside a review, nit's logo counts the pull requests waiting for you.
- Fix: the review sheet, the pull request panel and the AI panel take every click. A click made while one slid in or out was lost, and closing one too soon left the page unclickable.

## 1.12.0

- Comments, threads and check annotations under a line share one layout, and in a split diff they are as wide as the diff.
- Settings, the review sheet, the pull request and the AI panel are in the address, so Back, Forward and a reload work.
- A review with no changes takes a branch, commit or pull request to review, and fills in when the code changes.
- Copy link and Open on GitHub go to the line in the pull request's diff.
- Buttons show when they are working, and a disabled one says why.
- An update shows its progress on every page, and says when it is done.
- The outline's filter is behind a search icon.

### nit Pro

- The co-review is read in the code: a bar steps through its findings, and each file has a Co-review tab beside the outline.
- Findings are shorter, with Accept, Dismiss and Edit in the card's head.
- The AI review looks for bugs first and reads the description as context.
- Settings → AI is one choice, your subscription or an API key, and Model lists what your source offers.
- Settings → MCP asks which agent and shows its two commands.

## 1.11.0

- Review a pull request the way GitHub does. Post a comment at once, or add it to a review and submit them together with Approve, Request changes or Comment.
- The pull request panel has the review box, so you can approve with no comments.
- Copy in the line menu has its own submenu.
- Empty and failed states say why and offer the next step.
- Shorter text throughout, with the detail in tooltips.
- Fix: when some comments of a review didn't post, submitting again no longer posts the summary a second time.

### nit Pro

- The co-review screen has its controls: accept, edit or dismiss each finding, accept all, and move between findings from the keyboard.

## 1.10.0

- Resolve a merge without leaving nit. When the badge says files would conflict with the base, its menu now has Merge and resolve here: nit starts the merge and opens the merge view on the conflicts. It starts only from a clean checkout on a branch, and stops before the commit, which stays yours.
- Abort a merge from the merge view. Your checkout goes back to how it was before the merge.
- Pull requests without a GitHub sign-in. nit opens and refreshes a pull request with git alone when you aren't signed in to GitHub, or when the origin is GitLab or Gitea, and it notices new commits as they arrive. It says what a review does without a sign-in and what signing in adds.
- Links to a file's lines, the branch and the pull request on the host work without a sign-in.
- Search the whole repository from the palette by typing: where a name is declared, and the lines that hold the text. Search also finds the lines a change removed.
- Fix: Keyboard shortcuts opens from nit's own Settings page, by its link and by ⌘/. With no review open, both did nothing.

### nit Pro

- AI with nothing to install. nit now has its own engine: save an Anthropic or OpenAI API key, or the address of a server that speaks OpenAI's chat API (OpenRouter, Ollama, LM Studio), and AI runs. Claude Code and Codex work as before, on your own sign-in.
- One choice decides what runs AI: Run AI with, in Settings → AI. If you have a saved key and are signed in to Claude Code, nit stays on Claude Code and asks once whether to use the key. It never switches on its own, and nit status says what runs AI and why.
- Fix: in 1.9.0 a co-review, a question, the reading guide and applying comments were refused nit's tools. They work again.
- Co-review a change too large for one prompt. nit reviews it in parts, by folder, and joins the answers into one report.
- Co-review holds each finding to the code before reporting it: it follows the trigger through every guard and caller, and says only what it read.
- What a co-review said about a line shows under that line, even when it is short of a comment.

## 1.9.0

- Very large changes open much faster. nit sends the file list first and each file's diff as you reach it, so a review of tens of thousands of files is on screen without waiting for all of it.
- Navigate from removed lines. A name on a red line goes to its definition, shows its hover and finds its uses, as names on the new side do.
- Fix: nit no longer hangs while macOS asks whether it may read its keychain, as it can after an update. The page loads, says what your system is asking, and picks up your key once you answer.
- Fix: a pull request is no longer attached to a review after its folder moved to another branch.

### nit Pro

- Your agent gets eight tools in place of one: review, impact, diff, read, symbol, search, checks and source, each with typed inputs. The old code tool still answers.
- review opens with what nit already found for the change: migrations out of order, restated SQL, and what to check first.
- impact answers by the kind of change. A changed signature lists its uses, a changed thrown or returned value lists the code that reads it, and a refactor lists the calls left in the old form.
- search finds code by its shape, not only its text.
- checks lists the errors the change introduces, from your language servers.
- Faster and steadier answers: a cold impact takes about a third of the time, long calls report progress, and answers stay within what agents accept.
- Co-review follows the same method as the skills nit ships for your agent.
- nit's skills are rewritten for the new tools. Run nit mcp skill to install them again.

## 1.8.0

- Revert one change from the diff. With the cursor on a change, press ⌘⌫ (Ctrl+Backspace on Linux), or use the command palette or the right-click menu: the base's lines go back into your working tree. A toast undoes it. nit writes nothing when the file changed since the diff was read.
- Collapse every folder in the file list with one button, and expand them all again.
- Show a file or folder in Finder, or your system's file manager, from the file list's right-click menu.
- The button that finds the open file in the file list is now in the bar over the diff, so it is there when the list is closed.

### nit Pro

- Co-review picks the skills that fit a change on its own. Choosing them one by one is gone from Settings → AI and from the co-review: there is nothing to set up.
- For a pull request's description, co-review holds to one standard: your skill named pr when you have one.

## 1.7.1

### Fixes

- The menu bar icon opens its panel again. In 1.7.0 clicking the icon showed nothing.
- Settings → About looks for a newer nit every time it opens or reloads, not only when you press refresh.

## 1.7.0

- Notifications on your device, from nit itself: when a review is requested, when a pull request you have open changes, and when a newer nit is out. Choose which in Settings → Notifications.
- Updates reach you sooner. nit looks for a new version every hour and tells you outside the page too, and it can install updates on its own if you turn that on.
- Settings is nit's own page now. It opens without a review, and you pick a repository only where one decides something: its language servers, its commands.
- Every language server is listed in Settings → Languages, each ready to install or turn on.
- New toasts: clearer, stackable, and Esc dismisses them.
- Smaller fixes: the command palette shows its mode as you type a prefix, and long tooltips wrap.

### nit Pro

- Co-review now judges how a change is built, not only whether it works: duplication, tangled code, functions doing two jobs. Structure comments are marked apart from bugs.
- Co-review applies your own skills. It picks the ones that fit the change, from your skills folders and the repository's, and says which it used. Set each to Auto, Always or Never in Settings → AI.
- Open a co-review in full with g a: everything it checked, traced, let go and couldn't check, untruncated.
- You're notified when AI work finishes.
- What a change can break is more exact and now covers SQL: functions and views a migration restates, and the code that calls them by name. A migration dated before the newest on the base branch is flagged.
- A restated SQL function is compared with the one it replaces.
- Your agent gets exact answers without setup: nit starts an installed language server on its own, except ones that run the branch's build files.
- nit's skills for your agent are rewritten with worked examples, install once for every agent (Claude Code, Codex, Cursor, Gemini CLI, opencode), and a new one, nit-pr-body, writes a pull request's description from what the change really does.

## 1.6.1

- Settings has its own page. Open it with ⌘, from the home page or the menu bar, and switch between your repositories at the top.
- nit opens faster: each part of it loads when you first need it.
- Come back to nit and what changed while you were away is already up to date.

### nit Pro

- nit mcp works from Claude Desktop and opencode: run nit mcp add claude-desktop (or opencode). Your agent follows the review open in nit, or opens a pull request from its link.

## 1.5.0

- Archive a review from the Launchpad with its button or the e key, and bring it back from there or by opening it again.
- A review whose folder was deleted now says so on its page, with what to do next, instead of showing an error.
- nit update starts the new version right away, instead of leaving the old one running.
- C++ reads better: a macro like Handle(T) is no longer taken for a function, and a function's outline covers its whole body.
- Smaller fixes: a new install's Launchpad saves your theme.

### nit Pro

- nit mcp can read a dependency's own source, at the version your project uses.
- Pointing your agent at a pull request now gives it the changed files and the description, and the review skill checks the change against what the description says.
- A failed check shows its whole message, so your agent sees the assertion that failed, not just its first line.
- What a change can break is more exact: names that only match, such as an object key or a loop variable, no longer count as uses.
- Callers without a language server keep to the function's language and list the calls first.
- Search can keep to one file, and a new file's diff reads as all new.
- Your agent picks up new tools as soon as nit updates.

## 1.4.0

- Image diffs: see exactly which pixels changed in an image, with a tolerance, anti-aliasing ignored if you like, and a swipe between before and after. A re-saved file with the same pixels says so.
- Zig support, and more of every language read: constants, enums, records, trait methods and more now show up in outlines and go to definition.
- Markdown in descriptions and comments renders faster and lighter, with GitHub's alerts.
- Smaller fixes: a file you deleted on the branch and recreated no longer blanks the review (#3), the cursor line shows only once you move it, and merged pull requests get a cleaner header.

### nit Pro

- Every co-review now tells you what it read, what it followed, what it let go and what it couldn't check, so a review with nothing to raise still tells you something.
- Point a co-review at security, data and migrations, API compatibility or performance.
- On a pull request, it checks the change against its description: what it does beyond it, what it promises and doesn't deliver.
- After a push, it reviews only what's new and clears the earlier comments the new commits resolved.
- It learns which kinds of comments you dismiss, on your machine only, and raises fewer like them. See and reset it in Settings.
- It points out changed behaviour that no test covers.
- nit mcp: point your agent at any pull request or branch in one call, read the pull request's checks, and get diffs that spell out what only moved or only reformatted. Ships with skills that teach your agent to review with nit: install them with nit mcp skill.

## 1.3.0

nit is rebuilt from the ground up as one native binary that stays quick on huge pull requests.

- Go to definition and find references in eleven languages, with nothing to set up. Switch on the language server you already use for types on hover, even on a pull request you just opened.
- Search the whole repository, not just the diff.
- Merge conflicts: both sides and the result together, a key for each choice, and the obvious ones settled with one more key.
- The pull request beside the code: its description, checks, threads and linked issue, and which files will conflict before anyone merges.
- On a Mac, your reviews and pull requests are one click away in the menu bar.
- Vesper is the new default theme.

### nit Pro

AI that reviews with you, when you ask: ask about any lines, co-review the whole change, get a reading order, and hand your comments to your coding agent to apply. It works with Claude Code, Codex, or any agent that speaks the Agent Client Protocol. nit mcp gives your own agent nit's code tools. Everything you do yourself stays free. See https://sidwebworks.com/things/nit
