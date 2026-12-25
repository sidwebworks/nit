//! The language servers of the checkouts nit has open, as config.toml has them now: one you add,
//! change or take away counts from the next question, with every review left open.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use nit_app::conf::{ConfigFile, Loaded};
use nit_app::sync::lock;
use nit_lsp::{Declared, Lsp, Server};
use nit_repo::git;

/// Every checkout's servers, shared by its reviews while any is open.
#[derive(Default)]
pub struct Pool(Mutex<HashMap<(PathBuf, String), Weak<Lsp>>>);

impl Pool {
    /// The servers for a checkout, yours before nit's own: the first one on for a file answers.
    /// Making one starts nothing: a server starts on a question, once turned on.
    fn of(&self, root: &Path, yours: Vec<Declared>) -> Vec<Arc<Lsp>> {
        let mut kept = lock(&self.0);
        kept.retain(|_, l| l.strong_count() > 0);
        yours
            .into_iter()
            .map(Server::from)
            .chain(nit_lsp::adapters().into_iter().map(Into::into))
            .map(|server| {
                let key = (root.to_owned(), server.id().to_owned());
                let same = kept.get(&key).and_then(Weak::upgrade);
                if let Some(l) = same.filter(|l| l.runs(&server)) {
                    return l;
                }
                // HEAD is read before every question: in-process here, not by starting git.
                let l = Lsp::new(server, root).reading_head(Arc::new(|root| {
                    Box::pin(async move { git::head(&root).await })
                }));
                let l = Arc::new(l);
                kept.insert(key, Arc::downgrade(&l));
                l
            })
            .collect()
    }
}

/// What config.toml said when the servers were last listed, and the servers.
type Listed = Option<(Arc<Loaded>, Vec<Arc<Lsp>>)>;

/// One review's servers.
pub struct Servers {
    pool: Arc<Pool>,
    root: PathBuf,
    listed: Mutex<Listed>,
}

impl Servers {
    #[must_use]
    pub fn new(pool: &Arc<Pool>, root: &Path) -> Self {
        Self {
            pool: Arc::clone(pool),
            root: root.to_owned(),
            listed: Mutex::default(),
        }
    }

    /// The servers now.
    #[must_use]
    pub fn now(&self) -> Vec<Arc<Lsp>> {
        self.with(ConfigFile::shared().get())
    }

    /// The servers `read` declares, beside nit's own. Those it changes or leaves out stop once
    /// no review lists them; the others run on.
    fn with(&self, read: Arc<Loaded>) -> Vec<Arc<Lsp>> {
        let mut listed = lock(&self.listed);
        if let Some((last, servers)) = &*listed {
            if Arc::ptr_eq(last, &read) {
                return servers.clone();
            }
        }
        let servers = self.pool.of(&self.root, read.config.declared_servers());
        *listed = Some((read, servers.clone()));
        servers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Arc<Loaded> {
        let read = nit_app::conf::read(text, &Loaded::default());
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        Arc::new(read)
    }

    fn find<'a>(servers: &'a [Arc<Lsp>], id: &str) -> Option<&'a Arc<Lsp>> {
        servers.iter().find(|l| l.id() == id)
    }

    #[test]
    fn an_open_review_follows_the_servers_config_toml_declares() {
        let dir = tempfile::tempdir().unwrap();
        let pool = Arc::default();
        let (one, two) = (
            Servers::new(&pool, dir.path()),
            Servers::new(&pool, dir.path()),
        );
        let nix = "[language-servers.nix]\ncommand = [\"nixd\"]\nextensions = { nix = \"nix\" }\n";
        let none = one.with(config(""));
        assert!(find(&none, "nix").is_none());

        let added = one.with(config(nix));
        assert_eq!(added[0].id(), "nix", "yours answers before nit's own");
        let rust = |servers: &[Arc<Lsp>]| Arc::clone(find(servers, "rust").unwrap());
        assert!(
            Arc::ptr_eq(&rust(&none), &rust(&added)),
            "nit's own run on through the change"
        );
        let other = two.with(config(nix));
        assert!(
            Arc::ptr_eq(&added[0], &other[0]),
            "one server for a checkout, whichever review asks"
        );

        let changed = one.with(config(&nix.replace("nixd", "nil")));
        assert!(!Arc::ptr_eq(&added[0], &changed[0]), "started the new way");
        assert!(find(&one.with(config("")), "nix").is_none());
    }
}
