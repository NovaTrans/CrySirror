//! Aoi/AGS engine surface for CrySirror (`adopt` mode).
//!
//! This crate carries the native semantics that are specific to the Aoi
//! engine: VFS/BOX8 container access, the `AOIEV8` event-script VM, its
//! syscall table and the `dragon.sav` save files. Image, audio, text and
//! composition mechanisms stay in the shared CrySirror services.
//!
//! Landed pieces:
//!
//! * [`census`] — read-only inventory of the denominators (archives, entry
//!   classes, script counts, instruction units, opcode histogram, save
//!   headers) before any adapter claim is made;
//! * [`archive`] — mounts `*.vfs` through the shared `aoi/vfs` reader, opens
//!   BOX8 containers and splits `AOIEV8` bodies into code and string heap;
//! * [`media`] — dispatches image entries to the shared `aoi/iph`/`aoi/agf`
//!   decoders and strips the `AoiOgg` wrapper through the shared `aoi/aog`;
//! * [`vm`] — the instruction machine restricted to the opcodes whose native
//!   handler body was read, with named failures for the rest;
//! * [`syscalls`] — the image draw path over [`media`];
//! * [`recording`] — a headless `HostServices` double for replay.

#![forbid(unsafe_code)]

pub mod archive;
pub mod census;
pub mod media;
pub mod recording;
pub mod syscalls;
pub mod vm;

pub use archive::{BoxArchive, Mount, Script, mount_archives};
pub use census::{BOX8_MAGIC, BOX8_XOR_KEY, Census, OPCODE_DEFINED, SCRIPT_MAGIC};
pub use media::{AudioCodec, DecodedAudio, load_image, open_audio};
pub use recording::RecordingHost;
pub use syscalls::DrawCall;
pub use vm::{Machine, VmYield};
