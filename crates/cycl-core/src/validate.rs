//! Structural validation of scenes, packs and `.cycl` archives.
//!
//! Validation never stops at the first problem: every issue is collected into a [`Report`].
//! Archives are inspected in memory; unsafe entry names fail the whole archive.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::Serialize;

use crate::image::{ImageHeader, IndexedImage, MAX_COLORS};
use crate::loader::{EntryKind, check_variant_name, locate, variant_source};
use crate::manifest::{CycleManifest, DEFAULT_IMAGE};
use crate::pack::PackManifest;
use crate::store::{Root, normalize_rel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub location: String,
    pub message: String,
}

impl Issue {
    fn new(severity: Severity, location: impl Into<String>, message: impl ToString) -> Self {
        Self {
            severity,
            location: location.into(),
            message: message.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Fully decode images: verify pixel indices, unused spans and variant size parity.
    pub check_images: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub target: String,
    pub kind: Option<EntryKind>,
    pub archived: bool,
    pub variants: Vec<String>,
    pub issues: Vec<Issue>,
}

impl Report {
    pub fn errors(&self) -> usize {
        self.count(Severity::Error)
    }

    pub fn warnings(&self) -> usize {
        self.count(Severity::Warning)
    }

    fn count(&self, s: Severity) -> usize {
        self.issues.iter().filter(|i| i.severity == s).count()
    }

    /// Passed when there are no errors (and no warnings in strict mode).
    pub fn passed(&self, strict: bool) -> bool {
        self.errors() == 0 && (!strict || self.warnings() == 0)
    }

    fn error(&mut self, location: impl Into<String>, message: impl ToString) {
        self.issues
            .push(Issue::new(Severity::Error, location, message));
    }

    fn warn(&mut self, location: impl Into<String>, message: impl ToString) {
        self.issues
            .push(Issue::new(Severity::Warning, location, message));
    }
}

/// Manifest-level cycle checks against a palette of `palette_len` colors. Locations are
/// relative (`cycles[i]`); callers prefix them.
pub fn check_cycles(manifest: &CycleManifest, palette_len: usize) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut push = |s, loc: String, msg: String| issues.push(Issue::new(s, loc, msg));
    if manifest.fps_hint == 0 {
        push(
            Severity::Error,
            "fps_hint".into(),
            "fps_hint must be > 0".into(),
        );
    }
    let mut names = HashSet::new();
    for (i, c) in manifest.cycles.iter().enumerate() {
        let loc = format!("cycles[{i}] ({})", c.label(i));
        if c.start > c.end {
            push(
                Severity::Error,
                loc.clone(),
                format!("start {} > end {}", c.start, c.end),
            );
        }
        if usize::from(c.end) >= palette_len {
            push(
                Severity::Error,
                loc.clone(),
                format!(
                    "end {} out of bounds for a {palette_len}-color palette",
                    c.end
                ),
            );
        }
        if !c.rate_hz.is_finite() || c.rate_hz < 0.0 {
            push(
                Severity::Error,
                loc.clone(),
                format!("rate_hz must be a finite number >= 0, got {}", c.rate_hz),
            );
        } else if c.rate_hz == 0.0 {
            push(
                Severity::Warning,
                loc.clone(),
                "rate_hz is 0; cycle is inactive".into(),
            );
        }
        if let Some(n) = &c.name
            && !names.insert(n.as_str())
        {
            push(
                Severity::Warning,
                loc.clone(),
                format!("duplicate cycle name `{n}`"),
            );
        }
        for (j, o) in manifest.cycles.iter().enumerate().take(i) {
            if c.start <= o.end && o.start <= c.end && c.rate_hz != 0.0 && o.rate_hz != 0.0 {
                push(
                    Severity::Warning,
                    loc.clone(),
                    format!(
                        "range {}..={} overlaps cycles[{j}] ({}) {}..={}",
                        c.start,
                        c.end,
                        o.label(j),
                        o.start,
                        o.end
                    ),
                );
            }
        }
    }
    issues
}

/// Pixel-level checks (requires a full decode).
fn check_pixels(report: &mut Report, loc: &str, manifest: &CycleManifest, image: &IndexedImage) {
    let used = image.index_usage();
    if let Some(bad) = used[image.palette.len()..].iter().position(|&u| u) {
        report.error(
            loc,
            format!(
                "pixel index {} exceeds the {}-color palette",
                bad + image.palette.len(),
                image.palette.len()
            ),
        );
    }
    for (i, c) in manifest.cycles.iter().enumerate() {
        if c.start <= c.end
            && !used[usize::from(c.start)..=usize::from(c.end)]
                .iter()
                .any(|&u| u)
        {
            report.warn(
                format!("{loc}: cycles[{i}] ({})", c.label(i)),
                format!(
                    "unused span: no pixel references indices {}..={}",
                    c.start, c.end
                ),
            );
        }
    }
}

struct SharedImage {
    dims: (u32, u32),
    palette_len: usize,
    image: Option<IndexedImage>,
}

/// Validates one scene; returns image dimensions when the image could be read.
fn validate_scene(
    report: &mut Report,
    root: &Root,
    file: &str,
    opts: Options,
    shared: Option<&SharedImage>,
) -> Option<(u32, u32)> {
    let loc = root.display(file);
    let manifest = match root.read(file).and_then(|b| CycleManifest::parse(&loc, &b)) {
        Ok(m) => m,
        Err(e) => {
            report.error(&loc, e);
            return None;
        }
    };
    if let Err(e) = normalize_rel(&manifest.image) {
        report.error(format!("{loc}: image"), e);
        return None;
    }
    let (dims, mut palette_len, mut image) = if root.is_file(&manifest.image) {
        let image_loc = root.display(&manifest.image);
        let bytes = match root.read(&manifest.image) {
            Ok(b) => b,
            Err(e) => {
                report.error(format!("{loc}: image"), e);
                return None;
            }
        };
        if opts.check_images {
            match IndexedImage::decode(&image_loc, &bytes) {
                Ok(img) => ((img.width, img.height), img.palette.len(), Some(img)),
                Err(e) => {
                    report.error(&image_loc, e);
                    return None;
                }
            }
        } else {
            match ImageHeader::read(&image_loc, &bytes) {
                Ok(h) => ((h.width, h.height), h.palette.len(), None),
                Err(e) => {
                    report.error(&image_loc, e);
                    return None;
                }
            }
        }
    } else if let Some(s) = shared
        && manifest.image == DEFAULT_IMAGE
    {
        (s.dims, s.palette_len, s.image.clone())
    } else {
        let err = root.read(&manifest.image).unwrap_err();
        report.error(format!("{loc}: image"), err);
        return None;
    };
    if let Some(pal) = &manifest.palette {
        if pal.is_empty() || pal.len() > MAX_COLORS {
            report.error(
                format!("{loc}: palette"),
                format!(
                    "palette override must have 1..={MAX_COLORS} colors, got {}",
                    pal.len()
                ),
            );
            return Some(dims);
        }
        palette_len = pal.len();
        if let Some(img) = &mut image {
            img.palette = pal.iter().map(|&[r, g, b]| [r, g, b, 255]).collect();
        }
    }
    for issue in check_cycles(&manifest, palette_len) {
        report.issues.push(Issue {
            location: format!("{loc}: {}", issue.location),
            ..issue
        });
    }
    if let Some(img) = &image {
        check_pixels(report, &loc, &manifest, img);
    }
    Some(dims)
}

fn validate_pack(report: &mut Report, root: &Root, file: &str, opts: Options) {
    let loc = root.display(file);
    let pack = match root.read(file).and_then(|b| PackManifest::parse(&loc, &b)) {
        Ok(p) => p,
        Err(e) => {
            report.error(&loc, e);
            return;
        }
    };
    report.variants = pack.variants.keys().cloned().collect();
    if pack.variants.is_empty() {
        report.error(&loc, "pack defines no variants");
    }
    if !pack.variants.contains_key(&pack.default_variant) {
        report.error(
            &loc,
            format!(
                "default_variant `{}` is not a defined variant",
                pack.default_variant
            ),
        );
    }
    if let Err(e) = normalize_rel(&pack.variants_dir) {
        report.error(format!("{loc}: variants_dir"), e);
        return;
    }
    let shared = pack.image.as_deref().and_then(|path| {
        if let Err(e) = normalize_rel(path) {
            report.error(format!("{loc}: image"), e);
            return None;
        }
        let image_loc = root.display(path);
        let bytes = match root.read(path) {
            Ok(b) => b,
            Err(e) => {
                report.error(format!("{loc}: image"), e);
                return None;
            }
        };
        if opts.check_images {
            match IndexedImage::decode(&image_loc, &bytes) {
                Ok(img) => Some(SharedImage {
                    dims: (img.width, img.height),
                    palette_len: img.palette.len(),
                    image: Some(img),
                }),
                Err(e) => {
                    report.error(&image_loc, e);
                    None
                }
            }
        } else {
            match ImageHeader::read(&image_loc, &bytes) {
                Ok(h) => Some(SharedImage {
                    dims: (h.width, h.height),
                    palette_len: h.palette.len(),
                    image: None,
                }),
                Err(e) => {
                    report.error(&image_loc, e);
                    None
                }
            }
        }
    });
    let mut times = BTreeMap::new();
    for (name, time) in &pack.schedule_hints.clock {
        if !pack.variants.contains_key(name) {
            report.error(
                format!("{loc}: schedule_hints.clock"),
                format!("target `{name}` is not a defined variant"),
            );
        }
        if let Some(prev) = times.insert(*time, name) {
            report.warn(
                format!("{loc}: schedule_hints.clock"),
                format!("`{name}` and `{prev}` both start at {time}"),
            );
        }
    }
    let mut dims: Vec<(&str, (u32, u32))> = Vec::new();
    for (name, entry) in &pack.variants {
        let vloc = format!("{loc}: variants.{name}");
        if let Err(e) = check_variant_name(name) {
            report.error(&vloc, e);
            continue;
        }
        if let Err(e) = normalize_rel(&entry.manifest) {
            report.error(format!("{vloc}.manifest"), e);
            continue;
        }
        match variant_source(root, &pack, name) {
            Ok(src) => {
                if let Some(d) =
                    validate_scene(report, &src.root, &src.manifest, opts, shared.as_ref())
                {
                    dims.push((name, d));
                }
            }
            Err(e) => report.error(&vloc, e),
        }
    }
    if opts.check_images
        && let Some(&(first, d0)) = dims.first()
    {
        for &(name, d) in &dims[1..] {
            if d != d0 {
                report.error(
                    format!("{loc}: variants.{name}"),
                    format!(
                        "image is {}x{} but `{first}` is {}x{}; variants must share dimensions",
                        d.0, d.1, d0.0, d0.1
                    ),
                );
            }
        }
    }
}

/// Validates a directory, manifest or `.cycl` archive.
pub fn validate(path: &Path, opts: Options) -> Report {
    let mut report = Report {
        target: path.display().to_string(),
        kind: None,
        archived: false,
        variants: Vec::new(),
        issues: Vec::new(),
    };
    match locate(path) {
        Ok(entry) => {
            report.kind = Some(entry.kind);
            report.archived = entry.archived;
            match entry.kind {
                EntryKind::Scene => {
                    validate_scene(&mut report, &entry.root, &entry.file, opts, None);
                }
                EntryKind::Pack => validate_pack(&mut report, &entry.root, &entry.file, opts),
            }
        }
        Err(e) => report.error(path.display().to_string(), e),
    }
    report
}
