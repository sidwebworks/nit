# When something goes wrong

What to try when nit doesn't answer, a page breaks, or GitHub won't load.

## nit didn't answer

If nit stopped, run `nit` in a terminal. The tab loads again by itself once nit is back.

## See what nit logged

`nit logs` shows what the server logged, and `nit logs -f` keeps following it. `nit --attach` opens the review and keeps the terminal: you see the log, and `o` opens the tab and `r` restarts the server.

A terminal that supports the Program Resume Protocol can open `nit --attach` again on the same review after it restarts, crashes or updates, once you trust nit in that terminal. Leave with `q` or Ctrl-C and it won't.

## Start again

`nit stop` stops the server and every agent and language server it runs. The next `nit` starts it again. Your reviews, drafts and settings are kept.

## GitHub didn't answer

The Launchpad says so beside its title; point at it to see why. Check that nit can sign in: your `gh` login, or a token in Settings → Plugins → GitHub.

## Something broke on this page

Your comments are saved. Reload the page. **Error details** has what broke, to copy.

## Report a problem

**Report a problem** is on every error screen, in `kbd:Mod+K` and in Settings → About. Say what happened, and nit adds its version, your system and your browser. **Open on GitHub** fills in the issue; you post it there. nit's log goes in only if you turn it on, as it names your repositories.

## Help for a command

`nit <command> --help` says what a command is for, its options and examples.
