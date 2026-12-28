//! Wire protocol for `cyclpaper` CLI ↔ wallpaper daemon communication.
//!
//! Framing is newline-delimited JSON wrapped in a versioned envelope so protocol drift between
//! client and daemon fails loudly.

use std::path::PathBuf;

use cycl_core::BlendMode;
use cycl_core::loader::EntryKind;
use cycl_core::pack::ClockTime;
use serde::{Deserialize, Serialize};

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum JSON line size accepted from a peer (1 MiB).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub version: u32,
    pub request: Request,
}

impl RequestEnvelope {
    pub fn new(request: Request) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            request,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub version: u32,
    pub response: Response,
}

impl ResponseEnvelope {
    pub fn new(response: Response) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            response,
        }
    }
}

/// RPC commands sent by `cyclpaper` to the running wallpaper host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Switch active pack/scene or variant with optional transition and override policy.
    Apply(ApplyRequest),
    /// Explicitly pin playback position / parameters and engage a manual override.
    Set(SetRequest),
    /// Align active variant with wall-clock time against `schedule_hints.clock`.
    ClockTick(ClockTickRequest),
    /// Query current daemon state.
    Status,
    /// Re-read manifests and PNGs from disk, re-verifying bounds.
    Reload(ReloadRequest),
    /// Gracefully shut down the daemon.
    Stop,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRequest {
    /// Optional new pack directory, `.cycl` archive, or standalone scene manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Target variant inside the active or newly loaded pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Crossfade duration override in milliseconds (`None` uses the pack's default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_ms: Option<u64>,
    /// Hold manual override until another `Apply` or `Reload`.
    #[serde(default)]
    pub sticky: bool,
    /// Temporary override TTL in milliseconds before returning to clock schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_ms: Option<u64>,
}

/// Explicit playback position / parameter update.
///
/// Exact positioning semantics:
/// - `frame`: absolute frame index at the active scene's `fps_hint` (`t_ms = frame * 1000 / fps_hint`).
/// - `phase`: normalized loop phase in `[0.0, 1.0)` applied to every cycle's period.
/// - `step`: relative palette-slot offset added to every active cycle's accumulator.
///
/// Positioning fields are applied in order (`frame`, then `phase`, then `step`) if combined.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SetRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockTickRequest {
    /// Explicit local wall-clock time to evaluate (`None` uses daemon's current local clock).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<ClockTime>,
    /// Optional crossfade duration override in milliseconds on variant change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_ms: Option<u64>,
    /// Clear any active manual override when ticking.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadRequest {
    /// Preserve active cycle phase counters across reload.
    #[serde(default)]
    pub hot: bool,
}

/// Active manual override status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum OverrideState {
    None,
    Sticky,
    Ttl { remaining_ms: u64 },
    ManualSet,
}

/// Next scheduled variant boundary for packs with `schedule_hints.clock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextSchedule {
    pub variant: String,
    pub at: ClockTime,
    pub secs_until: u32,
}

/// Snapshot of daemon state returned by `Status` and mutating commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub pid: u32,
    pub socket: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<EntryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_variants: Vec<String>,
    pub override_state: OverrideState,
    pub speed: f64,
    pub blend: BlendMode,
    pub variant_blend: bool,
    pub paused: bool,
    pub phase: f64,
    pub fps_cap: u32,
    pub transitioning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_schedule: Option<NextSchedule>,
}

/// Reply sent by the daemon for every [`Request`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Response {
    Ok { status_info: StatusSnapshot },
    Stopping,
    Err { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_all_request_variants() {
        let requests = vec![
            Request::Apply(ApplyRequest {
                path: Some(PathBuf::from("/tmp/pack")),
                variant: Some("dusk".into()),
                transition_ms: Some(1500),
                sticky: true,
                ttl_ms: None,
            }),
            Request::Set(SetRequest {
                frame: Some(42),
                phase: Some(0.25),
                step: Some(-2),
                speed: Some(1.5),
                blend: Some(BlendMode::Blend),
                pause: Some(true),
            }),
            Request::ClockTick(ClockTickRequest {
                time: Some("17:30".parse().unwrap()),
                transition_ms: Some(4000),
                force: false,
            }),
            Request::Status,
            Request::Reload(ReloadRequest { hot: true }),
            Request::Stop,
        ];
        for req in requests {
            let env = RequestEnvelope::new(req);
            let json = serde_json::to_string(&env).unwrap();
            let back: RequestEnvelope = serde_json::from_str(&json).unwrap();
            assert_eq!(back, env);
        }
    }
}
