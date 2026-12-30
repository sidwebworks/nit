//! The page's TypeScript for types the server sends, written from the Rust types by a test of the
//! crate that has them (`types/wire.rs` here, `github/page.rs` in nit-repo). The test fails when
//! the file in the tree was out of date: CI then catches a Rust change the page wasn't given.

use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use ts_rs::{Config, TypeVisitor, TS};

/// The types added, and every type they name, each declared once: here, or in another written
/// file it is imported from.
pub struct Declarations {
    cfg: Config,
    seen: HashSet<TypeId>,
    /// By name: ts-rs visits what a type names in no fixed order, so the order found would change
    /// from one build to the next.
    out: BTreeMap<String, String>,
    /// The name of each type declared here, for another file to import.
    declared: HashMap<TypeId, String>,
    /// The types another file declares: the file and the name each is imported by.
    elsewhere: HashMap<TypeId, (String, String)>,
    /// What is imported, by file.
    imports: BTreeMap<String, BTreeSet<String>>,
}

impl Default for Declarations {
    fn default() -> Self {
        Self {
            cfg: Config::new().with_large_int("number"),
            seen: HashSet::new(),
            out: BTreeMap::new(),
            declared: HashMap::new(),
            elsewhere: HashMap::new(),
            imports: BTreeMap::new(),
        }
    }
}

impl Declarations {
    /// The types `other` declares, or imports itself, are imported from `file` (`"./repo"`)
    /// instead of declared here. Called before the types that name them are added.
    pub fn importing(&mut self, file: &str, other: &Self) -> &mut Self {
        self.elsewhere.extend(other.elsewhere.clone());
        let theirs = other.declared.iter();
        self.elsewhere
            .extend(theirs.map(|(id, name)| (*id, (file.to_owned(), name.clone()))));
        self
    }

    /// `T`, and what it names that isn't declared yet.
    pub fn add<T: TS + 'static + ?Sized>(&mut self) -> &mut Self {
        self.visit::<T>();
        T::visit_generics(self);
        self
    }

    /// How a type is named where it is used: `Array<Symbol>` for `Vec<Symbol>`. Its declaration
    /// is added with [`Declarations::add`].
    #[must_use]
    pub fn name_of<T: TS + ?Sized>(&self) -> String {
        T::name(&self.cfg)
    }

    /// A declaration written by hand, `text` whole, under `name`: what ts-rs can't derive, such as
    /// a map from names to types.
    pub fn raw(&mut self, name: &str, text: String) -> &mut Self {
        self.out.insert(name.to_owned(), text);
        self
    }

    /// The import of each type declared in another file, a line to a file.
    #[must_use]
    pub fn imports(&self) -> String {
        let line = |(file, names): (&String, &BTreeSet<String>)| {
            let names = names.iter().cloned().collect::<Vec<_>>().join(", ");
            format!("import type {{ {names} }} from \"{file}\";\n")
        };
        self.imports.iter().map(line).collect()
    }

    /// Every declaration, by name.
    #[must_use]
    pub fn written(&self) -> String {
        self.out.values().cloned().collect::<Vec<_>>().join("\n")
    }
}

impl TypeVisitor for Declarations {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        let id = TypeId::of::<T>();
        if !self.seen.insert(id) {
            return;
        }
        if let Some((file, name)) = self.elsewhere.get(&id) {
            let names = self.imports.entry(file.clone()).or_default();
            names.insert(name.clone());
            return;
        }
        // Only a derived type is declared. `Vec<T>` or `Option<T>` names `T`, which the type that
        // has it visits too (`visit_generics`); its dependencies would be `T`'s own, which another
        // file may declare: they are not named here.
        if T::output_path().is_none() {
            return;
        }
        let docs = T::docs().unwrap_or_default();
        let declared = format!("{docs}export {}\n", laid_out(&T::decl(&self.cfg)));
        let name = T::ident(&self.cfg);
        self.declared.insert(id, name.clone());
        self.out.insert(name, declared);
        T::visit_dependencies(self);
    }
}

/// Writes `now` to `file` (from the repository's top) when it differs.
///
/// # Panics
/// When it differed: the test that called it fails, so the new file is looked over first.
pub fn write_or_fail(file: &str, now: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(file);
    let before = std::fs::read_to_string(&path).unwrap_or_default();
    if before == now {
        return;
    }
    let written = match std::fs::write(&path, now) {
        Ok(()) => "and is written now: look it over and run the test again".to_owned(),
        Err(e) => format!("and couldn't be written: {e}"),
    };
    assert!(before == now, "{file} was out of date, {written}");
}

/// A declaration as a person would write it: ts-rs writes it all on one line. An object type
/// has one field to a line, and a union with an object in it one member to a line.
fn laid_out(decl: &str) -> String {
    let Some((head, body)) = decl.split_once(" = ") else {
        return decl.to_owned();
    };
    let body = body.strip_suffix(';').unwrap_or(body).trim();
    let members = split_top(body, b'|');
    if members.len() == 1 || !members.iter().any(|m| m.trim().starts_with('{')) {
        return format!("{head} = {};", object(body, ""));
    }
    let mut out = format!("{head} =");
    for member in members {
        out.push_str("\n  | ");
        out.push_str(&object(member.trim(), "  "));
    }
    out.push(';');
    out
}

/// An object type one field to a line, its lines indented by `indent`; any other type as it is.
fn object(ty: &str, indent: &str) -> String {
    let Some(body) = ty.strip_prefix('{').and_then(|b| b.strip_suffix('}')) else {
        return ty.to_owned();
    };
    let fields: Vec<&str> = split_top(body, b',')
        .into_iter()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    if let [field] = fields[..] {
        if !field.contains('\n') {
            return format!("{{ {field} }}");
        }
    }
    let mut out = String::from("{\n");
    for field in fields {
        for line in field.lines() {
            out.push_str(indent);
            out.push_str("  ");
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out.pop();
        out.push_str(";\n");
    }
    out.push_str(indent);
    out.push('}');
    out
}

/// `text` split at each `sep` outside a comment and outside a type's own brackets.
fn split_top(text: &str, sep: u8) -> Vec<&str> {
    let (mut parts, mut start, mut depth, mut comment) = (Vec::new(), 0, 0_i32, false);
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'/' if !comment && bytes.get(i + 1) == Some(&b'*') => comment = true,
            b'/' if comment && i > 0 && bytes[i - 1] == b'*' => comment = false,
            _ if comment => {}
            b'{' | b'[' | b'(' | b'<' => depth += 1,
            b'}' | b']' | b')' | b'>' => depth -= 1,
            _ if b == sep && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
#[allow(dead_code, reason = "only the TypeScript of these types is read")]
mod tests {
    use super::Declarations;

    #[derive(ts_rs::TS)]
    struct Inner {
        name: String,
    }

    #[derive(ts_rs::TS)]
    struct Around {
        inner: Option<Inner>,
    }

    #[derive(ts_rs::TS)]
    struct Under {
        inner: Inner,
    }

    #[derive(ts_rs::TS)]
    struct Outer {
        around: Around,
    }

    /// A type another file declares is imported by its name, with what that file imports in
    /// turn, and declared only there.
    #[test]
    fn a_type_declared_in_another_file_is_imported_from_it() {
        let mut inner = Declarations::default();
        inner.add::<Inner>();
        let mut around = Declarations::default();
        around.importing("./inner", &inner).add::<Around>();
        assert_eq!(
            around.imports(),
            "import type { Inner } from \"./inner\";\n"
        );
        assert!(!around.written().contains("type Inner"));
        assert!(around.written().contains("inner: Inner | null"));
        let mut outer = Declarations::default();
        outer.importing("./around", &around).add::<Outer>();
        assert_eq!(
            outer.imports(),
            "import type { Around } from \"./around\";\n"
        );
        let mut both = Declarations::default();
        both.importing("./around", &around).add::<Under>();
        assert_eq!(both.imports(), "import type { Inner } from \"./inner\";\n");
        assert!(both.written().contains("type Under"));
    }
}
