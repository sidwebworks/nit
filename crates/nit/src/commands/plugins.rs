//! `nit plugin`: install, list, update, remove and switch plugins from Git.

use super::say;
use crate::cli::PluginCmd;
use crate::this_nit::VERSION;
use nit_app::conf::file::ConfigFile;
use nit_app::error::explained;
use nit_app::store::Store;
use nit_app::term::{self, color as c};
use nit_plugins::{valid_name, AddPlugin, PluginManager, PluginSummary, Update};
use serde_json::Value;

fn manager() -> PluginManager {
    PluginManager::new(nit_plugins::Plugins::dir_for_user())
}

fn short(commit: &str) -> String {
    commit.chars().take(7).collect()
}

fn failed(title: &str, why: &str, hint: &str) -> anyhow::Error {
    explained(title, Some(why.to_string()), hint)
}

fn source_of(plugin: &PluginSummary) -> String {
    match &plugin.source {
        Some(source) => {
            let path = source
                .path
                .as_deref()
                .map_or_else(String::new, |p| format!(" ({p})"));
            format!(
                "{}#{}{} @ {}",
                source.source,
                source.reference,
                path,
                short(&source.commit)
            )
        }
        None => "local".into(),
    }
}

/// Prints a plugin on its row in `nit plugin list`.
fn show(plugin: &PluginSummary, on: bool) {
    let state = if plugin.error.is_some() {
        "broken"
    } else if on {
        "on"
    } else {
        "off"
    };
    let version = if plugin.version.is_empty() {
        "-".into()
    } else {
        plugin.version.clone()
    };
    say(&format!(
        "  {:<16} {:<10} {:<7} {}",
        plugin.name,
        version,
        state,
        c::dim(&source_of(plugin))
    ));
    if let Some(error) = &plugin.error {
        say(&format!("    {}", c::red(error)));
    }
}

/// Removes the plugin's `on` key from config.toml, when there is a config to clean.
fn forget_config(name: &str) {
    let path = nit_app::conf::file::user_config_path();
    if !path.exists() {
        return;
    }
    if let Ok(store) = Store::open("") {
        let key = nit_app::conf::schema::dotted(&["plugins".into(), name.into()]);
        let _ = ConfigFile::shared().set(&store, &key, &Value::Null);
    }
}

/// Sets whether config.toml turns plugin `name` on.
fn set_on(name: &str, on: bool) -> anyhow::Result<()> {
    if !valid_name(name) {
        return Err(explained(
            format!("{name:?} isn't a plugin name"),
            None,
            "Run nit plugin list to see your plugins.",
        ));
    }
    let folder = nit_plugins::Plugins::dir_for_user().join(name);
    if !folder.join("plugin.lua").is_file() {
        return Err(explained(
            format!("There's no plugin named {name:?}"),
            None,
            "Run nit plugin add to install one, or nit plugin list to see yours.",
        ));
    }
    let store = Store::open("")?;
    let key = nit_app::conf::schema::dotted(&["plugins".into(), name.into(), "on".into()]);
    ConfigFile::shared()
        .set(&store, &key, &Value::Bool(on))
        .map_err(|e| {
            explained(
                "Couldn't save that plugin switch",
                Some(e),
                "Edit config.toml by hand.",
            )
        })
}

/// `nit plugin`: installs, lists, updates and removes plugins.
///
/// # Errors
/// With an explained failure.
#[allow(clippy::too_many_lines, reason = "one arm per plugin subcommand")]
pub fn run(action: PluginCmd) -> anyhow::Result<()> {
    term::header(VERSION);
    match action {
        PluginCmd::Add {
            url,
            path,
            reference,
        } => {
            let installed = manager()
                .add(&AddPlugin {
                    url,
                    path,
                    reference,
                })
                .map_err(|e| {
                    failed(
                        "Couldn't install the plugin",
                        &e,
                        "Check the repository URL and its plugin.lua, then try again.",
                    )
                })?;
            say(&format!(
                "\n  {} {installed_name} {version} {}",
                c::green("✓"),
                c::dim(&format!(
                    "from {}#{} @ {}",
                    installed.source.source,
                    installed.source.reference,
                    short(&installed.source.commit)
                )),
                installed_name = c::bold(&installed.name),
                version = installed.version
            ));
            Ok(())
        }
        PluginCmd::List => {
            let plugins = manager().list().map_err(|e| {
                failed(
                    "Couldn't read your plugins",
                    &e,
                    "Fix the plugins folder or plugins.lock.toml, then try again.",
                )
            })?;
            say("");
            if plugins.is_empty() {
                say(&format!(
                    "  {}",
                    c::dim("No plugins installed. Add one with nit plugin add <url>.")
                ));
                return Ok(());
            }
            let loaded = ConfigFile::shared().get();
            for plugin in &plugins {
                show(plugin, loaded.config.plugin_on(&plugin.name));
            }
            Ok(())
        }
        PluginCmd::Update { name } => {
            let outcomes = manager().update(name.as_deref()).map_err(|e| {
                failed(
                    "Couldn't update the plugin",
                    &e,
                    "Check your connection and the plugin's repository, then try again.",
                )
            })?;
            say("");
            if outcomes.is_empty() {
                say(&format!(
                    "  {}",
                    c::dim("No plugins installed from Git to update.")
                ));
                return Ok(());
            }
            for outcome in outcomes {
                match outcome {
                    Update::Updated {
                        name,
                        version,
                        from,
                        to,
                        reference,
                    } => say(&format!(
                        "  {} {} {version} {}",
                        c::green("✓"),
                        c::bold(&name),
                        c::dim(&format!("{reference} · {} → {}", short(&from), short(&to)))
                    )),
                    Update::Current {
                        name,
                        version,
                        commit,
                    } => say(&format!(
                        "  {} {} {version} {}",
                        c::dim("·"),
                        c::bold(&name),
                        c::dim(&format!("is up to date at {}", short(&commit)))
                    )),
                }
            }
            Ok(())
        }
        PluginCmd::Remove { name } => {
            manager().remove(&name).map_err(|e| {
                failed(
                    "Couldn't remove the plugin",
                    &e,
                    "Run nit plugin list to see your plugins.",
                )
            })?;
            forget_config(&name);
            say(&format!("\n  {} Removed {}", c::green("✓"), c::bold(&name)));
            Ok(())
        }
        PluginCmd::Enable { name } => {
            set_on(&name, true)?;
            say(&format!("\n  {} Enabled {}", c::green("✓"), c::bold(&name)));
            Ok(())
        }
        PluginCmd::Disable { name } => {
            set_on(&name, false)?;
            say(&format!(
                "\n  {} Disabled {}",
                c::green("✓"),
                c::bold(&name)
            ));
            Ok(())
        }
    }
}
