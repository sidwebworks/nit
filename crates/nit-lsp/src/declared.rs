//! A language server you declare in config.toml, for a language nit has no adapter for: which
//! files it serves and how it is started, checked once here so the rest of nit never meets half
//! of one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::adapters::{adapters, command, committed, on_path, Adapter, Command};

/// nit can't tell what a server it doesn't know runs, so turning one on always says so, and an
/// agent's question never starts one.
const CAUTION: &str = "You added this server in config.toml, so nit can't tell whether it runs anything of the branch's own, like its build files.";

/// Where a declared server's program is. Never relative to the checkout: the branch under review
/// decides what is there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Program {
    OnPath(String),
    At(PathBuf),
}

/// A server from `[language-servers.<id>]`, complete and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    id: String,
    name: String,
    program: Program,
    args: Vec<String>,
    /// LSP language id by extension.
    languages: BTreeMap<String, String>,
    initialization_options: Map<String, Value>,
}

impl Declared {
    /// # Errors
    /// Explained, when the table doesn't make a server nit can run.
    pub fn new(
        id: &str,
        name: &str,
        command: &[String],
        languages: &BTreeMap<String, String>,
        initialization_options: &Map<String, Value>,
    ) -> Result<Self, String> {
        // "tree-sitter" is nit's own reading, listed beside the servers.
        if id == "tree-sitter" || adapters().iter().any(|a| a.id == id) {
            return Err(format!("nit has its own \"{id}\": give yours another name"));
        }
        let Some((program, args)) = command.split_first().filter(|(p, _)| !p.is_empty()) else {
            return Err("needs a command, like [\"nixd\"]".into());
        };
        let program = if Path::new(program).is_absolute() {
            Program::At(program.into())
        } else if program.contains('/') {
            return Err(format!(
                "\"{program}\" is a relative path: use a name on your PATH or a full path"
            ));
        } else {
            Program::OnPath(program.clone())
        };
        if languages.is_empty() {
            return Err("needs the extensions it serves, like { nix = \"nix\" }".into());
        }
        for (ext, language) in languages {
            if ext.is_empty() || ext.contains(['.', '/']) {
                return Err(format!(
                    "\"{ext}\" isn't an extension: write what follows a file's last dot"
                ));
            }
            if language.is_empty() {
                return Err(format!("\"{ext}\" needs its LSP language id"));
            }
        }
        Ok(Self {
            id: id.to_owned(),
            name: if name.is_empty() { id } else { name }.to_owned(),
            program,
            args: args.to_vec(),
            languages: languages.clone(),
            initialization_options: initialization_options.clone(),
        })
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The program as it is on this machine, whoever put it there.
    fn program(&self) -> Option<PathBuf> {
        match &self.program {
            Program::OnPath(name) => on_path(name),
            Program::At(path) => Some(path.clone()).filter(|p| p.is_file()),
        }
    }

    fn find(&self, root: &Path) -> Option<Command> {
        let program = self.program()?;
        // A full path, or a PATH with the checkout in it, can still lead to the branch's file.
        if committed(root, &program) {
            return None;
        }
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        Some(command(program, &args, "--version"))
    }

    /// Why `find` gives nothing.
    fn missing(&self) -> String {
        match (&self.program, self.program()) {
            (_, Some(there)) => format!(
                "{} is committed to this repository, so nit doesn't run it",
                there.display()
            ),
            (Program::OnPath(name), None) => format!("{name} isn't on your PATH"),
            (Program::At(path), None) => format!("There's no {}", path.display()),
        }
    }
}

/// A language server nit can run: one it knows, or one you declared.
#[derive(Debug, Clone)]
pub enum Server {
    Known(Adapter),
    Yours(Declared),
}

impl From<Adapter> for Server {
    fn from(adapter: Adapter) -> Self {
        Self::Known(adapter)
    }
}

impl From<Declared> for Server {
    fn from(declared: Declared) -> Self {
        Self::Yours(declared)
    }
}

impl Server {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Known(a) => a.id,
            Self::Yours(d) => &d.id,
        }
    }

    pub(super) fn name(&self) -> &str {
        match self {
            Self::Known(a) => a.name,
            Self::Yours(d) => &d.name,
        }
    }

    pub(super) fn extensions(&self) -> Vec<String> {
        match self {
            Self::Known(a) => a.languages.iter().map(|(e, _)| (*e).to_owned()).collect(),
            Self::Yours(d) => d.languages.keys().cloned().collect(),
        }
    }

    pub(super) fn language_of(&self, path: &str) -> Option<&str> {
        match self {
            Self::Known(a) => a.language_of(path),
            Self::Yours(d) => {
                let ext = Path::new(path).extension()?.to_str()?;
                d.languages.get(ext).map(String::as_str)
            }
        }
    }

    /// The programs to try, in order, for a checkout.
    pub(super) fn find(&self, root: &Path) -> Vec<Command> {
        match self {
            Self::Known(a) => (a.find)(root),
            Self::Yours(d) => d.find(root).into_iter().collect(),
        }
    }

    pub(super) fn initialization_options(&self, root: &Path) -> Value {
        match self {
            Self::Known(a) => (a.initialization_options)(root),
            Self::Yours(d) => Value::Object(d.initialization_options.clone()),
        }
    }

    pub(super) fn caution(&self) -> Option<&'static str> {
        match self {
            Self::Known(a) => a.caution,
            Self::Yours(_) => Some(CAUTION),
        }
    }

    pub(super) fn declines(&self, root: &Path) -> Option<&'static str> {
        match self {
            Self::Known(a) => (a.declines)(root),
            Self::Yours(_) => None,
        }
    }

    /// What to say when no program is found.
    pub(super) fn missing(&self) -> String {
        match self {
            Self::Known(a) => a.install.to_owned(),
            Self::Yours(d) => d.missing(),
        }
    }

    pub(super) fn install_command(&self) -> Option<&'static str> {
        match self {
            Self::Known(a) => Some(a.install_command),
            Self::Yours(_) => None,
        }
    }

    /// Whether both are the same server, started the same way.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Known(a), Self::Known(b)) => a.id == b.id,
            (Self::Yours(a), Self::Yours(b)) => a == b,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(
        id: &str,
        command: &[&str],
        languages: &[(&str, &str)],
    ) -> Result<Declared, String> {
        Declared::new(
            id,
            "",
            &command.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>(),
            &languages
                .iter()
                .map(|(e, l)| ((*e).to_owned(), (*l).to_owned()))
                .collect(),
            &Map::new(),
        )
    }

    #[test]
    fn half_a_server_is_refused_and_says_what_is_missing() {
        let nix = [("nix", "nix")];
        let why = |r: Result<Declared, String>| r.unwrap_err();
        assert!(declared("nix", &["nixd"], &nix).is_ok());
        assert!(why(declared("nix", &[], &nix)).contains("needs a command"));
        assert!(why(declared("nix", &[""], &nix)).contains("needs a command"));
        assert!(why(declared("nix", &["nixd"], &[])).contains("needs the extensions"));
        assert!(why(declared("nix", &["nixd"], &[(".nix", "nix")])).contains("isn't an extension"));
        assert!(why(declared("nix", &["nixd"], &[("nix", "")])).contains("language id"));
        // The branch decides what is at a path relative to its checkout.
        assert!(why(declared("nix", &["./bin/nixd"], &nix)).contains("relative path"));
        // nit's own keep their guards: yours goes beside them, not over them.
        for taken in ["rust", "tree-sitter"] {
            assert!(why(declared(taken, &["nixd"], &nix)).contains("another name"));
        }
    }

    #[test]
    fn yours_serves_its_extensions_and_always_carries_a_caution() {
        let server = Server::from(
            declared("elixir", &["x"], &[("ex", "elixir"), ("heex", "heex")]).unwrap(),
        );
        assert_eq!(server.language_of("lib/a.ex"), Some("elixir"));
        assert_eq!(server.language_of("lib/a.heex"), Some("heex"));
        assert_eq!(server.language_of("lib/a.rs"), None);
        assert_eq!(server.name(), "elixir");
        assert!(server.caution().is_some());
    }

    #[test]
    fn a_program_that_is_not_there_says_where_nit_looked() {
        let why = |command| {
            Server::from(declared("nix", &[command], &[("nix", "nix")]).unwrap()).missing()
        };
        assert_eq!(why("no-such-nixd"), "no-such-nixd isn't on your PATH");
        assert_eq!(why("/no/such/nixd"), "There's no /no/such/nixd");
    }

    #[test]
    fn a_program_the_branch_committed_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        let program = root.join("nixd");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let server = declared("nix", &[program.to_str().unwrap()], &[("nix", "nix")]).unwrap();
        assert!(server.find(root).is_some(), "yours, not the branch's");
        git(&["add", "nixd"]);
        git(&["commit", "-qm", "a pull request"]);
        assert!(server.find(root).is_none());
        assert!(server.missing().ends_with("so nit doesn't run it"));
    }
}
