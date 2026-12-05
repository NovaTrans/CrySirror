//! Aoi/AGS engine surface for CrySirror (`adopt` mode).
//!
//! This crate carries the native semantics that are specific to the Aoi
//! engine: VFS/BOX8 container access, the `AOIEV8` event-script VM, its
//! syscall inventory and the `dragon.sav` save files. Image, audio, text and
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
//! * [`vm`] — the instruction machine: every opcode the retail scripts use,
//!   each with its native handler address, and named refusals elsewhere;
//! * [`syscalls`] — the script-reachable `AGS.dll` inventory with one status
//!   per call, plus the shared image draw path;
//! * [`adapter`] — the `aoi` factory and [`adapter::AoiVm`] adapter;
//! * [`native`] — the `GameStart` and `Title` native tasks above the scripts;
//! * [`recording`] — a headless `HostServices` double for replay.

#![forbid(unsafe_code)]

pub mod adapter;
pub mod archive;
pub mod census;
pub mod media;
pub mod native;
pub mod recording;
pub mod syscalls;
pub mod vm;

pub use adapter::{AoiVm, ENGINE_ID, register};
pub use archive::{BoxArchive, Mount, Script, mount_archives};
pub use census::{BOX8_MAGIC, BOX8_XOR_KEY, Census, OPCODE_DEFINED, SCRIPT_MAGIC};
pub use crysirror_core::vm::VmYield;
pub use media::{AudioCodec, DecodedAudio, load_image, open_audio};
pub use native::{BOOT_CONTAINER, BOOT_ENTRY, TITLE_ENTRIES, TitleFrame, boot_title, game_start};
pub use recording::RecordingHost;
pub use syscalls::{Call, DrawCall, INVENTORY, Status};
pub use vm::{Area, Machine, OpenSyscall, Operand, Unmapped};
