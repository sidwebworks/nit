//! What nit was asked to do, from its arguments. clap parses them; the help text and the error
//! wording stay nit's own (`app::help`, `NitError`).

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Parser, Subcommand};

use crate::app::help::COMMANDS;
use nit_app::error::NitError;

#[derive(Debug, Parser)]
#[allow(clippy::struct_excessive_bools, reason = "each is a flag nit takes")]
#[command(
    name = "nit",
    disable_help_flag = true,
    disable_version_flag = true,
    disable_help_subcommand = true,
    args_conflicts_with_subcommands = true
)]
struct Args {
    #[arg(short = 'h', long = "help")]
    help: bool,
    #[arg(short = 'v', long = "version")]
    version: bool,
    /// Keep this terminal: the server's log, and keys to open, restart or leave.
    #[arg(long)]
    attach: bool,
    /// As --attach, and the server says more while you watch: each plugin's lines and effects,
    /// and the page's spans, with the trace that ties them together.
    #[arg(long)]
    debug: bool,
    /// A branch, a commit or a pull request: 2234, #2234 or its URL.
    target: Vec<String>,
    #[command(subcommand)]
    command: Option<Sub>,
}

#[derive(Debug, Subcommand)]
enum Sub {
    /// Version, sign-ins and the reviews open now.
    Status,
    /// Install the latest release.
    Update,
    /// Stop nit's server, and every review, agent and language server it runs.
    Stop,
    /// What nit's server logged; -f keeps following.
    Logs {
        #[arg(short = 'f', long)]
        follow: bool,
    },
    /// nit Pro: activate a licence key, see the edition, or free this device.
    License {
        #[command(subcommand)]
        action: Option<LicenseSub>,
    },
    /// Start nit at login (install), or not (uninstall).
    Service {
        #[arg(value_parser = ["install", "uninstall"])]
        action: String,
    },
    /// Install and manage plugins from Git.
    Plugin {
        #[command(subcommand)]
        action: Option<PluginSub>,
    },
    /// nit's code tools for any agent, over MCP on stdin and stdout; `nit mcp skill` installs
    /// the skills that teach an agent to use them, `nit mcp add <app>` adds nit to an app's MCP
    /// servers.
    Mcp {
        #[arg(value_parser = ["skill", "add"])]
        what: Option<String>,
        /// With add: the app (claude-desktop, opencode).
        #[arg(value_parser = ["claude-desktop", "opencode"])]
        app: Option<String>,
        /// With skill or add: print it instead of installing it.
        #[arg(long)]
        print: bool,
        /// The repository the tools answer for, when the agent starts nit mcp somewhere else.
        #[arg(long)]
        repo: Option<std::path::PathBuf>,
    },
    /// Claude Code or Codex as an Agent Client Protocol agent, for an editor that speaks ACP.
    /// Not about reviewing, so it stays out of `nit --help`; `nit acp --help` says what it is.
    #[command(hide = true)]
    Acp {
        #[arg(value_parser = ["claude", "codex"])]
        agent: String,
    },
    /// Where the notices of the third-party software nit includes are.
    Notices,
    /// Make nit.localhost name this machine, on a system that doesn't know it.
    Hosts {
        #[arg(long)]
        remove: bool,
    },
    /// Remove nit; --purge also removes your data.
    Uninstall {
        #[arg(long)]
        purge: bool,
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// A completion script for a shell: `nit completions zsh > _nit`.
    #[command(hide = true)]
    Completions { shell: clap_complete::Shell },
    /// The server itself, which `nit` starts in the background.
    #[command(hide = true)]
    Daemon {
        #[arg(long)]
        service: bool,
        /// Wait for the running daemon to stop, then take its place (after an update).
        #[arg(long)]
        takeover: bool,
    },
    /// A link at nit's scheme (`nit://github.com/acme/shop/pull/7`), opened: what nit's desktop
    /// entry runs on Linux for one.
    #[command(name = "open-link", hide = true)]
    OpenLink { link: String },
    /// The menu bar icon, which the server starts beside itself on a Mac.
    #[cfg(target_os = "macos")]
    #[command(hide = true)]
    Menubar {
        /// nit's notifications alone, with no icon in the menu bar.
        #[arg(long)]
        no_icon: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PluginSub {
    /// Install a plugin from a Git repository: `url[#ref]`, with an optional folder in the repo.
    Add {
        url: String,
        #[arg(long)]
        path: Option<String>,
        /// The branch, tag or full commit SHA to track. Default: the repository's branch.
        #[arg(long = "ref")]
        reference: Option<String>,
    },
    /// List installed plugins, their folders and where managed ones came from.
    List,
    /// Update one managed plugin, or every managed plugin.
    Update { name: Option<String> },
    /// Remove an installed plugin.
    Remove { name: String },
    /// Turn an installed plugin on.
    Enable { name: String },
    /// Turn an installed plugin off.
    Disable { name: String },
}

/// What `nit plugin` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginCmd {
    Add {
        url: String,
        path: Option<String>,
        reference: Option<String>,
    },
    List,
    Update {
        name: Option<String>,
    },
    Remove {
        name: String,
    },
    Enable {
        name: String,
    },
    Disable {
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum LicenseSub {
    /// Activate a licence key on this device.
    Activate { key: String },
    /// Community or Pro, and why.
    Status,
    /// Free this device's activation, so the key can be used on another.
    Deactivate,
}

/// What `nit license` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum License {
    Activate(String),
    Status,
    Deactivate,
}

/// What nit was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cli {
    License(License),
    Plugin(PluginCmd),
    Review {
        target: Option<String>,
        attach: bool,
        debug: bool,
    },
    Status,
    Update,
    Stop,
    Logs {
        follow: bool,
    },
    Service {
        install: bool,
    },
    Daemon {
        service: bool,
        takeover: bool,
    },
    /// `nit open-link <link>`: start nit if it isn't running, and open what the link names.
    OpenLink(String),
    #[cfg(target_os = "macos")]
    MenuBar {
        icon: bool,
    },
    Uninstall {
        purge: bool,
        yes: bool,
    },
    Notices,
    Hosts {
        remove: bool,
    },
    Mcp {
        repo: Option<std::path::PathBuf>,
    },
    /// `nit mcp add <app>`: add nit to the app's MCP servers, or print what to add.
    McpAdd {
        app: String,
        print: bool,
    },
    /// `nit mcp skill`: install the skills for every agent, or print them.
    McpSkill {
        print: bool,
    },
    Acp {
        codex: bool,
    },
    /// `nit --help`, or a command's own: `nit acp --help`, `nit help acp`.
    Help(Option<&'static str>),
    Version,
    Completions(clap_complete::Shell),
}

/// `args` without the program's name.
///
/// # Errors
/// With nit's own wording for what it was given and doesn't take.
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Cli, NitError> {
    let args: Vec<String> = args.into_iter().collect();
    if let Some(help) = command_help(&args) {
        return help;
    }
    let parsed =
        Args::try_parse_from(std::iter::once("nit".to_owned()).chain(args.iter().cloned()))
            .map_err(|e| explain(&e, &args))?;
    if parsed.help {
        return Ok(Cli::Help(None));
    }
    if parsed.version {
        return Ok(Cli::Version);
    }
    Ok(match parsed.command {
        Some(Sub::Status) => Cli::Status,
        Some(Sub::Update) => Cli::Update,
        Some(Sub::Stop) => Cli::Stop,
        Some(Sub::License { action }) => Cli::License(match action {
            Some(LicenseSub::Activate { key }) => License::Activate(key),
            Some(LicenseSub::Deactivate) => License::Deactivate,
            Some(LicenseSub::Status) | None => License::Status,
        }),
        Some(Sub::Logs { follow }) => Cli::Logs { follow },
        Some(Sub::Notices) => Cli::Notices,
        Some(Sub::Hosts { remove }) => Cli::Hosts { remove },
        Some(Sub::Mcp {
            what: Some(what),
            app,
            print,
            ..
        }) if what == "add" => Cli::McpAdd {
            app: app.ok_or_else(|| {
                NitError::new(
                    "nit mcp add needs an app",
                    None,
                    Some("nit mcp add claude-desktop, or nit mcp add opencode".into()),
                )
            })?,
            print,
        },
        Some(Sub::Mcp {
            what: Some(_),
            print,
            ..
        }) => Cli::McpSkill { print },
        Some(Sub::Mcp {
            what: None, repo, ..
        }) => Cli::Mcp { repo },
        Some(Sub::Acp { agent }) => Cli::Acp {
            codex: agent == "codex",
        },
        Some(Sub::Service { action }) => Cli::Service {
            install: action == "install",
        },
        Some(Sub::Plugin { action }) => Cli::Plugin(match action {
            Some(PluginSub::Add {
                url,
                path,
                reference,
            }) => PluginCmd::Add {
                url,
                path,
                reference,
            },
            Some(PluginSub::List) | None => PluginCmd::List,
            Some(PluginSub::Update { name }) => PluginCmd::Update { name },
            Some(PluginSub::Remove { name }) => PluginCmd::Remove { name },
            Some(PluginSub::Enable { name }) => PluginCmd::Enable { name },
            Some(PluginSub::Disable { name }) => PluginCmd::Disable { name },
        }),
        Some(Sub::Daemon { service, takeover }) => Cli::Daemon { service, takeover },
        Some(Sub::OpenLink { link }) => Cli::OpenLink(link),
        #[cfg(target_os = "macos")]
        Some(Sub::Menubar { no_icon }) => Cli::MenuBar { icon: !no_icon },
        Some(Sub::Uninstall { purge, yes }) => Cli::Uninstall { purge, yes },
        Some(Sub::Completions { shell }) => Cli::Completions(shell),
        None if parsed.target.len() > 1 => {
            return Err(NitError::new(
                "nit takes one thing to review",
                Some(format!(
                    "It got {}: {}",
                    parsed.target.len(),
                    parsed.target.join(" ")
                )),
                Some("Pass a branch, a commit or a pull request. See nit --help".into()),
            ))
        }
        None => Cli::Review {
            target: parsed.target.into_iter().next(),
            attach: parsed.attach || parsed.debug,
            debug: parsed.debug,
        },
    })
}

/// The completion script for `shell`, written to stdout.
pub fn completions(shell: clap_complete::Shell) {
    use clap::CommandFactory;
    clap_complete::generate(shell, &mut Args::command(), "nit", &mut std::io::stdout());
}

/// Help asked of a command, which clap never sees: `nit acp --help`, `nit --help acp`,
/// `nit help acp`, and `nit help` alone. `None` when the arguments ask for something else.
fn command_help(args: &[String]) -> Option<Result<Cli, NitError>> {
    let named = |name: &String| COMMANDS.iter().copied().find(|c| c == name);
    if args.first().is_some_and(|a| a == "help") {
        return Some(match args.get(1) {
            None => Ok(Cli::Help(None)),
            Some(name) => named(name).map(|c| Cli::Help(Some(c))).ok_or_else(|| {
                NitError::new(
                    format!("nit has no command {name}"),
                    None,
                    Some("See them all: nit --help".into()),
                )
            }),
        });
    }
    let asked = args.iter().any(|a| a == "-h" || a == "--help");
    let command = args.iter().find(|a| !a.starts_with('-')).and_then(named)?;
    asked.then_some(Ok(Cli::Help(Some(command))))
}

/// A clap error in nit's words.
fn explain(e: &clap::Error, args: &[String]) -> NitError {
    let command = args.first().and_then(|a| COMMANDS.iter().find(|c| *c == a));
    let hint = Some(match command {
        Some(cmd) => format!("See what it takes: nit {cmd} --help"),
        None => "See what nit takes: nit --help".to_owned(),
    });
    let invalid = match e.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(s)) => Some(s.clone()),
        _ => None,
    };
    match (e.kind(), command, invalid) {
        (ErrorKind::UnknownArgument | ErrorKind::TooManyValues, Some(cmd), Some(arg)) => {
            NitError::new(format!("nit {cmd} doesn't take {arg}"), None, hint)
        }
        (ErrorKind::UnknownArgument, None, Some(arg)) => {
            NitError::new(format!("nit doesn't know {arg}"), None, hint)
        }
        (ErrorKind::InvalidValue, Some(cmd), _) => NitError::new(
            format!("nit {cmd} doesn't take {}", args[1..].join(" ")),
            None,
            hint,
        ),
        _ => NitError::new(
            "nit didn't understand that",
            Some(
                e.render()
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("error: ")
                    .to_owned(),
            ),
            hint,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(args: &[&str]) -> Result<Cli, String> {
        parse(args.iter().map(|&a| a.to_owned())).map_err(|e| e.title)
    }

    fn hint(args: &[&str]) -> Option<String> {
        parse(args.iter().map(|&a| a.to_owned()))
            .err()
            .and_then(|e| e.hint)
    }

    #[test]
    fn what_to_review() {
        let review = |target: Option<&str>, attach| Cli::Review {
            target: target.map(str::to_owned),
            attach,
            debug: false,
        };
        assert_eq!(cli(&[]), Ok(review(None, false)));
        assert_eq!(cli(&["main"]), Ok(review(Some("main"), false)));
        assert_eq!(cli(&["#2234"]), Ok(review(Some("#2234"), false)));
        assert_eq!(
            cli(&["https://github.com/a/b/pull/2"]),
            Ok(review(Some("https://github.com/a/b/pull/2"), false))
        );
        assert_eq!(cli(&["--attach"]), Ok(review(None, true)));
        assert_eq!(cli(&["main", "--attach"]), Ok(review(Some("main"), true)));
        let debugging = Cli::Review {
            target: Some("main".into()),
            attach: true,
            debug: true,
        };
        assert_eq!(
            cli(&["main", "--debug"]),
            Ok(debugging),
            "--debug keeps the terminal, as --attach does"
        );
        assert_eq!(
            cli(&["a", "b"]),
            Err("nit takes one thing to review".into())
        );
    }

    #[test]
    fn commands_and_their_flags() {
        assert_eq!(cli(&["status"]), Ok(Cli::Status));
        assert_eq!(cli(&["update"]), Ok(Cli::Update));
        assert_eq!(
            cli(&["uninstall"]),
            Ok(Cli::Uninstall {
                purge: false,
                yes: false
            })
        );
        assert_eq!(
            cli(&["uninstall", "--purge", "-y"]),
            Ok(Cli::Uninstall {
                purge: true,
                yes: true
            })
        );
        assert_eq!(
            cli(&["uninstall", "--yes", "--purge"]),
            Ok(Cli::Uninstall {
                purge: true,
                yes: true
            })
        );
        assert_eq!(
            cli(&["completions", "zsh"]),
            Ok(Cli::Completions(clap_complete::Shell::Zsh))
        );
        assert_eq!(cli(&["stop"]), Ok(Cli::Stop));
        assert_eq!(cli(&["license"]), Ok(Cli::License(License::Status)));
        assert_eq!(cli(&["notices"]), Ok(Cli::Notices));
        assert_eq!(
            cli(&["open-link", "nit://github.com/acme/shop"]),
            Ok(Cli::OpenLink("nit://github.com/acme/shop".into()))
        );
        assert_eq!(cli(&["hosts"]), Ok(Cli::Hosts { remove: false }));
        assert_eq!(cli(&["hosts", "--remove"]), Ok(Cli::Hosts { remove: true }));
        assert_eq!(cli(&["mcp"]), Ok(Cli::Mcp { repo: None }));
        assert_eq!(
            cli(&["mcp", "--repo", "/src/app"]),
            Ok(Cli::Mcp {
                repo: Some("/src/app".into())
            })
        );
        assert_eq!(
            cli(&["mcp", "add", "claude-desktop"]),
            Ok(Cli::McpAdd {
                app: "claude-desktop".into(),
                print: false
            })
        );
        assert!(cli(&["mcp", "add"]).is_err());
        assert!(cli(&["mcp", "add", "notepad"]).is_err());
        assert_eq!(cli(&["mcp", "skill"]), Ok(Cli::McpSkill { print: false }));
        assert_eq!(
            cli(&["mcp", "skill", "--print"]),
            Ok(Cli::McpSkill { print: true })
        );
        assert_eq!(cli(&["acp", "codex"]), Ok(Cli::Acp { codex: true }));
        assert!(cli(&["acp", "gemini"]).is_err());
        assert_eq!(
            cli(&["license", "status"]),
            Ok(Cli::License(License::Status))
        );
        assert_eq!(
            cli(&["license", "activate", "ABCD-1234"]),
            Ok(Cli::License(License::Activate("ABCD-1234".into())))
        );
        assert_eq!(
            cli(&["license", "deactivate"]),
            Ok(Cli::License(License::Deactivate))
        );
        assert_eq!(cli(&["logs"]), Ok(Cli::Logs { follow: false }));
        assert_eq!(cli(&["logs", "-f"]), Ok(Cli::Logs { follow: true }));
        assert_eq!(
            cli(&["service", "install"]),
            Ok(Cli::Service { install: true })
        );
        assert_eq!(
            cli(&["service", "uninstall"]),
            Ok(Cli::Service { install: false })
        );
        assert_eq!(
            cli(&["service", "start"]),
            Err("nit service doesn't take start".into())
        );
        assert_eq!(
            cli(&["daemon", "--takeover"]),
            Ok(Cli::Daemon {
                service: false,
                takeover: true
            })
        );
    }

    #[test]
    fn plugin_commands_and_flags() {
        assert_eq!(
            cli(&["plugin"]),
            Ok(Cli::Plugin(PluginCmd::List)),
            "plugin alone lists the plugins"
        );
        assert_eq!(cli(&["plugin", "list"]), Ok(Cli::Plugin(PluginCmd::List)));
        assert_eq!(
            cli(&["plugin", "add", "https://example.com/demo.git"]),
            Ok(Cli::Plugin(PluginCmd::Add {
                url: "https://example.com/demo.git".into(),
                path: None,
                reference: None,
            }))
        );
        assert_eq!(
            cli(&[
                "plugin",
                "add",
                "https://example.com/mono.git",
                "--path",
                "plugins/linear",
                "--ref",
                "v1.2.0",
            ]),
            Ok(Cli::Plugin(PluginCmd::Add {
                url: "https://example.com/mono.git".into(),
                path: Some("plugins/linear".into()),
                reference: Some("v1.2.0".into()),
            }))
        );
        assert_eq!(
            cli(&["plugin", "update"]),
            Ok(Cli::Plugin(PluginCmd::Update { name: None }))
        );
        assert_eq!(
            cli(&["plugin", "update", "linear"]),
            Ok(Cli::Plugin(PluginCmd::Update {
                name: Some("linear".into())
            }))
        );
        assert_eq!(
            cli(&["plugin", "remove", "linear"]),
            Ok(Cli::Plugin(PluginCmd::Remove {
                name: "linear".into()
            }))
        );
        assert_eq!(
            cli(&["plugin", "enable", "linear"]),
            Ok(Cli::Plugin(PluginCmd::Enable {
                name: "linear".into()
            }))
        );
        assert_eq!(
            cli(&["plugin", "disable", "linear"]),
            Ok(Cli::Plugin(PluginCmd::Disable {
                name: "linear".into()
            }))
        );
    }

    #[test]
    fn help_and_version() {
        for a in ["-h", "--help", "help"] {
            assert_eq!(cli(&[a]), Ok(Cli::Help(None)));
        }
        // A branch is no command: its help is nit's.
        assert_eq!(cli(&["main", "--help"]), Ok(Cli::Help(None)));
        for a in ["-v", "--version"] {
            assert_eq!(cli(&[a]), Ok(Cli::Version));
        }
    }

    #[test]
    fn every_command_answers_for_itself() {
        use clap::CommandFactory;
        // Each command clap knows has a page, however its help is asked for.
        for sub in Args::command().get_subcommands() {
            let name = sub.get_name();
            let page = Ok(Cli::Help(COMMANDS.iter().copied().find(|c| *c == name)));
            assert_ne!(page, Ok(Cli::Help(None)), "{name} has no page");
            assert_eq!(cli(&[name, "--help"]), page);
            assert_eq!(cli(&[name, "-h"]), page);
            assert_eq!(cli(&["--help", name]), page);
            assert_eq!(cli(&["help", name]), page);
        }
        // Asked anywhere after the command, and before clap can object to what else is there.
        assert_eq!(
            cli(&["acp", "claude", "--help"]),
            Ok(Cli::Help(Some("acp")))
        );
        assert_eq!(cli(&["acp", "--help"]), Ok(Cli::Help(Some("acp"))));
        assert_eq!(
            cli(&["license", "activate", "-h"]),
            Ok(Cli::Help(Some("license")))
        );
        assert_eq!(
            cli(&["help", "nope"]),
            Err("nit has no command nope".into())
        );
    }

    #[test]
    fn errors_keep_nits_wording() {
        assert_eq!(cli(&["--nope"]), Err("nit doesn't know --nope".into()));
        assert_eq!(
            cli(&["status", "--purge"]),
            Err("nit status doesn't take --purge".into())
        );
        assert_eq!(
            cli(&["update", "now"]),
            Err("nit update doesn't take now".into())
        );
        assert_eq!(
            cli(&["notices", "all"]),
            Err("nit notices doesn't take all".into())
        );
    }

    #[test]
    fn errors_point_at_the_right_help() {
        assert_eq!(
            hint(&["acp", "gemini"]).as_deref(),
            Some("See what it takes: nit acp --help")
        );
        assert_eq!(
            hint(&["status", "--purge"]).as_deref(),
            Some("See what it takes: nit status --help")
        );
        assert_eq!(
            hint(&["--nope"]).as_deref(),
            Some("See what nit takes: nit --help")
        );
    }
}
