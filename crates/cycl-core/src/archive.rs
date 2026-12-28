//! Building `.cycl` (ZIP) archives from scene or pack directories.
//!
//! Only referenced files (manifests and images) are archived, entries are sorted and timestamps
//! fixed, so archives are reproducible. Variants stored as nested mono-layer `.cycl` archives are
//! flattened into `variants_dir/<name>/`.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::Path;

use crate::loader::{Bundle, EntryKind, locate, variant_source};
use crate::manifest::{CycleManifest, DEFAULT_IMAGE, DEFAULT_MANIFEST};
use crate::pack::{PACK_FILE, PackManifest};
use crate::store::{Root, join};
use crate::{Error, Result};

pub const SCHEMA_DIR: &str = "schemas";
pub const SCHEMA_SUFFIX: &str = ".schema.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Compression {
    Store,
    #[default]
    Deflate,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    pub compression: Compression,
    /// Bundle `*.schema.json` files from the root and `schemas/` when present.
    pub include_schema: bool,
}

#[derive(Debug, Clone)]
pub struct Built {
    pub kind: EntryKind,
    /// Archive entry names in archive order.
    pub entries: Vec<String>,
    pub bytes: Vec<u8>,
}

fn add_scene(
    files: &mut BTreeMap<String, Vec<u8>>,
    src: &Root,
    manifest_file: &str,
    target_dir: &str,
    target_manifest: &str,
    has_shared_image: bool,
) -> Result<()> {
    let raw = src.read(manifest_file)?;
    let manifest = CycleManifest::parse(&src.display(manifest_file), &raw)?;
    files.insert(join(target_dir, target_manifest)?, raw);
    if src.is_file(&manifest.image) || !(has_shared_image && manifest.image == DEFAULT_IMAGE) {
        files.insert(
            join(target_dir, &manifest.image)?,
            src.read(&manifest.image)?,
        );
    }
    Ok(())
}

fn add_schemas(files: &mut BTreeMap<String, Vec<u8>>, root: &Root) -> Result<()> {
    for name in root
        .list()
        .into_iter()
        .filter(|n| n.ends_with(SCHEMA_SUFFIX))
    {
        files.insert(join("", &name)?, root.read(&name)?);
    }
    if root.is_dir(SCHEMA_DIR) {
        let dir = root.sub(SCHEMA_DIR)?;
        for name in dir.list() {
            files.insert(join(SCHEMA_DIR, &name)?, dir.read(&name)?);
        }
    }
    Ok(())
}

/// Collects archive entries for the bundle rooted at `dir`.
pub fn collect(dir: &Path, opts: BuildOptions) -> Result<(EntryKind, BTreeMap<String, Vec<u8>>)> {
    if !dir.is_dir() {
        return Err(Error::invalid(
            dir.display().to_string(),
            "expected a scene or pack directory",
        ));
    }
    let entry = locate(dir)?;
    // Full load guarantees the archive will be loadable (images decode, ranges in bounds).
    Bundle::load_entry(&entry)?;
    let root = &entry.root;
    let mut files = BTreeMap::new();
    match entry.kind {
        EntryKind::Scene => add_scene(&mut files, root, &entry.file, "", DEFAULT_MANIFEST, false)?,
        EntryKind::Pack => {
            let raw = root.read(&entry.file)?;
            let pack = PackManifest::parse(&root.display(&entry.file), &raw)?;
            files.insert(PACK_FILE.to_owned(), raw);
            if let Some(shared) = &pack.image {
                files.insert(join("", shared)?, root.read(shared)?);
            }
            for (name, variant) in &pack.variants {
                let src = variant_source(root, &pack, name)?;
                let target = join(&pack.variants_dir, name)?;
                add_scene(
                    &mut files,
                    &src.root,
                    &src.manifest,
                    &target,
                    &variant.manifest,
                    pack.image.is_some(),
                )?;
            }
        }
    }
    if opts.include_schema {
        add_schemas(&mut files, root)?;
    }
    Ok((entry.kind, files))
}

/// Writes entries into a deterministic ZIP archive.
pub fn write_zip(files: &BTreeMap<String, Vec<u8>>, compression: Compression) -> Result<Vec<u8>> {
    let err = |e: &dyn std::fmt::Display| Error::Archive {
        path: "<output>".into(),
        message: e.to_string(),
    };
    let method = match compression {
        Compression::Store => zip::CompressionMethod::Stored,
        Compression::Deflate => zip::CompressionMethod::Deflated,
    };
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        w.start_file(name.as_str(), options).map_err(|e| err(&e))?;
        w.write_all(bytes).map_err(|e| err(&e))?;
    }
    Ok(w.finish().map_err(|e| err(&e))?.into_inner())
}

/// Builds a `.cycl` archive in memory.
pub fn build(dir: &Path, opts: BuildOptions) -> Result<Built> {
    let (kind, files) = collect(dir, opts)?;
    let bytes = write_zip(&files, opts.compression)?;
    Ok(Built {
        kind,
        entries: files.into_keys().collect(),
        bytes,
    })
}
