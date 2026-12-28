//! JSON Schemas generated from the data model (checked in under `schemas/`).

use crate::manifest::{CYCLE_SCHEMA_URL, CycleManifest};
use crate::pack::{PACK_SCHEMA_URL, PackManifest};

fn render<T: schemars::JsonSchema>(id: &str) -> String {
    let mut schema = schemars::schema_for!(T);
    schema.insert("$id".into(), id.into());
    serde_json::to_string_pretty(&schema).unwrap_or_default() + "\n"
}

/// Schema for `*.cycle.json` / `manifest.json`.
pub fn cycle_manifest_schema() -> String {
    render::<CycleManifest>(CYCLE_SCHEMA_URL)
}

/// Schema for `pack.json`.
pub fn pack_schema() -> String {
    render::<PackManifest>(PACK_SCHEMA_URL)
}

/// `(file name, contents)` of every published schema.
pub fn all() -> [(&'static str, String); 2] {
    [
        ("color-cycle-manifest-v1.json", cycle_manifest_schema()),
        ("color-cycle-pack-v1.json", pack_schema()),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// Pins checked-in schemas to the code. Regenerate with `UPDATE_SCHEMAS=1 cargo test`.
    #[test]
    fn checked_in_schemas_are_current() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let update = std::env::var_os("UPDATE_SCHEMAS").is_some();
        for (name, contents) in super::all() {
            let path = dir.join(name);
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &contents).unwrap();
            }
            let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            assert_eq!(
                on_disk, contents,
                "{name} is stale; run UPDATE_SCHEMAS=1 cargo test"
            );
        }
    }
}
