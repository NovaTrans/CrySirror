//! Maintained CMVS/CVNS native runtime imported from `Shizuku-in/cmvs-rs`
//! (MIT OR Apache-2.0) for CrySirror's integrated mode.
//!
//! No OS windowing, event loop, or OS audio playback devices are compiled in:
//! rendering outputs logical RGBA8 frames (`cmvs_wgpu` / CPU raster / console
//! GPU draw queues) and audio outputs pull-mode PCM (`cmvs_audio::PcmOutput`).
#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

extern crate self as cmvs_core;

pub mod format;
pub mod host;
pub mod profile;
pub mod render;
pub mod runtime;
pub mod vm;

pub mod cmvs_audio;
#[allow(unreachable_patterns)]
pub mod cmvs_console;
#[allow(unreachable_patterns)]
pub mod cmvs_font;
#[allow(unreachable_patterns)]
pub mod cmvs_host;
pub mod cmvs_video;
#[cfg(feature = "wgpu-renderer")]
pub mod cmvs_wgpu;

pub use host::TextEncoding;

use std::fmt;

/// A format validation failure, with a short description of the failed check.
///
/// Includes malformed, unsupported, and oversized data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(pub &'static str);

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for FormatError {}

/// Walk an error's `source` chain to locate the first inner error of type `T`.
pub(crate) fn find_error_source<'a, T: std::error::Error + 'static>(
    mut current: Option<&'a (dyn std::error::Error + 'static)>,
) -> Option<&'a T> {
    while let Some(error) = current {
        if let Some(found) = error.downcast_ref::<T>() {
            return Some(found);
        }
        current = error.source();
    }
    None
}

/// Maximum payload accepted by bounded readers, in bytes (64 MiB).
///
/// This is an allocation policy, not an on-disk format limit or a process memory budget.
pub const MAX_PAYLOAD: usize = 64 * 1024 * 1024;
