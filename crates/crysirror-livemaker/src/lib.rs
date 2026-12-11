// SPDX-License-Identifier: MPL-2.0
//! LiveMaker (Live Maker 2/3, LiveNovel) engine surface for CrySirror,
//! `adopt` mode. See README.md for the contract, evidence and gaps.
//!
//! * [`lsb`] — `*.lsb` charts and the `*.lpb` project, all 64 command types;
//! * [`tpword`] — compiled scenario text embedded in `TextIns`;
//! * [`expr`] — `TLiveParser` evaluation and the 171-entry function inventory;
//! * [`props`] — component property ids;
//! * [`value`] — values, variables and their scopes;
//! * [`vm`] — the command executor and component objects;
//! * [`adapter`] — the `livemaker` factory over shared layers/audio.
#![forbid(unsafe_code)]

pub mod adapter;
mod capture;
mod extract;
mod cgcaption;
mod editors;
mod gauge;
mod range_control;
mod history;
mod guest_file;
pub mod host_action;
mod image_map;
mod tile;
pub mod db;
pub mod expr;
pub mod lcm;
pub mod lpm;
pub mod mes_layout;
pub mod native_save;
pub mod lsb;
pub mod props;
pub mod tpword;
pub mod value;
pub mod vm;
mod wallpaper;
mod width;

pub use adapter::{Config, ENGINE_ID, LiveMakerVm, register};

pub mod fire;
pub mod particle;
pub mod window_menu;
pub mod wipe;
