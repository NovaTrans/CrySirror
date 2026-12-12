// SPDX-License-Identifier: MPL-2.0
//! Normalized gamepad input; enable the native feature for desktop device discovery.
use serde::{Deserialize, Serialize};

pub mod touch;

#[cfg(feature = "native")]
mod native;
#[cfg(feature = "native")]
mod worker;
#[cfg(feature = "native")]
pub use worker::Backend;

/// Maximum simultaneously connected devices in the engine input contract.
pub const MAX_GAMEPADS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadFamily {
    #[default]
    Generic,
    Xbox,
    Playstation,
    Nintendo,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadButton {
    South,
    East,
    West,
    North,
    LeftShoulder,
    RightShoulder,
    LeftTrigger,
    RightTrigger,
    Select,
    Start,
    Guide,
    LeftStick,
    RightStick,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
    DpadX,
    DpadY,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GamepadEvent {
    Connected {
        id: u32,
        family: GamepadFamily,
    },
    Disconnected {
        id: u32,
    },
    Button {
        id: u32,
        button: PadButton,
        value: f32,
    },
    Axis {
        id: u32,
        axis: PadAxis,
        value: f32,
    },
}

/// OS mapping identity (a model GUID, not a hardware serial). Identical models
/// require explicit profile-slot selection to keep mappings independent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: u32,
    pub name: String,
    pub model: String,
}
