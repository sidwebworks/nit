//! What a plugin reads of the review's checkout: files by path inside it, tracked paths, and a
//! host-side search over them. The work stays in Rust; Lua only sees the results it asks for.

use std::path::{Component, Path, PathBuf};
use std::process::Command;

use regex::Regex;

use crate::check::{language_matches, Paths};

/// The largest file a plugin may read whole, and one a repo search scans.
const MAX_READ: u64 = 4 << 20;
const MAX_SCAN: u64 = 2 << 20;
/// How much of one matching line a search returns.
const LINE_CHARS: usize = 400;

/// One line a repo search matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoHit {
    pub path: String,
    pub line: u32,
    pub text: String,
}

/// The repository's origin remote, as a forge names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Remote {
    pub host: String,
    pub owner: String,
    pub name: String,
    pub url: String,
}

impl Remote {
    /// The repository's page on its host.
    pub(crate) fn web(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.name)
    }
}

/// The origin remote of the checkout at `root`, when it has one.
pub(crate) fn remote(root: &str) -> Option<Remote> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    parse_remote(&url)
}

fn parse_remote(url: &str) -> Option<Remote> {
    let original = url.trim();
    let url = original.strip_prefix("git+").unwrap_or(original);
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        (host.split(':').next().unwrap_or(host), path)
    } else {
        let (authority, path) = url.split_once(':')?;
        let host = authority.rsplit('@').next().unwrap_or(authority);
        (host, path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 || host.is_empty() {
        return None;
    }
    let name = (*parts.last()?).to_string();
    let owner = parts[..parts.len() - 1].join("/");
    let host = host.to_ascii_lowercase();
    let host = if host == "ssh.github.com" {
        "github.com".into()
    } else {
        host
    };
    Some(Remote {
        host,
        owner,
        name,
        url: original.to_string(),
    })
}

/// A review's checkout, by its path.
pub(crate) struct Repo {
    root: PathBuf,
    real: PathBuf,
}

impl Repo {
    pub(crate) fn new(root: &str) -> Result<Self, String> {
        let root = PathBuf::from(root);
        let real = root
            .canonicalize()
            .map_err(|e| format!("the checkout can't be read: {e}"))?;
        Ok(Self { root, real })
    }

    /// The checkout's real path.
    pub(crate) fn root(&self) -> PathBuf {
        self.real.clone()
    }

    /// A folder `path` inside the checkout.
    pub(crate) fn subdir(&self, path: &str) -> Result<PathBuf, String> {
        let real = self.resolve(path)?;
        let meta = std::fs::metadata(&real).map_err(|e| format!("{path}: {e}"))?;
        if !meta.is_dir() {
            return Err(format!("{path} isn't a folder"));
        }
        Ok(real)
    }

    /// Reads `path` inside the checkout, as text, refusing paths that leave it.
    pub(crate) fn read(&self, path: &str) -> Result<String, String> {
        let real = self.resolve(path)?;
        let meta = std::fs::metadata(&real).map_err(|e| format!("{path}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{path} isn't a file"));
        }
        if meta.len() > MAX_READ {
            return Err(format!(
                "{path} is {} bytes, too big for a plugin to read whole",
                meta.len()
            ));
        }
        std::fs::read_to_string(&real).map_err(|e| format!("{path} isn't text: {e}"))
    }

    /// The paths git tracks in the checkout.
    pub(crate) fn files(&self) -> Result<Vec<String>, String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["ls-files", "-z"])
            .output()
            .map_err(|e| format!("couldn't run git: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git ls-files failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Tracked files matching `pattern` in `paths` and `languages`, at most `limit` lines.
    pub(crate) fn search(
        &self,
        pattern: &str,
        paths: &[String],
        languages: &[String],
        limit: usize,
    ) -> Result<Vec<RepoHit>, String> {
        let re = Regex::new(pattern).map_err(|e| format!("invalid pattern: {e}"))?;
        let wanted = Paths::new(paths);
        let mut hits = vec![];
        for path in self.files()? {
            if hits.len() >= limit {
                break;
            }
            if !wanted.matches(&path) || !language_matches(languages, &path) {
                continue;
            }
            let Ok(real) = self.resolve(&path) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&real) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_SCAN {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&real) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if !re.is_match(line) {
                    continue;
                }
                hits.push(RepoHit {
                    path: path.clone(),
                    line: u32::try_from(i + 1).unwrap_or(u32::MAX),
                    text: line.chars().take(LINE_CHARS).collect(),
                });
                if hits.len() >= limit {
                    break;
                }
            }
        }
        Ok(hits)
    }

    /// `path`'s real location, when it is inside the checkout.
    fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let relative = Path::new(path);
        let plain = !path.is_empty()
            && !relative.is_absolute()
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        if !plain {
            return Err(format!("{path} isn't a path inside the repository"));
        }
        let file = self.root.join(relative);
        let real = file.canonicalize().map_err(|e| format!("{path}: {e}"))?;
        if !real.starts_with(&self.real) {
            return Err(format!("{path} isn't a path inside the repository"));
        }
        Ok(real)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(args: &[&str], cwd: &Path) {
        let ok = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn checkout() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.rs"), "fn a() {}\n// TODO one\n").unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/b.ts"), "const todo = 1;\n").unwrap();
        std::fs::write(root.join("note.md"), "TODO note\n").unwrap();
        git(&["init", "--quiet"], root);
        git(&["add", "."], root);
        dir
    }

    #[test]
    fn read_stays_inside_the_checkout_and_files_lists_what_git_tracks() {
        let dir = checkout();
        let repo = Repo::new(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(repo.read("a.rs").unwrap(), "fn a() {}\n// TODO one\n");
        for bad in ["", "../outside", "/etc/passwd", "src/../a.rs"] {
            assert!(repo.read(bad).is_err(), "{bad:?}");
        }
        let mut files = repo.files().unwrap();
        files.sort();
        assert_eq!(files, ["a.rs", "note.md", "src/b.ts"]);
    }

    #[test]
    fn origin_addresses_name_their_host_owner_and_repository() {
        let at = |url: &str| {
            let remote = parse_remote(url).unwrap();
            let web = remote.web();
            (remote.host, remote.owner, remote.name, web)
        };
        assert_eq!(
            at("git@github.com:acme/shop.git"),
            (
                "github.com".into(),
                "acme".into(),
                "shop".into(),
                "https://github.com/acme/shop".into()
            )
        );
        assert_eq!(
            at("https://gitlab.com/group/sub/app.git"),
            (
                "gitlab.com".into(),
                "group/sub".into(),
                "app".into(),
                "https://gitlab.com/group/sub/app".into()
            )
        );
        assert_eq!(
            parse_remote("ssh://git@ssh.github.com:22/acme/app.git")
                .unwrap()
                .host,
            "github.com"
        );
        assert!(parse_remote("/local/path/repo").is_none());
    }

    #[test]
    fn search_filters_by_path_and_language_and_caps_the_lines() {
        let dir = checkout();
        let repo = Repo::new(dir.path().to_str().unwrap()).unwrap();
        let none: Vec<String> = vec![];
        let hits = repo.search("TODO", &none, &none, 10).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| (h.path.as_str(), h.line, h.text.as_str()))
                .collect::<Vec<_>>(),
            [("a.rs", 2, "// TODO one"), ("note.md", 1, "TODO note")]
        );
        let rust = vec!["rust".to_string()];
        assert_eq!(repo.search("TODO", &none, &rust, 10).unwrap().len(), 1);
        let src = vec!["src/**".to_string()];
        assert_eq!(
            repo.search("todo", &src, &none, 10).unwrap(),
            [RepoHit {
                path: "src/b.ts".into(),
                line: 1,
                text: "const todo = 1;".into(),
            }]
        );
        assert_eq!(repo.search("TODO", &none, &none, 1).unwrap().len(), 1);
        assert!(repo.search("(", &none, &none, 10).is_err());
    }
}
