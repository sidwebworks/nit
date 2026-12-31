//! nit's code engine. Every call takes source text, parses it, extracts plain data and drops
//! the tree: nothing here is cached and no syntax node leaves this crate.

mod aliases;
mod catalog;
mod cols;
mod diff_lang;
mod entries;
mod facts;
mod finder;
mod identifiers;
mod imports;
mod lang;
mod locals;
mod merge;
mod moves;
mod structural;
mod symbols;
mod syntax;
mod tokens;
mod treediff;
mod wand;

pub use catalog::{reads, Reads, Unserved, UNSERVED};
pub use diff_lang::{diff_language, diff_syntax, DiffLang, DiffSyntax};
pub use entries::{merge_entries, Entries, Format};
pub use facts::{clear as clear_facts, keep as keep_facts, Kept as KeptFacts, Written};
pub use finder::{
    is_member, stamp, Definition, FileHit, Finder, GrepOptions, Match, Page, Reference, References,
    Words,
};
pub use identifiers::FIELDS as IDENTIFIER_FIELDS;
pub use imports::{DefaultExport, Import, ModuleShape, Reexport};
pub use lang::{Lang, Spec};
pub use locals::local_definition;
pub use merge::{merge3, syntax_error, Chunk};
pub use moves::{moves, Change, Move};
pub use structural::{Shaped, StructuralMatch};
pub use symbols::{nested, Symbol};
pub use tokens::{noise, token_diff, Noise, TokenDiff};
pub use wand::{propose, Proposal};

/// Why the engine could not answer.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("nit has no grammar for {0:?}")]
    UnsupportedLanguage(String),
    #[error("the {lang:?} grammar does not fit this tree-sitter runtime: {source}")]
    Language {
        lang: Lang,
        source: tree_sitter::LanguageError,
    },
    #[error("a {lang:?} query does not compile: {source}")]
    Query {
        lang: Lang,
        source: tree_sitter::QueryError,
    },
    #[error("the {lang} grammar does not fit this tree-sitter runtime: {source}")]
    DiffLanguage {
        lang: String,
        source: tree_sitter::LanguageError,
    },
    #[error("tree-sitter gave up parsing")]
    Parse,
    #[error("the file index failed: {0}")]
    Index(#[from] fff_search::Error),
    #[error("the file index is closed")]
    Closed,
    #[error("not a pattern nit can search for: {0}")]
    Pattern(String),
}

/// What one parse of a file tells nit.
#[derive(Debug)]
pub struct Analysis {
    /// Definitions, for navigation. Ordered by position, outer before inner.
    pub definitions: Vec<Symbol>,
    /// What a reader scans the file by, where the language has its own outline query;
    /// `None` means the definitions are the outline.
    pub outline: Option<Vec<Symbol>>,
    /// Imports and exports, for JavaScript and TypeScript.
    pub shape: Option<ModuleShape>,
    /// Names imported under another name, (local, original), outside JavaScript and TypeScript
    /// (whose imports are in `shape`).
    pub aliases: Vec<(String, String)>,
}

/// Definitions, outline and module shape from a single parse.
///
/// # Errors
/// When the grammar or its queries fail to load, or the parse is abandoned.
pub fn analyze(source: &str, lang: Lang) -> Result<Analysis, EngineError> {
    let grammar = lang::grammar(lang)?;
    let tree = lang::parse(grammar, source)?;
    let root = tree.root_node();
    let exported = grammar
        .exports
        .as_ref()
        .map(|exports| symbols::Exported::read(exports, lang, root, source));
    // The flag goes on what the reader scans the file by: the outline, or the definitions where
    // the language has no outline of its own.
    let (for_outline, for_definitions) = if grammar.outline.is_some() {
        (exported.as_ref(), None)
    } else {
        (None, exported.as_ref())
    };
    Ok(Analysis {
        definitions: symbols::definitions(
            &grammar.definitions,
            lang,
            root,
            source,
            for_definitions,
        ),
        outline: grammar
            .outline
            .as_ref()
            .map(|tags| symbols::collect(tags, root, source, for_outline)),
        shape: lang
            .is_js_like()
            .then(|| imports::module_shape(root, source)),
        aliases: aliases::aliases(root, lang, source),
    })
}

/// Every identifier in the file as a flat table in document order, [`IDENTIFIER_FIELDS`]
/// numbers each: row (0-based), column and length (UTF-16 units), and for the property of
/// `ns.name` one more than the row of `ns` in this table (0 otherwise). Lookups by position
/// are then a binary search on the caller's side, with no further parse.
///
/// # Errors
/// When the grammar or its queries fail to load, or the parse is abandoned.
pub fn identifiers(source: &str, lang: Lang) -> Result<Vec<u32>, EngineError> {
    let grammar = lang::grammar(lang)?;
    let tree = lang::parse(grammar, source)?;
    Ok(identifiers::index(tree.root_node(), source))
}
