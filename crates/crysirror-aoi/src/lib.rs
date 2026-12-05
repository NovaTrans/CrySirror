//! Aoi/AGS engine surface for CrySirror (`adopt` mode).
//!
//! This crate carries the native semantics that are specific to the Aoi
//! engine: VFS/BOX8 container access, the `AOIEV8` event-script VM, its
//! syscall table and the `dragon.sav` save files. Image, audio, text and
//! composition mechanisms stay in the shared CrySirror services.
//!
//! The first landed piece is [`census`]: a read-only inventory that measures
//! the denominators (archives, entry classes, script counts, instruction
//! units, opcode histogram, save headers) before any adapter claim is made.

#![forbid(unsafe_code)]

pub mod census;

pub use census::{BOX8_MAGIC, BOX8_XOR_KEY, Census, OPCODE_DEFINED, SCRIPT_MAGIC};
