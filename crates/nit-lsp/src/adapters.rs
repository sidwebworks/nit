//! The language servers nit knows: for each, the files it serves, where its program is found on
//! this machine, how it is started, and what to say when it isn't installed.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

/// One language's server: how to find and start it, and the files it serves.
#[derive(Debug, Clone)]
pub struct Adapter {
    pub id: &'static str,
    /// What the page calls it.
    pub name: &'static str,
    /// How to get one, when none is installed.
    pub install: &'static str,
    /// Just the command that installs one, for nit to run or the page to copy: words, no shell.
    pub install_command: &'static str,
    /// Extension and LSP language id.
    pub languages: &'static [(&'static str, &'static str)],
    /// What the server is started with, for a checkout.
    pub initialization_options: fn(&Path) -> Value,
    /// The servers to try, in order, for a checkout.
    pub find: fn(&Path) -> Vec<Command>,
    /// What turning it on lets run, when the server evaluates the project's own build files
    /// (Gradle, Bundler, `MSBuild`, Cargo): shown before the reviewer turns it on.
    pub caution: Option<&'static str>,
    /// Why it isn't started for a checkout at all, if it isn't: asked before each start.
    pub declines: fn(&Path) -> Option<&'static str>,
}

/// A server program to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The flag that prints its version.
    pub version_arg: &'static str,
    /// Set for it and its version, over what nit runs with.
    pub env: Vec<(&'static str, String)>,
}

impl Adapter {
    pub(super) fn language_of(&self, path: &str) -> Option<&'static str> {
        let ext = Path::new(path).extension()?.to_str()?;
        self.languages
            .iter()
            .find(|(e, _)| *e == ext)
            .map(|(_, id)| *id)
    }
}

/// Every language server nit knows, one per language it serves. None runs until the reviewer
/// turns it on for the repository.
#[must_use]
pub fn adapters() -> Vec<Adapter> {
    vec![
        typescript(),
        go(),
        rust(),
        python(),
        cpp(),
        java(),
        ruby(),
        csharp(),
        php(),
        zig(),
    ]
}

/// The global `node_modules` folders: the one typescript-language-server is installed in, then
/// npm's (asked once: a version manager's shim on `PATH` can hide the real folder).
fn global_modules() -> Vec<PathBuf> {
    static NPM: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let npm = NPM.get_or_init(|| {
        let out = std::process::Command::new(on_path("npm")?)
            .args(["root", "-g"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let dir = String::from_utf8(out.stdout).ok()?;
        Some(PathBuf::from(dir.trim())).filter(|d| d.is_dir())
    });
    let beside = on_path("typescript-language-server")
        .and_then(|p| std::fs::canonicalize(p).ok())
        .and_then(|p| {
            p.ancestors()
                .find(|a| a.file_name().is_some_and(|n| n == "node_modules"))
                .map(Path::to_path_buf)
        });
    let mut out: Vec<PathBuf> = beside.into_iter().chain(npm.clone()).collect();
    out.dedup();
    out
}

/// `rel` in a global `node_modules`, if it is there.
fn beside_language_server(rel: &str) -> Option<PathBuf> {
    global_modules()
        .into_iter()
        .map(|m| m.join(rel))
        .find(|p| p.is_file())
}

/// A folder outside the checkout for a server's own files (jdtls's workspace, intelephense's
/// index), one per checkout, so nothing is written into the review.
fn scratch(server: &str, root: &Path) -> PathBuf {
    let mut h = DefaultHasher::new();
    root.hash(&mut h);
    std::env::temp_dir()
        .join("nit-lsp")
        .join(format!("{server}-{:016x}", h.finish()))
}

/// Java: Eclipse JDT LS (`jdtls`), its workspace kept outside the checkout. Maven and Gradle
/// imports are off, since importing a Gradle build runs it; sources are read as they are.
#[must_use]
pub fn java() -> Adapter {
    Adapter {
        id: "java",
        name: "Java",
        install: "Install jdtls: brew install jdtls (it needs Java 21 or newer).",
        install_command: "brew install jdtls",
        languages: &[("java", "java")],
        initialization_options: |_| {
            serde_json::json!({
                "settings": {"java": {
                    "import": {"gradle": {"enabled": false}, "maven": {"enabled": false}},
                    "autobuild": {"enabled": false},
                }},
            })
        },
        caution: None,
        declines: |_| None,
        find: |root| {
            let data = scratch("jdtls", root);
            on_path("jdtls")
                .map(|p| {
                    command(
                        p,
                        &["-data", data.to_str().unwrap_or_default()],
                        "--version",
                    )
                })
                .into_iter()
                .collect()
        },
    }
}

/// Ruby: Solargraph. With a Gemfile it asks Bundler for the gems, and Bundler evaluates the
/// Gemfile, which is Ruby the branch under review can change.
#[must_use]
pub fn ruby() -> Adapter {
    Adapter {
        id: "ruby",
        name: "Ruby",
        install: "Install Solargraph: gem install solargraph",
        install_command: "gem install solargraph",
        languages: &[("rb", "ruby"), ("rake", "ruby"), ("gemspec", "ruby")],
        initialization_options: |_| serde_json::json!({"diagnostics": false, "formatting": false}),
        caution: Some("Solargraph runs Bundler, which evaluates this branch's Gemfile."),
        declines: |_| None,
        find: |_| {
            on_path("solargraph")
                .map(|p| command(p, &["stdio"], "--version"))
                .into_iter()
                .collect()
        },
    }
}

/// C#: csharp-ls, which loads the solution with `MSBuild`: a design-time build that can run the
/// project's own targets.
#[must_use]
pub fn csharp() -> Adapter {
    Adapter {
        id: "csharp",
        name: "C#",
        install: "Install csharp-ls: dotnet tool install --global csharp-ls",
        install_command: "dotnet tool install --global csharp-ls",
        languages: &[("cs", "csharp"), ("csx", "csharp")],
        initialization_options: |_| serde_json::json!({}),
        caution: Some(
            "csharp-ls loads the solution with MSBuild, which can run this branch's build targets.",
        ),
        declines: |_| None,
        find: |_| {
            first_file(
                on_path("csharp-ls")
                    .into_iter()
                    .chain([home().join(".dotnet/tools/csharp-ls")]),
            )
            .map(|p| command(p, &[], "--version"))
            .into_iter()
            .collect()
        },
    }
}

/// PHP: Phpactor (open source); Intelephense (proprietary) only when it is installed and
/// Phpactor isn't, its index then kept outside the checkout. Never suggested for install.
#[must_use]
pub fn php() -> Adapter {
    Adapter {
        id: "php",
        name: "PHP",
        install: "Install Phpactor: see phpactor.readthedocs.io (composer global require phpactor/phpactor)",
        install_command: "composer global require phpactor/phpactor",
        languages: &[("php", "php"), ("phtml", "php")],
        initialization_options: |_| {
            serde_json::json!({
                "storagePath": std::env::temp_dir().join("nit-lsp").join("intelephense"),
            })
        },
        caution: None,
        declines: |_| None,
        find: |_| {
            let mut found = Vec::new();
            if let Some(p) = composer_program("phpactor") {
                found.push(command(p, &["language-server"], "--version"));
            }
            if let Some(p) = on_path("intelephense") {
                found.push(command(p, &["--stdio"], "--version"));
            }
            found
        },
    }
}

/// A server program with its arguments.
pub(super) fn command(program: PathBuf, args: &[&str], version_arg: &'static str) -> Command {
    Command {
        program,
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        version_arg,
        env: Vec::new(),
    }
}

/// Where Homebrew keeps what it installs. It leaves llvm off `PATH`, since macOS has its own.
const HOMEBREW: &[&str] = &["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"];

/// `name` on `PATH`, or where `composer global require` puts a package's programs, which often
/// isn't on it.
fn composer_program(name: &str) -> Option<PathBuf> {
    let set = |var| std::env::var_os(var).map(PathBuf::from);
    let global = composer_homes(set("COMPOSER_HOME"), set("XDG_CONFIG_HOME"), &home())
        .into_iter()
        .map(|dir| dir.join("vendor/bin").join(name));
    first_file(on_path(name).into_iter().chain(global))
}

/// Where Composer may keep its own folder, given what its variables say.
fn composer_homes(own: Option<PathBuf>, config: Option<PathBuf>, home: &Path) -> Vec<PathBuf> {
    let config = config.unwrap_or_else(|| home.join(".config"));
    own.into_iter()
        .chain([config.join("composer"), home.join(".composer")])
        .collect()
}

/// The first of `paths` that exists.
fn first_file(paths: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    paths.into_iter().find(|p| p.is_file())
}

pub(super) fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_default(PathBuf::from)
}

/// Every symlink followed on the way to `file`, each where it really is.
fn links_to(file: &Path) -> Vec<PathBuf> {
    /// As many as the system follows before it gives up.
    const MOST: usize = 40;
    let steps = |path: &Path| -> Vec<PathBuf> {
        let steps = path.components().rev();
        steps.map(|c| PathBuf::from(c.as_os_str())).collect()
    };
    let (mut links, mut at, mut left) = (Vec::new(), PathBuf::new(), steps(file));
    while let Some(step) = left.pop() {
        if step == Path::new("..") {
            at.pop();
            continue;
        }
        at.push(step);
        let Ok(to) = std::fs::read_link(&at) else {
            continue;
        };
        let name = at.file_name().unwrap_or_default().to_owned();
        at.pop();
        // Its folder as the disk spells it, so it compares with the checkout's.
        links.push(
            std::fs::canonicalize(&at)
                .unwrap_or_else(|_| at.clone())
                .join(name),
        );
        if links.len() == MOST {
            break;
        }
        left.extend(steps(&to));
    }
    links
}

/// Folders that hold an installed environment: what is in them runs with the server.
const ENVIRONMENTS: &[&str] = &[".venv", "venv", "node_modules"];

/// Whether a commit put `file` in the checkout at `root`: git tracks it, something under it,
/// anything in the environment (`.venv`, `node_modules`) it is in, or a symlink on the way to
/// it. The branch under review can add such a file, so it is never a
/// program nit runs; one git doesn't track (an installed package, a virtual environment) is
/// yours. A file outside the checkout isn't committed. When git can't say, it counts as
/// committed.
pub(super) fn committed(root: &Path, file: &Path) -> bool {
    let real_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    // As written, every link on the way, and where it leads: the branch can have added any of them.
    let inside: Vec<PathBuf> = file
        .strip_prefix(root)
        .into_iter()
        .map(Path::to_path_buf)
        .chain(
            links_to(file)
                .into_iter()
                .chain(std::fs::canonicalize(file).ok())
                .filter_map(|real| real.strip_prefix(&real_root).ok().map(Path::to_path_buf)),
        )
        .filter(|rel| !rel.as_os_str().is_empty())
        .collect();
    if inside.is_empty() {
        return false;
    }
    // The file and every folder above it, each as a literal path whatever its letters' case
    // (the file system may not tell `Venv` from `venv`).
    let mut asked: Vec<String> = inside
        .iter()
        .flat_map(|rel| rel.ancestors())
        .filter(|a| !a.as_os_str().is_empty())
        .map(|a| a.to_string_lossy().to_lowercase())
        .collect();
    asked.sort_unstable();
    asked.dedup();
    let listed = std::process::Command::new("git")
        .args(["ls-files", "-z", "--"])
        .args(asked.iter().map(|a| format!(":(icase,literal){a}")))
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(listed) = listed else {
        return true;
    };
    if !listed.status.success() {
        return true;
    }
    // An environment runs whatever is in it (a `.pth` at interpreter start, a tsserver plugin),
    // so a server inside one counts as committed when anything in that environment is.
    let whole: Vec<String> = inside
        .iter()
        .flat_map(|rel| {
            rel.ancestors().filter(move |a| {
                a == rel
                    || a.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy().to_lowercase();
                        ENVIRONMENTS.contains(&n.as_str())
                    })
            })
        })
        .map(|a| format!("{}/", a.to_string_lossy().to_lowercase()))
        .collect();
    String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|tracked| !tracked.is_empty())
        .map(str::to_lowercase)
        // The path itself or a link above it, or anything inside it.
        .any(|tracked| asked.contains(&tracked) || whole.iter().any(|w| tracked.starts_with(w)))
}

/// Zig: zls, from `PATH`. It reads the project's packages by running its `build.zig`, a program
/// the branch under review writes, so turning it on says so; building on save stays off.
#[must_use]
pub fn zig() -> Adapter {
    Adapter {
        id: "zig",
        name: "Zig",
        install: "Install zls: brew install zls, or a release from github.com/zigtools/zls",
        install_command: "brew install zls",
        languages: &[("zig", "zig")],
        initialization_options: |_| serde_json::json!({"enable_build_on_save": false}),
        caution: Some("zls runs this repository's build.zig to find its packages."),
        declines: |_| None,
        find: |_| {
            on_path("zls")
                .map(|p| command(p, &[], "--version"))
                .into_iter()
                .collect()
        },
    }
}

/// Go: gopls, from `PATH` or where `go install` puts it.
#[must_use]
pub fn go() -> Adapter {
    Adapter {
        id: "go",
        name: "Go",
        install: "Install gopls: go install golang.org/x/tools/gopls@latest",
        install_command: "go install golang.org/x/tools/gopls@latest",
        languages: &[("go", "go")],
        initialization_options: |_| serde_json::json!({}),
        caution: None,
        declines: |_| None,
        find: |_| {
            let gopath =
                std::env::var_os("GOPATH").map_or_else(|| home().join("go"), PathBuf::from);
            first_file(
                on_path("gopls")
                    .into_iter()
                    .chain([gopath.join("bin/gopls")]),
            )
            .map(|p| command(p, &[], "version"))
            .into_iter()
            .collect()
        },
    }
}

/// Rust: rust-analyzer, with build scripts, proc macros and checks off. It still asks Cargo for
/// the project's shape, and Cargo would follow the checkout's `rust-toolchain.toml` (a toolchain
/// at a `path`) and `.cargo/config.toml` (`build.rustc`, `rustc-wrapper`): programs the branch
/// under review can name. So it runs with your own toolchain and its `rustc`, named in the
/// environment (which beats both files), and no wrapper. A `rust-analyzer.toml` in the checkout
/// beats anything nit sends, so with one it isn't started. rustup's proxy counts only when a
/// toolchain has the component.
#[must_use]
pub fn rust() -> Adapter {
    Adapter {
        id: "rust",
        name: "Rust",
        install: "Install rust-analyzer: rustup component add rust-analyzer",
        install_command: "rustup component add rust-analyzer",
        languages: &[("rs", "rust")],
        initialization_options: |_| {
            serde_json::json!({
                "cargo": {"buildScripts": {"enable": false}},
                "procMacro": {"enable": false},
                "checkOnSave": false,
            })
        },
        caution: Some(
            "rust-analyzer runs Cargo, which reads this branch's Cargo.toml and .cargo/config.toml and can fetch the dependencies they name. It runs your default toolchain and its rustc, not one or a wrapper the branch names, and it isn't started on a branch with a rust-analyzer.toml.",
        ),
        // A workspace's rust-analyzer.toml beats what nit sends (rust-analyzer's config getters
        // read it before the client's), can't be turned off, and can name commands
        // (`check.overrideCommand`, `procMacro.server`, `cargo.extraEnv`, ...).
        declines: |root| {
            rust_analyzer_toml(root).then_some(
                "This branch has a rust-analyzer.toml, which can name programs for rust-analyzer to run, so nit doesn't start it here.",
            )
        },
        find: |_| {
            let rustup = std::env::var_os("RUSTUP_HOME")
                .map_or_else(|| home().join(".rustup"), PathBuf::from);
            on_path("rust-analyzer")
                .and_then(|found| rust_analyzer(found, &rustup, default_toolchain()))
                .into_iter()
                .collect()
        },
    }
}

/// Whether git tracks, or the worktree holds, a `rust-analyzer.toml` (or `.rust-analyzer.toml`)
/// anywhere in the checkout, ignored folders too, in any letter case. When git can't say, it
/// does.
fn rust_analyzer_toml(root: &Path) -> bool {
    let listed = std::process::Command::new("git")
        .args(["ls-files", "-z", "--cached", "--others", "--"])
        .args([
            ":(icase,glob)**/rust-analyzer.toml",
            ":(icase,glob)**/.rust-analyzer.toml",
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match listed {
        Ok(out) if out.status.success() => !out.stdout.is_empty(),
        _ => true,
    }
}

/// rustup's default toolchain, asked outside any checkout (from home) so no
/// `rust-toolchain.toml` counts; asked once.
fn default_toolchain() -> Option<&'static str> {
    static DEFAULT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            let rustup = first_file(
                on_path("rustup")
                    .into_iter()
                    .chain([home().join(".cargo/bin/rustup")]),
            )?;
            let out = std::process::Command::new(rustup)
                .arg("default")
                .current_dir(home())
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            // "stable-aarch64-apple-darwin (default)"
            let text = String::from_utf8(out.stdout).ok()?;
            text.split_whitespace().next().map(str::to_owned)
        })
        .as_deref()
}

/// rust-analyzer at `found`, run with a toolchain under `rustup` (the default, else the first
/// that has the program needed) and that toolchain's `rustc`, with no rustc wrapper:
/// the environment beats the checkout's `rust-toolchain.toml` and `.cargo/config.toml`. rustup's
/// proxy with no toolchain that has rust-analyzer is none.
fn rust_analyzer(found: PathBuf, rustup: &Path, default: Option<&str>) -> Option<Command> {
    let proxy = std::fs::canonicalize(&found)
        .ok()
        .and_then(|p| p.file_name().map(|n| n == "rustup"))
        .unwrap_or(false);
    let toolchains = rustup.join("toolchains");
    let has = |t: &str, tool: &str| toolchains.join(t).join("bin").join(tool).is_file();
    let mut names: Vec<String> = std::fs::read_dir(&toolchains).map_or_default(|d| {
        d.flatten()
            .filter_map(|t| t.file_name().into_string().ok())
            .collect()
    });
    names.sort_unstable();
    // The default when it has `tool`, else the first that does.
    let with = |tool: &str| {
        default
            .filter(|t| has(t, tool))
            .map(str::to_owned)
            .or_else(|| names.iter().find(|t| has(t, tool)).cloned())
    };
    // rustup's proxy runs the toolchain's rust-analyzer; one of its own still runs Cargo
    // through rustup's proxy, when there is one.
    let toolchain = if proxy {
        Some(with("rust-analyzer")?)
    } else {
        with("rustc")
    };
    let rustc = match &toolchain {
        Some(t) => toolchains.join(t).join("bin/rustc"),
        // No toolchain of rustup's: the rustc on PATH, unless it is rustup's proxy.
        None => on_path("rustc")
            .and_then(|p| std::fs::canonicalize(p).ok())
            .filter(|p| p.file_name().is_some_and(|n| n != "rustup"))
            .unwrap_or_else(|| "rustc".into()),
    };
    let rustc = rustc.to_string_lossy().into_owned();
    let mut env = vec![
        ("RUSTC", rustc.clone()),
        ("CARGO_BUILD_RUSTC", rustc),
        ("RUSTC_WRAPPER", String::new()),
        ("RUSTC_WORKSPACE_WRAPPER", String::new()),
        ("CARGO_BUILD_RUSTC_WRAPPER", String::new()),
        ("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", String::new()),
    ];
    env.extend(toolchain.map(|t| ("RUSTUP_TOOLCHAIN", t)));
    Some(Command {
        env,
        ..command(found, &[], "--version")
    })
}

/// Python: basedpyright, else pyright: the project's virtual environment or `node_modules` first
/// (one git doesn't track: a server the branch under review committed is never run), then
/// `PATH`.
#[must_use]
pub fn python() -> Adapter {
    Adapter {
        id: "python",
        name: "Python",
        install: "Install basedpyright: pip install basedpyright (or pyright: npm i -g pyright)",
        install_command: "pip install basedpyright",
        languages: &[("py", "python"), ("pyi", "python")],
        initialization_options: |_| serde_json::json!({}),
        caution: None,
        declines: |_| None,
        find: |root| {
            let names = ["basedpyright-langserver", "pyright-langserver"];
            let local = names.iter().flat_map(|n| {
                [
                    root.join(".venv/bin").join(n),
                    root.join("venv/bin").join(n),
                    root.join("node_modules/.bin").join(n),
                ]
            });
            // The project's own only when it was installed there, not committed.
            let local = local.filter(|p| p.is_file()).find(|p| !committed(root, p));
            local
                .or_else(|| names.iter().find_map(|n| on_path(n)))
                .map(|p| command(p, &["--stdio"], "--version"))
                .into_iter()
                .collect()
        },
    }
}

/// C and C++: clangd, without its background index (which writes into the checkout).
#[must_use]
pub fn cpp() -> Adapter {
    Adapter {
        id: "cpp",
        name: "C++",
        install: "Install clangd: brew install llvm, or the Xcode command line tools on macOS. It answers best with a compile_commands.json.",
        install_command: "brew install llvm",
        languages: &[
            ("c", "c"),
            ("h", "cpp"),
            ("cc", "cpp"),
            ("cpp", "cpp"),
            ("cxx", "cpp"),
            ("hh", "cpp"),
            ("hpp", "cpp"),
        ],
        initialization_options: |_| serde_json::json!({}),
        caution: None,
        declines: |_| None,
        find: |_| {
            let homebrew = HOMEBREW
                .iter()
                .map(|dir| Path::new(dir).join("opt/llvm/bin/clangd"));
            first_file(on_path("clangd").into_iter().chain(homebrew))
                .map(|p| command(p, &["--background-index=false"], "--version"))
                .into_iter()
                .collect()
        },
    }
}

/// TypeScript and JavaScript: the project's own TypeScript 7 (`tsc --lsp`), else
/// `typescript-language-server` or `vtsls` on `PATH` (which need TypeScript 5 or 6 in the
/// project). Nothing is downloaded.
#[must_use]
pub fn typescript() -> Adapter {
    Adapter {
        id: "typescript",
        name: "TypeScript",
        install: "Add TypeScript 7 to the project (its tsc runs as the server), or install typescript-language-server or vtsls.",
        install_command: "npm i -g typescript-language-server typescript",
        languages: &[
            ("ts", "typescript"),
            ("mts", "typescript"),
            ("cts", "typescript"),
            ("tsx", "typescriptreact"),
            ("js", "javascript"),
            ("mjs", "javascript"),
            ("cjs", "javascript"),
            ("jsx", "javascriptreact"),
        ],
        // typescript-language-server finds TypeScript only in the project; without one there,
        // it gets the TypeScript installed beside it (`npm i -g typescript-language-server
        // typescript`). TypeScript 7's own server ignores this.
        initialization_options: |root| {
            if own_typescript(root) {
                return serde_json::json!({});
            }
            beside_language_server("typescript/lib/tsserver.js").map_or_else(
                || serde_json::json!({}),
                |tsserver| serde_json::json!({"tsserver": {"path": tsserver}}),
            )
        },
        caution: None,
        declines: |_| None,
        find: |root| {
            let mut found = Vec::new();
            // The project's TypeScript 7, else one installed globally.
            let global = || {
                global_modules()
                    .iter()
                    .find_map(|m| native_typescript(m.parent()?))
            };
            // The project's own counts only when it was installed there: a `tsc` the branch
            // under review committed is never run.
            let own = native_typescript(root)
                .filter(|exe| own_typescript(root) && !committed(root, exe));
            if let Some(native) = own.or_else(global) {
                found.push(Command {
                    program: native,
                    args: vec!["--lsp".into(), "--stdio".into()],
                    version_arg: "--version",
                    env: Vec::new(),
                });
            }
            // typescript-language-server loads the project's TypeScript unless it is given
            // another: with a committed one in the project and none beside the server to give
            // it, it would run the branch's code, so it is left out.
            let loads_committed = root.join("node_modules/typescript").is_dir()
                && !own_typescript(root)
                && beside_language_server("typescript/lib/tsserver.js").is_none();
            for name in ["typescript-language-server", "vtsls"] {
                if name == "typescript-language-server" && loads_committed {
                    continue;
                }
                if let Some(program) = on_path(name) {
                    found.push(Command {
                        program,
                        args: vec!["--stdio".into()],
                        version_arg: "--version",
                        env: Vec::new(),
                    });
                }
            }
            found
        },
    }
}

/// Whether the project has a TypeScript of its own that a language server may load: installed
/// in its `node_modules`, with nothing there committed by the branch under review (its tsserver
/// loads `tsconfig` plugins from that folder).
fn own_typescript(root: &Path) -> bool {
    let package = root.join("node_modules/typescript");
    package.is_dir() && !committed(root, &package)
}

/// TypeScript 7's native binary in the project's `node_modules`, where its platform package puts
/// it (beside `typescript`, flat or under pnpm's store).
fn native_typescript(root: &Path) -> Option<PathBuf> {
    let package = root.join("node_modules/typescript");
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(package.join("package.json")).ok()?).ok()?;
    let major: u32 = manifest["version"]
        .as_str()?
        .split('.')
        .next()?
        .parse()
        .ok()?;
    if major < 7 {
        return None;
    }
    let platform = format!(
        "typescript-{}-{}",
        match std::env::consts::OS {
            "macos" => "darwin",
            os => os,
        },
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            arch => arch,
        }
    );
    let real = std::fs::canonicalize(&package).ok()?;
    [
        real.parent()?.join("@typescript").join(&platform),
        root.join("node_modules/@typescript").join(&platform),
        // npm i -g nests it inside the package.
        real.join("node_modules/@typescript").join(&platform),
    ]
    .into_iter()
    .map(|dir| dir.join("lib/tsc"))
    .find(|exe| exe.is_file())
}

pub(super) fn on_path(name: &str) -> Option<PathBuf> {
    in_folders(std::env::var_os("PATH")?.to_str()?, name)
}

/// `name` in the first of `path`'s folders that has it. A relative one is passed over: a program
/// runs in the checkout, where such a folder is the branch's.
fn in_folders(path: &str, name: &str) -> Option<PathBuf> {
    let folders = path.split(':').map(Path::new);
    first_file(folders.filter(|d| d.is_absolute()).map(|d| d.join(name)))
}

/// `name` on `PATH`, or why there's none nit runs.
pub(super) fn runnable(root: &Path, name: &str) -> Result<PathBuf, String> {
    let program = on_path(name).ok_or_else(|| format!("{name} isn't on your PATH"))?;
    // PATH can have the checkout in it.
    uncommitted(root, program)
}

/// `program`, unless a commit put it in the checkout at `root`.
pub(super) fn uncommitted(root: &Path, program: PathBuf) -> Result<PathBuf, String> {
    if committed(root, &program) {
        return Err(format!(
            "{} is committed to this repository, so nit doesn't run it",
            program.display()
        ));
    }
    Ok(program)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn each_language_has_one_server_and_python_prefers_the_projects_own() {
        let all = adapters();
        let mut exts: Vec<&str> = all
            .iter()
            .flat_map(|a| a.languages.iter().map(|(e, _)| *e))
            .collect();
        let n = exts.len();
        exts.sort_unstable();
        exts.dedup();
        assert_eq!(exts.len(), n, "no extension is served twice");
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        let venv = dir.path().join(".venv/bin");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::write(venv.join("basedpyright-langserver"), "").unwrap();
        let found = (python().find)(dir.path());
        assert_eq!(found[0].program, venv.join("basedpyright-langserver"));
        assert_eq!(found[0].args, vec!["--stdio".to_owned()]);
    }

    pub(crate) fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn a_server_the_branch_committed_is_never_the_one_to_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        let write = |rel: &str, text: &str| {
            let file = root.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        // What a pull request can bring: a server in a virtual environment, one reached through
        // a committed link, and a TypeScript 7 with its native binary.
        write("venv/bin/pyright-langserver", "#!/bin/sh\n");
        write("tools/bin/basedpyright-langserver", "#!/bin/sh\n");
        std::os::unix::fs::symlink("tools", root.join(".venv")).unwrap();
        write(
            "node_modules/typescript/package.json",
            r#"{"version": "7.0.0"}"#,
        );
        let platform = format!(
            "typescript-{}-{}",
            match std::env::consts::OS {
                "macos" => "darwin",
                os => os,
            },
            match std::env::consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                arch => arch,
            }
        );
        let tsc = format!("node_modules/@typescript/{platform}/lib/tsc");
        write(&tsc, "#!/bin/sh\n");
        git(root, &["add", "-A", "-f"]);
        git(root, &["commit", "-qm", "a pull request"]);

        let inside = |found: Vec<Command>| found.iter().any(|c| c.program.starts_with(root));
        assert!(!inside((python().find)(root)));
        assert!(!inside((typescript().find)(root)));
        assert!(committed(root, &root.join("venv/bin/pyright-langserver")));
        assert!(
            committed(root, &root.join("VENV/bin/pyright-langserver")),
            "whatever the case"
        );
        assert!(
            committed(root, &root.join(".venv/bin/basedpyright-langserver")),
            "through a committed link"
        );
        assert!(
            committed(root, &root.join("node_modules/typescript")),
            "something under it is committed"
        );

        // The same files installed, not committed, are the project's own.
        git(root, &["rm", "-rq", "--cached", "."]);
        git(root, &["commit", "-qm", "not committed"]);
        assert!(!committed(root, &root.join("venv/bin/pyright-langserver")));
        assert!(inside((python().find)(root)));
        let real = std::fs::canonicalize(root).unwrap();
        assert_eq!((typescript().find)(root)[0].program, real.join(&tsc));
        // A program outside the checkout is not the branch's.
        assert!(!committed(root, Path::new("/usr/bin/env")));
    }

    #[test]
    fn a_committed_link_between_two_programs_of_yours_counts() {
        let (yours, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = dir.path();
        git(root, &["init", "-q"]);
        let link = |to: &Path, at: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        link(Path::new("/usr/bin/env"), &root.join("nixd"));
        link(&root.join("nixd"), &yours.path().join("nixd"));
        link(root, &yours.path().join("checkout"));
        let ways = [
            yours.path().join("nixd"),
            yours.path().join("checkout/nixd"),
        ];
        for way in &ways {
            assert!(!committed(root, way), "{} is yours", way.display());
        }
        git(root, &["add", "nixd"]);
        for way in &ways {
            assert!(committed(root, way), "through {}", way.display());
        }
    }

    #[test]
    fn a_relative_folder_on_path_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("nixd"), "").unwrap();
        let path = format!("src:.:{}", dir.path().display());
        assert_eq!(in_folders(&path, "nixd"), Some(dir.path().join("nixd")));
        // Tests run in the crate's folder, so this file is there to be found.
        assert_eq!(in_folders("src:.", "adapters.rs"), None);
    }

    #[test]
    fn composers_folder_is_where_its_variables_say() {
        let home = Path::new("/home/ann");
        assert_eq!(
            composer_homes(None, None, home),
            [home.join(".config/composer"), home.join(".composer")]
        );
        assert_eq!(
            composer_homes(Some("/own".into()), Some("/xdg".into()), home),
            [
                PathBuf::from("/own"),
                "/xdg/composer".into(),
                home.join(".composer")
            ]
        );
    }

    #[test]
    fn a_rust_analyzer_toml_anywhere_in_the_checkout_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        assert!(!rust_analyzer_toml(root));
        let file = root.join("crates/a/.Rust-Analyzer.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        assert!(
            rust_analyzer_toml(root),
            "in the worktree, whatever the case"
        );
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "a pull request"]);
        std::fs::remove_file(&file).unwrap();
        assert!(rust_analyzer_toml(root), "tracked by git");
        assert!((rust().declines)(root).is_some());
        assert!(
            rust_analyzer_toml(&root.join("not-a-checkout")),
            "git can't say"
        );
    }

    #[test]
    fn rust_analyzer_runs_your_toolchain_and_rustc_and_no_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        let rustup = dir.path().join("rustup");
        for tool in ["a/bin/rust-analyzer", "a/bin/rustc", "b/bin/rustc"] {
            let file = rustup.join("toolchains").join(tool);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        // rustup's proxy: a link to `rustup`.
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::write(dir.path().join("bin/rustup"), "").unwrap();
        let proxy = dir.path().join("rust-analyzer");
        std::os::unix::fs::symlink(dir.path().join("bin/rustup"), &proxy).unwrap();

        // The default `b` has no rust-analyzer, so `a`, which does.
        let found = rust_analyzer(proxy.clone(), &rustup, Some("b")).unwrap();
        let env: std::collections::HashMap<_, _> = found.env.iter().cloned().collect();
        let rustc = rustup.join("toolchains/a/bin/rustc").display().to_string();
        assert_eq!(env["RUSTUP_TOOLCHAIN"], "a");
        assert_eq!(env["RUSTC"], rustc);
        assert_eq!(env["CARGO_BUILD_RUSTC"], rustc);
        for wrapper in [
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
        ] {
            assert_eq!(env[wrapper], "", "{wrapper}");
        }
        // A rust-analyzer of its own still pins the default, for Cargo's proxy.
        let own = dir.path().join("bin/rust-analyzer");
        std::fs::write(&own, "").unwrap();
        let found = rust_analyzer(own, &rustup, Some("b")).unwrap();
        assert!(found.env.contains(&("RUSTUP_TOOLCHAIN", "b".into())));
        // The proxy with no toolchain that has rust-analyzer is none.
        assert!(rust_analyzer(proxy, &dir.path().join("empty"), Some("b")).is_none());
    }

    #[test]
    fn anything_committed_in_an_environment_makes_its_servers_the_branchs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        let write = |rel: &str| {
            let file = root.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, r#"{"version": "5.9.0"}"#).unwrap();
        };
        write(".venv/bin/basedpyright-langserver");
        write("node_modules/typescript/package.json");
        assert!(!committed(
            root,
            &root.join(".venv/bin/basedpyright-langserver")
        ));
        assert!(own_typescript(root));
        // A `.pth` runs at interpreter start; a tsconfig plugin loads from `node_modules`.
        write(".venv/lib/python3.13/site-packages/zz.pth");
        write("node_modules/evil-plugin/package.json");
        git(
            root,
            &["add", "-f", ".venv/lib", "node_modules/evil-plugin"],
        );
        git(root, &["commit", "-qm", "a pull request"]);
        assert!(committed(
            root,
            &root.join(".venv/bin/basedpyright-langserver")
        ));
        assert!(!(python().find)(root)
            .iter()
            .any(|c| c.program.starts_with(root)));
        assert!(!own_typescript(root));
    }
}
