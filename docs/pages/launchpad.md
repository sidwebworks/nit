# The Launchpad

nit's home page lists your reviews, the comments you haven't posted, and the pull requests waiting for you.

It is at `http://nit.localhost:5486`. The list has the pull requests waiting for you, then the reviews open now, then the earlier ones, newest first. The sidebar narrows it to one of those, to the ones you archived or to one repository. Type in the filter to find one by its title, branch, number or author.

![The Launchpad, with the pull requests waiting for you above the reviews open now](/shots/launchpad.webp)

Click a group's name to close it. It stays closed until you open it again. The filter still searches a closed group.

The disc on a row fills as you view its files. The number beside the time counts the comments you haven't posted.

Click a review's title to open it. Click anywhere else on its row, or press `kbd:Space`, to see it beside the list first: what to look closely at, which parts of the code it changes the most, and how far you got. Open a part to see its files, and click one to open the review there.

## Waiting for you

Pull requests that ask for your review are listed too. nit asks GitHub for them when the page opens, and again when you press `kbd:r`. If GitHub doesn't answer, the list says so beside the filter. The preview shows a pull request's description before you open it.

## Keys

| Key | What it does |
| --- | --- |
| `kbd:j` `kbd:k` | Move down and up the list |
| `kbd:Space` | Show it beside the list |
| `kbd:Enter` | Open the review |
| `kbd:e` | Archive the review |
| `kbd:Mod+z` | Undo |
| `kbd:r` | Ask GitHub again |

## Open a page of GitHub in nit

Put `nit://` in place of `https://` in the address of a repository's page to open it in nit:

| Link | Opens |
| --- | --- |
| `nit://github.com/acme/shop` | The repository, at its default branch |
| `nit://github.com/acme/shop/tree/main/src` | Its code at a branch, a tag or a commit |
| `nit://github.com/acme/shop/blob/main/src/total.ts#L12` | A file, at its line |
| `nit://github.com/acme/shop/commit/1a2b3c4` | What a commit changed |
| `nit://github.com/acme/shop/compare/main...feat` | What a branch changes |
| `nit://github.com/acme/shop/pull/7` | A pull request's review |

The Open in nit bookmark, in Settings → Plugins → GitHub, does this from the page you're on. On a Mac, nit's app opens these links.

### From any app on a Mac

nit's app puts **Open in nit** in every app's Services menu. In Slack, a mail or any page, select a link to a pull request, or a message with one in it, then right-click and choose Services → Open in nit. Its review opens, and nit starts first if it isn't running.

Give it a shortcut in Settings → Plugins → GitHub: **Use ⌃⌥⌘O**, or **Other…** to set your own in System Settings → Keyboard → Keyboard Shortcuts → Services. A shortcut works on what you've selected, and an app you already had open may need a restart before it knows a new one.

Slack, Chrome and other apps built on Chromium hand a service only a link's words, not its address. A link shown as its address works. For one shown as words, such as `acme/shop#7`, right-click it, choose Copy Link, then Open in nit: when what you selected has no link, nit opens the one you copied. On Linux, nit's server adds nit to your applications and makes it what opens them, so they work once nit has run once. `nit uninstall` takes that away again. Windows doesn't open them yet.

A pull request opens in the folder you last reviewed its repository in. Everything else, and a pull request of a repository you haven't reviewed on this computer, opens in nit's own copy of the repository: a clone that downloads only the files you read, kept in nit's data folder and brought up to date each time a link opens it. Your own folders aren't touched. A copy is for reading, so changes such as reverting a hunk or applying a suggestion are turned off there. nit removes a copy no link has opened for 30 days.

nit copies from GitHub, GitLab, Bitbucket and Codeberg, and from any host of a repository you have reviewed. For a private repository on GitHub, sign in to GitHub in Settings → Plugins → GitHub first.
