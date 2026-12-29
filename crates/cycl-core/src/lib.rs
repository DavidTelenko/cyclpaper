//! `cycl-core`: platform-free color-cycling engine.
//!
//! * [`manifest`] / [`pack`]: `*.cycle.json` and `pack.json` data model (JSONC accepted on read).
//! * [`image`]: indexed PNG (`PLTE` + `tRNS`) decoding and encoding.
//! * [`animator`]: CLUT rotation state machine (`standard` and `blend`, canvascycle parity).
//! * [`render`]: palette LUT expansion into packed pixel buffers.
//! * [`store`] / [`loader`]: directory and in-memory `.cycl` archive access with path sanitizing.
//! * [`validate`]: structural validation reports.
//! * [`archive`]: `.cycl` archive building.
//! * [`schedule`]: clock based variant resolution ([`schedule::ResolvedPlan`]).

pub mod animator;
pub mod archive;
pub mod blend;
pub mod error;
pub mod image;
mod json;
pub mod loader;
pub mod manifest;
pub mod pack;
pub mod produce;
pub mod render;
pub mod schedule;
pub mod schema;
pub mod store;
pub mod validate;

pub use animator::Animator;
pub use error::{Error, Result};
pub use image::{IndexedImage, Rgba};
pub use loader::{Bundle, Pack, Scene};
pub use manifest::{BlendMode, Cycle, CycleManifest, CycleMode};
pub use pack::PackManifest;
