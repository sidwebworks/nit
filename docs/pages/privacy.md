# Privacy

What nit keeps on your computer, and when it talks to anyone else.

Your reviews, drafts and settings stay on your computer, in `~/.local/share/nit` (or `$NIT_DATA_DIR`). There's no telemetry.

## What nit asks on its own

- Every hour while its server runs, it asks GitHub whether there's a newer release.
- Once you have a key, once a day it asks Dodo Payments whether the key is still valid. That sends the key, this device's activation id, and "nit on macOS" (or Linux). Without a key, nit never calls Dodo.

## What happens when you ask

- nit talks to GitHub to open and post pull requests. Files you mark viewed are marked on the pull request too, where only you see them (off in Settings → Plugins → GitHub).
- On a review with a pull request, nit reads GitHub's security alerts for it (off in Settings → Plugins → GitHub). The security scanners you have run on your computer; some fetch their own vulnerability database, and nit asks before Trivy's first download.
- ⌘-click on a dependency asks its registry about it by name.
- Installing a checkout's packages runs its package manager.
- When an agent asks for a dependency's source that isn't installed, nit clones that package's repository once, at its version (off in Settings → MCP).
- When the AI runs on your API key, nit sends the job's prompt and the code its tools read to that provider, and nowhere else. A coding agent you picked talks to its own provider.
