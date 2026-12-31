//! The answers the server puts together itself, for the page's TypeScript: `crate::typescript`
//! writes them to `web/shared/server/nit.ts`, beside the daemon's.

use nit_app::typescript::Declarations;

pub(crate) fn declare(types: &mut Declarations) {
    super::ops::declare(types);
    types
        .add::<super::api::Problem>()
        .add::<super::code::MergeCheck>()
        .add::<super::code::Definitions>()
        .add::<super::code::ServerPlaces>()
        .add::<super::code::Hover>()
        .add::<super::code::References>()
        .add::<super::code::OutsideSource>()
        .add::<super::people::FileOwners>()
        .add::<super::people::FilePeople>()
        .add::<super::agent::KnownAgent>()
        .add::<super::settings::Asked<super::settings::AgentChoices>>()
        .add::<super::settings::Models>()
        .add::<super::settings::AiProviders>()
        .add::<super::settings::ProviderPreset>()
        .add::<super::settings::RepoAiEntry>()
        .add::<super::settings::RepoAiNow>()
        .add::<super::settings::RepoEntry>()
        .add::<super::shape::ReviewMap>()
        .add::<super::intel::IntelStatus>()
        .add::<super::languages::LanguageServers>()
        .add::<super::languages::ServerCheck>()
        .add::<super::languages::Saved>()
        .add::<super::plugins::PluginList>()
        .add::<super::plugins::PluginLog>()
        .add::<super::security::ScanAnswer>()
        .add::<super::security::Scanners>()
        .add::<nit_app::conf::page::Listing>()
        .add::<super::intel::Introduced>()
        .add::<super::conflicts::Conflicts>()
        .add::<super::conflicts::ConflictFile>()
        .add::<super::search::Removed>()
        .add::<super::drafts::Revert>()
        .add::<nit_ai::learned::Learned>()
        .add::<super::context::Context>()
        .add::<nit_ai::tools::execute::Executed>();
}
