//! Plugins bundled with nit: their sources are part of the binary and they are read-only. They
//! are listed apart from your own (`Plugins::core_plugins`).

/// One bundled plugin and its files, keyed by their path in the plugin folder.
pub(crate) struct CorePlugin {
    pub name: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

impl CorePlugin {
    pub(crate) fn file(&self, path: &str) -> Option<&'static str> {
        self.files
            .iter()
            .find_map(|(name, source)| (*name == path).then_some(*source))
    }
}

/// Bundled plugins, in the order they are listed. Scanners keep nit's scanner order.
pub(crate) const CORE: &[CorePlugin] = &[
    CorePlugin {
        name: "trivy",
        files: &[("plugin.lua", include_str!("../core/trivy/plugin.lua"))],
    },
    CorePlugin {
        name: "semgrep",
        files: &[("plugin.lua", include_str!("../core/semgrep/plugin.lua"))],
    },
    CorePlugin {
        name: "osv-scanner",
        files: &[("plugin.lua", include_str!("../core/osv-scanner/plugin.lua"))],
    },
    CorePlugin {
        name: "gitleaks",
        files: &[("plugin.lua", include_str!("../core/gitleaks/plugin.lua"))],
    },
    CorePlugin {
        name: "grype",
        files: &[("plugin.lua", include_str!("../core/grype/plugin.lua"))],
    },
    CorePlugin {
        name: "snyk",
        files: &[("plugin.lua", include_str!("../core/snyk/plugin.lua"))],
    },
    CorePlugin {
        name: "github",
        files: &[
            ("plugin.lua", include_str!("../core/github/plugin.lua")),
            ("api.lua", include_str!("../core/github/api.lua")),
        ],
    },
];

/// A bundled plugin by its name.
pub(crate) fn find(name: &str) -> Option<&'static CorePlugin> {
    CORE.iter().find(|p| p.name == name)
}

/// Every bundled plugin's entry file is there for reading.
#[cfg(test)]
#[test]
fn every_core_plugin_has_an_entry_file() {
    for plugin in CORE {
        assert!(plugin.file("plugin.lua").is_some(), "{}", plugin.name);
    }
}
