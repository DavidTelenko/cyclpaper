//! Deterministic mask-guided image-to-color-cycle conversion.
//!
//! Converts an RGBA base image, an aligned semantic mask, and a [`ProduceConfig`] into an
//! indexed [`crate::IndexedImage`] + `version: 1` [`crate::CycleManifest`] with contiguous,
//! non-overlapping palette ramps per active mask region.

pub mod palette;

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::image::MAX_COLORS;
use crate::manifest::{BlendMode, CycleMode};
use crate::{Error, Result};

pub use palette::{
    AllocatedEffect, PaletteLayout, RGB_STATIC_DEFAULT, RampSample, allocate_layout, build_ramp,
    hue_degrees, luminance, quantize_rgb, weighted_rgb_dist_sq,
};

/// Default Euclidean RGB snapping distance for AI-generated masks.
pub const DEFAULT_TOLERANCE: u16 = 48;
/// Default minimum palette slots reserved for static/unmasked pixels.
pub const DEFAULT_MIN_STATIC_SLOTS: usize = 16;
/// Default 1-pixel morphological border cleanup passes for noisy AI masks.
pub const DEFAULT_ERODE_BORDER: u8 = 1;
/// Default spatial wave period (in pixels) for `flow_y` / `flow_x` ramps.
pub const DEFAULT_FLOW_WAVELENGTH: f32 = 24.0;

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
        },
        EffectSpec {
            color: MaskColor::POOLS,
            name: "pools".to_owned(),
            slots: 16,
            rate_hz: 4.0,
            mode: CycleMode::Pingpong,
            ramp_sort: RampSort::Luminance,
            tolerance: None,
            dither: None,
            wavelength: None,
        },
        EffectSpec {
            color: MaskColor::MIST,
            name: "mist".to_owned(),
            slots: 12,
            rate_hz: 3.5,
            mode: CycleMode::Pingpong,
            ramp_sort: RampSort::Luminance,
            tolerance: None,
            dither: None,
            wavelength: None,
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
        },
        EffectSpec {
            color: MaskColor::ARCANE,
            name: "arcane".to_owned(),
            slots: 16,
            rate_hz: 5.0,
            mode: CycleMode::Pingpong,
            ramp_sort: RampSort::Hue,
            tolerance: None,
            dither: None,
            wavelength: None,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
