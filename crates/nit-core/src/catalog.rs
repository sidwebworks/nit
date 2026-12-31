//! Every language nit reads, beyond those a language server nit knows serves: what Settings →
//! Languages lists for them, and what nit does with a file without a server.

use crate::{diff_syntax, Lang};

/// A language nit reads that no server nit knows serves: SQL, Shell and CSS with nit's own
/// reading, the rest for their syntax diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unserved {
    pub id: &'static str,
    pub name: &'static str,
    /// Its extensions, each with the language id a server is told it is in.
    pub extensions: &'static [(&'static str, &'static str)],
}

/// The languages nit reads with no server it knows: each extension one [`reads`] says yes to.
pub const UNSERVED: &[Unserved] = &[
    lang("css", "CSS", &[("css", "css"), ("scss", "scss")]),
    lang("dart", "Dart", &[("dart", "dart")]),
    lang("elixir", "Elixir", &[("ex", "elixir"), ("exs", "elixir")]),
    lang("haskell", "Haskell", &[("hs", "haskell")]),
    lang(
        "hcl",
        "HCL, Terraform",
        &[
            ("hcl", "hcl"),
            ("tf", "terraform"),
            ("tfvars", "terraform-vars"),
        ],
    ),
    lang("html", "HTML", &[("html", "html"), ("htm", "html")]),
    lang("json", "JSON", &[("json", "json")]),
    lang("kotlin", "Kotlin", &[("kt", "kotlin"), ("kts", "kotlin")]),
    lang("lua", "Lua", &[("lua", "lua")]),
    lang(
        "markdown",
        "Markdown",
        &[("md", "markdown"), ("markdown", "markdown")],
    ),
    lang("nix", "Nix", &[("nix", "nix")]),
    lang(
        "scala",
        "Scala",
        &[("scala", "scala"), ("sc", "scala"), ("sbt", "scala")],
    ),
    lang(
        "shell",
        "Shell",
        &[
            ("sh", "shellscript"),
            ("bash", "shellscript"),
            ("zsh", "shellscript"),
        ],
    ),
    lang("solidity", "Solidity", &[("sol", "solidity")]),
    lang(
        "sql",
        "SQL",
        &[("sql", "sql"), ("psql", "sql"), ("pgsql", "sql")],
    ),
    lang("swift", "Swift", &[("swift", "swift")]),
    lang("yaml", "YAML", &[("yaml", "yaml"), ("yml", "yaml")]),
];

const fn lang(
    id: &'static str,
    name: &'static str,
    extensions: &'static [(&'static str, &'static str)],
) -> Unserved {
    Unserved {
        id,
        name,
        extensions,
    }
}

/// What nit does with a file of extension `ext` (no dot) on its own, without a server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reads {
    /// Its outline, definitions, imports and references, from nit's own queries.
    pub definitions: bool,
    /// A diff by its syntax, beside the line diff.
    pub syntax_diff: bool,
}

/// What nit does with a file of extension `ext` on its own.
#[must_use]
pub fn reads(ext: &str) -> Reads {
    let path = format!("x.{ext}");
    Reads {
        definitions: Lang::from_path(&path).is_some(),
        syntax_diff: diff_syntax(&path).is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_extension_listed_is_one_nit_reads() {
        for language in UNSERVED {
            for (ext, _) in language.extensions {
                assert_ne!(reads(ext), Reads::default(), "{} .{ext}", language.id);
            }
        }
        assert!(reads("sql").definitions && reads("sql").syntax_diff);
        assert!(!reads("yaml").definitions && reads("yaml").syntax_diff);
        assert_eq!(reads("cobol"), Reads::default());
    }
}
