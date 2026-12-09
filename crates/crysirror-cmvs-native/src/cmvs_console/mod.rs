//! Portable console GPU compositing, controller policy, and console filesystem
//! helpers shared by CrySirror Switch and PS Vita CMVS sessions.
pub mod backend;
pub mod controls;
#[cfg(feature = "std-fs")]
pub mod fs;
pub mod gpu;
mod gpu_device;
mod pad;
pub mod text_input;

#[cfg(feature = "std-fs")]
pub use fs::ConsoleFs;
pub use gpu::Compositor;
pub use gpu_device::{GpuDevice, GpuError, GpuTexture};
pub use pad::{PadInput, Touch};

/// What each console button means to the in-game controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonMap {
    /// Starts a game and leaves an error page.
    pub confirm: u32,
    /// Held in game, leaves the game.
    pub exit: u32,
    /// List navigation.
    pub up: u32,
    pub down: u32,
    pub page_up: u32,
    pub page_down: u32,
    /// In game: held buttons and the engine input codes they send.
    pub codes: Vec<(u32, usize)>,
    /// In game: buttons sending wheel notches (repeating while held).
    pub wheel_up: u32,
    pub wheel_down: u32,
}
