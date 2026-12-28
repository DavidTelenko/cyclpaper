//! File access abstraction over directories and in-memory `.cycl` archives.
//!
//! All paths handed to a [`Store`] are normalized relative paths (see [`normalize_rel`]);
//! archives are read fully into memory and never extracted, so untrusted entry names cannot
//! touch the filesystem.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{Error, Result};

/// Upper bound for the total uncompressed size of an archive (zip bomb guard).
pub const MAX_ARCHIVE_BYTES: u64 = 1 << 30;

/// Normalizes a relative path: rejects absolute paths, drive prefixes, backslashes and `..`;
/// drops `.` and empty segments. Returns segments joined with `/`.
pub fn normalize_rel(path: &str) -> Result<String> {
    let unsafe_path = || Error::UnsafePath(path.to_owned());
    if path.is_empty() || path.starts_with('/') || path.contains(['\\', ':', '\0']) {
        return Err(unsafe_path());
    }
    let mut out = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => return Err(unsafe_path()),
            s => out.push(s),
        }
    }
    if out.is_empty() {
        return Err(unsafe_path());
    }
    Ok(out.join("/"))
}

/// Joins a normalized directory (may be empty) with an untrusted relative path.
pub fn join(dir: &str, rel: &str) -> Result<String> {
    let rel = normalize_rel(rel)?;
    Ok(if dir.is_empty() {
        rel
    } else {
        format!("{dir}/{rel}")
    })
}

/// Read-only file tree.
pub trait Store: Send + Sync + fmt::Debug {
    fn read(&self, path: &str) -> Result<Vec<u8>>;
    fn is_file(&self, path: &str) -> bool;
    fn is_dir(&self, path: &str) -> bool;
    /// Sorted names of the files directly inside directory `path` (`""` is the root).
    fn list(&self, path: &str) -> Vec<String>;
    /// Human readable location of `path` for messages.
    fn display(&self, path: &str) -> String;
}

/// Filesystem directory store. Resolved paths must stay inside the root (symlinks included).
#[derive(Debug, Clone)]
pub struct DirStore {
    root: PathBuf,
}

impl DirStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let full = if path.is_empty() {
            self.root.clone()
        } else {
            self.root.join(path)
        };
        let canon = full.canonicalize().ok()?;
        let root = self.root.canonicalize().ok()?;
        canon.starts_with(&root).then_some(canon)
    }
}

impl Store for DirStore {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        let full = self
            .resolve(path)
            .filter(|p| p.is_file())
            .ok_or_else(|| Error::NotFound(self.display(path)))?;
        std::fs::read(&full).map_err(|source| Error::Io {
            path: self.display(path),
            source,
        })
    }

    fn is_file(&self, path: &str) -> bool {
        self.resolve(path).is_some_and(|p| p.is_file())
    }

    fn is_dir(&self, path: &str) -> bool {
        self.resolve(path).is_some_and(|p| p.is_dir())
    }

    fn list(&self, path: &str) -> Vec<String> {
        let Some(dir) = self.resolve(path).filter(|p| p.is_dir()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        names
    }

    fn display(&self, path: &str) -> String {
        self.root.join(path).display().to_string()
    }
}

/// In-memory archive contents keyed by normalized path.
#[derive(Debug, Clone, Default)]
pub struct MemStore {
    label: String,
    files: BTreeMap<String, Vec<u8>>,
}

impl MemStore {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            files: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, path: &str, bytes: Vec<u8>) -> Result<()> {
        self.files.insert(normalize_rel(path)?, bytes);
        Ok(())
    }

    /// Reads a ZIP archive into memory, rejecting unsafe entry names, symlinks, duplicate
    /// entries and archives exceeding [`MAX_ARCHIVE_BYTES`].
    pub fn from_zip(label: impl Into<String>, bytes: &[u8]) -> Result<Self> {
        let label = label.into();
        let err = |message: String| Error::Archive {
            path: label.clone(),
            message,
        };
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| err(format!("not a ZIP archive: {e}")))?;
        let mut files = BTreeMap::new();
        let mut total = 0u64;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| err(e.to_string()))?;
            let raw = String::from_utf8_lossy(entry.name_raw()).into_owned();
            if entry.is_symlink() {
                return Err(err(format!("symlink entry `{raw}` is not allowed")));
            }
            let name = normalize_rel(raw.trim_end_matches('/'))?;
            if entry.is_dir() {
                continue;
            }
            let remaining = MAX_ARCHIVE_BYTES - total;
            let mut data = Vec::new();
            (&mut entry)
                .take(remaining + 1)
                .read_to_end(&mut data)
                .map_err(|e| err(format!("`{raw}`: {e}")))?;
            total += data.len() as u64;
            if total > MAX_ARCHIVE_BYTES {
                return Err(err(format!(
                    "uncompressed size exceeds {MAX_ARCHIVE_BYTES} bytes"
                )));
            }
            if files.insert(name, data).is_some() {
                return Err(err(format!("duplicate entry `{raw}`")));
            }
        }
        Ok(Self { label, files })
    }

    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }
}

impl Store for MemStore {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| Error::NotFound(self.display(path)))
    }

    fn is_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    fn is_dir(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        path.is_empty() || self.files.keys().any(|k| k.starts_with(&prefix))
    }

    fn list(&self, path: &str) -> Vec<String> {
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        self.files
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter(|rest| !rest.contains('/'))
            .map(str::to_owned)
            .collect()
    }

    fn display(&self, path: &str) -> String {
        format!("{}!/{path}", self.label)
    }
}

/// A directory view inside a store.
#[derive(Debug, Clone)]
pub struct Root {
    store: Arc<dyn Store>,
    dir: String,
}

impl Root {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self {
            store,
            dir: String::new(),
        }
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// Store-relative path of `rel` (validated).
    pub fn path(&self, rel: &str) -> Result<String> {
        join(&self.dir, rel)
    }

    pub fn read(&self, rel: &str) -> Result<Vec<u8>> {
        self.store.read(&self.path(rel)?)
    }

    pub fn is_file(&self, rel: &str) -> bool {
        self.path(rel).is_ok_and(|p| self.store.is_file(&p))
    }

    pub fn is_dir(&self, rel: &str) -> bool {
        self.path(rel).is_ok_and(|p| self.store.is_dir(&p))
    }

    /// File names directly inside this directory.
    pub fn list(&self) -> Vec<String> {
        self.store.list(&self.dir)
    }

    pub fn sub(&self, rel: &str) -> Result<Root> {
        Ok(Self {
            store: Arc::clone(&self.store),
            dir: self.path(rel)?,
        })
    }

    /// Display string for `rel` (falls back to the raw string for unsafe paths).
    pub fn display(&self, rel: &str) -> String {
        match self.path(rel) {
            Ok(p) => self.store.display(&p),
            Err(_) => self.store.display(&format!("{}/{rel}", self.dir)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn normalizes_and_rejects() {
        assert_eq!(normalize_rel("./a//b/./c.png").unwrap(), "a/b/c.png");
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../../x",
            "C:/x",
            "a\\b",
            ".",
            "a/..",
        ] {
            assert!(normalize_rel(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    fn zip_with(names: &[&str]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for n in names {
            w.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(n.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn mem_store_reads_zip() {
        let s = MemStore::from_zip(
            "a.cycl",
            &zip_with(&["pack.json", "variants/day/scene.png"]),
        )
        .unwrap();
        assert!(s.is_file("pack.json"));
        assert!(s.is_dir("variants/day"));
        assert!(!s.is_dir("variants/da"));
        assert_eq!(
            s.read("variants/day/scene.png").unwrap(),
            b"variants/day/scene.png"
        );
        assert_eq!(s.display("x"), "a.cycl!/x");
        assert_eq!(s.list(""), vec!["pack.json"]);
        assert_eq!(s.list("variants/day"), vec!["scene.png"]);
    }

    #[test]
    fn mem_store_rejects_traversal() {
        for bad in ["../evil", "/abs", "a/../../b", "C:/win"] {
            let e = MemStore::from_zip("a.cycl", &zip_with(&[bad])).unwrap_err();
            assert!(matches!(e, Error::UnsafePath(_)), "{bad}: {e}");
        }
        assert!(MemStore::from_zip("a.cycl", b"not a zip").is_err());
    }

    #[test]
    fn root_views() {
        let mut m = MemStore::new("m");
        m.insert("v/day/manifest.json", b"{}".to_vec()).unwrap();
        let r = Root::new(Arc::new(m)).sub("v").unwrap().sub("day").unwrap();
        assert_eq!(r.read("manifest.json").unwrap(), b"{}");
        assert!(r.read("../day/manifest.json").is_err());
    }

    #[test]
    fn dir_store_blocks_symlink_escape() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"x").unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("ok"), b"y").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path().join("secret"), root.path().join("link"))
            .unwrap();
        let s = DirStore::new(root.path());
        assert_eq!(s.read("ok").unwrap(), b"y");
        assert!(s.read("link").is_err());
    }
}
