//! Animation cycle pack manifest (`pack.json`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::manifest::{DEFAULT_MANIFEST, Version};

pub const PACK_FILE: &str = "pack.json";
pub const DEFAULT_VARIANTS_DIR: &str = "variants";
pub const DEFAULT_TRANSITION_MS: u64 = 4000;
pub const PACK_SCHEMA_URL: &str = "https://example.com/schemas/color-cycle-pack-v1.json";

fn default_variants_dir() -> String {
    DEFAULT_VARIANTS_DIR.to_owned()
}

fn default_manifest() -> String {
    DEFAULT_MANIFEST.to_owned()
}

fn default_transition_ms() -> u64 {
    DEFAULT_TRANSITION_MS
}

fn default_true() -> bool {
    true
}

/// One variant entry: `variants_dir/<name>/` (or `variants_dir/<name>.cycl`) holds the scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantEntry {
    /// Scene manifest path relative to the variant directory.
    #[serde(default = "default_manifest")]
    pub manifest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl Default for VariantEntry {
    fn default() -> Self {
        Self {
            manifest: default_manifest(),
            tags: Vec::new(),
        }
    }
}

/// Easing curve used for variant crossfades.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Linear,
    #[default]
    Smoothstep,
    EaseIn,
    EaseOut,
    EaseInOut,
}

impl Curve {
    /// Maps linear progress `t` (clamped to `[0, 1]`) onto the curve.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Smoothstep => t * t * (3.0 - 2.0 * t),
            Self::EaseIn => t * t,
            Self::EaseOut => t * (2.0 - t),
            Self::EaseInOut => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Transitions {
    #[serde(default = "default_transition_ms")]
    pub default_duration_ms: u64,
    #[serde(default)]
    pub curve: Curve,
    /// Carry cycle accumulators across variant switches.
    #[serde(default = "default_true")]
    pub preserve_cycle_phase: bool,
}

impl Default for Transitions {
    fn default() -> Self {
        Self {
            default_duration_ms: DEFAULT_TRANSITION_MS,
            curve: Curve::default(),
            preserve_cycle_phase: true,
        }
    }
}

/// Wall-clock time of day with second precision, serialized as `HH:MM` or `HH:MM:SS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ClockTime(u32);

impl ClockTime {
    pub const SECONDS_PER_DAY: u32 = 86_400;

    /// Builds from seconds since midnight (wrapped into a day).
    pub fn from_seconds(secs: u32) -> Self {
        Self(secs % Self::SECONDS_PER_DAY)
    }

    pub fn from_hms(h: u32, m: u32, s: u32) -> Option<Self> {
        (h < 24 && m < 60 && s < 60).then_some(Self(h * 3600 + m * 60 + s))
    }

    pub fn seconds(self) -> u32 {
        self.0
    }

    /// Seconds from `self` forward to `later`, wrapping over midnight (0 if equal).
    pub fn seconds_until(self, later: ClockTime) -> u32 {
        (later.0 + Self::SECONDS_PER_DAY - self.0) % Self::SECONDS_PER_DAY
    }
}

impl std::str::FromStr for ClockTime {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let err = || format!("invalid clock time `{s}` (expected HH:MM or HH:MM:SS)");
        let parts: Vec<&str> = s.split(':').collect();
        if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.len() != 2) {
            return Err(err());
        }
        let num = |p: &str| p.parse::<u32>().map_err(|_| err());
        let h = num(parts[0])?;
        let m = num(parts[1])?;
        let sec = parts.get(2).map(|p| num(p)).transpose()?.unwrap_or(0);
        Self::from_hms(h, m, sec).ok_or_else(err)
    }
}

impl TryFrom<String> for ClockTime {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<ClockTime> for String {
    fn from(t: ClockTime) -> String {
        t.to_string()
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s) = (self.0 / 3600, self.0 / 60 % 60, self.0 % 60);
        if s == 0 {
            write!(f, "{h:02}:{m:02}")
        } else {
            write!(f, "{h:02}:{m:02}:{s:02}")
        }
    }
}

impl JsonSchema for ClockTime {
    fn schema_name() -> Cow<'static, str> {
        "ClockTime".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "pattern": "^([01][0-9]|2[0-3]):[0-5][0-9](:[0-5][0-9])?$"
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleHints {
    /// Variant name → local time of day at which it becomes active.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub clock: BTreeMap<String, ClockTime>,
}

/// Multi-variant pack manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Color Cycle Pack v1")]
pub struct PackManifest {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub version: Version,
    /// Pack identifier (slug).
    pub pack: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub default_variant: String,
    /// Optional shared indexed PNG path relative to the pack root, inherited by variants without their own image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Directory holding variant scenes, relative to the pack root.
    #[serde(default = "default_variants_dir")]
    pub variants_dir: String,
    pub variants: BTreeMap<String, VariantEntry>,
    #[serde(default)]
    pub transitions: Transitions,
    #[serde(default)]
    pub schedule_hints: ScheduleHints,
}

impl PackManifest {
    pub fn parse(path: &str, bytes: &[u8]) -> Result<Self> {
        crate::json::from_jsonc(path, bytes)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &[u8] = br#"{
      "$schema": "https://example.com/schemas/color-cycle-pack-v1.json",
      "version": 1,
      "pack": "jungle_waterfall",
      "title": "Jungle Waterfall",
      "default_variant": "day",
      "variants_dir": "variants", // default, can be omitted
      "variants": {
        "dawn": { "manifest": "manifest.json", "tags": ["day-phase", "morning"] },
        "day": { "tags": ["day-phase"] },
        "dusk": { "tags": ["day-phase", "evening"] },
        "night": { "tags": ["night-phase"] }
      },
      "transitions": { "default_duration_ms": 4000, "curve": "smoothstep", "preserve_cycle_phase": true },
      "schedule_hints": { "clock": { "dawn": "06:00", "day": "09:00", "dusk": "17:30", "night": "21:00" } }
    }"#;

    #[test]
    fn parses_example() {
        let p = PackManifest::parse("pack.json", EXAMPLE).unwrap();
        assert_eq!(p.variants.len(), 4);
        assert_eq!(p.variants["day"].manifest, "manifest.json");
        assert_eq!(
            p.schedule_hints.clock["dusk"].seconds(),
            17 * 3600 + 30 * 60
        );
        assert_eq!(p.transitions.curve, Curve::Smoothstep);
        let back = PackManifest::parse("pack.json", p.to_json().as_bytes()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn rejects_bad_clock_and_legacy_directory_key() {
        let bad = String::from_utf8_lossy(EXAMPLE).replace("\"17:30\"", "\"25:00\"");
        let e = PackManifest::parse("pack.json", bad.as_bytes()).unwrap_err();
        assert!(e.to_string().contains("invalid clock time"), "{e}");
        let legacy = String::from_utf8_lossy(EXAMPLE)
            .replace("\"dawn\": {", "\"directory\": \"variants\", \"dawn\": {");
        assert!(PackManifest::parse("pack.json", legacy.as_bytes()).is_err());
    }

    #[test]
    fn clock_time_format() {
        let t: ClockTime = "06:05:09".parse().unwrap();
        assert_eq!(t.to_string(), "06:05:09");
        assert_eq!("6:00".parse::<ClockTime>().ok(), None);
        assert_eq!(
            ClockTime::from_hms(23, 0, 0)
                .unwrap()
                .seconds_until(ClockTime::from_hms(1, 0, 0).unwrap()),
            7200
        );
    }

    #[test]
    fn curves_hit_endpoints() {
        for c in [
            Curve::Linear,
            Curve::Smoothstep,
            Curve::EaseIn,
            Curve::EaseOut,
            Curve::EaseInOut,
        ] {
            assert_eq!(c.apply(0.0), 0.0);
            assert!((c.apply(1.0) - 1.0).abs() < 1e-6);
            assert!((c.apply(2.0) - 1.0).abs() < 1e-6);
        }
    }
}
