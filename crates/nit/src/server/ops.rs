//! The page's typed requests about a review, asked over `/api/v1/events` (`plans/http-api-v1.md`):
//! each has a name, a typed input and a typed output, and none has an HTTP route. The list at the
//! bottom is the only place one is named: it registers it and writes its TypeScript (`Ops` in
//! `web/shared/server/nit.ts`).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::api::{fail, internal, ApiError};
use super::state::Shared;
use nit_app::progress::Say;

/// An answer on its way.
pub type Answer = Pin<Box<dyn Future<Output = Result<Value, ApiError>> + Send>>;

/// Who hears the steps of a request that reports them.
pub type Steps = Arc<Say>;

type Run = Box<dyn Fn(Shared, Value, Steps) -> Answer + Send + Sync>;

/// One request the page can make.
pub struct Op {
    pub name: &'static str,
    run: Run,
}

impl Op {
    /// `handler` answers `name`, taking `I` and answering `O`.
    pub fn new<I, O, F, Fut>(name: &'static str, handler: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize,
        F: Fn(Shared, I) -> Fut + Send + Sync + Copy + 'static,
        Fut: Future<Output = Result<O, ApiError>> + Send + 'static,
    {
        Self::with_steps(name, move |s, input: I, _: Steps| handler(s, input))
    }

    /// The same, for work that says its steps as it goes (`progress` frames).
    pub fn with_steps<I, O, F, Fut>(name: &'static str, handler: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize,
        F: Fn(Shared, I, Steps) -> Fut + Send + Sync + Copy + 'static,
        Fut: Future<Output = Result<O, ApiError>> + Send + 'static,
    {
        let run: Run = Box::new(move |s, input, steps| {
            Box::pin(async move {
                let input = decode::<I>(input)?;
                let output = handler(s, input, steps).await?;
                serde_json::to_value(output).map_err(internal)
            })
        });
        Self { name, run }
    }

    /// Answers `input` for the review `s`, telling `steps` of each step when it reports them.
    pub fn run(&self, s: Shared, input: Value, steps: Steps) -> Answer {
        (self.run)(s, input, steps)
    }
}

fn decode<I: DeserializeOwned>(input: Value) -> Result<I, ApiError> {
    // A request with no input may send none.
    let input = if input.is_null() {
        Value::Object(serde_json::Map::new())
    } else {
        input
    };
    serde_json::from_value(input).map_err(|e| fail(400, format!("invalid input: {e}")))
}

/// Every request a review answers, by name.
pub struct Ops(HashMap<&'static str, Op>);

impl Ops {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Op> {
        self.0.get(name)
    }

    #[cfg(test)]
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.keys().copied()
    }
}

/// The requests about a review.
pub static REVIEW: LazyLock<Ops> =
    LazyLock::new(|| Ops(all().into_iter().map(|op| (op.name, op)).collect()));

/// A request that takes nothing.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NoInput {}

/// A file of the review, by its path in the checkout.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PathInput {
    pub path: String,
}

/// A file's two sides: `path` in the working tree, `prev` at the base (`path` when not given).
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SidesInput {
    pub path: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub prev: Option<String>,
}

impl SidesInput {
    /// Both sides, when both are files inside the checkout.
    ///
    /// # Errors
    /// 400 when either isn't.
    pub fn sides<'a>(&'a self, s: &super::state::AppState) -> Result<(&'a str, &'a str), ApiError> {
        let prev = self
            .prev
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or(&self.path);
        if s.valid_path(&self.path) && s.valid_path(prev) {
            Ok((&self.path, prev))
        } else {
            Err(fail(400, "invalid path"))
        }
    }
}

impl PathInput {
    /// The path, when it is a file inside the checkout.
    ///
    /// # Errors
    /// 400 when it isn't.
    pub fn path<'a>(&'a self, s: &super::state::AppState) -> Result<&'a str, ApiError> {
        if s.valid_path(&self.path) {
            Ok(&self.path)
        } else {
            Err(fail(400, "invalid path"))
        }
    }
}

/// Registers each request, and writes the TypeScript of what it takes and answers.
/// `name => handler, Input => Output;` for a request, with `, steps` for one that reports them.
macro_rules! ops {
    ($( $name:literal => $handler:path, $input:ty => $output:ty $(, $steps:ident)? ;)*) => {
        fn all() -> Vec<Op> {
            vec![$( ops!(@op $name, $handler, $input, $output $(, $steps)?) ),*]
        }

        /// `Ops`, each request's input and output by its name, and the types they name.
        #[cfg(test)]
        pub(crate) fn declare(types: &mut nit_app::typescript::Declarations) {
            let mut map = String::from(
                "/** What each request over `/api/v1/events` takes and answers, by its name. */\nexport type Ops = {\n",
            );
            $(
                types.add::<$input>().add::<$output>();
                map.push_str(&format!(
                    "  \"{}\": {{ input: {}; output: {} }};\n",
                    $name,
                    types.name_of::<$input>(),
                    types.name_of::<$output>(),
                ));
            )*
            map.push_str("};\n");
            types.raw("Ops", map);
        }
    };
    (@op $name:literal, $handler:path, $input:ty, $output:ty, steps) => {
        Op::with_steps::<$input, $output, _, _>($name, $handler)
    };
    (@op $name:literal, $handler:path, $input:ty, $output:ty) => {
        Op::new::<$input, $output, _, _>($name, $handler)
    };
}

/// `languageServer.check`: it reads config.toml only, so the review isn't needed.
async fn check_server(
    _s: Shared,
    input: super::languages::Checked,
) -> Result<super::languages::ServerCheck, ApiError> {
    Ok(super::languages::check(&input))
}

use super::code::{
    ColumnInput, CommitInfo, Commits, DefinitionInput, Definitions, FindInput, Hover, Identifier,
    LineInput, MergeCheck, OutsideInput, OutsideSource, PackageInput, References, ReferencesInput,
    SearchInput, ServerPlaces, ShaInput, SymbolsInput,
};
use super::conflicts::{CheckInput, ConflictFile};
use super::languages::{Checked, ServerCheck};
use super::people::{FileOwners, FilePeople};
use super::plugins::{CheckAnswer, ChecksInput};
use super::review::{LoadInput, PartsInput};
use super::search::{Removed, RemovedInput};
use super::sides::FileSizes;
use nit_app::types::{FileContents, ReviewData};
use nit_code::rating::Rating;
use nit_repo::git::{Blame, CommitSize};
use nit_repo::lockfile::Changes;
use nit_repo::people::{LineAuthors, Suggestions};
use nit_repo::proposals::Checks;
use nit_repo::resolve::Staged;

ops! {
    "review.load" => super::review::load, LoadInput => ReviewData, steps;
    "review.parts" => super::review::parts, PartsInput => Vec<Option<String>>;
    "file.read" => super::sides::file, SidesInput => FileContents;
    "file.sizes" => super::sides::sizes, SidesInput => FileSizes;
    "file.lockfile" => super::sides::lockfile, SidesInput => Option<Changes>;
    "file.viewedText" => super::review::viewed_text, PathInput => super::review::ViewedText;
    "file.symbols" => super::code::symbols, SymbolsInput => Value;
    "file.tokenDiff" => super::code::token_diff, PathInput => Value;
    "file.blame" => super::code::blame, PathInput => Blame;
    "file.owners" => super::people::owners, PathInput => FileOwners;
    "file.people" => super::people::file_people, PathInput => FilePeople;
    "file.lineAuthors" => super::people::line_authors, PathInput => LineAuthors;
    "files.all" => super::code::all_files, NoInput => Vec<String>;
    "files.find" => super::code::files, FindInput => Vec<String>;
    "commits.list" => super::code::commits, NoInput => Commits;
    "commits.sizes" => super::code::commit_sizes, NoInput => HashMap<String, CommitSize>;
    "commit.get" => super::code::commit, ShaInput => CommitInfo;
    "commit.patch" => super::code::commit_patch, ShaInput => String;
    "people.suggested" => super::people::suggested, NoInput => Arc<Suggestions>;
    "search.text" => super::code::search, SearchInput => Value;
    "search.removed" => super::search::search_removed, RemovedInput => Vec<Removed>;
    "change.impact" => super::code::impact, NoInput => Value;
    "change.rating" => super::rating::rating, NoInput => Rating;
    "change.introduced" => super::intel::change_introduced, NoInput => super::intel::Introduced;
    "change.merge" => super::code::merge, NoInput => MergeCheck;
    "conflict.staged" => super::conflicts::staged, PathInput => Staged;
    "conflict.file" => super::conflicts::file, PathInput => ConflictFile;
    "conflict.check" => super::conflicts::check, CheckInput => Checks;
    "code.identifiers" => super::code::identifiers, LineInput => Vec<Identifier>;
    "code.definition" => super::code::definition, DefinitionInput => Definitions;
    "code.typeDefinition" => super::code::type_definition, ColumnInput => ServerPlaces;
    "code.implementations" => super::code::implementations, ColumnInput => ServerPlaces;
    "code.callers" => super::code::callers, ColumnInput => ServerPlaces;
    "code.hover" => super::code::hover, ColumnInput => Hover;
    "code.references" => super::code::references, ReferencesInput => References;
    "code.outside" => super::code::outside, OutsideInput => OutsideSource;
    "package.info" => super::code::package, PackageInput => Value;
    "checks.run" => super::plugins::run_checks, ChecksInput => CheckAnswer;
    "languageServer.check" => check_server, Checked => ServerCheck;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_has_one_name() {
        assert_eq!(REVIEW.names().count(), all().len(), "a name is used twice");
        for name in REVIEW.names() {
            assert!(
                name.split('.').count() == 2 && !name.contains('-') && !name.contains('_'),
                "{name}: `area.request`, in camelCase"
            );
        }
    }

    /// The requests `plans/http-api-v1.md` lists under "Requests over the WebSocket", and no
    /// other.
    #[test]
    fn every_request_in_the_contract_is_registered() {
        let mut contract = vec![
            "review.load",
            "review.parts",
            "file.read",
            "file.sizes",
            "file.lockfile",
            "file.viewedText",
            "file.symbols",
            "file.tokenDiff",
            "file.blame",
            "file.owners",
            "file.people",
            "file.lineAuthors",
            "files.all",
            "files.find",
            "commits.list",
            "commits.sizes",
            "commit.get",
            "commit.patch",
            "people.suggested",
            "search.text",
            "search.removed",
            "change.impact",
            "change.rating",
            "change.introduced",
            "change.merge",
            "conflict.staged",
            "conflict.file",
            "conflict.check",
            "code.identifiers",
            "code.definition",
            "code.typeDefinition",
            "code.implementations",
            "code.callers",
            "code.hover",
            "code.references",
            "code.outside",
            "package.info",
            "checks.run",
            "languageServer.check",
        ];
        let mut registered: Vec<&str> = REVIEW.names().collect();
        contract.sort_unstable();
        registered.sort_unstable();
        assert_eq!(registered, contract);
    }

    /// Each request's input and output are written for the page, by their names.
    #[test]
    fn every_request_has_its_typescript() {
        let mut types = nit_app::typescript::Declarations::default();
        declare(&mut types);
        let written = types.written();
        for line in [
            "\"code.hover\": { input: ColumnInput; output: Hover };",
            "\"file.lockfile\": { input: SidesInput; output: LockfileChanges | null };",
            "\"people.suggested\": { input: NoInput; output: Suggestions };",
            "\"file.symbols\": { input: SymbolsInput; output: JsonValue };",
        ] {
            assert!(written.contains(line), "{line} in:\n{written}");
        }
        assert!(written.contains("export type ColumnInput"), "{written}");
        assert!(written.contains("export type JsonValue"), "{written}");
    }

    /// The inputs read as the page sends them: numbers and booleans as JSON's, a side by its
    /// name, and what is optional left out.
    #[test]
    fn inputs_read_as_the_page_sends_them() {
        use serde_json::json;
        let at = decode::<super::super::code::ColumnInput>(
            json!({"path": "a.ts", "side": "deletions", "line": 3, "col": 4}),
        )
        .unwrap();
        assert_eq!(
            (at.at.path.as_str(), at.at.side, at.at.line, at.col),
            ("a.ts", nit_app::types::Side::Deletions, 3, 4)
        );
        let named = decode::<super::super::code::DefinitionInput>(
            json!({"path": "a.ts", "side": "additions", "line": 1, "name": "act"}),
        )
        .unwrap();
        assert_eq!((named.name.as_deref(), named.col), (Some("act"), None));
        let symbols =
            decode::<super::super::code::SymbolsInput>(json!({"path": "a.ts", "old": false}))
                .unwrap();
        assert_eq!((symbols.sides.prev, symbols.old), (None, Some(false)));
        let search = decode::<super::super::code::SearchInput>(json!({"q": "x"})).unwrap();
        assert_eq!(
            (search.regex, search.case, search.after),
            (None, None, None)
        );
        assert!(decode::<super::super::plugins::ChecksInput>(Value::Null)
            .unwrap()
            .paths
            .is_none());
        let refused = decode::<super::super::code::ColumnInput>(
            json!({"path": "a.ts", "side": "left", "line": 3, "col": 4}),
        )
        .unwrap_err();
        assert_eq!(refused.status, 400);
    }

    #[test]
    fn an_input_that_is_not_the_requests_is_refused() {
        let refused = decode::<PathInput>(serde_json::json!({"nope": 1})).unwrap_err();
        assert_eq!(refused.status, 400);
        assert!(decode::<NoInput>(Value::Null).is_ok());
    }
}
