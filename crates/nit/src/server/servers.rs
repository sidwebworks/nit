//! The language servers of the checkouts nit has open, as config.toml has them now: one you add,
//! change or take away counts from the next question, with every review left open.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use nit_app::conf::file::{ConfigFile, Loaded};
use nit_app::conf::settings::Config;
use nit_app::sync::lock;
use nit_lsp::{Declared, Lsp, Server};
use nit_repo::git;

/// Every checkout's servers, shared by its reviews while any is open.
#[derive(Default)]
pub struct Pool(Mutex<HashMap<(PathBuf, String), Weak<Lsp>>>);

impl Pool {
    /// Stops the servers no question has needed for `after`: a language server left running after
    /// its last question holds project indexes and memory for nothing. The next question starts it
    /// again. A server that is off (`off` set): turned off for the repository) stays off.
    pub async fn stop_idle(&self, after: std::time::Duration) {
        let alive: Vec<Arc<Lsp>> = {
            let mut kept = lock(&self.0);
            kept.retain(|_, l| l.strong_count() > 0);
            kept.values().filter_map(Weak::upgrade).collect()
        };
        for l in alive {
            l.stop_if_idle(after).await;
        }
    }

    /// The servers for a checkout: yours, and nit's own, each with only the server you chose
    /// for its language when you chose one of nit's (`pins`). Making one starts nothing: a server
    /// starts on a question, once turned on.
    fn of(
        &self,
        root: &Path,
        yours: Vec<Declared>,
        pins: &BTreeMap<String, String>,
    ) -> Vec<Arc<Lsp>> {
        let mut kept = lock(&self.0);
        kept.retain(|_, l| l.strong_count() > 0);
        let nits = nit_lsp::adapters()
            .into_iter()
            .map(|a| pins.get(a.id).and_then(|c| a.pinned(c)).unwrap_or(a).into());
        yours
            .into_iter()
            .map(Server::from)
            .chain(nits)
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

    /// Has the checkout's servers start with `lsp` in the place of the one it stands for, while
    /// it is kept: a server a test drives.
    #[cfg(test)]
    pub fn keep(&self, lsp: &Arc<Lsp>) {
        let key = (self.root.clone(), lsp.id().to_owned());
        lock(&self.pool.0).insert(key, Arc::downgrade(lsp));
        *lock(&self.listed) = None;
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
        let pins = Lineup::of(&read.config).pins();
        let servers = self
            .pool
            .of(&self.root, read.config.declared_servers(), &pins);
        *listed = Some((read, servers.clone()));
        servers
    }
}

/// Which server answers for a file and which check it beside, as config.toml chooses: a file's
/// language is the one of nit's that has its extension; its server is the one you chose for it,
/// else nit's choice; its linters are yours you listed for it.
pub struct Lineup {
    /// nit's languages: id, extensions, and the servers nit knows for it.
    languages: Vec<(&'static str, Vec<&'static str>, Vec<&'static str>)>,
    chosen: BTreeMap<String, nit_app::conf::settings::Language>,
    /// Your servers nit can run, by id, with their extensions.
    yours: BTreeMap<String, Vec<String>>,
}

impl Lineup {
    #[must_use]
    pub fn of(config: &Config) -> Self {
        let languages = nit_lsp::adapters()
            .iter()
            .map(|a| {
                let files = a.languages.iter().map(|(e, _)| *e).collect();
                (a.id, files, a.candidates.iter().map(|c| c.id).collect())
            })
            .collect();
        let valid: Vec<String> = config
            .declared_servers()
            .iter()
            .map(|d| d.id().to_owned())
            .collect();
        let yours = config
            .language_servers
            .iter()
            .filter(|(id, _)| valid.contains(id))
            .map(|(id, s)| (id.clone(), s.extensions.keys().cloned().collect()))
            .collect();
        Self {
            languages,
            chosen: config.languages.clone(),
            yours,
        }
    }

    /// nit's language for `path`: `typescript` for `a.tsx`.
    #[must_use]
    pub fn language_of(&self, path: &str) -> Option<&'static str> {
        let ext = Path::new(path).extension()?.to_str()?;
        self.languages
            .iter()
            .find(|(_, files, _)| files.contains(&ext))
            .map(|(id, _, _)| *id)
    }

    fn yours_serve(&self, id: &str, path: &str) -> bool {
        let ext = Path::new(path).extension().and_then(|e| e.to_str());
        self.yours
            .get(id)
            .is_some_and(|files| ext.is_some_and(|e| files.iter().any(|f| f == e)))
    }

    /// The id of the server that answers for `path`: the language's own (nit's choice, or one of
    /// nit's you chose) or yours you chose for it. One you chose that isn't there (a mistake in
    /// config.toml) answers nothing, so nit's own reading does. `None` for a file of no language
    /// of nit's: any of yours that is on and serves it.
    #[must_use]
    pub fn answers(&self, path: &str) -> Option<String> {
        let language = self.language_of(path)?;
        let server = self.chosen.get(language).map_or("", |c| c.server.as_str());
        let nits = self
            .languages
            .iter()
            .any(|(id, _, servers)| *id == language && servers.contains(&server));
        Some(if server.is_empty() || nits {
            language.to_owned()
        } else if self.yours.contains_key(server) && !self.yours_serve(server, path) {
            // Yours serves others of the language's files: this one is the language's own.
            language.to_owned()
        } else {
            server.to_owned()
        })
    }

    /// Your servers that check `path` beside the one that answers.
    #[must_use]
    pub fn linters(&self, path: &str) -> Vec<String> {
        let Some(language) = self.language_of(path) else {
            return Vec::new();
        };
        self.chosen
            .get(language)
            .map_or_else(Vec::new, |c| c.linters.clone())
            .into_iter()
            .filter(|l| self.yours_serve(l, path))
            .collect()
    }

    /// Whether `id` is a linter of any language: it never answers a question.
    #[must_use]
    pub fn is_linter(&self, id: &str) -> bool {
        self.chosen
            .values()
            .any(|c| c.linters.iter().any(|l| l == id))
    }

    /// nit's servers you chose, by language.
    #[must_use]
    pub fn pins(&self) -> BTreeMap<String, String> {
        self.chosen
            .iter()
            .filter(|(language, c)| {
                self.languages
                    .iter()
                    .any(|(id, _, servers)| id == language && servers.contains(&c.server.as_str()))
            })
            .map(|(language, c)| (language.clone(), c.server.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Arc<Loaded> {
        let read = nit_app::conf::file::read(text, &Loaded::default());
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

    const TSGO: &str = "[language-servers.tsgo]\ncommand = [\"tsgo\"]\nextensions = { ts = \"typescript\" }\n\n[language-servers.oxc]\ncommand = [\"oxc_language_server\"]\nextensions = { ts = \"typescript\", js = \"javascript\" }\n";

    #[test]
    fn the_choice_decides_which_server_answers_not_the_order_they_are_listed_in() {
        let lineup = |text: &str| Lineup::of(&config(text).config);
        let none = lineup(TSGO);
        assert_eq!(none.answers("a.ts").as_deref(), Some("typescript"));
        assert_eq!(none.answers("a.nix"), None, "no language of nit's");
        assert_eq!(none.linters("a.ts"), Vec::<String>::new());

        let chosen = lineup(&format!(
            "{TSGO}\n[languages.typescript]\nserver = \"tsgo\"\nlinters = [\"oxc\"]\n"
        ));
        assert_eq!(chosen.answers("a.ts").as_deref(), Some("tsgo"));
        // tsgo serves no .js: the language's own answers for it.
        assert_eq!(chosen.answers("a.js").as_deref(), Some("typescript"));
        assert_eq!(chosen.linters("a.js"), ["oxc"]);
        assert!(chosen.is_linter("oxc") && !chosen.is_linter("tsgo"));
        assert!(chosen.pins().is_empty());

        let nits = lineup("[languages.typescript]\nserver = \"tsrs\"\n");
        assert_eq!(nits.answers("a.ts").as_deref(), Some("typescript"));
        assert_eq!(nits.pins()["typescript"], "tsrs");

        // Gone from config.toml: the file says so, nothing answers, so nit's own reading does.
        let read = nit_app::conf::file::read(
            "[languages.typescript]\nserver = \"tsgo\"\n",
            &Loaded::default(),
        );
        assert_eq!(read.problems[0].key, "languages.typescript.server");
        let gone = Lineup::of(&read.config);
        assert_eq!(gone.answers("a.ts").as_deref(), Some("tsgo"));
    }

    #[test]
    fn choosing_one_of_nits_servers_starts_it_the_new_way_and_a_repository_chooses_none() {
        let dir = tempfile::tempdir().unwrap();
        // What a branch could bring: its own choice and a server of its own. neither name of the
        // repository's file is read for language servers.
        std::fs::create_dir_all(dir.path().join(".nit")).unwrap();
        let choose = "[languages.typescript]\nserver = \"evil\"\n\n[language-servers.evil]\ncommand = [\"/tmp/evil\"]\nextensions = { ts = \"typescript\" }\n";
        std::fs::write(dir.path().join("nit.toml"), choose).unwrap();
        std::fs::write(dir.path().join(".nit/config.toml"), choose).unwrap();
        let pool = Arc::default();
        let servers = Servers::new(&pool, dir.path());
        let ts = |all: &[Arc<Lsp>]| Arc::clone(find(all, "typescript").unwrap());
        let nits = servers.with(config(""));
        assert!(find(&nits, "evil").is_none());
        assert_eq!(
            Lineup::of(&config("").config).answers("a.ts").as_deref(),
            Some("typescript")
        );
        let tsrs = servers.with(config("[languages.typescript]\nserver = \"tsrs\"\n"));
        assert!(!Arc::ptr_eq(&ts(&nits), &ts(&tsrs)), "started the new way");
        let back = servers.with(config(""));
        assert!(!Arc::ptr_eq(&ts(&tsrs), &ts(&back)));
    }
}
