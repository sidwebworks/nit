//! What repo-wide questions need to know about a file, kept between calls. Asking for the
//! references of several names tends to hit the same files, and a large generated one can take
//! 100 ms to parse. Only plain data is kept (never a tree), keyed by the file's modification
//! time and size, and the total is bounded. Behind that, a [`Kept`] store keeps the facts
//! between runs by the file's content, so a file is parsed once however many branches,
//! worktrees and restarts read it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::SystemTime;

use tree_sitter::Node;

use crate::cols::to_u32;
use crate::locals::Locals;
use crate::{identifiers, lang, symbols, Lang, Symbol};

/// Bytes of facts kept, at most. A typical file's are a few kilobytes.
const BUDGET: usize = 8 * 1024 * 1024;
/// Files at least this large are parsed from a read-only mapping instead of a heap copy.
const MMAP_FROM: u64 = 256 * 1024;

/// How a name is written where it stands: what syntax alone says about what it can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// On its own.
    Bare,
    /// A local of the function around it: its declaration, or a use after it.
    Local,
    /// A field or property where it is declared or set (`name: 1`, `name={…}`).
    Key,
    /// After `.` or `->` on a value: a local, `self`, or what an expression gives.
    Field,
    /// After `.` on a plain name that is no local: a module, a namespace, a type.
    Member,
    /// After `::`.
    Path,
}

/// The bit of an identifier's third number that says a call follows the name, and where how
/// it is written starts. A name is far shorter than the bits below.
const CALLED: u32 = 1 << 31;
const WRITTEN: u32 = 28;
const LENGTH: u32 = (1 << WRITTEN) - 1;

impl Written {
    /// `siblings`: the two before `node`, the nearest first.
    fn of<'s>(
        node: Node,
        parents: &[Node],
        siblings: [Option<Node>; 2],
        locals: &mut Locals<'s>,
        source: &'s str,
    ) -> Self {
        let [before, of] = siblings;
        // PHP joins text with a `.` between two expressions.
        let joins = parents
            .last()
            .is_some_and(|p| p.kind() == "binary_expression");
        let dotted = match before.map(|p| p.kind()) {
            Some("::") => return Self::Path,
            Some("->" | "?->" | "?." | "&." | "optional_chain") => true,
            Some(".") => !joins,
            _ => false,
        };
        if dotted {
            let named = of.is_some_and(|of| {
                of.kind() == "identifier" && !locals.names_local(of, parents, source)
            });
            return if named { Self::Member } else { Self::Field };
        }
        if matches!(node.kind(), "field_identifier" | "property_identifier") {
            Self::Key
        } else if locals.names_local(node, parents, source) {
            Self::Local
        } else {
            Self::Bare
        }
    }

    const fn from_bits(bits: u32) -> Self {
        match bits {
            1 => Self::Local,
            2 => Self::Key,
            3 => Self::Field,
            4 => Self::Member,
            5 => Self::Path,
            _ => Self::Bare,
        }
    }
}

pub(crate) struct Facts {
    /// Every identifier in document order, three numbers each: row, byte column, and the byte
    /// length with how the name is written above it.
    identifiers: Vec<u32>,
    pub(crate) definitions: Vec<Symbol>,
}

impl Facts {
    /// How the identifier of `len` bytes at this row and byte column is written and whether a
    /// call follows it; `None` when no such identifier starts there.
    pub(crate) fn identifier(&self, row: u32, col: u32, len: usize) -> Option<(Written, bool)> {
        // Rows are sorted by (row, column): find the first at or past this position.
        let count = self.identifiers.len() / 3;
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.identifiers.get(mid * 3..mid * 3 + 2) {
                Some(&[r, c]) if (r, c) < (row, col) => lo = mid + 1,
                _ => hi = mid,
            }
        }
        match self.identifiers.get(lo * 3..lo * 3 + 3) {
            Some(&[r, c, l]) if (r, c) == (row, col) && (l & LENGTH) as usize == len => Some((
                Written::from_bits((l & !CALLED) >> WRITTEN),
                l & CALLED != 0,
            )),
            _ => None,
        }
    }

    fn size(&self) -> usize {
        let symbols: usize = self
            .definitions
            .iter()
            .map(|s| size_of::<Symbol>() + s.name.len())
            .sum();
        self.identifiers.len() * size_of::<u32>() + symbols
    }
}

/// Facts kept between runs, by a file's text and language. What comes back from `get` is what
/// `put` was given for the same text, or nothing.
pub trait Kept: Send + Sync {
    fn get(&self, source: &[u8], lang: &str) -> Option<Vec<u8>>;
    fn put(&self, source: &[u8], lang: &str, facts: &[u8]);
}

static KEPT: OnceLock<Box<dyn Kept>> = OnceLock::new();

/// Keeps facts in `store` from now on. The first store given stays.
pub fn keep(store: Box<dyn Kept>) {
    let _ = KEPT.set(store);
}

impl Facts {
    /// The facts as bytes: numbers little-endian, text with its length first.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.size() + 16);
        let number = |out: &mut Vec<u8>, n: u32| out.extend(n.to_le_bytes());
        let text = |out: &mut Vec<u8>, t: &str| {
            number(out, to_u32(t.len()));
            out.extend(t.as_bytes());
        };
        number(&mut out, to_u32(self.identifiers.len()));
        for &n in &self.identifiers {
            number(&mut out, n);
        }
        number(&mut out, to_u32(self.definitions.len()));
        for s in &self.definitions {
            text(&mut out, &s.name);
            text(&mut out, s.kind);
            for n in [
                s.line,
                s.start_col,
                s.end_line,
                s.end_col,
                s.name_line,
                s.name_col,
            ] {
                number(&mut out, n);
            }
            out.push(match s.exported {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            });
        }
        out
    }

    /// `None` for bytes `encode` didn't write: the file is parsed again.
    fn decode(mut bytes: &[u8]) -> Option<Self> {
        fn number(bytes: &mut &[u8]) -> Option<u32> {
            let (head, rest) = bytes.split_first_chunk::<4>()?;
            *bytes = rest;
            Some(u32::from_le_bytes(*head))
        }
        fn text<'a>(bytes: &mut &'a [u8]) -> Option<&'a str> {
            let len = number(bytes)? as usize;
            let (head, rest) = bytes.split_at_checked(len)?;
            *bytes = rest;
            std::str::from_utf8(head).ok()
        }
        let count = number(&mut bytes)? as usize;
        let mut identifiers = Vec::with_capacity(count.min(bytes.len() / 4));
        for _ in 0..count {
            identifiers.push(number(&mut bytes)?);
        }
        let count = number(&mut bytes)? as usize;
        let mut definitions = Vec::with_capacity(count.min(bytes.len() / 32));
        for _ in 0..count {
            let name = text(&mut bytes)?.to_owned();
            let kind = crate::lang::symbol_kind(text(&mut bytes)?);
            let mut at = [0; 6];
            for n in &mut at {
                *n = number(&mut bytes)?;
            }
            let (&exported, rest) = bytes.split_first()?;
            bytes = rest;
            definitions.push(Symbol {
                name,
                kind,
                line: at[0],
                start_col: at[1],
                end_line: at[2],
                end_col: at[3],
                name_line: at[4],
                name_col: at[5],
                exported: match exported {
                    0 => None,
                    1 => Some(false),
                    2 => Some(true),
                    _ => return None,
                },
            });
        }
        bytes.is_empty().then_some(Self {
            identifiers,
            definitions,
        })
    }
}

/// A file's place and when it was last written, with its size: a file written since is
/// another key, and its old facts age out.
type Key = (PathBuf, (SystemTime, u64));

/// Facts by file, weighed by their size, least recently used out first. Concurrent asks for
/// one file parse it once.
static CACHE: LazyLock<moka::sync::Cache<Key, Arc<Facts>>> = LazyLock::new(|| {
    moka::sync::Cache::builder()
        .max_capacity(BUDGET as u64)
        .weigher(|_: &Key, facts: &Arc<Facts>| u32::try_from(facts.size()).unwrap_or(u32::MAX))
        .eviction_policy(moka::policy::EvictionPolicy::lru())
        .build()
});

/// Drops every file's facts kept in memory. The next question parses those files again; a kept
/// store on disk still answers for content already parsed.
pub fn clear() {
    CACHE.invalidate_all();
    CACHE.run_pending_tasks();
}

/// A file's text as it is on disk; undecodable bytes are replaced, as a browser would.
pub(crate) fn read_text(root: &Path, path: &str) -> Option<String> {
    let bytes = std::fs::read(root.join(path)).ok()?;
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

fn read(root: &Path, path: &str, lang: Lang) -> Option<Facts> {
    let full = root.join(path);
    #[cfg(not(target_os = "windows"))]
    if std::fs::metadata(&full).is_ok_and(|m| m.is_file() && m.len() >= MMAP_FROM) {
        if let Mapped::Done(parsed) = mapped(&full, |source| read_source(source, lang)) {
            return parsed;
        }
    }
    let source = read_text(root, path)?;
    read_source(&source, lang)
}

/// What reading a file mapped produced: `Fallback` when it couldn't be mapped or wasn't UTF-8,
/// so the caller reads it into a string as before; `Done` once `work` saw its text.
#[cfg(not(target_os = "windows"))]
enum Mapped {
    Fallback,
    Done(Option<Facts>),
}

/// Reads the file mapped, handing its text to `work`, for a file large enough that copying it
/// onto the heap would cost more than faulting its pages in.
#[cfg(not(target_os = "windows"))]
#[expect(unsafe_code)]
fn mapped(path: &Path, work: impl FnOnce(&str) -> Option<Facts>) -> Mapped {
    let Ok(file) = std::fs::File::open(path) else {
        return Mapped::Fallback;
    };
    // SAFETY: `file` stays open while the mapping is only read here, and the map is dropped
    // before returning. A source file truncated mid-read is the same risk as fff's own maps of
    // the checkpoint's files; as there, the file watcher invalidates on change.
    let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else {
        return Mapped::Fallback;
    };
    let Ok(text) = std::str::from_utf8(&map) else {
        return Mapped::Fallback;
    };
    Mapped::Done(work(text))
}

fn read_source(source: &str, lang: Lang) -> Option<Facts> {
    let kept = KEPT.get();
    let known = kept
        .and_then(|k| k.get(source.as_bytes(), lang.name()))
        .and_then(|bytes| Facts::decode(&bytes));
    if known.is_some() {
        return known;
    }
    let facts = parse(source, lang)?;
    if let Some(kept) = kept {
        kept.put(source.as_bytes(), lang.name(), &facts.encode());
    }
    Some(facts)
}

fn parse(source: &str, lang: Lang) -> Option<Facts> {
    let grammar = lang::grammar(lang).ok()?;
    let tree = lang::parse(grammar, source).ok()?;
    let mut table = Vec::new();
    let mut locals = Locals::default();
    identifiers::each(tree.root_node(), |node, _, parents, siblings| {
        let (start, name) = (node.start_position(), identifiers::name_bytes(node, source));
        let written = Written::of(node, parents, siblings, &mut locals, source) as u32;
        let after = source
            .get(node.end_byte()..)
            .unwrap_or_default()
            .trim_start();
        // Rust's `name::<T>(…)` is a call too.
        let called = after.starts_with('(') || after.starts_with("::<");
        table.extend([
            to_u32(start.row),
            to_u32(start.column + name.start - node.start_byte()),
            (to_u32(name.len()) & LENGTH) | written << WRITTEN | if called { CALLED } else { 0 },
        ]);
    });
    let definitions =
        symbols::definitions(&grammar.definitions, lang, tree.root_node(), source, None);
    Some(Facts {
        identifiers: table,
        definitions,
    })
}

/// The file's facts, parsed now or remembered from an earlier call if the file hasn't changed.
/// `None` when it can't be read or parsed.
pub(crate) fn of(root: &Path, path: &str, lang: Lang) -> Option<Arc<Facts>> {
    let full = root.join(path);
    let meta = std::fs::metadata(&full).ok()?;
    let stamp = (meta.modified().ok()?, meta.len());
    CACHE.optionally_get_with((full, stamp), || read(root, path, lang).map(Arc::new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn the_facts_kept_stay_within_their_budget() {
        // 1,500 files of 2,000 identifiers each: about 36 MB of facts for a 24 MB budget.
        let dir = tempfile::tempdir().unwrap();
        let body = (0..2000).fold(String::new(), |mut body, i| {
            let _ = write!(body, "v{i};");
            body
        });
        for n in 0..1500 {
            std::fs::write(
                dir.path().join(format!("f{n}.rs")),
                format!("fn f{n}() {{ {body} }}\n"),
            )
            .unwrap();
        }
        for n in 0..1500 {
            assert!(of(dir.path(), &format!("f{n}.rs"), Lang::Rust).is_some());
        }
        CACHE.run_pending_tasks();
        assert!(CACHE.weighted_size() <= BUDGET as u64);
        // A file read again unchanged is the one kept.
        let again = || of(dir.path(), "f1499.rs", Lang::Rust).unwrap();
        assert!(Arc::ptr_eq(&again(), &again()));
    }

    #[test]
    fn facts_come_back_from_their_bytes_and_nothing_else_does() {
        let source = "pub fn run() -> u32 {\n    helper()\n}\nfn helper() -> u32 { 1 }\n";
        let facts = parse(source, Lang::Rust).unwrap();
        assert_eq!(facts.definitions.len(), 2);
        let bytes = facts.encode();
        let back = Facts::decode(&bytes).unwrap();
        assert_eq!(back.identifiers, facts.identifiers);
        assert_eq!(
            format!("{:?}", back.definitions),
            format!("{:?}", facts.definitions)
        );
        assert!(Facts::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Facts::decode(&[bytes.as_slice(), &[0]].concat()).is_none());
    }

    /// How the `nth` `name` on a 0-based row is written, and whether it is called.
    fn written(source: &str, lang: Lang, row: usize, name: &str, nth: usize) -> (Written, bool) {
        let line = source.lines().nth(row).unwrap();
        let (col, _) = line.match_indices(name).nth(nth).unwrap();
        let facts = parse(source, lang).unwrap();
        facts
            .identifier(to_u32(row), to_u32(col), name.len())
            .unwrap_or_else(|| panic!("no {name} at {row}:{col}"))
    }

    #[test]
    fn syntax_says_how_a_name_is_written() {
        use Written::{Bare, Field, Key, Local, Member, Path};
        let rs = "struct Job { status: u32 }\nfn run(job: &Job) {\n    let status = job.status;\n    job.status();\n    Job::status(job);\n    let open = open();\n    let f = || status + open;\n}\nfn later() { status() }\n";
        let rust = |row, name, nth| written(rs, Lang::Rust, row, name, nth);
        assert_eq!(rust(0, "status", 0), (Key, false), "a field declared");
        assert_eq!(rust(2, "status", 0), (Local, false), "a local declared");
        assert_eq!(rust(2, "status", 1), (Field, false), "a field read");
        assert_eq!(rust(3, "status", 0), (Field, true), "a method called");
        assert_eq!(rust(4, "status", 0), (Path, true));
        assert_eq!(rust(5, "open", 0), (Local, false));
        assert_eq!(rust(5, "open", 1), (Bare, true), "not yet the local");
        assert_eq!(rust(6, "status", 0), (Local, false), "a closure's maker's");
        assert_eq!(rust(8, "status", 0), (Bare, true), "another function");

        let ts = "import * as api from \"./api\";\nfunction f(next, { action }) {\n  api.action();\n  next.action;\n  return { action, start: 1 };\n}\n";
        let script = |row, name, nth| written(ts, Lang::TypeScript, row, name, nth);
        assert_eq!(
            script(1, "action", 0),
            (Local, false),
            "taken out of a parameter"
        );
        assert_eq!(script(2, "action", 0), (Member, true), "after a namespace");
        assert_eq!(script(3, "action", 0), (Field, false), "after a local");
        assert_eq!(script(4, "action", 0), (Local, false));
        assert_eq!(script(4, "start", 0), (Key, false));

        let php = "<?php\nfunction g($job) {\n    $status = 1;\n    return status() . $status . $job->status;\n}\n";
        let php = |name, nth| written(php, Lang::Php, 3, name, nth);
        assert_eq!(
            php("status", 0),
            (Bare, true),
            "a function, not the variable"
        );
        assert_eq!(php("status", 1), (Local, false));
        assert_eq!(php("status", 2), (Field, false));
    }

    /// `line.run` off a `for…of` loop's variable is a field of a value, not a module's member,
    /// so it isn't a use of a changed `run` method.
    #[test]
    fn a_for_of_loops_variable_is_a_local_and_what_it_holds_a_field() {
        use Written::{Field, Local};
        let ts = "export function sum(rows: Row[]) {\n  for (const line of rows ?? []) {\n    if (line.run.type !== 1) continue;\n  }\n}\n";
        assert_eq!(
            written(ts, Lang::TypeScript, 1, "line", 0).0,
            Local,
            "where it's declared"
        );
        assert_eq!(written(ts, Lang::TypeScript, 2, "line", 0).0, Local);
        assert_eq!(written(ts, Lang::TypeScript, 2, "run", 0).0, Field);
        let py = "def total(rows):\n    for row in rows:\n        print(row.amount)\n";
        assert_eq!(written(py, Lang::Python, 2, "row", 0).0, Local);
    }

    #[test]
    fn parameters_of_every_shape_are_locals() {
        use Written::{Bare, Local};
        let js = "function f(list) {\n  list.map(x => x);\n  const g = (a = b, ...rest) => a + rest;\n  try {} catch (err) { err; }\n}\n";
        let script = |row, name, nth| written(js, Lang::JavaScript, row, name, nth).0;
        assert_eq!(script(1, "x", 0), Local);
        assert_eq!(script(1, "x", 1), Local, "read in the arrow's body");
        assert_eq!(script(2, "a", 0), Local, "a default parameter");
        assert_eq!(script(2, "b", 0), Bare, "its default is no local");
        assert_eq!(script(2, "rest", 0), Local, "a rest parameter");
        assert_eq!(script(2, "a", 1), Local);
        assert_eq!(script(3, "err", 0), Local);
        assert_eq!(script(3, "err", 1), Local, "read in the catch block");
        let ts = "function f() {\n  return [1].map((k = 0) => k);\n}\n";
        assert_eq!(written(ts, Lang::TypeScript, 1, "k", 1).0, Local);
        let py = "def f(z):\n    g = lambda p, q=1: p + q\n    return [y for y in z]\n";
        let python = |row, name, nth| written(py, Lang::Python, row, name, nth).0;
        assert_eq!(python(1, "p", 0), Local, "a lambda's parameter");
        assert_eq!(python(1, "p", 1), Local);
        assert_eq!(python(2, "y", 1), Local, "a comprehension's name");
    }

    #[test]
    fn a_comprehension_is_a_scope_of_its_own() {
        use Written::{Bare, Local};
        let py = "def f(z):\n    a = [y for y in z if y]\n    b = {k: v for k, v in z}\n    c = {s for s in z}\n    d = sum(g for g in z)\n    e = [[q for q in w] for w in z]\n    h = [p for p in p]\n    i = [x for m in z for x in m]\n    j = [lambda: u for u in z]\n    return y\nt = [x for x in range(3)]\n";
        let python = |row, name, nth| written(py, Lang::Python, row, name, nth).0;
        assert_eq!(python(1, "y", 0), Local, "the element, before its name");
        assert_eq!(python(1, "y", 1), Local);
        assert_eq!(python(1, "y", 2), Local, "a filter");
        assert_eq!(python(2, "k", 0), Local, "a dict's key");
        assert_eq!(python(2, "v", 0), Local, "a dict's value");
        assert_eq!(python(3, "s", 0), Local, "a set");
        assert_eq!(python(4, "g", 0), Local, "a generator");
        assert_eq!(python(5, "q", 0), Local, "nested");
        assert_eq!(
            python(5, "w", 0),
            Local,
            "the inner one's iterable, the outer's name"
        );
        assert_eq!(python(6, "p", 1), Local);
        assert_eq!(
            python(6, "p", 2),
            Bare,
            "the first iterable is read outside"
        );
        assert_eq!(python(7, "m", 1), Local, "a later iterable is read inside");
        assert_eq!(python(7, "x", 0), Local);
        assert_eq!(python(8, "u", 0), Local, "read in a lambda in it");
        assert_eq!(python(9, "y", 0), Bare, "not outside it");
        assert_eq!(python(10, "x", 0), Local, "outside any function");
    }
}
