//! Opening a link to a page of a repository (`nit://github.com/acme/shop/blob/main/x.ts#L3`,
//! read by `app/forge_link.rs`): the review that shows it, and where in it.
//!
//! A pull request opens in the folder nit last reviewed its repository in, as the Launchpad's
//! Review does. Anything else, and a pull request of a repository you haven't reviewed here,
//! opens in nit's copy of the repository (`nit_repo::copies`): your own folders stay as they are.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use super::launchpad::reviews;
use super::operations::{self, Operations};
use super::spec::{self, resolve, specs, Spec};
use super::Daemon;
use crate::app::forge_link::{encoded, ForgeLink, Page, FORGES};
use crate::server::fail;
use nit_app::error::{explained, NitError};
use nit_app::progress::Say;
use nit_app::term;
use nit_repo::copies::{Copies, Want};
use nit_repo::git::Remote;

#[derive(Deserialize)]
pub(super) struct LinkBody {
    /// The link's path on nit's server, with its `#L12` (`/github.com/acme/shop/blob/main/x.ts#L12`).
    link: String,
}

/// `POST /api/v1/link-opens`: opens the review a link names, as an `open-link` operation that
/// ends with its id and where in it to go (`?open=src/x.ts&line=12`).
pub(super) async fn open_link(
    State(d): State<Arc<Daemon>>,
    Json(body): Json<LinkBody>,
) -> Response {
    let Some(link) = ForgeLink::parse(&body.link) else {
        return fail(400, "That isn't a link to a repository.").into_response();
    };
    let daemon = Arc::clone(&d);
    let op = Operations::start(&d, "open-link", move |say| async move {
        let (id, at) = open(&daemon, &link, &*say)
            .await
            .map_err(|e| fail(400, NitError::of(&e).one_line()))?;
        Ok(json!({"id": id, "at": at}))
    });
    operations::accepted(&op)
}

/// What a link's page opens as: a pull request's review, a copy shown at what it names, or nothing.
#[derive(Debug, PartialEq, Eq)]
enum Opening<'a> {
    Pull(u64),
    Show(Want<'a>),
    /// A page of the repository nit doesn't open: what the link called it.
    Refused(&'a str),
}

fn opening(page: &Page) -> Opening<'_> {
    match page {
        Page::Pull(number) => Opening::Pull(*number),
        Page::Repo => Opening::Show(Want::Repo),
        Page::Tree(at) | Page::Blob { at, .. } => Opening::Show(Want::At(at)),
        Page::Commit(sha) => Opening::Show(Want::Commit(sha)),
        Page::Compare(text) => Opening::Show(Want::Compare(text)),
        Page::Other(kind) => Opening::Refused(kind),
    }
}

/// Where in the review a link lands (`?open=src/x.ts&line=12`), in its checkout at `root`: a file
/// at its line; the code of a repository or a folder, which a review of nothing changed would not
/// show, at its README as the forge's page has it (else its first file); a change, at its start.
fn landing(page: &Page, root: &Path, path: Option<&str>) -> String {
    let file = match page {
        Page::Blob { line, .. } => path.map(|p| (p.to_owned(), line.unwrap_or(1))),
        Page::Repo | Page::Tree(_) => first_to_read(root, path.unwrap_or("")).map(|p| (p, 1)),
        Page::Commit(_) | Page::Compare(_) | Page::Pull(_) | Page::Other(_) => None,
    };
    file.map_or_else(String::new, |(path, line)| {
        format!("?open={}&line={line}", encoded(&path))
    })
}

/// The file a folder of the checkout is read from: its README, else its first file by name.
fn first_to_read(root: &Path, folder: &str) -> Option<String> {
    let mut files: Vec<String> = std::fs::read_dir(root.join(folder))
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    files.sort();
    let readme = files
        .iter()
        .filter(|name| name.to_ascii_lowercase().starts_with("readme"))
        .min_by_key(|name| !name.to_ascii_lowercase().ends_with(".md"));
    let name = readme.or_else(|| files.first())?;
    Some(if folder.is_empty() {
        name.clone()
    } else {
        format!("{}/{name}", folder.trim_end_matches('/'))
    })
}

/// The review `link` names, opened: its id, and the query that goes to its file.
async fn open(d: &Daemon, link: &ForgeLink, say: &Say) -> anyhow::Result<(String, String)> {
    let remote = Remote {
        host: link.host.clone(),
        owner: link.owner.clone(),
        name: link.name.clone(),
    };
    let copies = Copies::default();
    let mut at = String::new();
    let (spec, in_copy) = match opening(&link.page) {
        Opening::Refused(kind) => {
            return Err(explained(
                format!("nit doesn't open a repository's {kind}"),
                Some(format!("The link is to {}'s {kind}.", link.repo())),
                "Link to its code, a file, a commit, a comparison or a pull request.",
            ))
        }
        Opening::Pull(number) => {
            let number = number.to_string();
            if let Some(clone) = reviewed_in(link) {
                (
                    resolve(&clone, Some(&number), None, None, say).await?,
                    false,
                )
            } else {
                may_copy(link)?;
                let clone = copies.copy(&remote, say).await?;
                (resolve(&clone, Some(&number), None, None, say).await?, true)
            }
        }
        Opening::Show(want) => {
            may_copy(link)?;
            let shown = copies.show(&remote, &want, say).await?;
            at = landing(&link.page, &shown.root, shown.path.as_deref());
            (Spec::of(shown.root, shown.clone, shown.base), true)
        }
    };
    if in_copy {
        copies.prefetch(&spec.root, &remote, &spec.base).await;
    }
    let open = d.open(spec).await?;
    Ok((open.spec.id, at))
}

/// The clone you last reviewed `link`'s repository in.
fn reviewed_in(link: &ForgeLink) -> Option<PathBuf> {
    let repo = link.repo();
    specs()
        .into_iter()
        .find(|s| reviews(s, &link.host, &repo) && !nit_repo::copies::holds(&s.clone))
        .map(|s| s.clone)
}

/// Whether nit may copy from `link`'s host: one of [`FORGES`], or a host of a repository you have
/// reviewed here. A link can come from any page you visit, and nit doesn't fetch from a host just
/// because a page named it.
fn may_copy(link: &ForgeLink) -> anyhow::Result<()> {
    let host = link.host.as_str();
    let known = FORGES.contains(&host) || specs().iter().any(|s| s.host.as_deref() == Some(host));
    if known {
        return Ok(());
    }
    Err(explained(
        format!("nit doesn't copy repositories from {host} yet"),
        Some(format!(
            "A link opens repositories on {} and on the hosts of repositories you have reviewed here.",
            FORGES.join(", ")
        )),
        format!("Clone {} and run nit in it once: its links open after that.", link.repo()),
    ))
}

/// Removes the copies no link has used in a while, and forgets the reviews that were in them.
pub(super) fn tidy() {
    let gone = Copies::default().forget_unused();
    if gone.is_empty() {
        return;
    }
    spec::forget_in(&gone);
    term::log(
        &format!(
            "Removed {} copies of repositories no link opened in a while",
            gone.len()
        ),
        &[],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_link_opens_what_its_page_shows() {
        let tree = Page::Tree("main/src".into());
        let blob = Page::Blob {
            at: "main/src/b.ts".into(),
            line: Some(3),
        };
        assert_eq!(opening(&Page::Repo), Opening::Show(Want::Repo));
        assert_eq!(opening(&tree), Opening::Show(Want::At("main/src")));
        assert_eq!(opening(&blob), Opening::Show(Want::At("main/src/b.ts")));
        assert_eq!(
            opening(&Page::Commit("abc1".into())),
            Opening::Show(Want::Commit("abc1"))
        );
        assert_eq!(
            opening(&Page::Compare("main...fix".into())),
            Opening::Show(Want::Compare("main...fix"))
        );
        assert_eq!(opening(&Page::Pull(7)), Opening::Pull(7));
        assert_eq!(
            opening(&Page::Other("issues".into())),
            Opening::Refused("issues")
        );
    }

    #[test]
    fn a_repository_or_a_folder_opens_its_code_never_an_empty_review() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        std::fs::create_dir_all(src.join("deep")).unwrap();
        for file in [
            "README.md",
            "Cargo.toml",
            ".env",
            "src/b.ts",
            "src/a.ts",
            "src/deep/readme.txt",
        ] {
            std::fs::write(root.path().join(file), "").unwrap();
        }
        let at = |page: &Page, path: Option<&str>| landing(page, root.path(), path);
        assert_eq!(at(&Page::Repo, None), "?open=README.md&line=1");
        assert_eq!(
            at(&Page::Tree("main/src".into()), Some("src")),
            "?open=src/a.ts&line=1"
        );
        assert_eq!(
            at(&Page::Tree("main/src/deep".into()), Some("src/deep")),
            "?open=src/deep/readme.txt&line=1"
        );
        let blob = Page::Blob {
            at: "main/src/b.ts".into(),
            line: Some(3),
        };
        assert_eq!(at(&blob, Some("src/b.ts")), "?open=src/b.ts&line=3");
        // A change opens at its start.
        assert_eq!(at(&Page::Commit("abc1".into()), None), "");
        assert_eq!(at(&Page::Compare("main...fix".into()), None), "");
        assert_eq!(at(&Page::Pull(7), None), "");
    }
}
