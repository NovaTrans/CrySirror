// SPDX-License-Identifier: MPL-2.0
//! WOLF RPG Editor (2.x and 3.x).
pub mod adapter;
pub mod crypt;
pub mod data;
pub mod files;
pub mod game;
pub mod gfx;
pub mod host;
mod host_db;
pub mod host_effect;
mod host_hidden;
pub mod host_string;
pub mod interp;
pub mod movement;
pub mod picfx;
pub mod render;
pub mod save;
pub mod step;
pub mod sysvars;
pub mod text;
pub mod textlayout;
pub mod vars;
pub use adapter::register;
