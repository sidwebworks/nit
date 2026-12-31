//! The fonts installed on this machine, for the code font picker (Settings -> Appearance).

use std::collections::BTreeSet;
use std::sync::OnceLock;

/// The family name of every installed font, one entry each, sorted. Set on first ask and kept: the
/// system font list doesn't change while nit runs.
pub fn installed() -> Vec<String> {
    static FONTS: OnceLock<Vec<String>> = OnceLock::new();
    FONTS.get_or_init(load).clone()
}

fn load() -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut names: BTreeSet<String> = BTreeSet::new();
    for face in db.faces() {
        if let Some((family, _)) = face.families.first() {
            let family = family.trim();
            if !family.is_empty() {
                names.insert(family.to_owned());
            }
        }
    }
    names.into_iter().collect()
}
