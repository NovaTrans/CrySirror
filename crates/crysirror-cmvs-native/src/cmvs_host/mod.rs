//! Portable CMVS host session building blocks shared across CrySirror hosts.
mod backend;
mod comment_input;
mod encoding;
mod error;
mod frame;
mod input;
mod session;

pub use backend::HostBackend;
pub use comment_input::{CommentInput, CommentInputRequest};
pub use encoding::{
    EncodingPolicy, conversion_encoding_with_fs, resolve_encoding_with_fs,
    resolve_profile_encoding_with_fs,
};
pub use error::PlayerError;
pub use frame::{
    GpuFrameSource, GpuTarget, compose_cpu_frame, compose_cpu_frame_with_capture,
    compose_gpu_frame, with_gpu_target,
};
pub use input::InputState;
pub use session::{
    GameBootstrap, HostSession, KeyBindingPolicy, MovieConfig, RuntimeOpenReport, SessionConfig,
    bind_font,
};

/// Default `HostFs` for local filesystem hosts (`StdFs`).
#[cfg(feature = "std-fs")]
pub fn default_host_fs() -> std::sync::Arc<dyn crate::host::filesystem::HostFs> {
    crate::host::filesystem::default_fs()
}
