//! `navigate.test.ts`, `imports.test.ts`, `symbols.test.ts` and the engine checks of
//! `engine-parity.test.ts`, over temp repos.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use serde_json::{json, Value};

use super::{Navigator, Parsed, SearchOptions};
use nit_app::types::Side;

/// What the navigator reads: the working tree, or `git show` at the merge base.
pub(super) fn read(root: &Path, merge_base: &str, path: &str, side: Side) -> Option<String> {
    match side {
        Side::Additions => std::fs::read_to_string(root.join(path)).ok(),
        Side::Deletions => {
            let out = Command::new("git")
                .args(["show", &format!("{merge_base}:{path}")])
                .current_dir(root)
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        }
    }
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

async fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, Navigator) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    let nav = Navigator::open(dir.path(), "HEAD").await.unwrap();
    (dir, nav)
}

fn at(l: &Value) -> String {
    format!("{}:{}:{}", l["path"].as_str().unwrap(), l["line"], l["col"])
}

fn places(list: &Value) -> Vec<String> {
    let mut out: Vec<String> = list.as_array().unwrap().iter().map(at).collect();
    out.sort();
    out
}

// Repo-wide work goes through nit-core: fff's index finds lines, tree-sitter checks them.
const FILES: [(&str, &str); 4] = [
    ("src/token.ts", "export function resolveToken(cfg: Config) {\n  return cfg.token;\n}\n"),
    (
        "src/use.ts",
        "import { resolveToken } from \"./token\";\n// resolveToken in a comment\nconst s = \"resolveToken\";\nconst café = \"é\"; export const t = resolveToken(cfg);\nconsole.log(t, café, s);\n",
    ),
    ("docs/guide.md", "Call resolveToken first.\n"),
    ("notes.conf", "hook = resolveToken\n"),
];
// The diff adds line 4 of src/use.ts.
const PATCH: &str = "diff --git a/src/use.ts b/src/use.ts\n--- a/src/use.ts\n+++ b/src/use.ts\n@@ -3,2 +3,3 @@\n const s = \"resolveToken\";\n+const café = \"é\"; export const t = resolveToken(cfg);\n console.log(t, café, s);\n";

#[tokio::test]
async fn the_blast_radius_is_the_uses_a_change_leaves_untouched() {
    let (_dir, nav) = repo(&FILES).await;
    // The diff changes line 2 of src/token.ts, inside resolveToken.
    let patch = "diff --git a/src/token.ts b/src/token.ts\n--- a/src/token.ts\n+++ b/src/token.ts\n@@ -1,3 +1,3 @@\n export function resolveToken(cfg: Config) {\n-  return cfg.tok;\n+  return cfg.token;\n }\n";
    let impact = nav.impact(patch).await;
    let [only] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}");
    };
    assert_eq!(
        (
            &only["name"],
            &only["path"],
            &only["line"],
            &only["removed"]
        ),
        (
            &json!("resolveToken"),
            &json!("src/token.ts"),
            &json!(1),
            &json!(false)
        )
    );
    // The call; not the declaration, the comment, the string or the doc. The import is
    // counted, and listed only for a file with no other use.
    assert_eq!(places(&only["places"]), ["src/use.ts:4:35"]);
    assert_eq!(
        (&only["uses"], &only["files"], &only["ambiguous"]),
        (&json!(2), &json!(1), &json!(false))
    );
    assert_eq!(
        (&impact["uses"], &impact["files"], &impact["truncated"]),
        (&json!(2), &json!(1), &json!(false))
    );

    assert_eq!(impact["quiet"], json!([]), "{impact}");

    // A change that adds the call itself leaves only the import untouched, and a change to a
    // file with no declaration under it breaks nothing.
    let impact = nav.impact(PATCH).await;
    assert_eq!(impact["symbols"], json!([]), "{impact}");
}

#[tokio::test]
async fn two_changed_declarations_of_one_name_each_get_the_uses_that_import_them() {
    let (_dir, nav) = repo(&[
        ("src/sales.server.ts", "export function updateContact() {\n  return service();\n}\n"),
        ("src/sales.service.ts", "export function updateContact() {\n  return 2;\n}\nfunction unused() {\n  return 3;\n}\n"),
        ("src/api.ts", "import { updateContact } from \"./sales.server\";\nexport const a = updateContact();\n"),
        ("src/form.ts", "import { updateContact } from \"./sales.service\";\nexport const b = updateContact();\n"),
    ])
    .await;
    let patch = "diff --git a/src/sales.server.ts b/src/sales.server.ts\n--- a/src/sales.server.ts\n+++ b/src/sales.server.ts\n@@ -1,3 +1,3 @@\n export function updateContact() {\n-  return 1;\n+  return service();\n }\ndiff --git a/src/sales.service.ts b/src/sales.service.ts\n--- a/src/sales.service.ts\n+++ b/src/sales.service.ts\n@@ -1,3 +1,3 @@\n export function updateContact() {\n-  return 1;\n+  return 2;\n }\n@@ -4,3 +4,3 @@\n function unused() {\n-  return 1;\n+  return 3;\n }\n";
    let impact = nav.impact(patch).await;
    // Changed, and used nowhere else: listed all the same.
    assert_eq!(impact["quiet"][0]["name"], json!("unused"), "{impact}");
    let symbols = impact["symbols"].as_array().unwrap();
    let of = |path: &str| {
        let found = symbols.iter().find(|s| s["path"] == path);
        found.unwrap_or_else(|| panic!("{path} isn't listed: {impact}"))
    };
    // The calls; each file's import is counted, not listed.
    assert_eq!(
        places(&of("src/sales.server.ts")["places"]),
        ["src/api.ts:2:17"]
    );
    assert_eq!(of("src/sales.server.ts")["uses"], json!(2));
    assert_eq!(
        places(&of("src/sales.service.ts")["places"]),
        ["src/form.ts:2:17"]
    );
    assert_eq!(
        of("src/sales.service.ts")["ambiguous"],
        json!(false),
        "{impact}"
    );
}

/// A route's `loader` isn't used by unrelated routes that declare their own: in TypeScript a name
/// another file declares is only that file's where it is imported.
#[tokio::test]
async fn a_bare_name_no_import_brings_in_is_not_in_the_blast_radius() {
    let (_dir, nav) = repo(&[
        (
            "app/routes/attach.tsx",
            "export async function loader() {\n  return 2;\n}\n",
        ),
        // Another route's own loader, and the type of it.
        (
            "app/routes/other.tsx",
            "export async function loader() {\n  return 3;\n}\nexport type D = typeof loader;\n",
        ),
        // A re-export under the name, and a name no import brings in.
        (
            "app/routes/avatar.ts",
            "export { avatarLoader as loader } from \"./avatar-loader\";\n",
        ),
        (
            "app/routes/avatar-loader.ts",
            "export const avatarLoader = () => 1;\n",
        ),
        ("app/routes/global.ts", "export const x = loader;\n"),
        // The one real use: a type import of this route's loader.
        (
            "app/hooks/useAttach.ts",
            "import type { loader } from \"../routes/attach\";\nexport type A = typeof loader;\n",
        ),
        // A re-export of the name passes it on.
        (
            "app/routes/index.ts",
            "export { loader } from \"./attach\";\n",
        ),
    ])
    .await;
    let patch = "diff --git a/app/routes/attach.tsx b/app/routes/attach.tsx\n--- a/app/routes/attach.tsx\n+++ b/app/routes/attach.tsx\n@@ -1,3 +1,3 @@\n export async function loader() {\n-  return 1;\n+  return 2;\n }\n";
    let impact = nav.impact(patch).await;
    let [only] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}");
    };
    assert_eq!(
        (&only["uses"], &only["files"], &only["ambiguous"]),
        (&json!(3), &json!(2), &json!(false)),
        "{impact}"
    );
    // The type import's use, not its import line; the re-export, which has no other.
    assert_eq!(
        places(&only["places"]),
        ["app/hooks/useAttach.ts:2:23", "app/routes/index.ts:1:9"]
    );
}

/// A changed `run` method isn't used by the file's calls of the `run` it imports from a
/// package: a method is never a bare name a file imports.
#[tokio::test]
async fn a_method_is_not_used_where_its_name_is_imported() {
    let (_dir, nav) = repo(&[
        (
            "src/purchasing.server.ts",
            "import { run } from \"@shop/api/tools\";\nexport const update = define({\n  async run(ctx) {\n    return 2;\n  }\n});\nexport const other = () => run(update);\n",
        ),
        ("src/use.ts", "import { update } from \"./purchasing.server\";\nexport const x = update.run(ctx);\n"),
    ])
    .await;
    let patch = "diff --git a/src/purchasing.server.ts b/src/purchasing.server.ts\n--- a/src/purchasing.server.ts\n+++ b/src/purchasing.server.ts\n@@ -3,3 +3,3 @@\n   async run(ctx) {\n-    return 1;\n+    return 2;\n   }\n";
    let impact = nav.impact(patch).await;
    let [only] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}");
    };
    // The call on the object, not the imported `run` or its import.
    assert_eq!(places(&only["places"]), ["src/use.ts:2:24"], "{impact}");
    assert_eq!(only["uses"], json!(1), "{impact}");
}

/// Python and Rust need another file's name imported too: a bare name no import (or glob)
/// brings in is something else's, and a path names it without one.
#[tokio::test]
async fn in_python_and_rust_a_bare_name_no_import_brings_in_is_not_a_use() {
    let (_dir, nav) = repo(&[
        ("py/jobs.py", "def close_job():\n    return 2\n"),
        (
            "py/a.py",
            "from jobs import (\n    other,\n    close_job,\n)\nclose_job()\n",
        ),
        ("py/b.py", "def run():\n    close_job()\n"),
        ("py/c.py", "from jobs import *\nclose_job()\n"),
        ("src/job.rs", "pub fn close_job() -> u32 {\n    2\n}\n"),
        (
            "src/a.rs",
            "use crate::job::{close_job, other};\nfn a() -> u32 {\n    close_job()\n}\n",
        ),
        ("src/b.rs", "fn b() -> u32 {\n    close_job()\n}\n"),
        (
            "src/c.rs",
            "use crate::job::*;\nfn c() -> u32 {\n    close_job()\n}\n",
        ),
        (
            "src/d.rs",
            "fn d() -> u32 {\n    crate::job::close_job()\n}\n",
        ),
    ])
    .await;
    let patch = "diff --git a/py/jobs.py b/py/jobs.py\n--- a/py/jobs.py\n+++ b/py/jobs.py\n@@ -1,2 +1,2 @@\n def close_job():\n-    return 1\n+    return 2\ndiff --git a/src/job.rs b/src/job.rs\n--- a/src/job.rs\n+++ b/src/job.rs\n@@ -1,3 +1,3 @@\n pub fn close_job() -> u32 {\n-    1\n+    2\n }\n";
    let impact = nav.impact(patch).await;
    let of = |path: &str| {
        let symbols = impact["symbols"].as_array().unwrap();
        let found = symbols.iter().find(|s| s["path"] == path);
        places(&found.unwrap_or_else(|| panic!("{path}: {impact}"))["places"])
    };
    assert_eq!(of("py/jobs.py"), ["py/a.py:5:0", "py/c.py:2:0"]);
    assert_eq!(
        of("src/job.rs"),
        ["src/a.rs:3:4", "src/c.rs:3:4", "src/d.rs:2:16"]
    );
}

/// The lines that call a name say more than the lines that import it.
#[tokio::test]
async fn the_blast_radius_lists_call_sites_before_import_lines() {
    let (_dir, nav) = repo(&[
        ("src/inventory.ts", "export function postReceipt() {\n  return 2;\n}\n"),
        ("src/invoicing.ts", "import {\n  other,\n  postReceipt\n} from \"./inventory\";\nexport const a = () => postReceipt();\n"),
        ("src/barrel.ts", "import { postReceipt } from \"./inventory\";\nexport { postReceipt as post };\n"),
    ])
    .await;
    let patch = "diff --git a/src/inventory.ts b/src/inventory.ts\n--- a/src/inventory.ts\n+++ b/src/inventory.ts\n@@ -1,3 +1,3 @@\n export function postReceipt() {\n-  return 1;\n+  return 2;\n }\n";
    let impact = nav.impact(patch).await;
    let [only] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}");
    };
    // Every line counts; the multi-line import's line is left out where the file calls it.
    assert_eq!(
        (&only["uses"], &only["files"]),
        (&json!(4), &json!(2)),
        "{impact}"
    );
    assert_eq!(
        places(&only["places"]),
        ["src/barrel.ts:2:9", "src/invoicing.ts:5:23"]
    );
}

/// A SQL function a new migration restates is changed as any other is. Its uses are text: PL/pgSQL
/// bodies the grammar can't read, and TypeScript naming it in a string.
#[tokio::test]
async fn a_restated_sql_function_is_used_by_sql_text_and_exact_strings() {
    let function = |name: &str, body: &str| {
        format!("CREATE OR REPLACE FUNCTION public.{name}(p TEXT)\nRETURNS void\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  {body}\nEND;\n$$;\n")
    };
    let restate = function("complete_job", "PERFORM 2;");
    let (_dir, nav) = repo(&[
        ("db/migrations/20260101000000_complete.sql", &function("complete_job", "PERFORM 1;")),
        // A caller, and the later migration that restates it: only the later one runs.
        ("db/migrations/20260102000000_finish.sql", &function("finish_op", "PERFORM complete_job(p);")),
        ("db/migrations/20260103000000_finish_again.sql", &function("finish_op", "PERFORM complete_job(p || 'x');")),
        ("db/migrations/20260104000000_grant.sql", "GRANT EXECUTE ON FUNCTION public.complete_job(TEXT) TO authenticated;\n"),
        ("db/migrations/20260105000000_restate.sql", &restate),
        ("app/jobs.ts", "/** `complete_job` finishes it */\nexport const done = () => client.rpc(\"complete_job\", { p: 1 });\nexport const label = \"complete_job is slow\";\n"),
    ])
    .await;
    let added = restate
        .lines()
        .fold(String::new(), |all, l| all + "+" + l + "\n");
    let patch = format!("diff --git a/db/migrations/20260105000000_restate.sql b/db/migrations/20260105000000_restate.sql\nnew file mode 100644\n--- /dev/null\n+++ b/db/migrations/20260105000000_restate.sql\n@@ -0,0 +1,{} @@\n{added}", restate.lines().count());
    let impact = nav.impact(&patch).await;
    let [only] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}");
    };
    assert_eq!(
        (
            &only["name"],
            &only["byString"],
            &only["uses"],
            &only["files"]
        ),
        (&json!("complete_job"), &json!(true), &json!(2), &json!(2)),
        "{impact}"
    );
    assert_eq!(
        places(&only["places"]),
        [
            "app/jobs.ts:2:38",
            "db/migrations/20260103000000_finish_again.sql:6:10"
        ]
    );
}

/// A migration that restates a long function to change one statement is read as that one
/// change, against the migration it was copied from.
#[tokio::test]
async fn a_restated_sql_function_is_diffed_against_its_newest_earlier_definition() {
    let function = |name: &str, body: &str| {
        format!("CREATE OR REPLACE FUNCTION public.{name}(p TEXT)\nRETURNS void\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  PERFORM keep(p);\n  {body}\n  RETURN;\nEND;\n$$;\n")
    };
    let change = format!(
        "-- why\n{}\n{}",
        function("finish", "PERFORM step(p, 3);"),
        function("fresh", "PERFORM step(p);")
    );
    let a = function("finish", "PERFORM step(p, 1);");
    let b = format!("-- two\n{}", function("finish", "PERFORM step(p, 2);"));
    let d = function("finish", "PERFORM step(p, 4);");
    let added = change
        .lines()
        .fold(String::new(), |all, l| all + "+" + l + "\n");
    let patch = format!("diff --git a/db/m/20260103_c.sql b/db/m/20260103_c.sql\nnew file mode 100644\n--- /dev/null\n+++ b/db/m/20260103_c.sql\n@@ -0,0 +1,{} @@\n{added}", change.lines().count());
    let fresh = json!({"name": "fresh", "line": 13, "end": 22, "earlier": null, "overridden": false, "diff": "", "cut": 0});

    // d comes with the change: the next step after it, so c is diffed against b, before it.
    let (_dir, nav, _) = changed_repo(
        &[("db/m/20260101_a.sql", &a), ("db/m/20260102_b.sql", &b)],
        &[
            ("db/m/20260103_c.sql", &change),
            ("db/m/20260104_d.sql", &d),
        ],
    )
    .await;
    assert_eq!(
        nav.restated("db/m/20260103_c.sql", &patch).await,
        json!([
            {"name": "finish", "line": 2, "end": 11, "earlier": {"path": "db/m/20260102_b.sql", "line": 2},
                "overridden": false,
                "diff": "@@ -6,5 +6,5 @@\n BEGIN\n   PERFORM keep(p);\n-  PERFORM step(p, 2);\n+  PERFORM step(p, 3);\n   RETURN;\n END;\n", "cut": 0},
            fresh
        ])
    );

    // The base already has d, dated after c: c is overridden, and diffed against d.
    let (_dir, nav, _) = changed_repo(
        &[
            ("db/m/20260101_a.sql", &a),
            ("db/m/20260102_b.sql", &b),
            ("db/m/20260104_d.sql", &d),
        ],
        &[("db/m/20260103_c.sql", &change)],
    )
    .await;
    assert_eq!(
        nav.restated("db/m/20260103_c.sql", &patch).await,
        json!([
            {"name": "finish", "line": 2, "end": 11, "earlier": {"path": "db/m/20260104_d.sql", "line": 1},
                "overridden": true,
                "diff": "@@ -5,5 +6,5 @@\n BEGIN\n   PERFORM keep(p);\n-  PERFORM step(p, 4);\n+  PERFORM step(p, 3);\n   RETURN;\n END;\n", "cut": 0},
            fresh
        ])
    );
}

#[tokio::test]
async fn a_name_written_as_something_else_is_not_in_the_blast_radius() {
    use nit_lsp::code_intel::{Answer, Place};
    let (_dir, nav) = repo(&[
        (
            "src/job.rs",
            "pub struct Job { pub status: u32 }\nimpl Job {\n    pub fn status(&self) -> u32 {\n        self.status\n    }\n}\npub fn lock() -> u32 {\n    1\n}\n",
        ),
        (
            "src/use.rs",
            "use crate::job::{lock, Job};\nfn run(job: &Job) -> u32 {\n    let status = job.status;\n    let lock = lock();\n    job.status() + status + lock\n}\n",
        ),
        ("src/other.rs", "fn lock() {}\nfn held() {\n    lock()\n}\n"),
        ("web/job.ts", "export const held = job.status() + lock();\n"),
    ])
    .await;
    // The diff changes the bodies of the method `status` and the function `lock`.
    let patch = "diff --git a/src/job.rs b/src/job.rs\n--- a/src/job.rs\n+++ b/src/job.rs\n@@ -1,9 +1,9 @@\n pub struct Job { pub status: u32 }\n impl Job {\n     pub fn status(&self) -> u32 {\n-        self.status + 0\n+        self.status\n     }\n }\n pub fn lock() -> u32 {\n-    0\n+    1\n }\n";
    let impact = nav.impact(patch).await;
    let uses = |name: &str| {
        let symbols = impact["symbols"].as_array().unwrap();
        let found = symbols.iter().find(|s| s["name"] == name);
        places(&found.unwrap_or_else(|| panic!("{impact}"))["places"])
    };
    // The call on a value; not the field, the local, or another language's `status`.
    assert_eq!(uses("status"), ["src/use.rs:5:8"]);
    // The call (the `use` line is counted, not listed); not the local it is kept in, nor
    // another file's own `lock`.
    assert_eq!(uses("lock"), ["src/use.rs:4:15"]);
    assert_eq!(impact["uses"], json!(3), "{impact}");

    // A language server's references replace nit's reading of the declaration it answers
    // for; while it is still loading the project nothing is kept, and it is asked again.
    let loading = |_, _, _| async { Answer::NotReady };
    let waiting = nav.impact_exact(patch, loading).await;
    assert_eq!(waiting["settled"], json!(false));
    assert_eq!(waiting["symbols"], impact["symbols"]);
    let server = |path: String, line: u32, col: u32| async move {
        match (path.as_str(), line, col) {
            // The declaration, a use in its own body, one the diff's lines hold and one outside.
            ("src/job.rs", 3, 11) => Answer::Found(vec![
                Place::new("src/job.rs", 3, 11),
                Place::new("src/job.rs", 4, 13),
                Place::new("src/other.rs", 3, 4),
            ]),
            _ => Answer::Unavailable("not asked".into()),
        }
    };
    let exact = nav.impact_exact(patch, server).await;
    let of = |name: &str| {
        let symbols = exact["symbols"].as_array().unwrap();
        symbols.iter().find(|s| s["name"] == name).unwrap().clone()
    };
    assert_eq!(places(&of("status")["places"]), ["src/other.rs:3:4"]);
    assert_eq!(of("status")["places"][0]["text"], json!("lock()"));
    assert_eq!(
        (&of("status")["exact"], &of("lock")["exact"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(
        (&exact["uses"], &exact["settled"]),
        (&json!(3), &json!(true)),
        "{exact}"
    );
    // Settled: the answer is kept for the patch.
    assert_eq!(nav.impact_exact(patch, loading).await, exact);
}

/// Two changed declarations with uses outside the change: the method `status` and `lock`.
async fn rust_two_changed() -> (tempfile::TempDir, Navigator, String) {
    let (dir, nav) = repo(&[
        (
            "src/job.rs",
            "pub struct Job { pub status: u32 }\nimpl Job {\n    pub fn status(&self) -> u32 {\n        self.status\n    }\n}\npub fn lock() -> u32 {\n    1\n}\n",
        ),
        (
            "src/use.rs",
            "use crate::job::{lock, Job};\nfn run(job: &Job) -> u32 {\n    let status = job.status;\n    let lock = lock();\n    job.status() + status + lock\n}\n",
        ),
    ])
    .await;
    let patch = "diff --git a/src/job.rs b/src/job.rs\n--- a/src/job.rs\n+++ b/src/job.rs\n@@ -1,9 +1,9 @@\n pub struct Job { pub status: u32 }\n impl Job {\n     pub fn status(&self) -> u32 {\n-        self.status + 0\n+        self.status\n     }\n }\n pub fn lock() -> u32 {\n-    0\n+    1\n }\n";
    (dir, nav, patch.to_owned())
}

/// A language server slower than impact's budget isn't waited on: what it answered in time is
/// used, the rest stay nit's reading and the answer isn't settled, and the next question goes on
/// from what it already answered.
#[tokio::test]
async fn impact_spends_a_budget_on_a_slow_server_and_goes_on_next_time() {
    use nit_lsp::code_intel::{Answer, Place};
    let (_dir, nav, patch) = rust_two_changed().await;
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let slow = {
        let asked = Arc::clone(&asked);
        move |path: String, line: u32, _| {
            let asked = Arc::clone(&asked);
            async move {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                Answer::Found(vec![
                    Place::new(&path, line, 0),
                    Place::new("src/other.rs", 3, 4),
                ])
            }
        }
    };
    let first = nav.impact_exact(&patch, slow.clone()).await;
    assert_eq!(first["settled"], json!(false), "{first}");
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    let second = nav.impact_exact(&patch, slow).await;
    // The first answer is remembered; only the one left is asked.
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(second["settled"], json!(true), "{second}");
}

#[tokio::test]
async fn references_as_code_intel_are_the_uses_as_places() {
    let (_dir, nav) = repo(&FILES).await;
    // The same uses as places, when nit's reading answers for a language server.
    let nit_lsp::code_intel::Answer::Found(found) =
        nit_lsp::code_intel::CodeIntel::references(&nav, "src/use.ts", 4, 35).await
    else {
        panic!("no references")
    };
    let mut found: Vec<String> = found
        .iter()
        .map(|p| format!("{}:{}:{}", p.path, p.line, p.col))
        .collect();
    found.sort();
    assert_eq!(
        found,
        ["src/token.ts:1:16", "src/use.ts:1:9", "src/use.ts:4:35"]
    );
}

#[tokio::test]
async fn navigation_over_a_repo() {
    let (_dir, nav) = repo(&FILES).await;

    // References: identifiers only, split by what the diff changed.
    let r = nav.references("resolveToken", PATCH).await;
    assert_eq!(places(&r["changed"]), ["src/use.ts:4:35"]);
    assert_eq!(
        places(&r["untouched"]),
        ["src/token.ts:1:16", "src/use.ts:1:9"]
    );
    let def = r["untouched"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["path"] == "src/token.ts")
        .unwrap();
    assert_eq!(def["kind"], "definition");
    assert_eq!(r["changed"][0]["inDiff"], true);
    // No grammar for .conf, so it can't be checked; the comment, the string and the doc aren't uses.
    assert_eq!(places(&r["text"]), ["notes.conf:1:7"]);
    assert_eq!(r["truncated"], false);

    // Definition: found across the repo, with its snippet.
    let d = &nav
        .definition("resolveToken", "notes.conf", Side::Additions, 1, PATCH)
        .await[0];
    assert_eq!(
        (at(d), &d["kind"], &d["snippetStart"]),
        ("src/token.ts:1:16".into(), &json!("function"), &json!(1))
    );
    assert_eq!(d["snippet"].as_str().unwrap().split('\n').count(), 3);
    assert_eq!(
        (&d["inDiff"], &d["changed"]),
        (&json!(false), &json!(false))
    );

    // Search: ranges count UTF-16 units, context comes along.
    let options = |after: Option<&str>| SearchOptions {
        regex: false,
        case_sensitive: true,
        after: after.map(str::to_owned),
    };
    let r = nav.search("resolveToken(cfg)", options(None)).await;
    let m = r["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["path"] == "src/use.ts")
        .unwrap();
    assert_eq!(m["line"], 4);
    assert_eq!(m["ranges"], json!([[35, 52]]));
    assert_eq!(
        m["before"],
        json!([
            "// resolveToken in a comment",
            "const s = \"resolveToken\";"
        ])
    );
    assert_eq!((&r["next"], &r["truncated"]), (&Value::Null, &json!(false)));
    assert!(r.get("regexError").is_none());
    assert_eq!(
        nav.search("x", options(Some("nope"))).await["matches"],
        json!([])
    );

    // The agent's tools: grep marks definitions, find_files ranks by name.
    let grep = nav.grep_for_agent("resolveToken", false, |_| false).await;
    assert!(
        grep.contains("src/token.ts:1 [def]: export function resolveToken(cfg: Config) {"),
        "{grep}"
    );
    assert_eq!(
        nav.grep_for_agent("nothingLikeThis", false, |_| false)
            .await,
        "No matches for \"nothingLikeThis\"."
    );
    let multi = nav
        .multi_grep_for_agent(&["café".into(), "hook".into()], Some("*.conf"), |_| false)
        .await;
    assert_eq!(
        multi,
        "\"café\": none; \"hook\": 1 line in 1 file\nnotes.conf:1 [hook]: hook = resolveToken"
    );
    assert!(nav
        .find_for_agent("token", |_| false)
        .await
        .starts_with("src/token.ts"));
    assert_eq!(nav.files("token").await[0], "src/token.ts");

    // Identifiers as the page asks for them.
    assert_eq!(
        nav.identifiers("src/use.ts", Side::Additions, 1).await,
        json!([{"name": "resolveToken", "col": 9}])
    );
    assert_eq!(
        nav.identifier_at("src/use.ts", Side::Additions, 4, 40)
            .await
            .as_deref(),
        Some("resolveToken")
    );
    assert_eq!(
        nav.identifiers("notes.conf", Side::Additions, 1).await,
        json!([])
    );
}

#[tokio::test]
async fn an_agents_multi_grep_finds_lines_with_any_of_its_patterns() {
    let (_dir, nav) = repo(&[
        ("src/a.ts", "export const alpha = 1;\n"),
        ("src/b.ts", "export const beta = 2;\n"),
        ("src/both.ts", "export const alphaBeta = alpha + beta;\n"),
    ])
    .await;
    let multi = nav
        .multi_grep_for_agent(&["alpha".into(), "beta".into()], None, |_| false)
        .await;
    for file in ["src/a.ts", "src/b.ts", "src/both.ts"] {
        assert!(multi.contains(file), "{file} missing from:\n{multi}");
    }
}

/// An agent asking who matches a message, checks a status and catches a thrown Response wants
/// each answered: which pattern each line holds, and how many hits each had, none included.
#[tokio::test]
async fn an_agents_multi_grep_says_which_pattern_each_line_holds() {
    let (_dir, nav) = repo(&[
        ("src/client.ts", "if (res.status === 429) retry();\n"),
        (
            "src/match.ts",
            "if (text === \"Rate limit exceeded\") stop();\n",
        ),
    ])
    .await;
    let patterns = [
        "Rate limit exceeded",
        "status === 429",
        "instanceof Response",
    ]
    .map(String::from);
    let multi = nav.multi_grep_for_agent(&patterns, None, |_| false).await;
    assert!(
        multi.starts_with("\"Rate limit exceeded\": 1 line in 1 file; \"status === 429\": 1 line in 1 file; \"instanceof Response\": none\n"),
        "{multi}"
    );
    assert!(
        multi.contains("src/client.ts:1 [status === 429]: if (res.status === 429) retry();"),
        "{multi}"
    );
}

#[tokio::test]
async fn an_agents_grep_keeps_to_a_file_named_before_the_text() {
    let (_dir, nav) = repo(&[
        ("src/occt.cc", "void mesh() {}\nint main() { mesh(); }\n"),
        ("src/view.ts", "const mesh = 1;\n"),
    ])
    .await;
    let grep = nav
        .grep_for_agent("src/occt.cc mesh", false, |_| false)
        .await;
    assert!(
        grep.contains("src/occt.cc") && !grep.contains("src/view.ts"),
        "{grep}"
    );
    let grep = nav.grep_for_agent("occt.cc mesh", false, |_| false).await;
    assert!(
        grep.contains("src/occt.cc") && !grep.contains("src/view.ts"),
        "{grep}"
    );
}

/// The guideline files, as nit-ai's `is_guideline_file` names them, enough for the test.
fn guideline(path: &str) -> bool {
    path.rsplit('/').next() == Some("AGENTS.md") || path.starts_with(".claude/rules/")
}

#[tokio::test]
async fn an_agents_search_never_shows_a_guideline_file() {
    let (_dir, nav) = repo(&[
        ("AGENTS.md", "Never call resolveToken twice.\n"),
        ("src/AGENTS.md", "resolveToken is cached.\n"),
        (".claude/rules/x.md", "resolveToken is cached.\n"),
        ("src/token.ts", "export const resolveToken = 1;\n"),
    ])
    .await;
    let grep = nav.grep_for_agent("resolveToken", false, guideline).await;
    let multi = nav
        .multi_grep_for_agent(
            &["resolveToken".into(), "resolve_token".into()],
            None,
            guideline,
        )
        .await;
    for found in [&grep, &multi] {
        assert!(found.contains("src/token.ts"), "{found}");
        assert!(
            !found.contains(".md") && !found.contains("cached"),
            "{found}"
        );
    }
    let unhidden = nav.grep_for_agent("resolveToken", false, |_| false).await;
    assert!(
        unhidden.contains("AGENTS.md"),
        "the files are there to find: {unhidden}"
    );
    let files = nav.find_for_agent("md", guideline).await;
    assert!(
        !files.contains("AGENTS.md") && !files.contains("x.md"),
        "{files}"
    );
}

#[tokio::test]
async fn a_merge_breaks_what_the_base_removed_or_changed_the_head_of() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let body = |name: &str, params: &str, result: &str| {
        format!("export function {name}({params}) {{\n  return {result};\n}}\n")
    };
    let id = "id: string";
    git(&["init", "-q", "-b", "main"]);
    let lib = [
        body("load", id, "id"),
        body("drop", id, "id"),
        body("keep", id, "id"),
    ]
    .concat();
    let used = "import { load, drop, keep } from \"./lib\";\nexport const a = keep(\"1\");\n";
    write(root, &[("lib.ts", &lib), ("use.ts", used)]);
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    let merge_base = git(&["rev-parse", "HEAD"]).trim().to_owned();

    // The base: `load` takes one more, `drop` is gone, `keep` only works differently.
    let theirs = [
        body("load", "id: string, strict: boolean", "id"),
        body("keep", id, "id.trim()"),
    ];
    write(root, &[("lib.ts", &theirs.concat())]);
    git(&["commit", "-qam", "theirs"]);
    let their_patch = git(&["diff", "--no-ext-diff", "--no-color", &merge_base, "main"]);

    // The branch, from the merge base: three new lines that call all three.
    git(&["checkout", "-qb", "work", &merge_base]);
    let more = "export const b = load(\"2\");\nexport const c = drop(\"3\");\nexport const d = keep(\"4\");\n";
    write(root, &[("use.ts", &format!("{used}{more}"))]);
    git(&["commit", "-qam", "ours"]);
    let patch = git(&["diff", "--no-ext-diff", "--no-color", &merge_base]);

    let nav = Navigator::open(root, &merge_base).await.unwrap();
    let breaks = nav.merge_breaks(&patch, &their_patch, "main").await;
    let found: Vec<(&str, bool, String)> = breaks["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap(),
                s["removed"] == true,
                places(&s["places"]).join(" "),
            )
        })
        .collect();
    // The new calls only: the import was there before, and `keep` still takes what it took.
    assert_eq!(
        found,
        [
            ("load", false, "use.ts:3:17".to_owned()),
            ("drop", true, "use.ts:4:17".to_owned())
        ],
        "{breaks}"
    );
}

/// A git repository with `before` committed and `after` written over it: its navigator, and
/// the diff from the commit.
async fn changed_repo(
    before: &[(&str, &str)],
    after: &[(&str, &str)],
) -> (tempfile::TempDir, Navigator, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    write(root, before);
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    write(root, after);
    let patch = git(&["diff", "--no-color", "--no-ext-diff", "HEAD"]);
    let nav = Navigator::open(root, "HEAD").await.unwrap();
    (dir, nav, patch)
}

/// A one-line change: a function that throws a `Response` now sends its 429's body as JSON. Its
/// callers by name (hundreds, in a large app) don't matter; what can break is what reads the
/// response: a catcher of thrown Responses, a check for status 429, a match on the message, and the
/// `OpenAPI` spec that declares the 429 as text/plain.
#[tokio::test]
async fn a_changed_thrown_value_is_answered_by_what_reads_it_not_by_callers() {
    let before = "export function requirePermissions(user) {\n  if (!user.ok) {\n    throw new Response(\"Rate limit exceeded\", { status: 429, headers: { \"content-type\": \"text/plain\" } });\n  }\n  return user;\n}\n";
    let after = "export function requirePermissions(user) {\n  if (!user.ok) {\n    throw new Response(JSON.stringify({ error: \"Rate limit exceeded\" }), { status: 429, headers: { \"content-type\": \"application/json\" } });\n  }\n  return user;\n}\n";
    let rest: [(&str, &str); 6] = [
        ("src/routes/orders.ts", "import { requirePermissions } from \"../auth\";\nexport const list = (u) => requirePermissions(u);\n"),
        ("src/routes/items.ts", "import { requirePermissions } from \"../auth\";\nexport const get = (u) => requirePermissions(u);\n"),
        ("src/server.ts", "export async function handle(run) {\n  try {\n    return await run();\n  } catch (e) {\n    if (e instanceof Response) return e;\n    throw e;\n  }\n}\n"),
        ("src/client.ts", "export function retry(res) {\n  if (res.status === 429) return true;\n  return false;\n}\n"),
        ("test/limits.test.ts", "export const said = (text) => text === \"Rate limit exceeded\";\nexport function other() {\n  throw new Response(\"Rate limit exceeded\", { status: 503 });\n}\n"),
        ("docs/openapi.yaml", "openapi: 3.0.0\npaths:\n  /v1/items:\n    get:\n      responses:\n        \"429\":\n          description: Rate limit exceeded\n          content:\n            text/plain:\n              schema:\n                type: string\n"),
    ];
    let with = |auth: &'static str| {
        let mut files = rest.to_vec();
        files.push(("src/auth.ts", auth));
        files
    };
    let (_dir, nav, patch) = changed_repo(&with(before), &with(after)).await;
    let impact = nav.impact(&patch).await;
    let found = impact["symbols"].as_array().unwrap();
    let it = found
        .iter()
        .find(|s| s["name"] == "requirePermissions")
        .unwrap_or_else(|| panic!("{impact}"));
    assert!(
        it["change"].as_array().unwrap().contains(&json!("throws")),
        "{it}"
    );
    // Its callers aren't what breaks: counted, not listed.
    assert_eq!(it["uses"], json!(4), "{it}");
    assert_eq!(it["places"], json!([]), "{it}");
    let readers: Vec<String> = it["readers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| {
            r["places"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| format!("{} {}", r["what"].as_str().unwrap(), at(p)))
        })
        .collect();
    for want in [
        "status 429 src/client.ts:2:",
        "status 429 docs/openapi.yaml:6:",
        "\"Rate limit exceeded\" test/limits.test.ts:1:",
        "\"Rate limit exceeded\" docs/openapi.yaml:7:",
        "text/plain docs/openapi.yaml:9:",
    ] {
        assert!(
            readers.iter().any(|r| r.starts_with(want)),
            "{want} not in {readers:#?}"
        );
    }
    assert!(
        !readers.iter().any(|r| r.contains("src/routes/")),
        "{readers:#?}"
    );
    // Another line that throws the same message makes it; it doesn't read it.
    assert!(
        !readers.iter().any(|r| r.contains("test/limits.test.ts:3:")),
        "{readers:#?}"
    );
}

/// The same change laid out another way: the throw over several lines, only its body's line
/// changed, the status on the next line, and the spec declared in code (`"429": { … }` in a
/// TypeScript file). The thrown value is the whole statement, and a status written as a key
/// declares it wherever it is.
#[tokio::test]
async fn a_thrown_value_is_its_whole_statement_and_a_status_key_in_code_declares_it() {
    use nit_lsp::code_intel::{Answer, Place};
    let auth = |body: &str| {
        format!("export function requirePermissions(user) {{\n  if (!user.ok) {{\n    throw new Response({body}, {{\n      status: 429,\n      headers: {{ \"Retry-After\": \"60\" }},\n    }});\n  }}\n  return user;\n}}\n")
    };
    let before = auth("\"Rate limit exceeded\"");
    let after = auth("JSON.stringify({ error: \"Rate limit exceeded\" })");
    let rest: [(&str, &str); 3] = [
        ("src/routes/orders.ts", "import { requirePermissions } from \"../auth\";\nexport const list = (u) => requirePermissions(u);\n"),
        ("src/spec-options.ts", "export const responses = {\n  \"429\": {\n    description: \"Rate limited\",\n    content: text\n  },\n};\n"),
        ("src/retry.ts", "export function wait(res) {\n  switch (res.code) {\n    case 429:\n      return 60;\n  }\n  return 0;\n}\n"),
    ];
    let with = |a: String| {
        let mut files: Vec<(&str, String)> =
            rest.iter().map(|(p, t)| (*p, (*t).to_owned())).collect();
        files.push(("src/auth.ts", a));
        files
    };
    let (b, a) = (with(before), with(after));
    let b: Vec<(&str, &str)> = b.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let a: Vec<(&str, &str)> = a.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let (_dir, nav, patch) = changed_repo(&b, &a).await;
    let impact = nav.impact(&patch).await;
    let it = impact["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "requirePermissions")
        .unwrap_or_else(|| panic!("{impact}"))
        .clone();
    let readers: Vec<String> = it["readers"]
        .as_array()
        .unwrap_or_else(|| panic!("{it}"))
        .iter()
        .flat_map(|r| {
            r["places"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| format!("{} {}", r["what"].as_str().unwrap(), at(p)))
                .collect::<Vec<_>>()
        })
        .collect();
    for want in [
        "status 429 src/spec-options.ts:2:",
        "status 429 src/retry.ts:3:",
    ] {
        assert!(
            readers.iter().any(|r| r.starts_with(want)),
            "{want} not in {readers:#?}"
        );
    }
    // The status as a spec declares it comes before the lines that check it.
    let first = readers.iter().find(|r| r.starts_with("status 429"));
    assert!(
        first.is_some_and(|r| r.contains("src/spec-options.ts:2:")),
        "{readers:#?}"
    );
    // A server that sees only the declaring file (no packages installed) finds just the
    // declaration: nit's reading, uses and readers, stays.
    let blind = |path: String, _, _| async move { Answer::Found(vec![Place::new(&path, 1, 16)]) };
    let exact = nav.impact_exact(&patch, blind).await;
    let kept = exact["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "requirePermissions")
        .unwrap_or_else(|| panic!("{exact}"));
    assert_eq!(
        (&kept["uses"], &kept["readers"]),
        (&it["uses"], &it["readers"]),
        "{exact}"
    );
}

/// A change inside a body that alters no signature, thrown value, return or literal: said in
/// one line, its uses counted and not listed.
#[tokio::test]
async fn a_body_only_change_is_said_in_a_line() {
    let before = "export function total(xs) {\n  let sum = 0;\n  for (const x of xs) sum += x;\n  return sum;\n}\n";
    let after = "export function total(xs) {\n  let sum = 0;\n  for (const x of xs) { sum += x; }\n  return sum;\n}\n";
    let user = (
        "src/use.ts",
        "import { total } from \"./total\";\nexport const t = total([1]);\n",
    );
    let (_dir, nav, patch) = changed_repo(
        &[("src/total.ts", before), user],
        &[("src/total.ts", after), user],
    )
    .await;
    let impact = nav.impact(&patch).await;
    let [it] = impact["symbols"].as_array().unwrap().as_slice() else {
        panic!("{impact}")
    };
    assert_eq!(
        (&it["change"], &it["places"], &it["uses"]),
        (&json!(["body"]), &json!([]), &json!(2)),
        "{it}"
    );
}

#[tokio::test]
async fn the_old_side_comes_from_the_merge_base() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(root)
            .status()
            .unwrap();
        assert!(ok.success());
    };
    git(&["init", "-q"]);
    let keep = "keep();\n".repeat(7);
    write(
        root,
        &[(
            "a.ts",
            &format!("function foo(a, b) {{}}\nfoo(a, b);\n{keep}"),
        )],
    );
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    write(
        root,
        &[(
            "a.ts",
            &format!("function foo(a, b) {{}}\nfoo(\n  a,\n  b,\n);\n{keep}"),
        )],
    );
    let out = Command::new("git")
        .args(["diff", "--no-color", "--no-ext-diff", "HEAD"])
        .current_dir(root)
        .output()
        .unwrap();
    let patch = String::from_utf8(out.stdout).unwrap();
    let nav = Navigator::open(root, "HEAD").await.unwrap();

    let d = nav.token_diff("a.ts", &patch).await;
    assert_eq!(d["noise"], json!([["commas"]]));
    assert_eq!(nav.token_diff("missing.ts", &patch).await, Value::Null);
    let noise = nav.noise_hunks(&patch, &["commas"]).await;
    assert_eq!(
        noise
            .get("a.ts")
            .map(|h| h.iter().copied().collect::<Vec<_>>()),
        Some(vec![0])
    );
    assert_eq!(nav.noise_hunks(&patch, &["layout"]).await.len(), 0);

    let s = nav.symbols("a.ts", None, true).await;
    assert_eq!(
        (&s["new"][0]["name"], &s["old"][0]["name"]),
        (&json!("foo"), &json!("foo"))
    );
    assert_eq!(nav.symbols("a.ts", None, false).await["old"], Value::Null);
    // On the old side, the definition is read from the merge base.
    let d = &nav
        .definition("foo", "a.ts", Side::Deletions, 2, &patch)
        .await[0];
    assert_eq!((at(d), &d["inDiff"]), ("a.ts:1:9".into(), &json!(true)));
}

const IMPORTS: [(&str, &str); 7] = [
    ("tsconfig.json", r#"{"compilerOptions":{"baseUrl":".","paths":{"~/*":["./src/*"]}}}"#),
    ("src/lib/impl.ts", "export function thing() {\n  return 1;\n}\n"),
    ("src/lib/other.ts", "export const other = 2;\n"),
    ("src/lib/index.ts", "export * from \"./impl\";\nexport { other as renamed } from \"./other\";\nexport * as group from \"./other\";\n"),
    ("src/make.ts", "export default function make() {\n  return 3;\n}\n"),
    ("src/value.ts", "const hidden = 4;\nexport { hidden as visible };\nexport default hidden;\n"),
    (
        "src/use.ts",
        "import { thing as t, renamed, group } from \"./lib\";\nimport mk from \"./make\";\nimport * as L from \"~/lib\";\nimport val, { visible } from \"./value\";\nt(); renamed; group; mk(); L.thing(); val; visible;\n",
    ),
];

#[tokio::test]
async fn go_to_definition_follows_imports() {
    let (_dir, nav) = repo(&IMPORTS).await;
    let first = async |name: &str| {
        let r = &nav
            .definition(name, "src/use.ts", Side::Additions, 5, "")
            .await[0];
        format!(
            "{}:{} {}",
            r["path"].as_str().unwrap(),
            r["line"],
            r["kind"].as_str().unwrap()
        )
    };
    // A renamed import through export *, a renamed re-export, a namespace re-export (the module).
    assert_eq!(first("t").await, "src/lib/impl.ts:1 function");
    assert_eq!(first("renamed").await, "src/lib/other.ts:1 constant");
    assert_eq!(first("group").await, "src/lib/other.ts:1 module");
    // A default export with a name, a tsconfig path and namespace member, a default local.
    assert_eq!(first("mk").await, "src/make.ts:1 function");
    assert_eq!(first("thing").await, "src/lib/impl.ts:1 function");
    assert_eq!(first("val").await, "src/value.ts:1 constant");
    assert_eq!(first("visible").await, "src/value.ts:1 constant");
}

fn parsed(path: &str, source: &str) -> Arc<Parsed> {
    Arc::new(Parsed::analyze(nit_core::Lang::from_path(path).unwrap(), source.to_owned()).unwrap())
}

const TS: &str = "export function resolveToken(cfg: Config) {
  return cfg.token ?? fallback(cfg);
}

export class Client {
  get(url: string) {
    return fetch(url);
  }
}

interface Config { token?: string }

export type Id = string;
enum Mode { A, B }
export const LIMIT = 10;
const helper = () => 1;
function inner() { const local = 1; return local; }
";

#[tokio::test]
async fn definitions_with_kinds_and_ranges_and_identifiers() {
    let p = parsed("a.ts", TS);
    let got: Vec<String> = p
        .symbols
        .iter()
        .map(|s| format!("{}:{}@{}-{}", s.kind, s.name, s.line, s.end_line))
        .collect();
    for want in [
        "function:resolveToken@1-3",
        "class:Client@5-9",
        "method:get@6-8",
        "interface:Config@11-11",
        "type:Id@13-13",
        "enum:Mode@14-14",
        "constant:LIMIT@15-15",
        "function:helper@16-16",
    ] {
        assert!(got.iter().any(|g| g == want), "{want} in {got:?}");
    }
    assert!(!got.iter().any(|g| g.contains(":local@")));

    assert_eq!(p.identifier_at(2, 14).await.as_deref(), Some("token")); // cfg.t|oken
    assert_eq!(p.identifier_at(2, 3).await, None); // inside the `return` keyword
    let names: Vec<String> = p
        .identifiers_on_line(2)
        .await
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(
        names,
        ["cfg", "token", "fallback", "cfg"],
        "each use, in order"
    );
    assert_eq!(p.namespace_of(2, "token").await.as_deref(), Some("cfg"));
}

#[tokio::test]
async fn a_failed_identifier_pass_is_not_kept() {
    let p = parsed("a.ts", TS);
    let ids = p
        .ids_by(|_, _| Err(nit_core::EngineError::UnsupportedLanguage("x".into())))
        .await;
    assert!(ids.table.is_empty(), "a failed pass reads as none");
    assert_eq!(p.identifier_at(2, 14).await.as_deref(), Some("token"));
}

const TEST_FILE: &str = r#"import { describe, expect, it } from "vitest";

describe("Ramp bill payment confirm items", () => {
  const bill = { id: "bill-a" };
  const payment = (method: string) => ({ id: "batch-pay-1", method });
  const deps = {
    getMappedInvoiceId: async () => null,
  };

  it("keys a card-paid bill by the bill", async () => {
    expect(payment("CARD")).toBeTruthy();
  });

  it.each([1, 2])("handles %i", () => {});
});

export class Store {
  count = 0;
  bump() {
    return ++this.count;
  }
}

export const LIMIT = 10;
export const make = () => new Store();
"#;

#[test]
fn the_outline_has_test_blocks_and_declarations_but_no_locals() {
    let p = parsed("a.test.ts", TEST_FILE);
    let got: Vec<String> = p
        .outline()
        .iter()
        .map(|s| format!("{}:{}", s.kind, s.name))
        .collect();
    assert_eq!(
        got,
        [
            "suite:Ramp bill payment confirm items",
            "test:keys a card-paid bill by the bill",
            "class:Store",
            "field:count",
            "method:bump",
            "variable:LIMIT",
            "function:make",
        ]
    );
    // Definitions for navigation still include what the tags query finds (e.g. the property).
    assert!(p.symbols.iter().any(|s| s.name == "getMappedInvoiceId"));
}

#[test]
fn the_outline_says_which_module_level_declarations_are_exported() {
    let source = "export function a() {}\nfunction b() {}\nconst c = 1, d = 2;\nclass E { m() {} }\nexport { c, E as Renamed };\nexport default b;\ndescribe(\"s\", () => {});";
    let outline = |path: &str, source: &str| -> Vec<Value> {
        parsed(path, source)
            .outline()
            .iter()
            .map(super::symbol_json)
            .collect()
    };
    let got: serde_json::Map<String, Value> = outline("a.ts", source)
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s.get("exported").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    // Members and tests carry no flag (the page reads it as undefined): only module-level declarations do.
    assert_eq!(
        Value::Object(got),
        json!({"a": true, "b": true, "c": true, "d": false, "E": true, "m": null, "s": null})
    );
    let go: Vec<(Value, Value)> =
        outline("a.go", "package a\nfunc Public() {}\nfunc private() {}\n")
            .iter()
            .map(|s| (s["name"].clone(), s["exported"].clone()))
            .collect();
    assert_eq!(
        go,
        [
            (json!("Public"), json!(true)),
            (json!("private"), json!(false))
        ]
    );
    // Python by its convention: a leading underscore is private.
    let py = outline("a.py", "def f():\n    pass\ndef _g():\n    pass\n");
    assert_eq!(
        (&py[0]["exported"], &py[1]["exported"]),
        (&json!(true), &json!(false))
    );
}

/// nit-core's fixtures, one per language: every identifier a line lists is found again at its
/// first and last column, and not just past its end unless another starts there.
#[tokio::test]
async fn identifier_lookups_agree_across_every_language() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../nit-core/tests/fixtures");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.to_str().unwrap();
        let source = std::fs::read_to_string(&path).unwrap();
        let p = parsed(name, &source);
        assert!(!p.symbols.is_empty(), "{name}");
        let total = u32::try_from(source.split('\n').count()).unwrap();
        for line in 1..=total {
            for (id, col) in p.identifiers_on_line(line).await {
                let len = u32::try_from(id.encode_utf16().count()).unwrap();
                assert_eq!(
                    p.identifier_at(line, col).await.as_deref(),
                    Some(id.as_str()),
                    "{name}:{line}:{col}"
                );
                assert!(
                    p.identifier_at(line, col + len - 1).await.is_some(),
                    "{name}:{line}:{col}"
                );
            }
        }
        seen += 1;
    }
    assert_eq!(seen, nit_core::Lang::ALL.len());
}

#[tokio::test]
async fn a_name_used_twice_on_a_line_is_there_at_both_columns() {
    let p = parsed("src/twice.ts", "const rev = st.get().rev;\n");
    let ids: Vec<(String, u32)> = p.identifiers_on_line(1).await;
    let at = |name: &str| -> Vec<u32> {
        ids.iter()
            .filter(|(n, _)| n == name)
            .map(|(_, c)| *c)
            .collect()
    };
    assert_eq!(at("rev"), [6, 21], "{ids:?}");
    assert_eq!(p.identifier_at(1, 22).await.as_deref(), Some("rev"));
}

#[tokio::test]
async fn a_local_shadows_an_import_but_not_a_member() {
    let (_dir, nav) = repo(&[
        ("a.ts", "export function helper() {}\nexport class Box { helper() {} }\n"),
        (
            "b.ts",
            "import { helper, Box } from \"./a\";\nfunction f(box: Box) {\n  const helper = 5;\n  box.helper();\n  return helper;\n}\n",
        ),
    ])
    .await;
    let local = nav
        .definition("helper", "b.ts", Side::Additions, 5, "")
        .await;
    assert_eq!(places(&local), ["b.ts:3:8"]);
    let member = nav
        .definition("helper", "b.ts", Side::Additions, 4, "")
        .await;
    assert!(
        places(&member).iter().all(|p| p.starts_with("a.ts")),
        "{member}"
    );
}

/// A refactor that missed a place: the change moved two files from `toCents` to `money` and left
/// a third calling `toCents`. The one it left is listed; a comment naming it isn't.
#[tokio::test]
async fn a_call_the_change_replaced_elsewhere_and_left_here_is_still_the_old_form() {
    let lib =
        "export const toCents = (x) => Math.round(x * 100);\nexport const money = (x) => x;\n";
    let uses = |call: &str| {
        format!(
            "import {{ toCents, money }} from \"./lib\";\nexport const total = (x) => {call}(x);\n"
        )
    };
    let before = [
        ("src/lib.ts", lib.to_owned()),
        ("src/a.ts", uses("toCents")),
        ("src/b.ts", uses("toCents")),
        ("src/c.ts", uses("toCents")),
        (
            "src/d.ts",
            "// toCents(x) is the old way\nexport const d = 1;\n".to_owned(),
        ),
    ];
    let mut after = before.clone();
    after[1].1 = uses("money");
    after[2].1 = uses("money");
    let b: Vec<(&str, &str)> = before.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let a: Vec<(&str, &str)> = after.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let (_dir, nav, patch) = changed_repo(&b, &a).await;
    let impact = nav.impact(&patch).await;
    let forms = impact["oldForms"]
        .as_array()
        .unwrap_or_else(|| panic!("{impact}"));
    assert_eq!(forms.len(), 1, "{impact}");
    let form = &forms[0];
    assert_eq!(
        (form["old"].as_str(), form["new"].as_str()),
        (Some("toCents"), Some("money"))
    );
    assert_eq!(
        (form["replaced"].as_u64(), form["left"].as_u64()),
        (Some(2), Some(1)),
        "{form}"
    );
    assert_eq!(places(&form["places"]), ["src/c.ts:2:28"], "{form}");
}

/// A 404 now built as a class of its own, the rest still an `ApiError`: what checks for an
/// `ApiError` two calls up no longer sees the 404. A check for any `Error` isn't listed.
#[tokio::test]
async fn a_class_the_change_stops_building_for_some_cases_is_read_where_it_is_checked() {
    let before = "export function toApiError(status) {\n  return new ApiError(status);\n}\n";
    let after = "export function toApiError(status) {\n  if (status === 404) return new NotFoundError(status);\n  return new ApiError(status);\n}\n";
    let rest = [
        ("src/read.ts", "export function read(e) {\n  if (e instanceof ApiError && e.status === 404) return null;\n  if (e instanceof Error) throw e;\n}\n"),
        ("src/use.ts", "import { toApiError } from \"./errors\";\nexport const fail = (s) => { throw toApiError(s); };\n"),
    ];
    let with = |errors: &'static str| {
        let mut files = rest.to_vec();
        files.push(("src/errors.ts", errors));
        files
    };
    let (_dir, nav, patch) = changed_repo(&with(before), &with(after)).await;
    let impact = nav.impact(&patch).await;
    let row = impact["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "toApiError")
        .unwrap_or_else(|| panic!("{impact}"));
    let readers: Vec<String> = row["readers"]
        .as_array()
        .unwrap_or_else(|| panic!("{row}"))
        .iter()
        .flat_map(|r| {
            r["places"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| format!("{} {}", r["what"].as_str().unwrap(), at(p)))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        readers
            .iter()
            .any(|r| r.starts_with("a thrown ApiError src/read.ts:2:")),
        "{readers:#?}"
    );
    assert!(
        !readers.iter().any(|r| r.contains("src/read.ts:3:")),
        "{readers:#?}"
    );
}

#[test]
fn words_of_a_language_nit_has_no_grammar_for_have_utf16_columns() {
    let words = super::words_in;
    let at = |name: &str, col| (name.to_owned(), col);
    assert_eq!(
        words("  a.foo-bar_2 = 3x;"),
        [at("a", 2), at("foo", 4), at("bar_2", 8)]
    );
    assert_eq!(words("\"😀\" + café"), [at("café", 7)]);
    assert_eq!(words(""), []);
}
