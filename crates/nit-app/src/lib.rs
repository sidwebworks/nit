//! nit's own state on this machine, and the words it shares with the page: the wire types, ids,
//! the store, settings, the keychain, the licence, and what nit prints where it was started.
//! Nothing here knows about a repository or a review's code.
//!
//! The `testing` feature is for the tests of the crates built on this one: with it, settings
//! and secrets go to stand-ins in the temp folder, never to your config.toml or your keychain,
//! as they always do in this crate's own tests.

pub mod background;
pub mod clone;
pub mod conf;
pub mod env;
pub mod error;
pub mod fonts;
pub mod id;
pub mod keychain;
pub mod license;
pub mod progress;
pub mod store;
pub mod sync;
pub mod term;
pub mod text;
pub mod themes;
pub mod types;
#[cfg(any(test, feature = "testing"))]
pub mod typescript;
pub mod upgrade;

// What a release looks like on GitHub is spelled by hand in install.sh and scripts/compile.ts
// too: a test in crates/nit/src/app/release.rs checks they agree.
/// Where nit's releases live.
pub const REPO: &str = "sidwebworks/nit";
