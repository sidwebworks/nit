//! Writes the page's TypeScript for the answers nit puts together itself,
//! `web/shared/server/nit.ts`: the server's and the daemon's. It names both, so it is the top part.

use nit_app::typescript::{write_or_fail, Declarations};

const HEADER: &str = "// Written by `cargo test -p nit nit_ts` from crates/nit/src: change the Rust, never this file.\n";

#[test]
fn nit_ts_is_written_from_the_rust_types() {
    let mut types = Declarations::default();
    types
        .importing("./wire", &nit_app::types::wire::declarations())
        .importing("./code", &nit_code::navigate::page::declarations())
        .importing("./repo", &nit_repo::page::declarations());
    crate::server::typescript::declare(&mut types);
    types
        .add::<crate::daemon::launchpad::Bases>()
        .add::<crate::daemon::launchpad::Launchpad>()
        .add::<crate::daemon::launchpad::Waiting>()
        .add::<crate::daemon::license::LicenseStatus>()
        .add::<crate::daemon::update::AboutNit>()
        .add::<crate::daemon::operations::Operation>()
        .add::<crate::daemon::events::ClientFrame>()
        .add::<crate::daemon::events::ServerFrame>();
    write_or_fail(
        "web/shared/server/nit.ts",
        &format!("{HEADER}{}\n{}", types.imports(), types.written()),
    );
}
