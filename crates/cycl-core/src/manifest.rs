//! Animation cycle manifest (`*.cycle.json` / `manifest.json`).

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

use crate::Result;

/// Default image file name when `image` is omitted.
pub const DEFAULT_IMAGE: &str = "scene.png";
/// Default scene manifest file name inside a scene root.
pub const DEFAULT_MANIFEST: &str = "manifest.json";
/// Default presentation rate hint.
pub const DEFAULT_FPS_HINT: u32 = 60;
pub const CYCLE_SCHEMA_URL: &str = "https://example.com/schemas/color-cycle-manifest-v1.json";

/// Format version marker. Only `1` deserializes; anything else fails loudly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct Version;

impl Version {
    pub const CURRENT: u64 = 1;
}

impl TryFrom<u64> for Version {
    type Error = String;
    fn try_from(v: u64) -> Result<Self, String> {
        if v == Self::CURRENT {
            Ok(Version)
        } else {
            Err(format!(
                "unsupported version {v}, expected {}",
                Self::CURRENT
            ))
        }
    }
}

impl From<Version> for u64 {
    fn from(_: Version) -> u64 {
        Version::CURRENT
    }
}

impl JsonSchema for Version {
    fn schema_name() -> Cow<'static, str> {
        "Version".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "integer", "const": Version::CURRENT })
    }
}

/// Palette interpolation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    /// Hard rotation: colors jump one slot per step.
    #[default]
    Standard,
    /// BlendShift: colors fade into the next slot between steps.
    Blend,
}

impl std::str::FromStr for BlendMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "standard" => Ok(Self::Standard),
            "blend" => Ok(Self::Blend),
            other => Err(format!(
                "unknown blend mode `{other}` (expected standard|blend)"
            )),
        }
    }
}

impl std::fmt::Display for BlendMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Standard => "standard",
            Self::Blend => "blend",
        })
    }
}

/// Direction of a single cycle range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CycleMode {
    #[default]
    Forward,
    Reverse,
    Pingpong,
}

/// One animated palette range `start..=end`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cycle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// First palette index (inclusive).
    pub start: u8,
    /// Last palette index (inclusive).
    pub end: u8,
    /// Palette steps per second. `0` disables the cycle.
    pub rate_hz: f64,
    #[serde(default)]
    pub mode: CycleMode,
}

impl Cycle {
    /// Number of palette slots in the range (0 when `start > end`).
    pub fn len(&self) -> usize {
        (usize::from(self.end) + 1).saturating_sub(usize::from(self.start))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Human label: name or `#index`.
    pub fn label(&self, index: usize) -> String {
        self.name.clone().unwrap_or_else(|| format!("#{index}"))
    }
}

fn default_image() -> String {
    DEFAULT_IMAGE.to_owned()
}

fn is_default_image(s: &str) -> bool {
    s == DEFAULT_IMAGE
}

fn default_fps_hint() -> u32 {
    DEFAULT_FPS_HINT
}

/// Animation cycle manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Color Cycle Manifest v1")]
pub struct CycleManifest {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub version: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default = "default_fps_hint")]
    pub fps_hint: u32,
    /// Indexed PNG path relative to the manifest directory.
    #[serde(default = "default_image", skip_serializing_if = "is_default_image")]
    pub image: String,
    /// Optional RGB palette override (replaces the PNG's PLTE when present).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<Vec<[u8; 3]>>,
    #[serde(default)]
    pub cycles: Vec<Cycle>,
}

impl CycleManifest {
    pub fn new(cycles: Vec<Cycle>) -> Self {
        Self {
            schema: Some(CYCLE_SCHEMA_URL.to_owned()),
            version: Version,
            title: None,
            blend_mode: BlendMode::Standard,
            fps_hint: DEFAULT_FPS_HINT,
            image: default_image(),
            palette: None,
            cycles,
        }
    }

    /// Parses a manifest (JSONC accepted). `path` is only used for error messages.
    pub fn parse(path: &str, bytes: &[u8]) -> Result<Self> {
        crate::json::from_jsonc(path, bytes)
    }

    pub fn to_json(&self) -> String {
        // Serialization of plain data structures cannot fail.
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_todo_example_with_comments() {
        let src = br#"{
          "$schema": "https://example.com/schemas/color-cycle-manifest-v1.json",
          "version": 1,
          "title": "Jungle Waterfall - Morning",
          "blend_mode": "standard",
          "fps_hint": 60,
          "image": "scene.png", // default, can be omitted
          "cycles": [
            { "name": "main_waterfall", "start": 16, "end": 31, "rate_hz": 12.0, "mode": "forward" },
            { "name": "mist_shimmer", "start": 32, "end": 47, "rate_hz": 4.5, "mode": "pingpong" },
            { "name": "lower_stream", "start": 48, "end": 63, "rate_hz": 8.0, "mode": "reverse" }
          ]
        }"#;
        let m = CycleManifest::parse("m.json", src).unwrap();
        assert_eq!(m.cycles.len(), 3);
        assert_eq!(m.cycles[1].mode, CycleMode::Pingpong);
        assert_eq!(m.cycles[0].len(), 16);
        assert_eq!(m.image, "scene.png");
    }

    #[test]
    fn defaults_apply() {
        let m = CycleManifest::parse("m.json", br#"{"version":1}"#).unwrap();
        assert_eq!(m.image, DEFAULT_IMAGE);
        assert_eq!(m.fps_hint, 60);
        assert_eq!(m.blend_mode, BlendMode::Standard);
        assert!(m.cycles.is_empty());
    }

    #[test]
    fn rejects_wrong_version_and_unknown_fields() {
        let e = CycleManifest::parse("m.json", br#"{"version":2}"#).unwrap_err();
        assert!(e.to_string().contains("unsupported version 2"), "{e}");
        let e = CycleManifest::parse("m.json", br#"{"version":1,"bogus":true}"#).unwrap_err();
        assert!(e.to_string().contains("bogus"), "{e}");
        let e = CycleManifest::parse("m.json", br#"{"cycles":[]}"#).unwrap_err();
        assert!(e.to_string().contains("version"), "{e}");
    }

    #[test]
    fn roundtrips() {
        let mut m = CycleManifest::new(vec![Cycle {
            name: Some("a".into()),
            start: 1,
            end: 4,
            rate_hz: 2.5,
            mode: CycleMode::Reverse,
        }]);
        m.blend_mode = BlendMode::Blend;
        let back = CycleManifest::parse("m.json", m.to_json().as_bytes()).unwrap();
        assert_eq!(back, m);
    }
}
