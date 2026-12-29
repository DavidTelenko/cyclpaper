//! Deterministic mask-guided image-to-color-cycle conversion.
//!
//! Converts an RGBA base image, an aligned semantic mask, and a [`ProduceConfig`] into an
//! indexed [`crate::IndexedImage`] + `version: 1` [`crate::CycleManifest`] with contiguous,
//! non-overlapping palette ramps per active mask region.

pub mod dither;
pub mod mask;
pub mod palette;
pub mod prepass;

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::image::{IndexedImage, MAX_COLORS, Rgba};
use crate::manifest::{BlendMode, CycleManifest, CycleMode};
use crate::{Error, Result};

pub use mask::{MaskLabel, SnappedMask, resize_nearest_rgb, snap_mask};
pub use palette::{
    AllocatedEffect, PaletteLayout, RGB_STATIC_DEFAULT, RampSample, TonalBand, allocate_layout,
    build_ramp, build_tonal_bands, hue_degrees, luminance, quantize_rgb, weighted_rgb_dist_sq,
};
pub use prepass::apply_prepass;

/// Default Euclidean RGB snapping distance for AI-generated masks.
pub const DEFAULT_TOLERANCE: u16 = 48;
/// Default minimum palette slots reserved for static/unmasked pixels.
pub const DEFAULT_MIN_STATIC_SLOTS: usize = 16;
/// Default 1-pixel morphological border cleanup passes for noisy AI masks.
pub const DEFAULT_ERODE_BORDER: u8 = 1;
/// Default spatial wave period (in pixels) for `flow_y` / `flow_x` ramps.
pub const DEFAULT_FLOW_WAVELENGTH: f32 = 24.0;
/// Default luminance shimmer amplitude for tonally-bounded multi-band cycles (`0.10` ≈ ±10 luma).
pub const DEFAULT_SHIMMER: f32 = 0.10;

/// RGB color used to identify a semantic region in a mask image.
///
/// Accepts either `"#RRGGBB"` / `"RRGGBB"` hex strings or `[r, g, b]` arrays when deserialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MaskColor(pub [u8; 3]);

impl MaskColor {
    pub const BLACK: Self = Self([0x00, 0x00, 0x00]);
    pub const WATERFALLS: Self = Self([0x00, 0xA8, 0xFF]);
    pub const POOLS: Self = Self([0x1B, 0x3B, 0x6F]);
    pub const MIST: Self = Self([0xFF, 0xF2, 0xA6]);
    pub const FIRE: Self = Self([0xFF, 0x6A, 0x00]);
    pub const ARCANE: Self = Self([0x4B, 0x00, 0x82]);

    pub const fn rgb(self) -> [u8; 3] {
        self.0
    }

    /// Squared Euclidean RGB distance between two colors.
    #[inline]
    pub fn dist_sq(self, other: [u8; 3]) -> u32 {
        let dr = i32::from(self.0[0]) - i32::from(other[0]);
        let dg = i32::from(self.0[1]) - i32::from(other[1]);
        let db = i32::from(self.0[2]) - i32::from(other[2]);
        (dr * dr + dg * dg + db * db) as u32
    }
}

impl From<[u8; 3]> for MaskColor {
    fn from(rgb: [u8; 3]) -> Self {
        Self(rgb)
    }
}

impl fmt::Display for MaskColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0[0], self.0[1], self.0[2])
    }
}

impl FromStr for MaskColor {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hex RGB color `{s}` (expected #RRGGBB)"));
        }
        let r = u8::from_str_radix(&hex[0..2], 16).map_err(|e| e.to_string())?;
        let g = u8::from_str_radix(&hex[2..4], 16).map_err(|e| e.to_string())?;
        let b = u8::from_str_radix(&hex[4..6], 16).map_err(|e| e.to_string())?;
        Ok(Self([r, g, b]))
    }
}

impl Serialize for MaskColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MaskColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct MaskColorVisitor;

        impl<'de> Visitor<'de> for MaskColorVisitor {
            type Value = MaskColor;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a hex color string like \"#00A8FF\" or an [r, g, b] array")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                v.parse().map_err(E::custom)
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let r: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let g: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let b: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(4, &self));
                }
                Ok(MaskColor([r, g, b]))
            }
        }

        deserializer.deserialize_any(MaskColorVisitor)
    }
}

/// How colors inside an animated mask region are ordered into a palette ramp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RampSort {
    /// Order ramp entries by ascending perceptual luminance.
    #[default]
    Luminance,
    /// Order ramp entries around the hue wheel `[0, 360)`.
    Hue,
    /// Directional vertical flow (top-to-bottom for `forward`, bottom-to-top for `reverse`).
    FlowY,
    /// Directional horizontal flow (left-to-right for `forward`, right-to-left for `reverse`).
    FlowX,
}

impl RampSort {
    pub const fn is_directional(self) -> bool {
        matches!(self, Self::FlowY | Self::FlowX)
    }
}

/// Dithering algorithm used when mapping pixels into their assigned palette slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DitherMode {
    None,
    #[default]
    Bayer4,
    Bayer8,
    Atkinson,
    FloydSteinberg,
}

/// Configuration for one animated semantic mask color.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectSpec {
    pub color: MaskColor,
    pub name: String,
    pub slots: u16,
    pub rate_hz: f64,
    #[serde(default)]
    pub mode: CycleMode,
    #[serde(default)]
    pub ramp_sort: RampSort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dither: Option<DitherMode>,
    /// Optional wave period in pixels for `flow_y` / `flow_x` spatial phase mapping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wavelength: Option<f32>,
    /// Optional number of tonal sub-bands (`1` = single ramp, `2..=8` = Mark Ferrari style
    /// tonally-bounded shimmer sub-cycles). When omitted, high-contrast `luminance`/`hue`
    /// regions automatically split into tonal bands to avoid dark/bright inversion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bands: Option<u8>,
    /// Optional luminance shimmer amplitude in `[0.02, 1.0]` for multi-band shimmer waves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shimmer: Option<f32>,
    /// Optional wave travel direction in degrees (`0.0` = right `+x`, `90.0` = down `+y`,
    /// `180.0` = left `-x`, `270.0` = up `-y`). Controls both multi-band shimmer travel and
    /// directional (`flow_y` / `flow_x`) projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle_deg: Option<f32>,
}

/// Global defaults applied to mask snapping, palette budgeting, and quantization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProduceDefaults {
    #[serde(default = "default_tolerance")]
    pub tolerance: u16,
    #[serde(default)]
    pub dither: DitherMode,
    /// Number of 1-px morphological border cleanup passes for AI mask fringes (`0` disables).
    #[serde(default = "default_erode_border")]
    pub erode_border: u8,
    /// Minimum number of palette slots guaranteed to unmasked/static pixels.
    #[serde(default = "default_min_static_slots")]
    pub min_static_slots: usize,
    /// Always lock palette index `0` as transparent even when the input image is fully opaque.
    #[serde(default)]
    pub reserve_index_zero: bool,
    /// Mask color treated as static/unmasked background.
    #[serde(default = "default_static_color")]
    pub static_color: MaskColor,
    /// Default `blend_mode` emitted in `manifest.json`.
    #[serde(default = "default_blend_mode")]
    pub blend_mode: BlendMode,
}

impl Default for ProduceDefaults {
    fn default() -> Self {
        Self {
            tolerance: default_tolerance(),
            dither: DitherMode::default(),
            erode_border: default_erode_border(),
            min_static_slots: default_min_static_slots(),
            reserve_index_zero: false,
            static_color: default_static_color(),
            blend_mode: default_blend_mode(),
        }
    }
}

/// Optional pre-quantization image polish (all disabled by default).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepassConfig {
    /// Edge-preserving light denoise strength in `[0.0, 1.0]` (`0.0` = off).
    #[serde(default)]
    pub denoise: f32,
    /// Saturation multiplier (`1.0` = neutral, `> 1.0` boosts chroma).
    #[serde(default = "default_saturation")]
    pub saturation: f32,
    /// Edge-guided cell flattening strength in `[0.0, 1.0]` (`0.0` = off).
    #[serde(default)]
    pub flatten: f32,
}

impl Default for PrepassConfig {
    fn default() -> Self {
        Self {
            denoise: 0.0,
            saturation: default_saturation(),
            flatten: 0.0,
        }
    }
}

impl PrepassConfig {
    pub fn is_identity(&self) -> bool {
        self.denoise <= 0.0 && (self.saturation - 1.0).abs() < 1e-6 && self.flatten <= 0.0
    }
}

/// Top-level converter configuration (`mask-effects.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProduceConfig {
    #[serde(default)]
    pub defaults: ProduceDefaults,
    #[serde(default)]
    pub prepass: PrepassConfig,
    #[serde(default = "default_effects")]
    pub effects: Vec<EffectSpec>,
}

impl Default for ProduceConfig {
    fn default() -> Self {
        Self {
            defaults: ProduceDefaults::default(),
            prepass: PrepassConfig::default(),
            effects: default_effects(),
        }
    }
}

/// Built-in semantic mask effect defaults for the 5 animated colors (`#000000` is static).
pub fn default_effects() -> Vec<EffectSpec> {
    vec![
        EffectSpec {
            color: MaskColor::WATERFALLS,
            name: "waterfalls".to_owned(),
            slots: 16,
            rate_hz: 10.0,
            mode: CycleMode::Forward,
            ramp_sort: RampSort::FlowY,
            tolerance: None,
            dither: None,
            wavelength: None,
            bands: Some(1),
            shimmer: None,
            angle_deg: Some(90.0),
        },
        EffectSpec {
            color: MaskColor::POOLS,
            name: "pools".to_owned(),
            slots: 24,
            rate_hz: 4.5,
            mode: CycleMode::Forward,
            ramp_sort: RampSort::Luminance,
            tolerance: None,
            dither: None,
            wavelength: Some(18.0),
            bands: Some(4),
            shimmer: Some(0.11),
            angle_deg: Some(90.0),
        },
        EffectSpec {
            color: MaskColor::MIST,
            name: "mist".to_owned(),
            slots: 24,
            rate_hz: 3.5,
            mode: CycleMode::Forward,
            ramp_sort: RampSort::Luminance,
            tolerance: None,
            dither: None,
            wavelength: Some(36.0),
            bands: Some(4),
            shimmer: Some(0.08),
            angle_deg: Some(0.0),
        },
        EffectSpec {
            color: MaskColor::FIRE,
            name: "fire".to_owned(),
            slots: 16,
            rate_hz: 9.0,
            mode: CycleMode::Reverse,
            ramp_sort: RampSort::FlowY,
            tolerance: None,
            dither: None,
            wavelength: None,
            bands: Some(1),
            shimmer: None,
            angle_deg: Some(90.0),
        },
        EffectSpec {
            color: MaskColor::ARCANE,
            name: "arcane".to_owned(),
            slots: 20,
            rate_hz: 5.0,
            mode: CycleMode::Forward,
            ramp_sort: RampSort::Hue,
            tolerance: None,
            dither: None,
            wavelength: Some(28.0),
            bands: Some(4),
            shimmer: Some(0.14),
            angle_deg: Some(270.0),
        },
    ]
}

impl ProduceConfig {
    /// Validates static config invariants before image processing starts.
    pub fn validate(&self, path: &str) -> Result<()> {
        if self.defaults.min_static_slots >= MAX_COLORS {
            return Err(Error::invalid(
                path,
                format!(
                    "defaults.min_static_slots must be < {MAX_COLORS}, got {}",
                    self.defaults.min_static_slots
                ),
            ));
        }
        if !self.prepass.denoise.is_finite() || !(0.0..=1.0).contains(&self.prepass.denoise) {
            return Err(Error::invalid(
                path,
                format!(
                    "prepass.denoise must be within 0.0..=1.0, got {}",
                    self.prepass.denoise
                ),
            ));
        }
        if !self.prepass.saturation.is_finite() || self.prepass.saturation < 0.0 {
            return Err(Error::invalid(
                path,
                format!(
                    "prepass.saturation must be finite and >= 0.0, got {}",
                    self.prepass.saturation
                ),
            ));
        }
        if !self.prepass.flatten.is_finite() || !(0.0..=1.0).contains(&self.prepass.flatten) {
            return Err(Error::invalid(
                path,
                format!(
                    "prepass.flatten must be within 0.0..=1.0, got {}",
                    self.prepass.flatten
                ),
            ));
        }
        let mut colors = BTreeSet::new();
        let mut names = BTreeSet::new();
        for (i, eff) in self.effects.iter().enumerate() {
            if eff.name.trim().is_empty() {
                return Err(Error::invalid(
                    path,
                    format!("effects[{i}].name must not be empty"),
                ));
            }
            if !names.insert(eff.name.as_str()) {
                return Err(Error::invalid(
                    path,
                    format!("duplicate effect name `{}`", eff.name),
                ));
            }
            if eff.color == self.defaults.static_color {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}) reuses static_color {}",
                        eff.name, eff.color
                    ),
                ));
            }
            if !colors.insert(eff.color) {
                return Err(Error::invalid(
                    path,
                    format!(
                        "duplicate mask color {} in effects[{i}] ({})",
                        eff.color, eff.name
                    ),
                ));
            }
            if eff.slots < 2 || usize::from(eff.slots) > MAX_COLORS {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}): slots must be in 2..={MAX_COLORS}, got {}",
                        eff.name, eff.slots
                    ),
                ));
            }
            if !eff.rate_hz.is_finite() || eff.rate_hz < 0.0 {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}): rate_hz must be finite and >= 0, got {}",
                        eff.name, eff.rate_hz
                    ),
                ));
            }
            if let Some(w) = eff.wavelength
                && (!w.is_finite() || w <= 0.0)
            {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}): wavelength must be finite and > 0, got {w}",
                        eff.name
                    ),
                ));
            }
            if let Some(b) = eff.bands
                && b == 0
            {
                return Err(Error::invalid(
                    path,
                    format!("effects[{i}] ({}): bands must be >= 1", eff.name),
                ));
            }
            if let Some(s) = eff.shimmer
                && (!s.is_finite() || !(0.02..=1.0).contains(&s))
            {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}): shimmer must be within 0.02..=1.0, got {s}",
                        eff.name
                    ),
                ));
            }
            if let Some(angle) = eff.angle_deg
                && !angle.is_finite()
            {
                return Err(Error::invalid(
                    path,
                    format!(
                        "effects[{i}] ({}): angle_deg must be finite, got {angle}",
                        eff.name
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Effective RGB tolerance for effect index `idx`.
    pub fn effect_tolerance(&self, idx: usize) -> u16 {
        self.effects[idx]
            .tolerance
            .unwrap_or(self.defaults.tolerance)
    }

    /// Effective dithering mode for effect index `idx`.
    pub fn effect_dither(&self, idx: usize) -> DitherMode {
        self.effects[idx].dither.unwrap_or(self.defaults.dither)
    }

    /// Effective spatial flow wavelength for effect index `idx`.
    pub fn effect_wavelength(&self, idx: usize) -> f32 {
        self.effects[idx]
            .wavelength
            .unwrap_or(DEFAULT_FLOW_WAVELENGTH)
    }

    /// Effective luminance shimmer amplitude for effect index `idx`.
    pub fn effect_shimmer(&self, idx: usize) -> f32 {
        self.effects[idx].shimmer.unwrap_or(DEFAULT_SHIMMER)
    }

    /// Effective wave travel direction in degrees (`0.0` = `+x`, `90.0` = `+y`).
    pub fn effect_angle_deg(&self, idx: usize) -> f32 {
        let spec = &self.effects[idx];
        if let Some(angle) = spec.angle_deg {
            return angle;
        }
        match spec.ramp_sort {
            RampSort::FlowY => 90.0,
            RampSort::FlowX | RampSort::Luminance | RampSort::Hue => 0.0,
        }
    }
}

/// Palette allocation policy derived from [`ProduceDefaults`] and image transparency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PalettePolicy {
    pub reserve_index_zero: bool,
    pub min_static_slots: usize,
}

impl From<&ProduceDefaults> for PalettePolicy {
    fn from(d: &ProduceDefaults) -> Self {
        Self {
            reserve_index_zero: d.reserve_index_zero,
            min_static_slots: d.min_static_slots,
        }
    }
}

/// Non-fatal diagnostic emitted during non-strict conversion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProduceWarning {
    pub code: String,
    pub message: String,
}

impl ProduceWarning {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

fn default_tolerance() -> u16 {
    DEFAULT_TOLERANCE
}

fn default_erode_border() -> u8 {
    DEFAULT_ERODE_BORDER
}

fn default_min_static_slots() -> usize {
    DEFAULT_MIN_STATIC_SLOTS
}

fn default_static_color() -> MaskColor {
    MaskColor::BLACK
}

fn default_blend_mode() -> BlendMode {
    BlendMode::Blend
}

fn default_saturation() -> f32 {
    1.0
}

/// Runtime options passed to [`produce_scene`].
#[derive(Debug, Clone, Default)]
pub struct ProduceOptions {
    pub title: Option<String>,
    pub blend_mode: Option<BlendMode>,
    pub strict: bool,
}

/// Complete result of a deterministic mask-guided image-to-color-cycle conversion.
#[derive(Debug, Clone)]
pub struct ProducedScene {
    pub image: IndexedImage,
    pub manifest: CycleManifest,
    pub layout: PaletteLayout,
    pub warnings: Vec<ProduceWarning>,
    pub transparent_pixels: usize,
    pub static_pixels: usize,
    pub effect_pixels: Vec<(String, usize)>,
}

/// Converts aligned RGBA base pixels and RGB mask pixels into an indexed scene + `version: 1`
/// manifest according to `config`.
///
/// Both `image_rgba` and `mask_rgb` must have exact length `width * height`. Callers that need
/// to resize `mask_rgb` first must use nearest-neighbor sampling (see [`resize_nearest_rgb`]).
pub fn produce_scene(
    width: u32,
    height: u32,
    image_rgba: &[Rgba],
    mask_rgb: &[[u8; 3]],
    config: &ProduceConfig,
    options: &ProduceOptions,
) -> Result<ProducedScene> {
    config.validate("<config>")?;
    let expected = width as usize * height as usize;
    if width == 0 || height == 0 {
        return Err(Error::invalid(
            "<image>",
            format!("invalid dimensions {width}x{height}: width and height must be > 0"),
        ));
    }
    if image_rgba.len() != expected {
        return Err(Error::invalid(
            "<image>",
            format!(
                "image buffer has {} pixels, expected {expected} ({width}x{height})",
                image_rgba.len()
            ),
        ));
    }
    if mask_rgb.len() != expected {
        return Err(Error::invalid(
            "<mask>",
            format!(
                "mask buffer has {} pixels, expected {expected} ({width}x{height})",
                mask_rgb.len()
            ),
        ));
    }

    // 1. Base image optional pre-pass.
    let mut working = image_rgba.to_vec();
    apply_prepass(width, height, &mut working, config.prepass);

    // 2. Mask snapping + morphological border cleanup.
    let snapped = snap_mask(width, height, mask_rgb, config);
    let mut warnings = Vec::new();
    if snapped.unmapped_count > 0 {
        let top = snapped
            .unmapped_samples
            .iter()
            .map(|(rgb, count)| format!("{} ({count} px)", MaskColor(*rgb)))
            .collect::<Vec<_>>()
            .join(", ");
        let msg = format!(
            "{} mask pixel(s) did not match any configured color within tolerance (top: {top})",
            snapped.unmapped_count
        );
        if options.strict {
            return Err(Error::invalid("<mask>", msg));
        }
        warnings.push(ProduceWarning::new("unmapped_mask_colors", msg));
    }

    // 3. Partition pixels into transparent, static, and per-effect sample lists.
    let mut transparent_pixels = 0usize;
    let mut static_rgb: Vec<[u8; 3]> = Vec::new();
    let mut effect_samples: Vec<Vec<RampSample>> = vec![Vec::new(); config.effects.len()];
    let w = width as usize;

    for (i, (&px, &label)) in working.iter().zip(&snapped.labels).enumerate() {
        if px[3] < 255 {
            transparent_pixels += 1;
            continue;
        }
        let rgb = [px[0], px[1], px[2]];
        match label {
            MaskLabel::Effect(e) => {
                let x = (i % w) as u32;
                let y = (i / w) as u32;
                effect_samples[e].push(RampSample { x, y, rgb });
            }
            MaskLabel::Static | MaskLabel::Unmapped => {
                static_rgb.push(rgb);
            }
        }
    }

    let active_effects: Vec<(usize, &EffectSpec)> = config
        .effects
        .iter()
        .enumerate()
        .filter(|(idx, _)| !effect_samples[*idx].is_empty())
        .collect();

    let has_transparent = transparent_pixels > 0;
    let has_static = !static_rgb.is_empty();
    let policy = PalettePolicy::from(&config.defaults);

    // 4. Allocate partitioned CLUT layout.
    let (mut layout, alloc_warnings) = allocate_layout(
        has_transparent,
        has_static,
        policy,
        &active_effects,
        options.strict,
    )?;
    warnings.extend(alloc_warnings);

    // 5. Quantize static slice and compact unused static slots so palette stays tight.
    let static_colors = if has_static && layout.static_budget > 0 {
        let mut q = quantize_rgb(&static_rgb, layout.static_budget);
        if q.is_empty() {
            q.push(RGB_STATIC_DEFAULT);
        }
        layout.compact_static(q.len());
        q
    } else {
        Vec::new()
    };

    // 6. Assemble full palette: [optional transparent 0] + [static] + [per-effect ramps].
    //    High-contrast non-directional regions (or effects with `bands > 1`) split their
    //    contiguous slot budget into multiple tonally-bounded closed-wave sub-cycles so bright
    //    highlights never rotate into dark shadows.
    let mut palette: Vec<Rgba> = Vec::with_capacity(layout.total_slots().max(1));
    if layout.transparent_index.is_some() {
        palette.push([0, 0, 0, 0]);
    }
    for [r, g, b] in static_colors {
        palette.push([r, g, b, 255]);
    }

    let mut expanded_effects: Vec<AllocatedEffect> = Vec::new();
    let mut mapping_plans: Vec<dither::EffectMappingPlan> = Vec::new();
    let mut effect_pixels: Vec<(String, usize)> = Vec::new();

    for eff in &layout.effects {
        let samples = &effect_samples[eff.effect_index];
        let spec = &config.effects[eff.effect_index];
        let target_bands = resolve_effect_bands(spec, eff.slots(), samples);

        if target_bands > 1 {
            let shimmer = config.effect_shimmer(eff.effect_index);
            let bands = build_tonal_bands(samples, eff.slots(), target_bands, eff.mode, shimmer);
            if !bands.is_empty() {
                let multi = bands.len() > 1;
                let mut cursor = usize::from(eff.start);
                let mut targets = Vec::with_capacity(bands.len());
                for (b_idx, band) in bands.into_iter().enumerate() {
                    let b_slots = band.ramp.len();
                    let start = cursor as u8;
                    let end = (cursor + b_slots - 1) as u8;
                    let name = if multi {
                        format!("{}_{}", eff.name, b_idx + 1)
                    } else {
                        eff.name.clone()
                    };
                    let alloc = AllocatedEffect {
                        effect_index: eff.effect_index,
                        name,
                        start,
                        end,
                        rate_hz: eff.rate_hz,
                        mode: eff.mode,
                        ramp_sort: eff.ramp_sort,
                    };
                    debug_assert_eq!(palette.len(), cursor);
                    palette.extend(band.ramp);
                    cursor += b_slots;
                    effect_pixels.push((alloc.name.clone(), band.pixel_count));
                    expanded_effects.push(alloc.clone());
                    targets.push(dither::BandTarget {
                        alloc,
                        centroid: band.centroid,
                        lo_luma: band.lo_luma,
                        hi_luma: band.hi_luma,
                    });
                }
                debug_assert_eq!(cursor, usize::from(eff.end) + 1);
                mapping_plans.push(dither::EffectMappingPlan::MultiBand {
                    effect_index: eff.effect_index,
                    bands: targets,
                });
                continue;
            }
        }

        let ramp = build_ramp(samples, eff.slots(), eff.ramp_sort, eff.mode);
        debug_assert_eq!(palette.len(), usize::from(eff.start));
        palette.extend(ramp);
        debug_assert_eq!(palette.len(), usize::from(eff.end) + 1);
        effect_pixels.push((eff.name.clone(), samples.len()));
        expanded_effects.push(eff.clone());
        mapping_plans.push(dither::EffectMappingPlan::Single(eff.clone()));
    }
    layout.effects = expanded_effects;

    if palette.is_empty() {
        palette.push([0, 0, 0, 255]);
    }

    // 7. Map pixels strictly into their own partition with region-isolated dithering.
    let pixels = dither::map_indices(
        width,
        height,
        &working,
        &snapped.labels,
        &palette,
        &layout,
        &mapping_plans,
        config,
    );
    let image = IndexedImage::new(width, height, palette, pixels)?;

    // 8. Guardrail: warn if any emitted cycle has a severe open-ramp luminance wrap or
    //    high-contrast pingpong inversion that would look photo-negative during playback.
    for eff in &layout.effects {
        let slice = &image.palette[usize::from(eff.start)..=usize::from(eff.end)];
        if slice.len() < 3 {
            continue;
        }
        let first_luma = luminance([slice[0][0], slice[0][1], slice[0][2]]);
        let last = slice[slice.len() - 1];
        let last_luma = luminance([last[0], last[1], last[2]]);
        let seam_jump = (last_luma - first_luma).abs();
        let (min_l, max_l) = slice.iter().fold((f64::MAX, f64::MIN), |(lo, hi), c| {
            let l = luminance([c[0], c[1], c[2]]);
            (lo.min(l), hi.max(l))
        });
        let span = max_l - min_l;
        if seam_jump > 75.0 || (eff.mode == CycleMode::Pingpong && span > 95.0) {
            warnings.push(ProduceWarning::new(
                "high_contrast_cycle_wrap",
                format!(
                    "cycle `{}` ({}..={}, {:?}) has luminance span {:.0} (seam jump {:.0}), which may invert brightness during animation; prefer multi-band forward shimmer (`bands = 4`, `mode = \"forward\"`)",
                    eff.name, eff.start, eff.end, eff.mode, span, seam_jump
                ),
            ));
        }
    }

    // 9. Build version: 1 CycleManifest.
    let cycles = layout
        .effects
        .iter()
        .map(AllocatedEffect::to_cycle)
        .collect();
    let mut manifest = CycleManifest::new(cycles);
    manifest.title = options.title.clone();
    manifest.blend_mode = options.blend_mode.unwrap_or(config.defaults.blend_mode);

    Ok(ProducedScene {
        image,
        manifest,
        layout,
        warnings,
        transparent_pixels,
        static_pixels: static_rgb.len(),
        effect_pixels,
    })
}

/// Decides how many tonal sub-bands an active effect should use.
fn resolve_effect_bands(spec: &EffectSpec, slots: usize, samples: &[RampSample]) -> usize {
    if let Some(explicit) = spec.bands {
        return usize::from(explicit).min(slots / 3).max(1);
    }
    if spec.ramp_sort.is_directional() || slots < 8 || samples.len() < 8 {
        return 1;
    }
    let mut lumas: Vec<f64> = samples.iter().map(|s| luminance(s.rgb)).collect();
    lumas.sort_by(f64::total_cmp);
    let p05 = lumas[(lumas.len() - 1) * 5 / 100];
    let p95 = lumas[(lumas.len() - 1) * 95 / 100];
    if p95 - p05 > 40.0 {
        (slots / 6).clamp(2, 4)
    } else {
        1
    }
}

/// Renders a visual RGBA debug strip showing all 256 `PLTE` swatch slots and `[start..=end]`
/// bracket lanes for every animated cycle range.
pub fn build_preview_ramp_rgba(scene: &ProducedScene) -> (u32, u32, Vec<u8>) {
    let slot_w = 4usize;
    let width = MAX_COLORS * slot_w; // 1024 px
    let swatch_h = 44usize;
    let lane_h = 14usize;
    let lanes = scene.manifest.cycles.len().max(1);
    let height = swatch_h + 6 + lanes * lane_h + 6;
    let mut buf = vec![0u8; width * height * 4];

    let mut set_px = |x: usize, y: usize, rgba: Rgba| {
        if x < width && y < height {
            let off = (y * width + x) * 4;
            buf[off..off + 4].copy_from_slice(&rgba);
        }
    };

    // Dark neutral canvas background.
    for y in 0..height {
        for x in 0..width {
            set_px(x, y, [20, 22, 26, 255]);
        }
    }

    // Top row: 256 palette slots (4x44 px each), with 16-slot tick marks at top.
    for slot in 0..MAX_COLORS {
        let x0 = slot * slot_w;
        for y in 0..swatch_h {
            for dx in 0..slot_w {
                let x = x0 + dx;
                let color = if y < 4 && slot % 16 == 0 && dx == 0 {
                    [210, 210, 210, 255]
                } else if y < 4 {
                    [34, 38, 44, 255]
                } else if let Some(&rgba) = scene.image.palette.get(slot) {
                    if rgba[3] < 255 {
                        // Checkerboard indicator for transparent index 0.
                        let checker = (x / 2 + y / 2).is_multiple_of(2);
                        if checker {
                            [180, 180, 180, 255]
                        } else {
                            [90, 90, 90, 255]
                        }
                    } else {
                        rgba
                    }
                } else {
                    // Unused slot beyond palette.len(): subtle diagonal hatch.
                    if (x + y).is_multiple_of(6) {
                        [52, 56, 62, 255]
                    } else {
                        [32, 35, 40, 255]
                    }
                };
                set_px(x, y, color);
            }
        }
    }

    // Static slice marker bar right below the swatches.
    if scene.layout.static_budget > 0 {
        let sx0 = scene.layout.static_start * slot_w;
        let sx1 = (scene.layout.static_start + scene.layout.static_budget) * slot_w;
        for x in sx0..sx1 {
            set_px(x, swatch_h + 1, [140, 145, 155, 255]);
            set_px(x, swatch_h + 2, [140, 145, 155, 255]);
        }
    }

    // Bracket lanes: one colored `[start..=end]` bar per cycle.
    const BRACKET_COLORS: [Rgba; 6] = [
        [0x00, 0xA8, 0xFF, 255],
        [0x4A, 0x90, 0xE2, 255],
        [0xFF, 0xF2, 0xA6, 255],
        [0xFF, 0x6A, 0x00, 255],
        [0xB2, 0x66, 0xFF, 255],
        [0x4E, 0xDC, 0x88, 255],
    ];
    for (lane, cycle) in scene.manifest.cycles.iter().enumerate() {
        let y0 = swatch_h + 6 + lane * lane_h;
        let x0 = usize::from(cycle.start) * slot_w;
        let x1 = (usize::from(cycle.end) + 1) * slot_w;
        let col = BRACKET_COLORS[lane % BRACKET_COLORS.len()];
        let mid_y = y0 + lane_h / 2;

        // Horizontal bracket line.
        for x in x0..x1 {
            set_px(x, mid_y, col);
            set_px(x, mid_y + 1, col);
        }
        // Left & right end-caps.
        for y in (y0 + 2)..(y0 + lane_h - 2) {
            set_px(x0, y, col);
            set_px(x0 + 1, y, col);
            set_px(x1.saturating_sub(1), y, col);
            set_px(x1.saturating_sub(2), y, col);
        }
    }

    (width as u32, height as u32, buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animator::Animator;
    use crate::validate::check_cycles;

    #[test]
    fn mask_color_parses_hex_and_array() {
        let hex: MaskColor = serde_json::from_str("\"#00a8ff\"").unwrap();
        assert_eq!(hex, MaskColor::WATERFALLS);
        assert_eq!(hex.to_string(), "#00A8FF");

        let bare: MaskColor = "1b3b6f".parse().unwrap();
        assert_eq!(bare, MaskColor::POOLS);

        let arr: MaskColor = serde_json::from_str("[255, 106, 0]").unwrap();
        assert_eq!(arr, MaskColor::FIRE);

        assert!("#12345".parse::<MaskColor>().is_err());
        assert!("#GGGGGG".parse::<MaskColor>().is_err());
    }

    #[test]
    fn default_config_is_valid() {
        let cfg = ProduceConfig::default();
        assert_eq!(cfg.effects.len(), 5);
        cfg.validate("defaults").unwrap();
    }

    #[test]
    fn validate_rejects_bad_configs() {
        let mut dup_color = ProduceConfig::default();
        dup_color.effects[1].color = dup_color.effects[0].color;
        assert!(dup_color.validate("c.toml").is_err());

        let mut bad_slots = ProduceConfig::default();
        bad_slots.effects[0].slots = 1;
        assert!(bad_slots.validate("c.toml").is_err());

        let mut static_clash = ProduceConfig::default();
        static_clash.effects[0].color = MaskColor::BLACK;
        assert!(static_clash.validate("c.toml").is_err());

        let mut nan_angle = ProduceConfig::default();
        nan_angle.effects[1].angle_deg = Some(f32::NAN);
        assert!(nan_angle.validate("c.toml").is_err());

        let mut tiny_shimmer = ProduceConfig::default();
        tiny_shimmer.effects[1].shimmer = Some(0.01);
        assert!(tiny_shimmer.validate("c.toml").is_err());
    }

    #[test]
    fn produce_scene_is_deterministic_valid_and_bleed_free() {
        let (w, h) = (32u32, 24u32);
        let mut image = Vec::with_capacity((w * h) as usize);
        let mut mask = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                if x < 16 {
                    // Left half: warm static stone gradient.
                    image.push([(60 + x * 4) as u8, (50 + y * 3) as u8, 40, 255]);
                    mask.push(MaskColor::BLACK.rgb());
                } else {
                    // Right half: blue waterfall gradient.
                    image.push([
                        (30 + y * 4) as u8,
                        (120 + (y * 5).min(130)) as u8,
                        (200 + (x - 16) * 3) as u8,
                        255,
                    ]);
                    mask.push(MaskColor::WATERFALLS.rgb());
                }
            }
        }

        let mut cfg = ProduceConfig::default();
        cfg.defaults.erode_border = 0;
        let opts = ProduceOptions {
            title: Some("Waterfall Fixture".into()),
            blend_mode: Some(BlendMode::Blend),
            strict: true,
        };

        let a = produce_scene(w, h, &image, &mask, &cfg, &opts).unwrap();
        let b = produce_scene(w, h, &image, &mask, &cfg, &opts).unwrap();

        // Byte-identical PNG and JSON determinism.
        assert_eq!(a.image.encode().unwrap(), b.image.encode().unwrap());
        assert_eq!(a.manifest.to_json(), b.manifest.to_json());

        // Manifest passes cycl-core structural cycle checks with zero issues.
        let issues = check_cycles(&a.manifest, a.image.palette.len());
        assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");
        assert_eq!(a.manifest.cycles.len(), 1);
        let c = &a.manifest.cycles[0];
        assert_eq!(c.name.as_deref(), Some("waterfalls"));

        // Zero mask bleeding: left half never uses animated range, right half always uses it.
        for y in 0..h {
            for x in 0..w {
                let idx = a.image.pixels[(y * w + x) as usize];
                let in_cycle = idx >= c.start && idx <= c.end;
                if x < 16 {
                    assert!(!in_cycle, "static pixel ({x},{y}) bled into cycle index {idx}");
                } else {
                    assert!(
                        in_cycle,
                        "waterfall pixel ({x},{y}) escaped cycle range: {idx}"
                    );
                }
            }
        }

        // Animator rotates the waterfall range cleanly while keeping static entries fixed.
        let mut anim = Animator::new(&a.image.palette, &a.manifest.cycles, BlendMode::Standard);
        let p0 = anim.palette();
        anim.seek_ms(200.0);
        let p1 = anim.palette();
        assert_eq!(p0[..usize::from(c.start)], p1[..usize::from(c.start)]);
        assert_ne!(
            p0[usize::from(c.start)..=usize::from(c.end)],
            p1[usize::from(c.start)..=usize::from(c.end)]
        );

        // Preview ramp strip matches expected dimensions.
        let (pw, ph, rgba) = build_preview_ramp_rgba(&a);
        assert_eq!(pw, 1024);
        assert!(ph > 44);
        assert_eq!(rgba.len(), (pw * ph * 4) as usize);
    }

    #[test]
    fn produce_scene_strict_rejects_unmapped_solid_block() {
        let (w, h) = (8u32, 8u32);
        let image = vec![[120, 120, 120, 255]; (w * h) as usize];
        let mask = vec![[255, 0, 255]; (w * h) as usize];
        let cfg = ProduceConfig::default();

        let strict_err = produce_scene(
            w,
            h,
            &image,
            &mask,
            &cfg,
            &ProduceOptions {
                strict: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(strict_err.to_string().contains("#FF00FF"), "{strict_err}");

        // Non-strict falls back to Static with a warning.
        let lenient = produce_scene(
            w,
            h,
            &image,
            &mask,
            &cfg,
            &ProduceOptions {
                strict: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(lenient.warnings.len(), 1);
        assert_eq!(lenient.warnings[0].code, "unmapped_mask_colors");
        assert!(lenient.manifest.cycles.is_empty());
    }

    #[test]
    fn angle_deg_controls_shimmer_direction_and_avoids_rigid_stripes() {
        let (w, h) = (64u32, 64u32);
        // Smooth flat overcast sky: without organic warping, columns (at 0°) or rows (at 90°)
        // would be completely uniform straight zebra bars.
        let image = vec![[210, 215, 200, 255]; (w * h) as usize];
        let mask = vec![MaskColor::MIST.rgb(); (w * h) as usize];

        let mut cfg_horiz = ProduceConfig::default();
        cfg_horiz.defaults.erode_border = 0;
        cfg_horiz.defaults.dither = DitherMode::None;
        cfg_horiz.effects[2].angle_deg = Some(0.0);
        cfg_horiz.effects[2].wavelength = Some(16.0);

        let mut cfg_vert = cfg_horiz.clone();
        cfg_vert.effects[2].angle_deg = Some(90.0);

        let opts = ProduceOptions {
            strict: true,
            ..Default::default()
        };
        let horiz = produce_scene(w, h, &image, &mask, &cfg_horiz, &opts).unwrap();
        let vert = produce_scene(w, h, &image, &mask, &cfg_vert, &opts).unwrap();

        assert_ne!(
            horiz.image.pixels, vert.image.pixels,
            "angle_deg must change shimmer wave orientation"
        );

        // Along a single constant-x column at angle_deg=0°, organic warping must vary the
        // assigned palette index rather than drawing a rigid vertical stripe.
        let col_x = 16usize;
        let col_indices: BTreeSet<u8> = (0..h as usize)
            .map(|y| horiz.image.pixels[y * w as usize + col_x])
            .collect();
        assert!(
            col_indices.len() >= 3,
            "expected organic variation along wave front, got only {col_indices:?}"
        );
    }

    #[test]
    fn outlier_dark_patch_inside_bright_mask_keeps_own_tonal_band() {
        let (w, h) = (64u32, 64u32);
        let mut image = Vec::with_capacity((w * h) as usize);
        let mask = vec![MaskColor::MIST.rgb(); (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                if (28..34).contains(&x) && (28..34).contains(&y) {
                    // Small 6x6 (36 px, <1% of 4096 px) dark olive patch inside bright sky.
                    image.push([65, 72, 54, 255]);
                } else {
                    let v = (185 + ((x + y) / 3).min(55)) as u8;
                    image.push([v, v.saturating_add(4), v.saturating_sub(12), 255]);
                }
            }
        }

        let mut cfg = ProduceConfig::default();
        cfg.defaults.erode_border = 0;
        let scene = produce_scene(
            w,
            h,
            &image,
            &mask,
            &cfg,
            &ProduceOptions {
                strict: true,
                ..Default::default()
            },
        )
        .unwrap();

        let dark_idx = scene.image.pixels[(31 * w + 31) as usize] as usize;
        let bright_idx = scene.image.pixels[(5 * w + 5) as usize] as usize;
        let mut anim = Animator::new(&scene.image.palette, &scene.manifest.cycles, BlendMode::Blend);
        for step in 0..12 {
            anim.seek_ms(f64::from(step) * 200.0);
            let pal = anim.palette();
            let dl = luminance([pal[dark_idx][0], pal[dark_idx][1], pal[dark_idx][2]]);
            let bl = luminance([pal[bright_idx][0], pal[bright_idx][1], pal[bright_idx][2]]);
            assert!(
                dl < 110.0,
                "dark outlier patch blew out bright at step {step}: luma={dl:.1} ({:?})",
                pal[dark_idx]
            );
            assert!(
                bl > 165.0,
                "bright sky dropped dark at step {step}: luma={bl:.1} ({:?})",
                pal[bright_idx]
            );
        }
    }

    #[test]
    fn high_contrast_open_pingpong_cycle_emits_guardrail_warning() {
        let (w, h) = (32u32, 16u32);
        let mut image = Vec::with_capacity((w * h) as usize);
        let mask = vec![MaskColor::POOLS.rgb(); (w * h) as usize];
        for _y in 0..h {
            for x in 0..w {
                let v = (20 + x * 7).min(240) as u8;
                image.push([v, v, v, 255]);
            }
        }

        let mut cfg = ProduceConfig::default();
        cfg.defaults.erode_border = 0;
        // Explicitly force the problematic single-band open pingpong ramp.
        cfg.effects[1].bands = Some(1);
        cfg.effects[1].mode = CycleMode::Pingpong;

        let scene = produce_scene(
            w,
            h,
            &image,
            &mask,
            &cfg,
            &ProduceOptions {
                strict: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            scene
                .warnings
                .iter()
                .any(|w| w.code == "high_contrast_cycle_wrap"),
            "expected high_contrast_cycle_wrap warning, got {:?}",
            scene.warnings
        );
    }
}
