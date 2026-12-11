// SPDX-License-Identifier: MPL-2.0
//! `CommonEvent.dat`: a version byte (0x8f–0x92 plain; 0x93 and later with
//! an LZ4-packed body and 3.5 command blocks), the event count, the events
//! and a terminator byte.
use super::command::{Command, read_commands};
use super::{Kind, Reader, open, unpack_lz4};
use anyhow::{Result, bail, ensure};

#[derive(Clone, Debug, Default)]
pub struct CommonEvent {
    pub id: u32,
    /// Trigger (low nibble: 0 call only, 1 auto, 2 parallel, 3 parallel
    /// always) and the condition's operator (high nibble: 0 >, 1 ≥, 2 =,
    /// 3 ≤, 4 <, 5 ≠, 6 bits set) on `variable` against `value`.
    pub trigger: u8,
    pub variable: i32,
    pub value: i32,
    /// Numbers of int and string arguments.
    pub int_args: u8,
    pub string_args: u8,
    pub name: String,
    pub commands: Vec<Command>,
    pub memo: String,
    pub description: String,
    /// Argument names, types, option labels and option values.
    pub arg_names: Vec<String>,
    pub arg_flags: Vec<u8>,
    pub arg_option_labels: Vec<Vec<String>>,
    pub arg_option_values: Vec<Vec<u32>>,
    /// Argument defaults and counts (0x1d bytes).
    pub arg_block: [u8; 0x1d],
    /// Names of the self variables (CSelf 0–99).
    pub self_names: Vec<String>,
    pub return_name: String,
    /// 0x92 tail (2.2+): a string and an int.
    pub tail: Option<(String, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct CommonEvents {
    pub version: u8,
    pub events: Vec<CommonEvent>,
    pub terminator: u8,
}

impl CommonEvent {
    fn read(r: &mut Reader, v35: bool) -> Result<Self> {
        r.expect_u8(0x8e, "common event header")?;
        let id = r.u32()?;
        let trigger = r.u8()?;
        let variable = r.i32()?;
        let value = r.i32()?;
        let int_args = r.u8()?;
        let string_args = r.u8()?;
        let name = r.string()?;
        let commands = read_commands(r, v35)?;
        let memo = r.string()?;
        let description = r.string()?;
        r.expect_u8(0x8f, "common event arguments")?;
        let arg_names = r.strings()?;
        let arg_flags = r.byte_array()?;
        let n = r.count()?;
        let arg_option_labels = (0..n).map(|_| r.strings()).collect::<Result<_>>()?;
        let n = r.count()?;
        let arg_option_values = (0..n).map(|_| r.u32s()).collect::<Result<_>>()?;
        let arg_block: [u8; 0x1d] = r.bytes(0x1d)?.try_into().unwrap();
        let self_names = (0..100).map(|_| r.string()).collect::<Result<_>>()?;
        r.expect_u8(0x91, "common event return")?;
        let return_name = r.string()?;
        let tail = match r.u8()? {
            0x91 => None,
            0x92 => {
                let s = r.string()?;
                let v = r.u32()?;
                r.expect_u8(0x92, "common event end")?;
                Some((s, v))
            }
            b => bail!("common event {id} end marker {b:#04x}"),
        };
        Ok(Self {
            id,
            trigger,
            variable,
            value,
            int_args,
            string_args,
            name,
            commands,
            memo,
            description,
            arg_names,
            arg_flags,
            arg_option_labels,
            arg_option_values,
            arg_block,
            self_names,
            return_name,
            tail,
        })
    }
}

impl CommonEvents {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let o = open(data, Kind::CommonEvent)?;
        let mut r = Reader::new(&o.bytes, o.encoding);
        r.seek(o.body)?;
        let version = r.u8()?;
        let v35 = version >= 0x93;
        let unpacked;
        let mut r = if v35 {
            unpacked = unpack_lz4(&mut r)?;
            ensure!(r.eof(), "data after the packed common events");
            Reader::new(&unpacked, o.encoding)
        } else {
            r
        };
        let n = r.count()?;
        let events = (0..n).map(|_| CommonEvent::read(&mut r, v35)).collect::<Result<Vec<_>>>()?;
        let terminator = r.u8()?;
        ensure!(terminator >= 0x89, "common events terminator {terminator:#04x}");
        ensure!(r.eof(), "{} bytes after the common events", r.remaining());
        Ok(Self { version, events, terminator })
    }
}
