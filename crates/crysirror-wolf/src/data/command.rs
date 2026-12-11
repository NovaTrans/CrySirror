// SPDX-License-Identifier: MPL-2.0
//! Event command records, shared by map event pages and common events:
//! a count byte (int arguments + 1), the command code, the int arguments,
//! the indent, a string count and the strings, then a terminator (0 for a
//! plain command, 1 for a movement command followed by its route). From
//! 3.5 data (map version 0x67, common event version 0x93) each record ends
//! with a length-prefixed byte block.
use super::Reader;
use anyhow::{Result, bail, ensure};

/// Command codes (the editor's command numbers).
pub mod code {
    pub const BLANK: u32 = 0;
    pub const CHECKPOINT: u32 = 99;
    pub const MESSAGE: u32 = 101;
    pub const CHOICES: u32 = 102;
    pub const COMMENT: u32 = 103;
    pub const STOP_MESSAGE: u32 = 104;
    pub const STOP_CHOICE: u32 = 105;
    pub const DEBUG_MESSAGE: u32 = 106;
    pub const CLEAR_DEBUG_TEXT: u32 = 107;
    pub const VARIABLE_CONDITION: u32 = 111;
    pub const STRING_CONDITION: u32 = 112;
    pub const SET_VARIABLE: u32 = 121;
    pub const SET_STRING: u32 = 122;
    pub const INPUT_KEY: u32 = 123;
    pub const SET_VARIABLE_EX: u32 = 124;
    pub const AUTO_INPUT: u32 = 125;
    pub const BAN_INPUT: u32 = 126;
    pub const TELEPORT: u32 = 130;
    pub const SOUND: u32 = 140;
    pub const PICTURE: u32 = 150;
    pub const CHANGE_COLOR: u32 = 151;
    pub const SET_TRANSITION: u32 = 160;
    pub const PREPARE_TRANSITION: u32 = 161;
    pub const EXECUTE_TRANSITION: u32 = 162;
    pub const START_LOOP: u32 = 170;
    pub const BREAK_LOOP: u32 = 171;
    pub const BREAK_EVENT: u32 = 172;
    pub const ERASE_EVENT: u32 = 173;
    pub const RETURN_TO_TITLE: u32 = 174;
    pub const END_GAME: u32 = 175;
    pub const START_LOOP2: u32 = 176;
    pub const STOP_NON_PIC: u32 = 177;
    pub const RESUME_NON_PIC: u32 = 178;
    pub const LOOP_TIMES: u32 = 179;
    pub const WAIT: u32 = 180;
    pub const MOVE: u32 = 201;
    pub const WAIT_FOR_MOVE: u32 = 202;
    pub const COMMON_EVENT: u32 = 210;
    pub const COMMON_EVENT_RESERVE: u32 = 211;
    pub const SET_LABEL: u32 = 212;
    pub const JUMP_LABEL: u32 = 213;
    pub const SAVE_LOAD: u32 = 220;
    pub const LOAD_GAME: u32 = 221;
    pub const SAVE_GAME: u32 = 222;
    pub const MOVE_DURING_EVENT_ON: u32 = 230;
    pub const MOVE_DURING_EVENT_OFF: u32 = 231;
    pub const CHIP: u32 = 240;
    pub const CHIP_SET: u32 = 241;
    pub const DATABASE: u32 = 250;
    pub const DATABASE_CSV: u32 = 251;
    pub const DATABASE_DATA: u32 = 252;
    pub const XY_CELL: u32 = 255;
    pub const XY_CSV: u32 = 256;
    pub const XY_DATA: u32 = 257;
    pub const DOWNLOAD: u32 = 260;
    pub const SPEECH: u32 = 141;
    pub const CHIP_OVERWRITE: u32 = 242;
    pub const PARTY: u32 = 270;
    pub const MAP_EFFECT: u32 = 280;
    pub const SCROLL_SCREEN: u32 = 281;
    pub const EFFECT: u32 = 290;
    pub const COMMON_EVENT_BY_NAME: u32 = 300;
    pub const CHOICE_CASE: u32 = 401;
    pub const SPECIAL_CHOICE_CASE: u32 = 402;
    pub const ELSE_CASE: u32 = 420;
    pub const CANCEL_CASE: u32 = 421;
    pub const LOOP_END: u32 = 498;
    pub const BRANCH_END: u32 = 499;
    pub const PRO_FEATURE: u32 = 1000;
}

/// One step of a movement route: its code and int arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteCommand {
    pub code: u8,
    pub args: Vec<i32>,
}

/// A route with its flags (repeat, skip impossible moves, wait).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    pub flags: u8,
    pub commands: Vec<RouteCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub code: u32,
    pub args: Vec<i32>,
    pub strings: Vec<String>,
    pub indent: u8,
    /// Movement commands (terminator 1): five header bytes and the route.
    pub movement: Option<([u8; 5], Route)>,
    /// 3.5 trailing block.
    pub extra: Vec<u8>,
}

impl RouteCommand {
    pub fn read(r: &mut Reader) -> Result<Self> {
        let code = r.u8()?;
        let n = r.u8()?;
        let args = (0..n).map(|_| r.i32()).collect::<Result<_>>()?;
        r.expect(&[1, 0], "route command terminator")?;
        Ok(Self { code, args })
    }
}

pub fn read_route_commands(r: &mut Reader) -> Result<Vec<RouteCommand>> {
    let n = r.count()?;
    (0..n).map(|_| RouteCommand::read(r)).collect()
}

impl Command {
    pub fn read(r: &mut Reader, v35: bool) -> Result<Self> {
        let at = r.at();
        let n = r.u8()?;
        ensure!(n >= 1, "command at {at:#x} with argument count byte 0");
        let code = r.u32()?;
        let args = (0..n - 1).map(|_| r.i32()).collect::<Result<_>>()?;
        let indent = r.u8()?;
        let ns = r.u8()?;
        let strings = (0..ns).map(|_| r.string()).collect::<Result<_>>()?;
        let movement = match r.u8()? {
            0 => None,
            1 => {
                let head: [u8; 5] = r.bytes(5)?.try_into().unwrap();
                let flags = r.u8()?;
                Some((head, Route { flags, commands: read_route_commands(r)? }))
            }
            t => bail!("command {code} at {at:#x} has terminator {t:#04x}"),
        };
        let extra = if v35 {
            let n = r.u8()?;
            r.bytes(n as usize)?.to_vec()
        } else {
            Vec::new()
        };
        Ok(Self { code, args, strings, indent, movement, extra })
    }

    pub fn arg(&self, i: usize) -> i32 {
        self.args.get(i).copied().unwrap_or(0)
    }
    pub fn string(&self, i: usize) -> &str {
        self.strings.get(i).map_or("", |s| s.as_str())
    }
}

pub fn read_commands(r: &mut Reader, v35: bool) -> Result<Vec<Command>> {
    let n = r.count()?;
    (0..n).map(|_| Command::read(r, v35)).collect()
}
