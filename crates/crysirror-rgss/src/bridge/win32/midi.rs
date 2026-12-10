// SPDX-License-Identifier: MPL-2.0
//! WINMM MIDI output: device 0 is a General MIDI software synthesizer (the
//! shared live MIDI channel of the host audio service, `PlayMidiStream`);
//! MIDI_MAPPER selects it as well. Short and long messages, MIDIHDR state,
//! volume, and `midiStream*` buffers scheduled by tempo and time division
//! on the multimedia clock. There are no MIDI input devices.
use super::{
    kernel::{put32, word},
    memory::{read_bytes, store_at},
    state,
};
use crate::{Event, sound::Action};
use anyhow::Result;
use crysirror_core::service::{AudioParameters, AudioRequest, PcmBus};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::winmm::{self as mm, MidiHeader, MidiOut, MidiStream, StreamOutput};

pub(super) const EXPORTS: &[&str] = &[
    "midiInGetNumDevs", "midiInGetDevCapsA", "midiInGetDevCapsW", "midiInOpen", "midiConnect", "midiDisconnect",
    "midiOutGetNumDevs", "midiOutGetDevCapsA", "midiOutGetDevCapsW", "midiOutOpen", "midiOutClose",
    "midiOutShortMsg", "midiOutLongMsg", "midiOutPrepareHeader", "midiOutUnprepareHeader", "midiOutReset",
    "midiOutSetVolume", "midiOutGetVolume", "midiOutGetErrorTextA", "midiOutGetErrorTextW", "midiOutGetID",
    "midiOutMessage", "midiOutCachePatches", "midiOutCacheDrumPatches", "midiStreamOpen", "midiStreamClose",
    "midiStreamOut", "midiStreamPause", "midiStreamRestart", "midiStreamStop", "midiStreamPosition",
    "midiStreamProperty",
];

const MIDI_CHANNEL_BASE: u32 = 0x3d00;

fn send(vm: &mut Vm, channel: u32, messages: Vec<Vec<u8>>) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    state(vm)?.exchange(Event::Sound(Action::Request(AudioRequest::MidiMessages { channel, messages })))
}

fn now_ms(vm: &mut Vm) -> Result<f64> {
    Ok(state(vm)?.win32_clock.counter() as f64 / 10_000.)
}

fn notify(vm: &mut Vm, h: u32, msg: u32, p1: u32) -> Result<()> {
    let Some(d) = state(vm)?.win32_winmm.midis.get(&h) else { return Ok(()) };
    let (flags, callback, instance) = (d.flags, d.callback, d.instance);
    super::winmm::notify_device(vm, flags, callback, instance, h, msg, p1)
}

fn header_flags(vm: &mut Vm, hdr: Value) -> Result<u32, u32> {
    let b = read_bytes(vm, hdr, 20).map_err(|_| mm::MMSYSERR_INVALPARAM)?;
    Ok(u32::from_le_bytes(b[16..20].try_into().unwrap()))
}
fn set_flags(vm: &mut Vm, hdr: Value, flags: u32) {
    let _ = store_at(vm, hdr, 16, &flags.to_le_bytes());
}
/// lpData bytes of a MIDIHDR (`recorded`: dwBytesRecorded, else dwBufferLength).
fn header_data(vm: &mut Vm, hdr: Value, recorded: bool) -> Result<Vec<u8>, u32> {
    let b = read_bytes(vm, hdr, 12).map_err(|_| mm::MMSYSERR_INVALPARAM)?;
    let data = u32::from_le_bytes(b[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(b[if recorded { 8..12 } else { 4..8 }].try_into().unwrap());
    if len > 1 << 20 {
        return Err(mm::MMSYSERR_INVALPARAM);
    }
    read_bytes(vm, Value::Int(data.into()), len as usize).map_err(|_| mm::MMSYSERR_INVALPARAM)
}

fn error_text(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "The specified command was carried out.",
        1 => "Undefined external error.",
        2 => "A device ID has been used that is out of range for your system.",
        5 => "The specified device handle is invalid.",
        8 => "The function requested by a message is not supported.",
        10 => "An invalid flag was passed to a system function.",
        11 => "An invalid parameter was passed to a system function.",
        64 => "The MIDI header was not prepared. Use the Prepare function to prepare the header, and then try again.",
        65 => "Cannot perform this operation while media data is still playing. Reset the device, or wait until the data is finished playing.",
        66 => "A MIDI map was not found. There may be a problem with the driver, or the MIDIMAP.CFG file may be corrupt or missing.",
        67 => "The port is transmitting data to the device. Wait until the data has been transmitted, and then try again.",
        68 => "The current MIDI Mapper setup refers to a MIDI device that is not installed on the system.",
        69 => "The MIDI device was not found.",
        70 => "The MIDI Mapper cannot find the instrument selected in the setup.",
        71 => "The MIDI device is already in use.",
        _ => return None,
    })
}

fn open(vm: &mut Vm, id: u32, callback: u32, instance: u32, flags: u32, stream: bool) -> Result<Result<u32, u32>> {
    if id != 0 && id != mm::MIDI_MAPPER {
        return Ok(Err(mm::MMSYSERR_BADDEVICEID));
    }
    if !matches!(flags & 0x70000, 0 | 0x10000 | 0x20000 | 0x30000 | 0x50000) || flags & !0x7_0020 != 0 {
        return Ok(Err(mm::MMSYSERR_INVALFLAG));
    }
    let w = &mut state(vm)?.win32_winmm;
    let h = w.handle();
    let channel = MIDI_CHANNEL_BASE + (h >> 2 & 0xff);
    let clock = 0.;
    w.midis.insert(h, MidiOut {
        handle: h,
        channel,
        callback,
        instance,
        flags,
        volume: 0xffff_ffff,
        running: 0,
        stream: stream.then(MidiStream::default),
        clock_ms: clock,
    });
    let parameters = AudioParameters { gain: 1., bus: PcmBus::Music, rate: 1., restart: true, ..Default::default() };
    state(vm)?.exchange(Event::Sound(Action::Begin(AudioRequest::PlayMidiStream { channel, parameters })))?;
    let now = now_ms(vm)?;
    if let Some(d) = state(vm)?.win32_winmm.midis.get_mut(&h) {
        d.clock_ms = now;
    }
    notify(vm, h, mm::MOM_OPEN, 0)?;
    Ok(Ok(h))
}

fn device(vm: &mut Vm, h: Value) -> Result<Option<(u32, u32)>> {
    let h = word(h).unwrap_or(0);
    Ok(state(vm)?.win32_winmm.midis.get(&h).map(|d| (h, d.channel)))
}

/// Return finished stream buffers (MHDR_DONE, MOM_DONE).
fn done(vm: &mut Vm, h: u32, headers: Vec<u32>) -> Result<()> {
    for a in headers {
        let a = Value::Int(a.into());
        let f = header_flags(vm, a).unwrap_or(0);
        set_flags(vm, a, (f | mm::MHDR_DONE) & !mm::MHDR_INQUEUE);
        notify(vm, h, mm::MOM_DONE, word(a).unwrap_or(0))?;
    }
    Ok(())
}

/// Advance every playing stream to the multimedia clock.
pub(super) fn poll(vm: &mut Vm) -> Result<()> {
    let handles: Vec<u32> = state(vm)?.win32_winmm.midis.iter().filter(|(_, d)| d.stream.is_some()).map(|(h, _)| *h).collect();
    if handles.is_empty() {
        return Ok(());
    }
    let now = now_ms(vm)?;
    for h in handles {
        let (channel, out) = {
            let Some(d) = state(vm)?.win32_winmm.midis.get_mut(&h) else { continue };
            let elapsed = (now - d.clock_ms).max(0.);
            d.clock_ms = now;
            let out = d.stream.as_mut().map(|s| s.advance(elapsed)).unwrap_or_default();
            (d.channel, out)
        };
        let mut messages = Vec::new();
        for o in out {
            match o {
                StreamOutput::Message(m) => messages.push(m),
                StreamOutput::Position(address, offset) => {
                    send(vm, channel, std::mem::take(&mut messages))?;
                    let _ = store_at(vm, Value::Int(address.into()), 28, &offset.to_le_bytes());
                    notify(vm, h, mm::MOM_POSITIONCB, address)?;
                }
                StreamOutput::Done(address) => {
                    send(vm, channel, std::mem::take(&mut messages))?;
                    done(vm, h, vec![address])?;
                }
            }
        }
        send(vm, channel, messages)?;
    }
    Ok(())
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<u32> {
    let wide = name.ends_with('W');
    Ok(match (name, args) {
        ("midiInGetNumDevs", []) => 0,
        ("midiInGetDevCapsA" | "midiInGetDevCapsW", [_, _, _]) => mm::MMSYSERR_BADDEVICEID,
        ("midiInOpen", [out, ..]) => {
            put32(vm, *out, 0).ok();
            mm::MMSYSERR_BADDEVICEID
        }
        ("midiConnect" | "midiDisconnect", _) => mm::MMSYSERR_NOTSUPPORTED,
        ("midiOutGetNumDevs", []) => 1,
        ("midiOutGetDevCapsA" | "midiOutGetDevCapsW", [id, caps, size]) => {
            let id = word(*id).unwrap_or(0);
            let mapper = id == mm::MIDI_MAPPER || id == 0xffff;
            if !mapper && id != 0 && device(vm, Value::Int(id.into()))?.is_none() {
                return Ok(mm::MMSYSERR_BADDEVICEID);
            }
            let b = mm::midi_out_caps(mapper, wide);
            let n = (word(*size).unwrap_or(0) as usize).min(b.len());
            if n == 0 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            if store_at(vm, *caps, 0, &b[..n]).is_err() {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            0
        }
        ("midiOutOpen", [out, id, callback, instance, flags]) => {
            let r = open(vm, word(*id).unwrap_or(0), word(*callback).unwrap_or(0), word(*instance).unwrap_or(0), word(*flags).unwrap_or(0), false)?;
            match r {
                Ok(h) => {
                    put32(vm, *out, h).ok();
                    0
                }
                Err(e) => {
                    put32(vm, *out, 0).ok();
                    e
                }
            }
        }
        ("midiStreamOpen", [out, id, count, callback, instance, flags]) => {
            if word(*count).unwrap_or(0) != 1 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let id = read_bytes(vm, *id, 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
            match open(vm, id, word(*callback).unwrap_or(0), word(*instance).unwrap_or(0), word(*flags).unwrap_or(0), true)? {
                Ok(h) => {
                    put32(vm, *out, h).ok();
                    0
                }
                Err(e) => e,
            }
        }
        ("midiOutGetErrorTextA" | "midiOutGetErrorTextW", [code, buf, size]) => {
            let Some(text) = error_text(word(*code).unwrap_or(u32::MAX)) else { return Ok(mm::MMSYSERR_BADERRNUM) };
            let size = word(*size).unwrap_or(0) as usize;
            if size == 0 {
                return Ok(0);
            }
            let mut bytes: Vec<u8> = if wide {
                text.encode_utf16().take(size - 1).flat_map(u16::to_le_bytes).chain([0, 0]).collect()
            } else {
                text.bytes().take(size - 1).chain([0]).collect()
            };
            bytes.truncate(if wide { size * 2 } else { size });
            if store_at(vm, *buf, 0, &bytes).is_err() {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            0
        }
        (_, [h, rest @ ..]) => {
            let Some((handle, channel)) = device(vm, *h)? else { return Ok(mm::MMSYSERR_INVALHANDLE) };
            handle_call(vm, name, handle, channel, rest)?
        }
        _ => mm::MMSYSERR_INVALPARAM,
    })
}

fn stream(vm: &mut Vm, h: u32) -> Result<Option<&mut MidiStream>> {
    Ok(state(vm)?.win32_winmm.midis.get_mut(&h).and_then(|d| d.stream.as_mut()))
}

fn handle_call(vm: &mut Vm, name: &str, h: u32, channel: u32, a: &[Value]) -> Result<u32> {
    Ok(match (name, a) {
        ("midiOutShortMsg", [msg]) => {
            let msg = word(*msg).unwrap_or(0);
            let bytes = {
                let d = state(vm)?.win32_winmm.midis.get_mut(&h).unwrap();
                mm::short_message(msg, &mut d.running)
            };
            match bytes {
                Some(b) => {
                    send(vm, channel, vec![b])?;
                    0
                }
                None => mm::MMSYSERR_INVALPARAM,
            }
        }
        ("midiOutPrepareHeader" | "midiOutUnprepareHeader", [hdr, size]) => {
            if word(*size).unwrap_or(0) < 32 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let Ok(flags) = header_flags(vm, *hdr) else { return Ok(mm::MMSYSERR_INVALPARAM) };
            if name == "midiOutPrepareHeader" {
                set_flags(vm, *hdr, flags | mm::MHDR_PREPARED);
            } else {
                if flags & mm::MHDR_INQUEUE != 0 {
                    return Ok(mm::MIDIERR_STILLPLAYING);
                }
                set_flags(vm, *hdr, flags & !mm::MHDR_PREPARED);
            }
            0
        }
        ("midiOutLongMsg", [hdr, size]) => {
            if word(*size).unwrap_or(0) < 32 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let Ok(flags) = header_flags(vm, *hdr) else { return Ok(mm::MMSYSERR_INVALPARAM) };
            if flags & mm::MHDR_PREPARED == 0 {
                return Ok(mm::MIDIERR_UNPREPARED);
            }
            let data = match header_data(vm, *hdr, false) {
                Ok(d) => d,
                Err(e) => return Ok(e),
            };
            send(vm, channel, vec![data])?;
            set_flags(vm, *hdr, (flags | mm::MHDR_DONE) & !mm::MHDR_INQUEUE);
            notify(vm, h, mm::MOM_DONE, word(*hdr).unwrap_or(0))?;
            0
        }
        ("midiStreamOut", [hdr, size]) => {
            if word(*size).unwrap_or(0) < 32 || stream(vm, h)?.is_none() {
                return Ok(if stream(vm, h)?.is_none() { mm::MMSYSERR_INVALHANDLE } else { mm::MMSYSERR_INVALPARAM });
            }
            let address = word(*hdr).unwrap_or(0);
            if address == 0 {
                return Ok(mm::MMSYSERR_INVALPARAM); // buffers stay queued: guest memory only
            }
            let Ok(flags) = header_flags(vm, *hdr) else { return Ok(mm::MMSYSERR_INVALPARAM) };
            if flags & mm::MHDR_PREPARED == 0 {
                return Ok(mm::MIDIERR_UNPREPARED);
            }
            if flags & mm::MHDR_INQUEUE != 0 {
                return Ok(mm::MIDIERR_STILLPLAYING);
            }
            let data = match header_data(vm, *hdr, true) {
                Ok(d) => d,
                Err(e) => return Ok(e),
            };
            if let Err(e) = stream(vm, h)?.unwrap().queue(MidiHeader { address, data }) {
                return Ok(e);
            }
            set_flags(vm, *hdr, (flags | mm::MHDR_INQUEUE | mm::MHDR_ISSTRM) & !mm::MHDR_DONE);
            0
        }
        ("midiStreamRestart" | "midiStreamPause", []) => {
            let now = now_ms(vm)?;
            let d = state(vm)?.win32_winmm.midis.get_mut(&h).unwrap();
            let Some(s) = d.stream.as_mut() else { return Ok(mm::MMSYSERR_INVALHANDLE) };
            s.paused = name == "midiStreamPause";
            d.clock_ms = now;
            if name == "midiStreamPause" {
                // Sounding notes are released while the stream is paused.
                send(vm, channel, (0..16u8).map(|c| vec![0xb0 | c, 123, 0]).collect())?;
            }
            0
        }
        ("midiStreamStop", []) => {
            let Some(s) = stream(vm, h)? else { return Ok(mm::MMSYSERR_INVALHANDLE) };
            let headers = s.stop();
            send(vm, channel, mm::reset_messages())?;
            done(vm, h, headers)?;
            0
        }
        ("midiOutReset", []) => {
            let headers = stream(vm, h)?.map(MidiStream::stop).unwrap_or_default();
            send(vm, channel, mm::reset_messages())?;
            done(vm, h, headers)?;
            0
        }
        ("midiStreamPosition", [mmt, size]) => {
            if word(*size).unwrap_or(0) < 12 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let Some(s) = stream(vm, h)? else { return Ok(mm::MMSYSERR_INVALHANDLE) };
            let (ticks, ms) = (s.ticks.round() as u32, s.millis.round() as u32);
            let kind = read_bytes(vm, *mmt, 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).unwrap_or(1);
            // TIME_TICKS is reported as asked; any other format becomes TIME_MS.
            let (kind, value): (u32, u32) = if kind == 0x20 { (0x20, ticks) } else { (1, ms) };
            let _ = store_at(vm, *mmt, 0, &[kind.to_le_bytes(), value.to_le_bytes()].concat());
            0
        }
        ("midiStreamProperty", [data, property]) => {
            let property = word(*property).unwrap_or(0);
            let (get, set) = (property & 0x4000_0000 != 0, property & 0x8000_0000 != 0);
            let which = property & 0x3fff_ffff;
            if get == set || !matches!(which, 1 | 2) {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let Ok(b) = read_bytes(vm, *data, 8) else { return Ok(mm::MMSYSERR_INVALPARAM) };
            if u32::from_le_bytes(b[0..4].try_into().unwrap()) < 8 {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            let value = u32::from_le_bytes(b[4..8].try_into().unwrap());
            let Some(s) = stream(vm, h)? else { return Ok(mm::MMSYSERR_INVALHANDLE) };
            if get {
                let v = if which == 1 { s.time_division } else { s.tempo };
                let _ = store_at(vm, *data, 4, &v.to_le_bytes());
            } else if which == 1 {
                s.time_division = value;
            } else {
                s.tempo = value.max(1);
            }
            0
        }
        ("midiStreamClose" | "midiOutClose", []) => {
            if name == "midiOutClose" && stream(vm, h)?.is_some_and(|s| s.queued().next().is_some()) {
                return Ok(mm::MIDIERR_STILLPLAYING);
            }
            let headers = stream(vm, h)?.map(MidiStream::stop).unwrap_or_default();
            done(vm, h, headers)?;
            state(vm)?.exchange(Event::Sound(Action::Request(AudioRequest::Stop { channel, fade_ms: 0. })))?;
            notify(vm, h, mm::MOM_CLOSE, 0)?;
            state(vm)?.win32_winmm.midis.remove(&h);
            0
        }
        ("midiOutSetVolume", [v]) => {
            let v = word(*v).unwrap_or(0);
            state(vm)?.win32_winmm.midis.get_mut(&h).unwrap().volume = v;
            let gains = [(v & 0xffff) as f32 / 65535., (v >> 16) as f32 / 65535.];
            state(vm)?.exchange(Event::Sound(Action::Request(AudioRequest::SetStereoGain { channel, gains, fade_ms: 0. })))?;
            0
        }
        ("midiOutGetVolume", [out]) => {
            let v = state(vm)?.win32_winmm.midis[&h].volume;
            if put32(vm, *out, v).is_err() {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            0
        }
        ("midiOutGetID", [out]) => {
            if put32(vm, *out, 0).is_err() {
                return Ok(mm::MMSYSERR_INVALPARAM);
            }
            0
        }
        ("midiOutMessage" | "midiOutCachePatches" | "midiOutCacheDrumPatches", _) => mm::MMSYSERR_NOTSUPPORTED,
        _ => mm::MMSYSERR_INVALPARAM,
    })
}
