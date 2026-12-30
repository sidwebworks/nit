//! `nit --help` and `nit <command> --help`: what each command is for, when you need it and how
//! it is typed. Colour marks what you type (cyan) and what is beside the point (dim); the words
//! carry the rest.

use nit_app::term::color as c;

/// One line of a page.
enum L {
    /// A heading, and a quiet word beside it.
    H(&'static str, &'static str),
    /// Prose, wrapped to the page.
    P(&'static str),
    /// What to type, and what it does.
    Row(&'static str, &'static str),
    /// A point worth knowing, wrapped under its dot.
    Li(&'static str),
    /// A line to copy as it is.
    Code(&'static str),
}

use L::{Code, Li, Row, H, P};

/// Every command that has a page, as it is typed.
pub const COMMANDS: &[&str] = &[
    "status",
    "stop",
    "logs",
    "service",
    "plugin",
    "mcp",
    "acp",
    "license",
    "update",
    "notices",
    "hosts",
    "uninstall",
    "completions",
    "daemon",
    "open-link",
    #[cfg(target_os = "macos")]
    "menubar",
];

/// The widest a page gets, so it reads in a terminal of 80 columns.
const WIDTH: usize = 78;
/// Where a row's description starts, when what is typed leaves room.
const COLUMN: usize = 24;

const TOP: &[L] = &[
    H("Review", "in a repository"),
    Row("nit", "this branch against its default base"),
    Row(
        "nit <branch>",
        "this branch against another branch or commit",
    ),
    Row("nit <pr>", "a pull request: 2234, #2234 or its URL"),
    Row(
        "nit --attach",
        "also keep this terminal on the server's log",
    ),
    Row(
        "nit --debug",
        "as --attach, with plugins' lines, effects and traces",
    ),
    H("Server", "one in the background serves every review"),
    Row("nit status", "version, sign-ins and the reviews open now"),
    Row("nit stop", "stop it, with every agent and language server"),
    Row("nit logs [-f]", "what it logged; -f keeps following"),
    Row(
        "nit service install",
        "start it at login; service uninstall undoes it",
    ),
    H("Plugins", "commands, scanners and integrations of your own"),
    Row("nit plugin add <url>", "install from Git; pin with #ref"),
    Row(
        "nit plugin list",
        "installed plugins and where they came from",
    ),
    Row(
        "nit plugin update",
        "update managed plugins to their tracked ref",
    ),
    Row("nit plugin enable|disable", "turn a plugin on or off"),
    H(
        "AI",
        "on your own key or a coding agent; choose it in Settings → AI",
    ),
    Row("nit mcp", "let your own coding agent use nit's code tools"),
    H("nit itself", ""),
    Row(
        "nit license",
        "Community or Pro; activate <key>, deactivate",
    ),
    Row("nit update", "install the latest release"),
    Row(
        "nit notices",
        "nit's licence, and those of the software in it",
    ),
    Row("nit hosts", "make nit.localhost name this machine (sudo)"),
    Row(
        "nit uninstall",
        "remove nit; --purge also removes your data",
    ),
    H("Options", ""),
    Row("-h, --help", "show this"),
    Row("-v, --version", "print the version"),
    H("Environment", ""),
    Row("NIT_PORT", "the port to serve on (5486)"),
    Row("NIT_NO_OPEN=1", "don't open the browser"),
    Row("NIT_DEBUG=1", "show stack traces with errors"),
    Row("NIT_NO_UPDATE_CHECK=1", "don't check for a newer nit"),
];

/// A command's page: how it is typed, then what there is to say.
#[allow(clippy::too_many_lines, reason = "one arm per command, all words")]
fn page(command: &str) -> Option<(&'static str, &'static [L])> {
    Some(match command {
        "status" => (
            "nit status",
            &[P(
                "What this nit is and what it can reach: its version and whether a newer one is \
                 out, where it is installed and keeps its data, whether Claude Code, Codex and \
                 GitHub are signed in, and the server with the reviews it has open. It works \
                 from any folder and starts nothing.",
            )],
        ),
        "stop" => (
            "nit stop",
            &[
                P(
                    "Stops nit's server, and with it every review, agent and language server \
                     it runs. The next nit starts it again.",
                ),
                H("See also", ""),
                Row("nit status", "whether it is running, and what it has open"),
                Row("nit service uninstall", "keep it from starting at login"),
            ],
        ),
        "logs" => (
            "nit logs [-f]",
            &[
                P(
                    "Prints what nit's server wrote to its log, from the start. Look here when \
                     a review won't open or an agent stops.",
                ),
                H("Options", ""),
                Row(
                    "-f, --follow",
                    "keep printing as the server writes; ⌃C leaves",
                ),
                H("Examples", ""),
                Row("nit logs | tail -50", "the last fifty lines"),
                Row("nit logs -f", "watch while you try something again"),
                H("See also", ""),
                Row("nit --attach", "open a review and follow the log in one go"),
            ],
        ),
        "plugin" => (
            "nit plugin <command>",
            &[
                P(
                    "Installs and manages plugins from Git repositories. A repository holds \
                     plugin.lua at its root, or in the folder passed with --path. A plugin \
                     registers itself with nit.plugin, nit.command, nit.check and \
                     nit.scanner; older plugins return a table from nit.plugin. The name in \
                     plugin.lua decides the plugin's folder under the plugins folder beside \
                     config.toml.",
                ),
                H("Commands", ""),
                Row(
                    "nit plugin add <url>",
                    "install from Git; --path picks a folder",
                ),
                Row("nit plugin list", "plugins, versions and sources"),
                Row("nit plugin update [name]", "update one or all managed plugins"),
                Row("nit plugin remove <name>", "remove its folder and source record"),
                Row("nit plugin enable|disable <name>", "turn a plugin on or off"),
                H("Good to know", ""),
                Li(
                    "A Git plugin is copied into the plugins folder without .git. The lock \
                     file plugins.lock.toml records its URL, path, ref and commit.",
                ),
                Li(
                    "Refs may be branches, tags or full commit SHAs. Updates fetch the \
                     tracked ref and leave the old copy in place when the new one fails.",
                ),
                Li(
                    "Plugins in the folder without a lock entry are local. list shows them; \
                     update leaves them alone.",
                ),
                H("Examples", ""),
                Row(
                    "nit plugin add <url>#v1.2.0",
                    "install a tagged release",
                ),
                Row(
                    "nit plugin add ./repo --path plugins/demo",
                    "install a repository subfolder",
                ),
            ],
        ),
        "service" => (
            "nit service install|uninstall",
            &[
                P(
                    "Makes nit's server start when you log in and stay up until nit stop. \
                     Without it the server starts with your first nit of the day and stays \
                     until nit stop, or until you log out.",
                ),
                H("Usage", ""),
                Row("nit service install", "start at login, from now on"),
                Row("nit service uninstall", "no longer start at login"),
                H("Good to know", ""),
                Li("A launch agent on macOS, a systemd user service on Linux."),
                Li(
                    "It runs with the PATH of the shell you install it from, so it finds the \
                     same git, agents and language servers you do.",
                ),
                Li("Installing replaces a server that is already running."),
            ],
        ),
        "mcp" => (
            "nit mcp",
            &[
                P(
                    "Lets any coding agent that takes MCP servers ask nit about the branch \
                     you are on: what the change can break, what really changed, where a name is declared and used. The tools \
                     only read. You don't type this yourself: you add it to the agent once, \
                     and the agent starts it in a repository, as an MCP server on stdin and \
                     stdout. nit's server is started if it isn't running.",
                ),
                P(
                    "nit's own AI needs none of this: it has these tools already, and which \
                     agent it runs is chosen in Settings → AI.",
                ),
                P(
                    "It is part of nit Pro. On Community the agent can add it, and each call \
                     is answered with what nit Pro needs (nit license).",
                ),
                H("Add it to an agent", ""),
                Row("claude mcp add nit -- nit mcp", ""),
                Row("codex mcp add nit -- nit mcp", ""),
                Row("nit mcp add claude-desktop", "writes nit into Claude Desktop's config"),
                Row("nit mcp add opencode", "writes nit into opencode's config"),
                Li("Any other agent: the command nit with the argument mcp, over stdio. --print after add shows what to add by hand."),
                H("Teach it when to use them", ""),
                Row("nit mcp skill", "install nit's five skills for every agent"),
                Row("nit mcp skill --print", "print them, for any other agent"),
                Li("They are nit-review-pr, nit-what-breaks, nit-ci-to-diff, \
                    nit-library-source and nit-pr-body; the longer ones have worked examples \
                    of the tools' answers beside them. The server also offers them as prompts, \
                    to any agent that adds it."),
                H("Which review", ""),
                P(
                    "The tools start on the branch of the folder the agent runs them in. The \
                     agent switches them with review: a pull request by number or URL, \
                     checked out in a worktree of its own as nit 2223 does (or in the worktree \
                     that already has its branch, which it then says) and brought up to its \
                     head when nothing of yours is lost; a branch; open, for the review shown \
                     in nit; a repository folder; or here. review alone says which review \
                     they answer for.",
                ),
                P(
                    "An app that starts nit mcp outside any repository (Claude Desktop) gets \
                     the review open in nit, and with none open the tools say how to choose \
                     one. --repo <folder> fixes the repository instead.",
                ),
                H(
                    "What the agent gets",
                    "eight tools, places written path:line in and out",
                ),
                Row("review", "start here: the change, its files, impact and CI"),
                Row("impact", "what the change can break, by the kind of change"),
                Row("diff", "real changes, formatting and moved blocks set aside"),
                Row("read", "a file's lines, or its declarations"),
                Row("symbol", "a name's declaration, uses, callers, type"),
                Row("search", "text, several at once, or file names"),
                Row("checks", "the pull request's CI, failures first"),
                Row("source", "a dependency's own code, at the version used"),
                Li("code, the one tool of earlier releases, still answers this release."),
            ],
        ),
        "acp" => (
            "nit acp claude|codex",
            &[
                P(
                    "Claude Code or Codex as the agent in your editor. An editor that speaks \
                     the Agent Client Protocol (Zed, for example) starts this command and \
                     talks to it on stdin and stdout; nit runs the agent's own CLI behind it, \
                     with the model and sign-in that CLI already has. You don't type this \
                     yourself: it goes in the editor's settings.",
                ),
                H("Usage", ""),
                Row("nit acp claude", "Claude Code"),
                Row("nit acp codex", "Codex"),
                H("In Zed", "settings.json, then pick it in the agent panel"),
                Code("\"agent_servers\": {"),
                Code("  \"Claude Code (nit)\": {"),
                Code("    \"type\": \"custom\","),
                Code("    \"command\": \"nit\","),
                Code("    \"args\": [\"acp\", \"claude\"],"),
                Code("    \"env\": {}"),
                Code("  }"),
                Code("}"),
                H("Good to know", ""),
                Li("The agent's CLI must be installed and signed in: nit status shows both."),
                Li(
                    "The agent can edit files in the folder the editor gives it. When it asks \
                     permission for an action, your editor asks you.",
                ),
                Li(
                    "One turn runs at a time. Only the text and links of a prompt reach the \
                     agent. A session can't be loaded again once the editor has closed it.",
                ),
                Li(
                    "This is not how nit's own AI is chosen. Settings → AI does that, and \
                     takes any agent that speaks ACP.",
                ),
            ],
        ),
        "license" => (
            "nit license [activate <key> | deactivate]",
            &[
                P(
                    "nit is Community or Pro. Pro is the AI features, turned on with a \
                     licence key that is activated on each device.",
                ),
                H("Usage", ""),
                Row("nit license", "the edition, and the key on this device"),
                Row("nit license activate <key>", "turn Pro on for this device"),
                Row(
                    "nit license deactivate",
                    "free this device for another to use the key",
                ),
                H("Good to know", ""),
                Li("nit license asks the licence server now, so a renewal shows at once."),
                Li("Keys come from https://nit.sidwebworks.com"),
            ],
        ),
        "update" => (
            "nit update",
            &[
                P(
                    "Installs the latest release. The build for this machine is downloaded, \
                     checked against its checksum and swapped in; a nit from Homebrew is \
                     upgraded by Homebrew. A running server is restarted on the new version.",
                ),
                H("Good to know", ""),
                Li("A nit built from source is updated with git pull instead."),
                Li("nit's server looks for a newer release every hour; NIT_NO_UPDATE_CHECK=1 stops it."),
                Li("Settings, About can have nit install updates itself: auto-install = true, under [updates]."),
            ],
        ),
        "notices" => (
            "nit notices",
            &[
                P(
                    "Says nit's licence, where its source is, and where the notices of the \
                     third-party software in it are: the file \
                     THIRD-PARTY-NOTICES.txt, beside nit in every release archive. It lists each \
                     one with its licence.",
                ),
            ],
        ),
        "hosts" => (
            "sudo nit hosts [--remove]",
            &[
                P(
                    "nit's pages are at nit.localhost, a name no other server on your machine \
                     has, so the cookie that signs your browser in goes to nit alone. Chrome, \
                     Edge and Firefox know the name themselves. Safari asks the system, and a \
                     system that doesn't know it keeps nit at plain localhost. This command \
                     adds the name to /etc/hosts, which only an administrator may write.",
                ),
                H("Options", ""),
                Row("--remove", "take nit's lines out again"),
                H("Good to know", ""),
                Li("nit status says when this system doesn't know the name."),
                Li("Where the system already knows it, nothing is written."),
                Li("The two lines end in \"# added by nit hosts\"; no other line is touched."),
            ],
        ),
        "uninstall" => (
            "nit uninstall [--purge] [-y]",
            &[
                P(
                    "Removes nit: stops the server, removes the login service and deletes the \
                     binary, or the Homebrew package. It lists what will go and asks first. \
                     Your reviews and settings stay unless you pass --purge.",
                ),
                H("Options", ""),
                Row("--purge", "also your reviews, settings, config and keys"),
                Row("-y, --yes", "don't ask; needed outside a terminal"),
                H("Examples", ""),
                Row("nit uninstall", "nit goes, your data stays"),
                Row("nit uninstall --purge -y", "everything goes, unasked"),
            ],
        ),
        "completions" => (
            "nit completions <shell>",
            &[
                P(
                    "Prints a completion script for bash, elvish, fish, powershell or zsh. \
                     Save it where your shell looks for completions.",
                ),
                H("Examples", ""),
                Row("nit completions zsh > _nit", ""),
                Row(
                    "nit completions fish > ~/.config/fish/completions/nit.fish",
                    "",
                ),
            ],
        ),
        "daemon" => (
            "nit daemon [--service] [--takeover]",
            &[
                P(
                    "The server itself. nit starts it in the background, so you never type \
                     this; nit status, nit stop and nit logs are how you look after it.",
                ),
                H("Options", ""),
                Row(
                    "--service",
                    "stay up with no review open: the login service",
                ),
                Row(
                    "--takeover",
                    "wait for the running server to stop, then replace it",
                ),
            ],
        ),
        "open-link" => (
            "nit open-link <link>",
            &[
                P(
                    "Opens what a link at nit's scheme names, starting nit's server when it isn't \
                     running. Your desktop runs it for a nit:// link, so you never type this: \
                     put nit:// in place of https:// on a page of a repository to open it in nit.",
                ),
                H("Links", ""),
                Row("nit://github.com/acme/shop", "the repository's default branch"),
                Row(
                    "nit://github.com/acme/shop/pull/7",
                    "a pull request's review",
                ),
                Row("nit://start", "only starts nit"),
            ],
        ),
        #[cfg(target_os = "macos")]
        "menubar" => (
            "nit menubar",
            &[
                P(
                    "nit's icon in the menu bar, and the panel it opens. nit's server starts it \
                     beside itself and it leaves with the server, so you never type this.",
                ),
                H("To turn it off", ""),
                Row(
                    "Settings → About",
                    "the Menu bar icon switch",
                ),
                Row(
                    "config.toml",
                    "menu-bar = false, under [appearance]",
                ),
            ],
        ),
        _ => return None,
    })
}

/// What is typed, coloured: `nit` quiet, a placeholder plain, the rest as the thing to type.
fn typed(text: &str) -> String {
    let words: Vec<String> = text
        .split(' ')
        .enumerate()
        .map(|(i, word)| match word {
            "nit" if i == 0 => c::dim(word),
            _ if word.starts_with(['<', '[', '|']) || word.ends_with(']') => word.to_owned(),
            _ => c::cyan(word),
        })
        .collect();
    words.join(" ")
}

/// `text` in lines of at most `width` characters, broken between words.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn render(lines: &[L]) -> Vec<String> {
    let typed_width = |line: &L| match line {
        Row(what, _) => Some(what.chars().count()),
        _ => None,
    };
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        match line {
            H(title, aside) => {
                out.push(String::new());
                let aside = if aside.is_empty() {
                    String::new()
                } else {
                    format!("  {}", c::dim(aside))
                };
                out.push(format!("  {}{aside}", c::bold(title)));
            }
            P(text) => {
                out.push(String::new());
                out.extend(wrap(text, WIDTH - 2).iter().map(|l| format!("  {l}")));
            }
            Row(what, does) => {
                // The rows around this one share a column, wide enough for the longest.
                let before = lines[..i].iter().rev().map_while(typed_width);
                let after = lines[i..].iter().map_while(typed_width);
                let column = before.chain(after).max().unwrap_or(0).max(COLUMN - 2) + 2;
                let gap = " ".repeat(column - what.chars().count());
                out.push(
                    format!("    {}{gap}{does}", typed(what))
                        .trim_end()
                        .to_owned(),
                );
            }
            Li(text) => {
                for (n, l) in wrap(text, WIDTH - 6).iter().enumerate() {
                    let dot = if n == 0 { c::dim("·") } else { " ".into() };
                    out.push(format!("    {dot} {l}"));
                }
            }
            Code(text) => out.push(format!("    {text}")),
        }
    }
    out
}

/// The help for `command`, or for nit as a whole: `None`, or a name that has no page.
#[must_use]
pub fn text(version: &str, command: Option<&str>) -> String {
    let mut out = vec![String::new()];
    if let Some((usage, lines)) = command.and_then(page) {
        out.push(format!("  {}", typed(usage)));
        out.extend(render(lines));
        out.push(String::new());
        out.push(format!("  {}", c::dim("Every command: nit --help")));
    } else {
        out.push(format!(
            "  {} {}  keyboard-first code review",
            c::bold("nit"),
            c::dim(version)
        ));
        out.extend(render(TOP));
        out.push(String::new());
        out.push(format!(
            "  More on a command: {}",
            typed("nit <command> --help")
        ));
        out.push(format!("  {}", c::dim("https://nit.sidwebworks.com")));
    }
    out.push(String::new());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line without its colours, as wide as the terminal shows it.
    fn shown(line: &str) -> usize {
        let mut width = 0;
        let mut colour = false;
        for ch in line.chars() {
            match (colour, ch) {
                (false, '\x1b') => colour = true,
                (true, 'm') => colour = false,
                (false, _) => width += 1,
                (true, _) => {}
            }
        }
        width
    }

    #[test]
    fn every_page_fits_eighty_columns() {
        let pages = std::iter::once(None).chain(COMMANDS.iter().copied().map(Some));
        for command in pages {
            for line in text("0.0.0", command).lines() {
                assert!(shown(line) <= 80, "{command:?} is too wide: {line}");
            }
        }
    }

    #[test]
    fn every_command_has_its_own_page() {
        let top = text("0.0.0", None);
        for command in COMMANDS.iter().copied() {
            let page = text("0.0.0", Some(command));
            assert_ne!(page, top, "{command} has no page");
            assert!(page.contains(command), "{command}'s page doesn't name it");
        }
        assert_eq!(text("0.0.0", Some("nope")), top);
    }

    #[test]
    fn rows_share_a_column_and_prose_wraps_between_words() {
        let lines = render(&[
            Row("nit a", "one"),
            Row("nit a-much-longer-command <x>", "two"),
        ]);
        let column = |l: &str| shown(l) - l.trim_start().split("  ").last().unwrap_or("").len();
        assert_eq!(column(&lines[0]), column(&lines[1]));
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    }
}
