# Ask and co-review

With nit Pro, the AI answers questions about the code and reviews the change with you. It never posts, approves or changes code by itself.

## Ask about lines

Select lines and press `key:ask`. The AI reads the code around them with the same go to definition and search you use, checks the project's guidelines, and answers under the lines.

## Co-review

Co-review the diff, in `kbd:Mod+k`, reviews the whole change. Three reviewers read each part from a different angle, and each finding is checked against the code before you see it.

Findings show as proposed comments. `key:accept-proposal` keeps one, and you can edit or drop it. `key:next-finding` and `key:prev-finding` move between findings, and `key:coreview-summary` goes to the co-review's summary. `key:agent-panel` opens the AI panel, with everything the AI is doing. During a co-review it shows how much of each part of the change has been read. Open a part to see its files, and click one to open it.

## What co-review learns from you

Co-review remembers what you do with its findings: which you accept, which you edit, and which you dismiss. A dismissed finding stays folded where it was. Its **Why?** says what was wrong with it:

- **Wrong**: the code doesn't fail the way it says.
- **Not worth raising**: it may be so, but it isn't worth a comment.
- **Already handled**: it's so, and taken care of. Co-review learns nothing from it.

Co-review is told about a kind of finding, such as minor nitpicks in `.ts` files, once you've dismissed two as wrong or three in all, and more than you accepted, in the last 90 days. It raises fewer minor findings like those. It never drops an important kind: it checks one harder before it raises it.

Settings → Review Style shows what it learned in each repository: each kind with its counts, whether co-review is told about it, and the exact words it's told. Forget one kind or everything. It stays on your computer. Nitpicks in co-review, Follow the reading order and Project guidelines are set there too.

## Learn from past reviews

Learn from past reviews, in `kbd:Mod+k`, reads the review threads of your repository's last 50 merged pull requests. It adds the problems reviewers raised more than once to REVIEW.md, and the co-review checks every change against them. It needs a GitHub sign-in.

## Turn comments into code

`key:agent-apply` hands your comments to Claude Code, which makes the changes in your working tree. You review them in the diff like any other change.

## Which AI

Pick it in Settings → AI:

- The coding agent you're signed in to: Claude Code or Codex.
- An API key: Anthropic, OpenAI, or any server that speaks OpenAI's chat API, like OpenRouter, Ollama or LM Studio.
- Any agent that speaks the Agent Client Protocol, by the command that starts it.

The AI runs on your own plan or key, so nit adds no AI bill.

The default `[ai]` choices can be overridden for one repository in `config.toml`, under `[repo."…".ai]`. A key can be an exact repository origin (`github.com/acme/shop`), a GitHub organization (`github.com/acme`), or a directory (`~/work`). An exact origin beats the deepest matching directory, which beats the organization. Linked worktrees follow their main repository, even when they live outside the directory. Each field set there overrides the same one in `[ai]`; a field left out uses `[ai]`'s value. Only `reviewer`, `sign-in`, `model`, `effort`, `provider` and `url` (an ACP agent's `agent`, `command`, `model`, `effort`; and an account `account`) override. An override is strict: when the chosen reviewer isn't signed in, AI is off for that repository rather than using another reviewer or account.

Settings → AI & MCP does the same: pick a repository, organization or folder under **For**, and choose there. The ones with choices of their own are listed under every repository's.

```toml
[ai]
reviewer = "auto"

[repo."github.com/acme".ai]
reviewer = "codex"

[repo."github.com/acme/shop".ai]
reviewer = "claude"
[repo."github.com/acme/shop".ai.claude]
model = "opus"
effort = "high"

[repo."~/work/client".ai.nit]
provider = "anthropic"
model = "opus"
```

## More than one account

One machine can review with two logins of the same agent, such as a work and a personal Claude Code. Add the other one in Settings → AI & MCP → Accounts: name it, press Sign in, and finish in the browser. nit runs the agent's own login in a folder of its own, so the login you use elsewhere stays as it is, and it never sees the password or token. Give a folder to use a login you already have. Removing the account signs out the folder nit made and deletes it. Then pick the account for a repository under **For**, or name it in `config.toml`. nit runs a review under that account's login, so work code never reaches your personal account. If a repository names an account nit doesn't have, AI is off there.

```toml
[accounts.work]
agent = "claude"
folder = "~/.claude-work"
signed-in-as = "me@acme.com"

[repo."github.com/acme/shop".ai]
account = "work"
```

nit writes `signed-in-as` when you sign in. AI is off while that folder is signed in to anyone else, and Accounts says so, with a button to use the new login. It works for Claude Code only: Codex doesn't say who is signed in.

An account can be an API key instead, so two keys of one provider can be two accounts. Add it in Settings → AI & MCP → Accounts. The key goes to your keychain, and `config.toml` holds only `sign-in = "api-key"`. The agent runs on that key and never falls back to another one.

Provider presets and model lists fall back to the [models.dev](https://models.dev) catalog when no key is saved or the provider can't list its models. A provider's own list and an agent's own list take priority.
