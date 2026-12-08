//! A headless `HostServices` double that records what the machine submits.
//!
//! This is the "no GPU" half of the leaf: it proves which commands the script
//! layer asks for without building the desktop stack. Pixel work still goes
//! through the shared decoder, so a recorded draw can be checked for a real
//! surface rather than trusted.

use crysirror_core::path::VfsPath;
use crysirror_core::service::{
    FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    HostServices, LogReceipt,
};
use crysirror_core::state::{ClientId, Command};

/// Records submitted commands and answers the clock deterministically.
#[derive(Default)]
pub struct RecordingHost {
    commands: Vec<Command>,
    clock: u64,
    face: Option<&'static str>,
    fonts_unavailable: bool,
    logs: Vec<String>,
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

    /// Publish one catalogue face answering [`crate::native::MESSAGE_FACE`].
    pub fn with_face(mut self, alias: &'static str) -> Self {
        self.face = Some(alias);
        self
    }

    /// Refuse the font-catalogue handle, the way a host without font
    /// services answers.
    pub fn without_font_catalogue(mut self) -> Self {
        self.fonts_unavailable = true;
        self
    }

    pub fn logs(&self) -> &[String] {
        &self.logs
    }
}

struct Faces {
    alias: Option<&'static str>,
}

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported(
            "recording host font registration",
        ))
    }

    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported(
            "recording host font status",
        ))
    }

    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }

    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }

    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok(self
            .alias
            .filter(|_| name == crate::native::MESSAGE_FACE)
            .map(str::to_owned))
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

    fn font_library(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn FontLibrary>> {
        if self.fonts_unavailable {
            return Err(crysirror_core::Error::Unsupported(
                "recording host font catalogue",
            ));
        }
        Ok(std::sync::Arc::new(Faces { alias: self.face }))
    }

    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<LogReceipt> {
        self.logs.push(message.to_string());
        Ok(LogReceipt {
            client,
            sequence: self.logs.len() as u64,
        })
    }
}
