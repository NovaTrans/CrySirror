//! A headless `HostServices` double that records what the machine submits.
//!
//! This is the "no GPU" half of the leaf: it proves which commands the script
//! layer asks for without building the desktop stack. Pixel work still goes
//! through the shared decoder, so a recorded draw can be checked for a real
//! surface rather than trusted.

use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices};
use crysirror_core::state::{ClientId, Command};

/// Records submitted commands and answers the clock deterministically.
#[derive(Default)]
pub struct RecordingHost {
    commands: Vec<Command>,
    clock: u64,
}

impl RecordingHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn take(&mut self) -> Vec<Command> {
        core::mem::take(&mut self.commands)
    }

    /// Advance the fake clock; the machine never reads wall time.
    pub fn set_clock(&mut self, ms: u64) {
        self.clock = ms;
    }
}

impl FileSystem for RecordingHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("recording host files"))
    }

    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for RecordingHost {
    fn submit(&mut self, _client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.commands.extend_from_slice(commands);
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.clock
    }
}
