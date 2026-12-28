//! Locating and loading scenes and packs from directories, manifests and `.cycl` archives.
//!
//! Entry resolution: a loader checks for `pack.json` first, then `manifest.json`, then a single
//! `*.cycle.json`. Pack variants live in `variants_dir/<name>/` or `variants_dir/<name>.cycl`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::animator::Animator;
use crate::image::{IndexedImage, MAX_COLORS};
use crate::manifest::{CycleManifest, DEFAULT_IMAGE, DEFAULT_MANIFEST};
use crate::pack::{PACK_FILE, PackManifest};
use crate::store::{DirStore, MemStore, Root, normalize_rel};
use crate::validate::{Severity, check_cycles};
use crate::{Error, Result};

pub const ARCHIVE_EXT: &str = "cycl";
pub const SCENE_SUFFIX: &str = ".cycle.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Pack,
    Scene,
}

/// Resolved root entry point of a bundle.
#[derive(Debug, Clone)]
pub struct Entry {
    pub root: Root,
    /// Manifest file name relative to `root`.
    pub file: String,
    pub kind: EntryKind,
    /// True when the bundle is a `.cycl` archive.
    pub archived: bool,
}

fn is_archive(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == ARCHIVE_EXT)
}

/// Opens a `.cycl` file as an in-memory root.
pub fn open_archive(label: &str, bytes: &[u8]) -> Result<Root> {
    Ok(Root::new(Arc::new(MemStore::from_zip(label, bytes)?)))
}

/// Finds the entry manifest inside a root directory.
pub fn find_entry(root: &Root) -> Result<(String, EntryKind)> {
    if root.is_file(PACK_FILE) {
        return Ok((PACK_FILE.to_owned(), EntryKind::Pack));
    }
    if root.is_file(DEFAULT_MANIFEST) {
        return Ok((DEFAULT_MANIFEST.to_owned(), EntryKind::Scene));
    }
    let scenes: Vec<String> = root
        .list()
        .into_iter()
        .filter(|n| n.ends_with(SCENE_SUFFIX))
        .collect();
    match scenes.as_slice() {
        [one] => Ok((one.clone(), EntryKind::Scene)),
        [] => Err(Error::NotFound(format!(
            "{} (no {PACK_FILE}, {DEFAULT_MANIFEST} or *{SCENE_SUFFIX})",
            root.display("")
        ))),
        many => Err(Error::invalid(
            root.display(""),
            format!(
                "ambiguous entry: several scene manifests ({}); pass one explicitly",
                many.join(", ")
            ),
        )),
    }
}

/// Resolves a user supplied path (directory, `.cycl`, `pack.json` or scene manifest).
pub fn locate(path: &Path) -> Result<Entry> {
    let display = path.display().to_string();
    if path.is_dir() {
        let root = Root::new(Arc::new(DirStore::new(path)));
        let (file, kind) = find_entry(&root)?;
        return Ok(Entry {
            root,
            file,
            kind,
            archived: false,
        });
    }
    if !path.is_file() {
        return Err(Error::NotFound(display));
    }
    if is_archive(path) {
        let bytes = std::fs::read(path).map_err(|source| Error::Io {
            path: display.clone(),
            source,
        })?;
        let root = open_archive(&display, &bytes)?;
        let (file, kind) = find_entry(&root)?;
        return Ok(Entry {
            root,
            file,
            kind,
            archived: true,
        });
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = path
        .file_name()
        .and_then(|f| f.to_str())
        .ok_or_else(|| Error::invalid(&display, "file name is not valid UTF-8"))?
        .to_owned();
    let root = Root::new(Arc::new(DirStore::new(parent)));
    let bytes = root.read(&file)?;
    let kind = if file == PACK_FILE || crate::json::has_top_level_key(&display, &bytes, "variants")?
    {
        EntryKind::Pack
    } else {
        EntryKind::Scene
    };
    Ok(Entry {
        root,
        file,
        kind,
        archived: false,
    })
}

/// Where a pack variant's scene lives.
#[derive(Debug, Clone)]
pub struct VariantSource {
    pub root: Root,
    pub manifest: String,
    /// True when the variant is a nested mono-layer `.cycl`.
    pub archived: bool,
}

/// Checks that a variant name is a single safe path segment.
pub fn check_variant_name(name: &str) -> Result<()> {
    if normalize_rel(name).ok().as_deref() == Some(name) && !name.contains('/') {
        Ok(())
    } else {
        Err(Error::UnsafePath(name.to_owned()))
    }
}

/// Resolves the directory (or nested archive) holding variant `name`.
pub fn variant_source(pack_root: &Root, pack: &PackManifest, name: &str) -> Result<VariantSource> {
    check_variant_name(name)?;
    let entry = pack.variants.get(name).ok_or_else(|| {
        Error::invalid(
            pack_root.display(PACK_FILE),
            format!("unknown variant `{name}`"),
        )
    })?;
    let dir = pack_root.sub(&pack.variants_dir)?;
    if dir.is_dir(name) {
        return Ok(VariantSource {
            root: dir.sub(name)?,
            manifest: entry.manifest.clone(),
            archived: false,
        });
    }
    let archive = format!("{name}.{ARCHIVE_EXT}");
    if dir.is_file(&archive) {
        let label = dir.display(&archive);
        let root = open_archive(&label, &dir.read(&archive)?)?;
        if root.is_file(PACK_FILE) {
            return Err(Error::invalid(
                label,
                "nested packs are not supported; variant archives must be mono-layer",
            ));
        }
        let manifest = if root.is_file(&entry.manifest) {
            entry.manifest.clone()
        } else {
            DEFAULT_MANIFEST.to_owned()
        };
        return Ok(VariantSource {
            root,
            manifest,
            archived: true,
        });
    }
    Err(Error::NotFound(format!(
        "variant `{name}`: neither {} nor {}",
        dir.display(name),
        dir.display(&archive)
    )))
}

/// A loaded single scene.
#[derive(Debug, Clone)]
pub struct Scene {
    pub manifest: CycleManifest,
    pub image: IndexedImage,
    /// Display location of the manifest.
    pub location: String,
}

impl Scene {
    /// Loads a manifest and its image, rejecting out-of-bounds ranges.
    pub fn load(root: &Root, file: &str) -> Result<Self> {
        Self::load_with_shared(root, file, None)
    }

    /// Loads a scene, falling back to `shared_image` when the variant omits its own default image.
    pub(crate) fn load_with_shared(
        root: &Root,
        file: &str,
        shared_image: Option<&IndexedImage>,
    ) -> Result<Self> {
        let location = root.display(file);
        let manifest = CycleManifest::parse(&location, &root.read(file)?)?;
        let mut image = if root.is_file(&manifest.image) {
            let image_path = root.display(&manifest.image);
            IndexedImage::decode(&image_path, &root.read(&manifest.image)?)?
        } else if let Some(shared) = shared_image
            && manifest.image == DEFAULT_IMAGE
        {
            shared.clone()
        } else {
            let image_path = root.display(&manifest.image);
            IndexedImage::decode(&image_path, &root.read(&manifest.image)?)?
        };
        if let Some(pal) = &manifest.palette {
            if pal.is_empty() || pal.len() > MAX_COLORS {
                return Err(Error::invalid(
                    &location,
                    format!(
                        "palette override must have 1..={MAX_COLORS} colors, got {}",
                        pal.len()
                    ),
                ));
            }
            image.palette = pal.iter().map(|&[r, g, b]| [r, g, b, 255]).collect();
            if let Some(&max) = image.pixels.iter().max()
                && usize::from(max) >= image.palette.len()
            {
                return Err(Error::invalid(
                    &location,
                    format!(
                        "pixel index {max} exceeds the {}-color palette override",
                        image.palette.len()
                    ),
                ));
            }
        }
        if let Some(issue) = check_cycles(&manifest, image.palette.len())
            .into_iter()
            .find(|i| i.severity == Severity::Error)
        {
            return Err(Error::invalid(&location, issue.message));
        }
        Ok(Self {
            manifest,
            image,
            location,
        })
    }

    /// Fresh animator at time zero.
    pub fn animator(&self) -> Animator {
        Animator::new(
            &self.image.palette,
            &self.manifest.cycles,
            self.manifest.blend_mode,
        )
    }
}

/// A loaded multi-variant pack.
#[derive(Debug, Clone)]
pub struct Pack {
    pub manifest: PackManifest,
    pub variants: BTreeMap<String, Scene>,
    pub location: String,
}

impl Pack {
    pub fn load(root: &Root, file: &str) -> Result<Self> {
        let location = root.display(file);
        let manifest = PackManifest::parse(&location, &root.read(file)?)?;
        if !manifest.variants.contains_key(&manifest.default_variant) {
            return Err(Error::invalid(
                &location,
                format!(
                    "default_variant `{}` is not a variant",
                    manifest.default_variant
                ),
            ));
        }
        let shared_image = match &manifest.image {
            Some(path) => {
                let image_loc = root.display(path);
                Some(IndexedImage::decode(&image_loc, &root.read(path)?)?)
            }
            None => None,
        };
        let variants = manifest
            .variants
            .keys()
            .map(|name| {
                let src = variant_source(root, &manifest, name)?;
                Ok((
                    name.clone(),
                    Scene::load_with_shared(&src.root, &src.manifest, shared_image.as_ref())?,
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            manifest,
            variants,
            location,
        })
    }

    /// Variant by name, or the default variant.
    pub fn variant(&self, name: Option<&str>) -> Result<(&str, &Scene)> {
        let name = name.unwrap_or(&self.manifest.default_variant);
        self.variants
            .get_key_value(name)
            .map(|(k, v)| (k.as_str(), v))
            .ok_or_else(|| {
                Error::invalid(
                    &self.location,
                    format!(
                        "unknown variant `{name}` (available: {})",
                        self.variants.keys().cloned().collect::<Vec<_>>().join(", ")
                    ),
                )
            })
    }
}

/// Either a scene or a pack.
#[derive(Debug, Clone)]
pub enum Bundle {
    Scene(Scene),
    Pack(Pack),
}

impl Bundle {
    pub fn load_entry(entry: &Entry) -> Result<Self> {
        Ok(match entry.kind {
            EntryKind::Pack => Self::Pack(Pack::load(&entry.root, &entry.file)?),
            EntryKind::Scene => Self::Scene(Scene::load(&entry.root, &entry.file)?),
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_entry(&locate(path)?)
    }

    /// Scene to display: the requested/default variant for packs; scenes reject `--variant`.
    pub fn scene(&self, variant: Option<&str>) -> Result<(Option<&str>, &Scene)> {
        match self {
            Self::Pack(p) => p.variant(variant).map(|(n, s)| (Some(n), s)),
            Self::Scene(s) => match variant {
                Some(v) => Err(Error::invalid(
                    &s.location,
                    format!("`{v}`: variants are only available for packs"),
                )),
                None => Ok((None, s)),
            },
        }
    }
}
