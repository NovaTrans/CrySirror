// SPDX-License-Identifier: MPL-2.0
//! DirectSound for guest code: devices (IDirectSound, IDirectSound8),
//! secondary and primary buffers (IDirectSoundBuffer, IDirectSoundBuffer8),
//! 3D buffers and the listener (IDirectSound3DBuffer,
//! IDirectSound3DListener), position notifications (IDirectSoundNotify) and
//! capture (IDirectSoundCapture, IDirectSoundCaptureBuffer[8]).
//!
//! Secondary buffers play as writable PCM rings (`AudioRequest::PlayPcmRing`):
//! bytes written through Lock/Unlock while a buffer plays reach its voice,
//! Stop keeps the play cursor and Play resumes from it. Volume, pan,
//! frequency and 3D parameters combine into one gain, balance and rate per
//! voice; 3D positions render to stereo through `crysirror_audio::spatial3d`
//! (the DS3DALG_NO_VIRTUALIZATION model). Set* calls need the matching
//! DSBCAPS_CTRL* flag, as in DirectSound. Effects (DSBCAPS_CTRLFX) are not
//! available: SetFX reports DSERR_FXUNAVAILABLE.
//!
//! Capture reads the audio input the host owner granted (see
//! `HostServices::open_audio_capture`); without one there is no capture
//! device (DSERR_NODRIVER, no enumerated drivers). Notification events and
//! capture data advance whenever WINMM polls: every frame and inside Sleep,
//! waits and message waits.
use super::directx::{Kind, arg, dx, finish, object, r, release, w};
use super::{guest::Return, state};
use crate::{Event, sound::Action};
use anyhow::Result;
use crysirror_audio::spatial3d::{self, Listener3d, Mode3d, Source3d};
use crysirror_core::service::{AudioParameters, AudioRequest, PcmBus};
use crysirror_ruby::Vm;

const DS_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DSERR_INVALIDPARAM: u32 = 0x8007_0057;
const DSERR_INVALIDCALL: u32 = 0x8878_0032;
const DSERR_CONTROLUNAVAIL: u32 = 0x8878_001e;
const DSERR_BADFORMAT: u32 = 0x8878_0064;
const DSERR_NODRIVER: u32 = 0x8878_0078;
const DSERR_ALREADYINITIALIZED: u32 = 0x8878_0082;
const DSERR_UNSUPPORTED: u32 = 0x8000_4001;
const DSERR_FXUNAVAILABLE: u32 = 0x8878_00b0;
const DSERR_OBJECTNOTFOUND: u32 = 0x8878_1161;
const DSERR_NOAGGREGATION: u32 = 0x8004_0110;
const DSBPN_OFFSETSTOP: u32 = 0xffff_ffff;

// DSBCAPS
const PRIMARY: u32 = 0x1;
const LOCSOFTWARE: u32 = 0x8;
const CTRL3D: u32 = 0x10;
const CTRLFREQUENCY: u32 = 0x20;
const CTRLPAN: u32 = 0x40;
const CTRLVOLUME: u32 = 0x80;
const CTRLPOSITIONNOTIFY: u32 = 0x100;
const CTRLFX: u32 = 0x200;
const MUTE3DATMAXDISTANCE: u32 = 0x2_0000;

/// A DirectSound device and its 3D listener.
#[derive(Clone, Default)]
pub(super) struct Device {
    pub coop: u32,
    pub v8: bool,
    pub listener: Listener3d,
    pub pending: Option<Listener3d>,
}

/// A sound buffer. `start` is the frame its current voice started at, or the
/// play cursor while stopped.
#[derive(Clone)]
pub(super) struct SoundBuf {
    pub format: [u8; 16],
    pub size: u32,
    pub bits: u32,
    pub flags: u32,
    /// State id of the device (its listener).
    pub device: u32,
    pub v8: bool,
    pub playing: bool,
    pub looping: bool,
    pub channel: u32,
    pub volume: i32,
    pub pan: i32,
    pub frequency: u32,
    pub start: u32,
    /// Notification positions (offset, event); `last` is the cursor seen last.
    pub notify: Vec<(u32, u32)>,
    pub last: u32,
    pub d3: Source3d,
    pub pending3d: Option<Source3d>,
}

/// A capture buffer: the host input written into guest memory as a ring.
#[derive(Clone)]
pub(super) struct CaptureBuf {
    pub format: [u8; 16],
    pub size: u32,
    pub bits: u32,
    pub flags: u32,
    pub v8: bool,
    pub capturing: bool,
    pub looping: bool,
    pub stream: Option<u32>,
    /// Bytes captured since creation.
    pub written: u64,
    pub notify: Vec<(u32, u32)>,
}

const IIDS: &[(&str, [u8; 16])] = &[
    ("IUnknown", guid(0x0000_0000, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46])),
    ("IDirectSound", guid(0x279a_fa83, 0x4981, 0x11ce, [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60])),
    ("IDirectSound8", guid(0xc50a_7e93, 0xf395, 0x4834, [0x9e, 0xf6, 0x7f, 0xa9, 0x9d, 0xe5, 0x09, 0x66])),
    ("IDirectSoundBuffer", guid(0x279a_fa85, 0x4981, 0x11ce, [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60])),
    ("IDirectSoundBuffer8", guid(0x6825_a449, 0x7524, 0x4d82, [0x92, 0x0f, 0x50, 0xe3, 0x6a, 0xb3, 0xab, 0x1e])),
    ("IDirectSoundNotify", guid(0xb021_0783, 0x89cd, 0x11d0, [0xaf, 0x08, 0x00, 0xa0, 0xc9, 0x25, 0xcd, 0x16])),
    ("IDirectSound3DListener", guid(0x279a_fa84, 0x4981, 0x11ce, [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60])),
    ("IDirectSound3DBuffer", guid(0x279a_fa86, 0x4981, 0x11ce, [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60])),
    ("IDirectSoundCapture", guid(0xb021_0781, 0x89cd, 0x11d0, [0xaf, 0x08, 0x00, 0xa0, 0xc9, 0x25, 0xcd, 0x16])),
    ("IDirectSoundCaptureBuffer", guid(0xb021_0782, 0x89cd, 0x11d0, [0xaf, 0x08, 0x00, 0xa0, 0xc9, 0x25, 0xcd, 0x16])),
    ("IDirectSoundCaptureBuffer8", guid(0x0099_0df4, 0x0dbb, 0x4872, [0x83, 0x3e, 0x6d, 0x30, 0x3e, 0x80, 0xae, 0xb6])),
    ("IDirectSoundFullDuplex", guid(0xedcb_4c7a, 0xdaab, 0x4216, [0xa4, 0x2e, 0x6c, 0x50, 0x59, 0x6d, 0xdc, 0x1d])),
];

/// DSDEVID_DefaultPlayback .. DSDEVID_DefaultVoiceCapture (last byte of
/// Data1: 0 playback, 1 capture, 2 voice playback, 3 voice capture).
fn default_device_id(kind: u8) -> [u8; 16] {
    guid(0xdef0_0000 | u32::from(kind), 0x9c6d, 0x47ed, [0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b, 0x5c, 0x03])
}
/// The device GUIDs of this process's single playback and capture devices.
fn device_guid(capture: bool) -> [u8; 16] {
    guid(0x4352_5953 + u32::from(capture), 0x5253, 0x0001, *b"CrySirrr")
}

const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_le_bytes();
    let b = d2.to_le_bytes();
    let c = d3.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

fn read_guid(vm: &mut Vm, p: u32) -> Result<[u8; 16]> {
    let mut g = [0u8; 16];
    state(vm)?.win32_memory.read(p, &mut g).map_err(|e| anyhow::anyhow!("GUID ({e})"))?;
    Ok(g)
}
fn write_bytes(vm: &mut Vm, p: u32, b: &[u8]) -> Result<()> {
    state(vm)?.win32_memory.write(p, b).map_err(|e| anyhow::anyhow!("DirectSound structure ({e})"))
}
fn read_bytes(vm: &mut Vm, p: u32, n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    state(vm)?.win32_memory.read(p, &mut b).map_err(|e| anyhow::anyhow!("DirectSound structure ({e})"))?;
    Ok(b)
}
fn f(vm: &mut Vm, i: u32) -> Result<f32> {
    Ok(f32::from_bits(arg(vm, i + 1)?))
}
fn vector(b: &[u8], at: usize) -> [f32; 3] {
    std::array::from_fn(|k| f32::from_le_bytes(b[at + k * 4..at + k * 4 + 4].try_into().unwrap()))
}
fn put_vector(b: &mut [u8], at: usize, v: [f32; 3]) {
    for (k, x) in v.iter().enumerate() {
        b[at + k * 4..at + k * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn put_vec_at(vm: &mut Vm, p: u32, v: [f32; 3]) -> Result<()> {
    let mut b = [0u8; 12];
    put_vector(&mut b, 0, v);
    write_bytes(vm, p, &b)
}

/// DSBPAN (-10000..10000 hundredths of a dB) as a 0..1 balance.
fn pan_of(pan: i32) -> f32 {
    0.5 + (pan as f32 / 20000.).clamp(-0.5, 0.5)
}

/// Stereo frames of PCM bytes in a WAVEFORMATEX (8/16/24/32-bit integer or
/// 32-bit float, mono or stereo; extra channels are dropped).
fn pcm_frames(format: &[u8; 16], data: &[u8]) -> Vec<[f32; 2]> {
    let tag = u16::from_le_bytes([format[0], format[1]]);
    let channels = usize::from(u16::from_le_bytes([format[2], format[3]]).max(1));
    let bits = usize::from(u16::from_le_bytes([format[14], format[15]]));
    let width = (bits / 8).max(1);
    let sample = |b: &[u8]| -> f32 {
        match (tag, width) {
            (3, 4) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]).clamp(-16., 16.),
            (_, 1) => (f32::from(b[0]) - 128.) / 128.,
            (_, 2) => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.,
            (_, 3) => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.,
            _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.,
        }
    };
    data.chunks_exact(width * channels)
        .map(|fr| {
            let l = sample(&fr[..width]);
            let r = if channels > 1 { sample(&fr[width..width * 2]) } else { l };
            if l.is_finite() && r.is_finite() { [l, r] } else { [0., 0.] }
        })
        .collect()
}

/// Stereo frames as PCM bytes (8 or 16 bit, mono or stereo).
fn pcm_bytes(format: &[u8; 16], frames: &[[f32; 2]]) -> Vec<u8> {
    let channels = u16::from_le_bytes([format[2], format[3]]).max(1);
    let bits = u16::from_le_bytes([format[14], format[15]]);
    let mut out = Vec::with_capacity(frames.len() * usize::from(channels) * usize::from(bits / 8));
    for fr in frames {
        let values: &[f32] = if channels == 1 { &[(fr[0] + fr[1]) * 0.5] } else { &fr[..] };
        for &v in values {
            let v = v.clamp(-1., 1.);
            if bits == 8 {
                out.push((v * 127. + 128.).round() as u8);
            } else {
                out.extend_from_slice(&((v * 32767.).round() as i16).to_le_bytes());
            }
        }
    }
    out
}

/// A WAVEFORMATEX DirectSound accepts: PCM or IEEE float, 1..8 channels,
/// 8/16/24/32 bits, 100..200000 Hz, consistent block alignment.
fn valid_format(f: &[u8; 16], capture: bool) -> bool {
    let tag = u16::from_le_bytes([f[0], f[1]]);
    let channels = u16::from_le_bytes([f[2], f[3]]);
    let rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
    let align = u16::from_le_bytes([f[12], f[13]]);
    let bits = u16::from_le_bytes([f[14], f[15]]);
    let ok = matches!(tag, 1 | 3) && (1..=8).contains(&channels) && matches!(bits, 8 | 16 | 24 | 32) && align == channels * bits / 8;
    if capture {
        ok && tag == 1 && channels <= 2 && matches!(bits, 8 | 16) && (8000..=192_000).contains(&rate)
    } else {
        ok && (100..=200_000).contains(&rate) && (tag != 3 || bits == 32)
    }
}

fn sound(vm: &mut Vm, id: u32) -> Result<Option<SoundBuf>> {
    Ok(match dx(vm)?.states.get(&id) {
        Some((Kind::Buffer(b), _)) => Some((**b).clone()),
        _ => None,
    })
}
fn with_sound(vm: &mut Vm, id: u32, f: impl FnOnce(&mut SoundBuf)) -> Result<()> {
    if let Some((Kind::Buffer(b), _)) = dx(vm)?.states.get_mut(&id) {
        f(b);
    }
    Ok(())
}
fn device_of(vm: &mut Vm, id: u32) -> Result<Option<Device>> {
    Ok(match dx(vm)?.states.get(&id) {
        Some((Kind::Sound(d), _)) => Some(d.clone()),
        _ => None,
    })
}
fn capture_buf(vm: &mut Vm, id: u32) -> Result<Option<CaptureBuf>> {
    Ok(match dx(vm)?.states.get(&id) {
        Some((Kind::CaptureBuffer(c), _)) => Some((**c).clone()),
        _ => None,
    })
}
fn with_capture(vm: &mut Vm, id: u32, f: impl FnOnce(&mut CaptureBuf)) -> Result<()> {
    if let Some((Kind::CaptureBuffer(c), _)) = dx(vm)?.states.get_mut(&id) {
        f(c);
    }
    Ok(())
}
fn send(vm: &mut Vm, r: AudioRequest) -> Result<()> {
    state(vm)?.exchange(Event::Sound(Action::Request(r)))
}

/// The state a device object starts with (DirectSoundCreate[8]).
pub(super) fn device_kind(v8: bool) -> Kind {
    Kind::Sound(Device { v8, ..Default::default() })
}

/// Whether the host granted an audio input (a capture device exists).
pub(super) fn capture_available(vm: &mut Vm) -> Result<bool> {
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    state(vm)?.exchange(Event::CaptureAvailable(reply))?;
    Ok(result.recv()?)
}

/// Gain, balance and rate of a buffer's voice from its volume, pan,
/// frequency and 3D parameters.
fn mix_values(vm: &mut Vm, b: &SoundBuf) -> Result<(f32, f32, f32)> {
    let base = u32::from_le_bytes(b.format[4..8].try_into().unwrap()).clamp(8000, 192_000);
    let mut gain = 10f32.powf(b.volume as f32 / 2000.);
    let mut pan = pan_of(b.pan);
    let mut rate = b.frequency as f32 / base as f32;
    if b.flags & CTRL3D != 0 {
        let listener = device_of(vm, b.device)?.map(|d| d.listener).unwrap_or_default();
        let source = Source3d { mute_at_max: b.flags & MUTE3DATMAXDISTANCE != 0, ..b.d3 };
        let out = spatial3d::render(&listener, &source);
        gain *= if out.gain_db.is_finite() { 10f32.powf(out.gain_db / 20.) } else { 0. };
        pan = 0.5 + 0.5 * out.pan;
        rate *= out.doppler_ratio;
    }
    Ok((gain, pan, rate))
}

/// Re-apply a playing buffer's gain, balance and rate.
fn remix(vm: &mut Vm, id: u32) -> Result<()> {
    let Some(b) = sound(vm, id)? else { return Ok(()) };
    if !b.playing {
        return Ok(());
    }
    let (gain, pan, rate) = mix_values(vm, &b)?;
    send(vm, AudioRequest::SetGain { channel: b.channel, gain, fade_ms: 0. })?;
    send(vm, AudioRequest::SetPan { channel: b.channel, pan, fade_ms: 0. })?;
    send(vm, AudioRequest::SetRate { channel: b.channel, rate })
}

/// Start the buffer's voice at frame `at` over its current bytes.
fn play_ring(vm: &mut Vm, id: u32, at: u32, looping: bool) -> Result<()> {
    let Some(b) = sound(vm, id)? else { return Ok(()) };
    let data = read_bytes(vm, b.bits, b.size as usize)?;
    let frames = pcm_frames(&b.format, &data);
    if frames.is_empty() {
        return Ok(());
    }
    let base = u32::from_le_bytes(b.format[4..8].try_into().unwrap()).clamp(8000, 192_000);
    let at = at.min(frames.len() as u32 - 1);
    let (gain, pan, rate) = mix_values(vm, &b)?;
    let params = AudioParameters { gain, rate: 1., looping, pan, bus: PcmBus::Sfx, ..Default::default() };
    send(vm, AudioRequest::PlayPcmRing { channel: b.channel, rate: base, frames, start_frame: at, parameters: params })?;
    if (rate - 1.).abs() > 1e-6 {
        send(vm, AudioRequest::SetRate { channel: b.channel, rate })?;
    }
    let align = block_align(&b.format);
    with_sound(vm, id, |s| {
        s.playing = true;
        s.looping = looping;
        s.start = at;
        s.last = at * align;
    })
}

fn block_align(format: &[u8; 16]) -> u32 {
    u32::from(u16::from_le_bytes([format[12], format[13]])).max(1)
}

/// (play cursor, write cursor, still playing) in bytes. A playing buffer's
/// cursor is its voice position from the frame it started at, wrapped at
/// the buffer's end; a stopped buffer keeps its cursor.
fn cursor(vm: &mut Vm, b: &SoundBuf) -> Result<(u32, u32, bool)> {
    let align = block_align(&b.format);
    let size = b.size.max(1);
    let frames = u64::from((size / align).max(1));
    let ahead = |p: u32| (p + align * 441) % size;
    if !b.playing {
        let p = (u64::from(b.start) % frames) as u32 * align;
        return Ok((p, ahead(p), false));
    }
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    state(vm)?.exchange(Event::AudioInfo(b.channel, reply))?;
    Ok(match result.recv()? {
        Some(i) => {
            let total = u64::from(b.start) + i.position_frames;
            let ended = !i.source_playing;
            // a finished one-shot buffer rests at its end, which wraps to 0
            let p = if ended && !b.looping { 0 } else { (total % frames) as u32 * align };
            (p, ahead(p), i.source_playing)
        }
        None => (0, 0, false),
    })
}

/// Notification events between cursor positions `from` and `to` (bytes,
/// moving forward with wrap at `size`).
fn passed(notify: &[(u32, u32)], from: u32, to: u32, size: u32) -> Vec<u32> {
    notify
        .iter()
        .filter(|(o, _)| *o != DSBPN_OFFSETSTOP && *o < size)
        .filter(|(o, _)| if to >= from { *o >= from && *o < to } else { *o >= from || *o < to })
        .map(|(_, e)| *e)
        .collect()
}
fn signal(vm: &mut Vm, events: impl IntoIterator<Item = u32>) -> Result<()> {
    for e in events {
        let _ = state(vm)?.win32_events.set(e);
    }
    Ok(())
}
fn stop_events(notify: &[(u32, u32)]) -> Vec<u32> {
    notify.iter().filter(|(o, _)| *o == DSBPN_OFFSETSTOP).map(|(_, e)| *e).collect()
}

/// Advance notifications of playing buffers and capture into capture
/// buffers (called from WINMM's poll).
pub(super) fn poll(vm: &mut Vm) -> Result<()> {
    let ids: Vec<u32> = dx(vm)?
        .states
        .iter()
        .filter(|(_, (k, _))| match k {
            Kind::Buffer(b) => b.playing && !b.notify.is_empty(),
            Kind::CaptureBuffer(c) => c.capturing,
            _ => false,
        })
        .map(|(&id, _)| id)
        .collect();
    for id in ids {
        if let Some(b) = sound(vm, id)? {
            let (p, _, playing) = cursor(vm, &b)?;
            let size = b.size;
            if !playing && !b.looping {
                // ran to its end: the rest of the positions, then stop
                let mut ev = passed(&b.notify, b.last, size, size + 1);
                ev.extend(stop_events(&b.notify));
                with_sound(vm, id, |s| {
                    s.playing = false;
                    s.start = 0;
                    s.last = 0;
                })?;
                signal(vm, ev)?;
            } else if p != b.last {
                let ev = passed(&b.notify, b.last, p, size);
                with_sound(vm, id, |s| s.last = p)?;
                signal(vm, ev)?;
            }
        } else if let Some(c) = capture_buf(vm, id)? {
            capture_poll(vm, id, c)?;
        }
    }
    Ok(())
}

fn capture_poll(vm: &mut Vm, id: u32, c: CaptureBuf) -> Result<()> {
    let Some(stream) = c.stream else { return Ok(()) };
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    state(vm)?.exchange(Event::CaptureRead(stream, reply))?;
    let frames = result.recv()?;
    if frames.is_empty() {
        return Ok(());
    }
    let align = u64::from(block_align(&c.format));
    let mut bytes = pcm_bytes(&c.format, &frames);
    let size = u64::from(c.size);
    let start = c.written;
    if !c.looping {
        bytes.truncate((size.saturating_sub(start)) as usize);
    }
    let mut at = start;
    for chunk in bytes.chunks(4096) {
        let mut off = 0usize;
        while off < chunk.len() {
            let pos = at % size;
            let n = (chunk.len() - off).min((size - pos) as usize);
            write_bytes(vm, c.bits + pos as u32, &chunk[off..off + n])?;
            off += n;
            at += n as u64;
        }
    }
    let end = at - at % align;
    let from = (start % size) as u32;
    let to = (end % size) as u32;
    let full = !c.looping && end >= size;
    let mut ev = passed(&c.notify, from, if full { c.size } else { to }, c.size + u32::from(full));
    if full {
        ev.extend(stop_events(&c.notify));
        state(vm)?.exchange(Event::CaptureClose(stream))?;
    }
    with_capture(vm, id, |s| {
        s.written = end;
        if full {
            s.capturing = false;
            s.stream = None;
        }
    })?;
    signal(vm, ev)
}

/// Close a released buffer's voice or capture stream.
pub(super) fn released(vm: &mut Vm, kind: &Kind) -> Result<()> {
    match kind {
        Kind::Buffer(b) => {
            let shared = dx(vm)?.states.values().any(|(k, _)| matches!(k, Kind::Buffer(o) if o.bits == b.bits));
            if !shared {
                let _ = state(vm)?.win32_memory.free(b.bits, 0, 0x8000);
            }
            send(vm, AudioRequest::Stop { channel: b.channel, fade_ms: 0. })
        }
        Kind::CaptureBuffer(c) => {
            let _ = state(vm)?.win32_memory.free(c.bits, 0, 0x8000);
            if let Some(s) = c.stream {
                state(vm)?.exchange(Event::CaptureClose(s))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Stack arguments (excluding `this`) of each method of these interfaces.
fn argc(interface: &str, method: &str) -> u32 {
    let capture = interface.starts_with("IDirectSoundCaptureBuffer");
    match (interface, method) {
        (_, "QueryInterface") => 2,
        (_, "AddRef" | "Release" | "Stop" | "Compact" | "CommitDeferredSettings" | "Restore") => 0,
        ("IDirectSound" | "IDirectSound8", "CreateSoundBuffer") => 3,
        ("IDirectSound" | "IDirectSound8", "DuplicateSoundBuffer" | "SetCooperativeLevel") => 2,
        ("IDirectSound" | "IDirectSound8", "GetCaps" | "GetSpeakerConfig" | "SetSpeakerConfig" | "Initialize" | "VerifyCertification") => 1,
        ("IDirectSoundCapture", "CreateCaptureBuffer") => 3,
        ("IDirectSoundCapture", _) => 1,
        ("IDirectSoundNotify", _) => 2,
        ("IDirectSoundFullDuplex", _) => 8,
        ("IDirectSound3DBuffer", m) => match m {
            "SetAllParameters" | "SetConeOutsideVolume" | "SetMaxDistance" | "SetMinDistance" | "SetMode" | "GetConeAngles" => 2,
            "SetConeAngles" => 3,
            "SetConeOrientation" | "SetPosition" | "SetVelocity" => 4,
            _ => 1,
        },
        ("IDirectSound3DListener", m) => match m {
            "SetAllParameters" | "SetDistanceFactor" | "SetDopplerFactor" | "SetRolloffFactor" | "GetOrientation" => 2,
            "SetPosition" | "SetVelocity" => 4,
            "SetOrientation" => 7,
            _ => 1,
        },
        (_, "Lock") => 7,
        (_, "Unlock") => 4,
        (_, "Play") => 3,
        (_, "GetCurrentPosition" | "SetCurrentPosition") => if method == "SetCurrentPosition" { 1 } else { 2 },
        (_, "GetFormat" | "SetFX" | "AcquireResources") => 3,
        (_, "GetObjectInPath") => 4,
        (_, "Initialize") => 2,
        (_, "GetFXStatus") => 2,
        (_, "Start") if capture => 1,
        _ => 1,
    }
}

/// Execute a DirectSound method.
pub(super) fn call(vm: &mut Vm, interface: &'static str, method: &str) -> Result<Option<Return>> {
    let this = arg(vm, 0)?;
    let n = argc(interface, method);
    let id = dx(vm)?.objects.get(&this).copied().unwrap_or(0);
    let result = match (interface, method) {
        (_, "QueryInterface") => query(vm, this, id, interface)?,
        (_, "AddRef") => {
            let c = r(vm, this + 4)? + 1;
            w(vm, this + 4, c)?;
            c
        }
        (_, "Release") => release(vm, this)?,
        ("IDirectSound" | "IDirectSound8", m) => device(vm, id, m)?,
        ("IDirectSoundBuffer" | "IDirectSoundBuffer8", m) => buffer(vm, id, m)?,
        ("IDirectSound3DBuffer", m) => buffer3d(vm, id, m)?,
        ("IDirectSound3DListener", m) => listener(vm, id, m)?,
        ("IDirectSoundNotify", "SetNotificationPositions") => set_notify(vm, id)?,
        ("IDirectSoundCapture", m) => capture(vm, id, m)?,
        ("IDirectSoundCaptureBuffer" | "IDirectSoundCaptureBuffer8", m) => capture_buffer(vm, id, m)?,
        ("IDirectSoundFullDuplex", "Initialize") => DSERR_ALREADYINITIALIZED,
        _ => DSERR_UNSUPPORTED,
    };
    finish(vm, result, n)
}

fn query(vm: &mut Vm, this: u32, id: u32, interface: &'static str) -> Result<u32> {
    let (iid, out) = (arg(vm, 1)?, arg(vm, 2)?);
    let g = read_guid(vm, iid)?;
    let Some(&(name, _)) = IIDS.iter().find(|(_, x)| *x == g) else {
        w(vm, out, 0)?;
        return Ok(E_NOINTERFACE);
    };
    let allowed: Vec<&'static str> = match dx(vm)?.states.get(&id).map(|(k, _)| k.clone()) {
        Some(Kind::Sound(d)) => if d.v8 { vec!["IDirectSound", "IDirectSound8"] } else { vec!["IDirectSound"] },
        Some(Kind::Buffer(b)) => {
            let primary = b.flags & PRIMARY != 0;
            let mut v = vec!["IDirectSoundBuffer"];
            if b.v8 && !primary {
                v.push("IDirectSoundBuffer8");
            }
            if b.flags & CTRL3D != 0 {
                v.push(if primary { "IDirectSound3DListener" } else { "IDirectSound3DBuffer" });
            }
            if b.flags & CTRLPOSITIONNOTIFY != 0 && !primary {
                v.push("IDirectSoundNotify");
            }
            v
        }
        Some(Kind::Capture(_)) => vec!["IDirectSoundCapture"],
        Some(Kind::CaptureBuffer(c)) => {
            let mut v = vec!["IDirectSoundCaptureBuffer", "IDirectSoundNotify"];
            if c.v8 {
                v.push("IDirectSoundCaptureBuffer8");
            }
            v
        }
        Some(Kind::FullDuplex) => vec!["IDirectSoundFullDuplex"],
        _ => vec![],
    };
    let target: &'static str = if name == "IUnknown" { interface } else { name };
    if !allowed.contains(&target) && target != interface {
        w(vm, out, 0)?;
        return Ok(E_NOINTERFACE);
    }
    let _ = this;
    let o = object(vm, target, None, Some(id))?;
    w(vm, out, o)?;
    Ok(DS_OK)
}

/// IDirectSound::CreateSoundBuffer core: a new buffer object.
fn create_buffer(vm: &mut Vm, device: u32, desc: u32) -> Result<Result<u32, u32>> {
    let Some(dev) = device_of(vm, device)? else { return Ok(Err(DSERR_INVALIDCALL)) };
    let size_field = r(vm, desc)?;
    if size_field != 20 && size_field != 36 {
        return Ok(Err(DSERR_INVALIDPARAM));
    }
    let (flags, bytes, fmt) = (r(vm, desc + 4)?, r(vm, desc + 8)?, r(vm, desc + 16)?);
    let primary = flags & PRIMARY != 0;
    let mut format = [1, 0, 2, 0, 0x44, 0xac, 0, 0, 0x10, 0xb1, 2, 0, 4, 0, 16, 0u8];
    if primary {
        if bytes != 0 || fmt != 0 {
            return Ok(Err(DSERR_INVALIDPARAM));
        }
    } else {
        if fmt == 0 {
            return Ok(Err(DSERR_INVALIDPARAM));
        }
        format.copy_from_slice(&read_bytes(vm, fmt, 16)?);
        if !valid_format(&format, false) {
            return Ok(Err(DSERR_BADFORMAT));
        }
        if !(4..=0x0fff_ffff).contains(&bytes) {
            return Ok(Err(DSERR_INVALIDPARAM));
        }
        // DirectSound 8: 3D buffers are mono and cannot pan
        if dev.v8 && flags & CTRL3D != 0 && (u16::from_le_bytes([format[2], format[3]]) != 1 || flags & CTRLPAN != 0) {
            return Ok(Err(DSERR_INVALIDPARAM));
        }
    }
    let size = if primary { 0x10000 } else { bytes - bytes % block_align(&format) };
    let bits = state(vm)?.win32_memory.alloc(0, size.max(4), 0x3000, 4).map_err(|e| anyhow::anyhow!("sound buffer ({e})"))?;
    let n = dx(vm)?.next;
    let rate = u32::from_le_bytes(format[4..8].try_into().unwrap());
    let b = SoundBuf {
        format, size, bits, flags, device, v8: dev.v8, playing: false, looping: false, channel: 0x3c00 + (n & 0xff),
        volume: 0, pan: 0, frequency: rate, start: 0, notify: Vec::new(), last: 0, d3: Source3d::default(), pending3d: None,
    };
    Ok(Ok(object(vm, "IDirectSoundBuffer", Some(Kind::Buffer(Box::new(b))), None)?))
}

fn device(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    Ok(match method {
        "SetCooperativeLevel" => {
            let level = a(vm, 1)?;
            if !(1..=4).contains(&level) {
                return Ok(DSERR_INVALIDPARAM);
            }
            if let Some((Kind::Sound(d), _)) = dx(vm)?.states.get_mut(&id) {
                d.coop = level;
            }
            DS_OK
        }
        "GetSpeakerConfig" => {
            let p = a(vm, 0)?;
            w(vm, p, 0x0000_0004)?; // DSSPEAKER_STEREO
            DS_OK
        }
        "SetSpeakerConfig" | "Compact" => DS_OK,
        "Initialize" => DSERR_ALREADYINITIALIZED,
        "VerifyCertification" => {
            // the software device is not certified hardware
            let p = a(vm, 0)?;
            w(vm, p, 1)?; // DS_UNCERTIFIED
            DS_OK
        }
        "CreateSoundBuffer" => {
            let (desc, out, outer) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            if outer != 0 {
                return Ok(DSERR_NOAGGREGATION);
            }
            match create_buffer(vm, id, desc)? {
                Ok(o) => {
                    w(vm, out, o)?;
                    DS_OK
                }
                Err(e) => {
                    w(vm, out, 0)?;
                    e
                }
            }
        }
        "DuplicateSoundBuffer" => {
            // a second buffer over the same memory with its own voice
            let (orig, out) = (a(vm, 0)?, a(vm, 1)?);
            let src = dx(vm)?.objects.get(&orig).copied();
            let Some(mut b) = src.and_then(|s| sound(vm, s).ok().flatten()) else { return Ok(DSERR_INVALIDPARAM) };
            if b.flags & PRIMARY != 0 {
                return Ok(DSERR_INVALIDCALL);
            }
            let n = dx(vm)?.next;
            b.channel = 0x3c00 + (n & 0xff);
            b.playing = false;
            b.start = 0;
            b.notify.clear();
            let o = object(vm, "IDirectSoundBuffer", Some(Kind::Buffer(Box::new(b))), None)?;
            w(vm, out, o)?;
            DS_OK
        }
        "GetCaps" => {
            // DSCAPS: mono/stereo, 8/16-bit primary and secondary buffers,
            // continuous rates 100..200000 Hz, one primary buffer
            let caps = a(vm, 0)?;
            let size = r(vm, caps)?;
            if size != 96 {
                return Ok(DSERR_INVALIDPARAM);
            }
            let mut b = vec![0u8; 96];
            for (at, v) in [(0, 96u32), (4, 0x0f1f | 0x0f00), (8, 100), (12, 200_000), (16, 1)] {
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
            write_bytes(vm, caps, &b)?;
            DS_OK
        }
        _ => DSERR_UNSUPPORTED,
    })
}

fn buffer(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let Some(b) = sound(vm, id)? else { return Ok(DSERR_INVALIDCALL) };
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let primary = b.flags & PRIMARY != 0;
    let align = block_align(&b.format);
    Ok(match method {
        "GetCaps" => {
            let caps = a(vm, 0)?;
            if r(vm, caps)? != 20 {
                return Ok(DSERR_INVALIDPARAM);
            }
            w(vm, caps + 4, if primary { b.flags } else { b.flags | LOCSOFTWARE })?;
            w(vm, caps + 8, b.size)?;
            w(vm, caps + 12, 0)?;
            w(vm, caps + 16, 0)?;
            DS_OK
        }
        "Lock" => {
            let (offset, mut bytes, p1, n1, p2, n2, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?, a(vm, 5)?, a(vm, 6)?);
            let offset = if flags & 1 != 0 { cursor(vm, &b)?.1 } else { offset };
            if flags & 2 != 0 {
                bytes = b.size;
            }
            if offset >= b.size || bytes > b.size || bytes == 0 {
                return Ok(DSERR_INVALIDPARAM);
            }
            let first = bytes.min(b.size - offset);
            w(vm, p1, b.bits + offset)?;
            w(vm, n1, first)?;
            if p2 != 0 {
                w(vm, p2, if bytes > first { b.bits } else { 0 })?;
            }
            if n2 != 0 {
                w(vm, n2, bytes - first)?;
            }
            DS_OK
        }
        "Unlock" => {
            // regions written while the buffer plays reach its live voice
            let (p1, n1, p2, n2) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?);
            if b.playing && !primary {
                for (ptr, n) in [(p1, n1), (p2, n2)] {
                    if ptr < b.bits || n == 0 || ptr - b.bits >= b.size {
                        continue;
                    }
                    let (off, n) = ((ptr - b.bits) / align, n.min(b.size - (ptr - b.bits)) / align);
                    if n == 0 {
                        continue;
                    }
                    let data = read_bytes(vm, b.bits + off * align, (n * align) as usize)?;
                    let frames = pcm_frames(&b.format, &data);
                    send(vm, AudioRequest::PcmRingWrite { channel: b.channel, offset: off, frames })?;
                }
            }
            DS_OK
        }
        "Play" => {
            let flags = a(vm, 2)?;
            if primary {
                return Ok(DS_OK);
            }
            let loop_flag = flags & 1 != 0;
            if b.playing && loop_flag == b.looping && cursor(vm, &b)?.2 {
                return Ok(DS_OK);
            }
            let at = if b.playing { cursor(vm, &b)?.0 / align } else { b.start };
            play_ring(vm, id, at, loop_flag)?;
            DS_OK
        }
        "Stop" => {
            if primary {
                return Ok(DS_OK);
            }
            let at = cursor(vm, &b)?.0 / align;
            if b.playing {
                send(vm, AudioRequest::Stop { channel: b.channel, fade_ms: 0. })?;
                signal(vm, stop_events(&b.notify))?;
            }
            with_sound(vm, id, |s| {
                s.playing = false;
                s.start = at;
                s.last = at * align;
            })?;
            DS_OK
        }
        "GetStatus" => {
            let out = a(vm, 0)?;
            let active = b.playing && cursor(vm, &b)?.2;
            let soft = if primary { 0 } else { 0x10 }; // DSBSTATUS_LOCSOFTWARE
            w(vm, out, if active { 1 | if b.looping { 4 } else { 0 } } else { 0 } | soft)?;
            DS_OK
        }
        "GetCurrentPosition" => {
            let (play, write) = (a(vm, 0)?, a(vm, 1)?);
            let (p, wpos, _) = cursor(vm, &b)?;
            if play != 0 {
                w(vm, play, p)?;
            }
            if write != 0 {
                w(vm, write, wpos)?;
            }
            DS_OK
        }
        "SetCurrentPosition" => {
            let pos = a(vm, 0)?;
            if pos >= b.size {
                return Ok(DSERR_INVALIDPARAM);
            }
            let at = pos / align;
            if b.playing && !primary {
                play_ring(vm, id, at, b.looping)?;
            } else {
                with_sound(vm, id, |s| {
                    s.start = at;
                    s.last = at * align;
                })?;
            }
            DS_OK
        }
        "GetFormat" => {
            let (out, size, written) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let mut fmt = b.format.to_vec();
            fmt.extend_from_slice(&[0, 0]); // cbSize
            if out != 0 {
                if size < 16 {
                    return Ok(DSERR_INVALIDPARAM);
                }
                write_bytes(vm, out, &fmt[..(size as usize).min(18)])?;
            }
            if written != 0 {
                w(vm, written, if out != 0 { size.min(18) } else { 18 })?;
            }
            DS_OK
        }
        "SetFormat" => {
            if !primary {
                return Ok(DSERR_INVALIDCALL);
            }
            let fmt = a(vm, 0)?;
            let mut f = [0u8; 16];
            f.copy_from_slice(&read_bytes(vm, fmt, 16)?);
            if !valid_format(&f, false) {
                return Ok(DSERR_BADFORMAT);
            }
            with_sound(vm, id, |s| s.format = f)?;
            DS_OK
        }
        "GetVolume" | "GetPan" | "GetFrequency" => {
            let need = match method { "GetVolume" => CTRLVOLUME, "GetPan" => CTRLPAN, _ => CTRLFREQUENCY };
            if b.flags & need == 0 {
                return Ok(DSERR_CONTROLUNAVAIL);
            }
            let p = a(vm, 0)?;
            w(vm, p, match method { "GetVolume" => b.volume as u32, "GetPan" => b.pan as u32, _ => b.frequency })?;
            DS_OK
        }
        "SetVolume" => {
            if b.flags & CTRLVOLUME == 0 {
                return Ok(DSERR_CONTROLUNAVAIL);
            }
            let v = a(vm, 0)? as i32;
            if !(-10000..=0).contains(&v) {
                return Ok(DSERR_INVALIDPARAM);
            }
            with_sound(vm, id, |s| s.volume = v)?;
            remix(vm, id)?;
            DS_OK
        }
        "SetPan" => {
            if b.flags & CTRLPAN == 0 {
                return Ok(DSERR_CONTROLUNAVAIL);
            }
            let v = a(vm, 0)? as i32;
            if !(-10000..=10000).contains(&v) {
                return Ok(DSERR_INVALIDPARAM);
            }
            with_sound(vm, id, |s| s.pan = v)?;
            remix(vm, id)?;
            DS_OK
        }
        "SetFrequency" => {
            if b.flags & CTRLFREQUENCY == 0 || primary {
                return Ok(DSERR_CONTROLUNAVAIL);
            }
            let fq = a(vm, 0)?;
            let base = u32::from_le_bytes(b.format[4..8].try_into().unwrap());
            if fq != 0 && !(100..=200_000).contains(&fq) {
                return Ok(DSERR_INVALIDPARAM);
            }
            let fq = if fq == 0 { base } else { fq };
            with_sound(vm, id, |s| s.frequency = fq)?;
            remix(vm, id)?;
            DS_OK
        }
        "SetFX" => {
            let count = a(vm, 0)?;
            if b.flags & CTRLFX == 0 {
                return Ok(DSERR_CONTROLUNAVAIL);
            }
            if b.playing {
                return Ok(DSERR_INVALIDCALL);
            }
            if count == 0 { DS_OK } else { DSERR_FXUNAVAILABLE }
        }
        "AcquireResources" => DS_OK,
        "GetObjectInPath" => DSERR_OBJECTNOTFOUND,
        "Initialize" => DSERR_ALREADYINITIALIZED,
        "Restore" => DS_OK,
        _ => DSERR_UNSUPPORTED,
    })
}

/// DS3DBUFFER (64 bytes) of a source.
fn source_bytes(s: &Source3d) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[..4].copy_from_slice(&64u32.to_le_bytes());
    put_vector(&mut b, 4, s.position);
    put_vector(&mut b, 16, s.velocity);
    b[28..32].copy_from_slice(&s.cone_angles[0].to_le_bytes());
    b[32..36].copy_from_slice(&s.cone_angles[1].to_le_bytes());
    put_vector(&mut b, 36, s.cone_orientation);
    b[48..52].copy_from_slice(&((s.cone_outside_db * 100.).round() as i32).to_le_bytes());
    b[52..56].copy_from_slice(&s.min_distance.to_le_bytes());
    b[56..60].copy_from_slice(&s.max_distance.to_le_bytes());
    let mode: u32 = match s.mode { Mode3d::Normal => 0, Mode3d::HeadRelative => 1, Mode3d::Disabled => 2 };
    b[60..64].copy_from_slice(&mode.to_le_bytes());
    b
}
fn mode_of(v: u32) -> Option<Mode3d> {
    match v {
        0 => Some(Mode3d::Normal),
        1 => Some(Mode3d::HeadRelative),
        2 => Some(Mode3d::Disabled),
        _ => None,
    }
}
fn valid_source(s: &Source3d) -> bool {
    let finite = |v: [f32; 3]| v.iter().all(|x| x.is_finite());
    finite(s.position) && finite(s.velocity) && finite(s.cone_orientation)
        && s.cone_angles[0] <= s.cone_angles[1] && s.cone_angles[1] <= 360
        && (-10000. ..=0.).contains(&(s.cone_outside_db * 100.))
        && s.min_distance > 0. && s.max_distance > 0. && s.min_distance.is_finite() && s.max_distance.is_finite()
}

/// Apply new 3D settings now (DS3D_IMMEDIATE 0) or at commit (DS3D_DEFERRED 1).
fn set_source(vm: &mut Vm, id: u32, apply: u32, f: impl FnOnce(&mut Source3d)) -> Result<u32> {
    let Some(b) = sound(vm, id)? else { return Ok(DSERR_INVALIDCALL) };
    if apply > 1 {
        return Ok(DSERR_INVALIDPARAM);
    }
    let mut s = b.pending3d.unwrap_or(b.d3);
    f(&mut s);
    if !valid_source(&s) {
        return Ok(DSERR_INVALIDPARAM);
    }
    if apply == 1 {
        with_sound(vm, id, |x| x.pending3d = Some(s))?;
    } else {
        with_sound(vm, id, |x| {
            x.d3 = s;
            x.pending3d = None;
        })?;
        remix(vm, id)?;
    }
    Ok(DS_OK)
}

fn buffer3d(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let Some(b) = sound(vm, id)? else { return Ok(DSERR_INVALIDCALL) };
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let s = b.d3;
    Ok(match method {
        "GetAllParameters" => {
            let p = a(vm, 0)?;
            if r(vm, p)? != 64 {
                return Ok(DSERR_INVALIDPARAM);
            }
            write_bytes(vm, p, &source_bytes(&s))?;
            DS_OK
        }
        "GetConeAngles" => {
            let (i, o) = (a(vm, 0)?, a(vm, 1)?);
            w(vm, i, s.cone_angles[0])?;
            w(vm, o, s.cone_angles[1])?;
            DS_OK
        }
        "GetConeOrientation" => {
            let p = a(vm, 0)?;
            put_vec_at(vm, p, s.cone_orientation)?;
            DS_OK
        }
        "GetConeOutsideVolume" => {
            let p = a(vm, 0)?;
            w(vm, p, (s.cone_outside_db * 100.).round() as i32 as u32)?;
            DS_OK
        }
        "GetMaxDistance" | "GetMinDistance" => {
            let p = a(vm, 0)?;
            w(vm, p, if method == "GetMaxDistance" { s.max_distance } else { s.min_distance }.to_bits())?;
            DS_OK
        }
        "GetMode" => {
            let p = a(vm, 0)?;
            w(vm, p, match s.mode { Mode3d::Normal => 0, Mode3d::HeadRelative => 1, Mode3d::Disabled => 2 })?;
            DS_OK
        }
        "GetPosition" | "GetVelocity" => {
            let p = a(vm, 0)?;
            put_vec_at(vm, p, if method == "GetPosition" { s.position } else { s.velocity })?;
            DS_OK
        }
        "SetAllParameters" => {
            let (p, apply) = (a(vm, 0)?, a(vm, 1)?);
            let raw = read_bytes(vm, p, 64)?;
            if u32::from_le_bytes(raw[..4].try_into().unwrap()) != 64 {
                return Ok(DSERR_INVALIDPARAM);
            }
            let Some(mode) = mode_of(u32::from_le_bytes(raw[60..64].try_into().unwrap())) else { return Ok(DSERR_INVALIDPARAM) };
            let n = Source3d {
                position: vector(&raw, 4),
                velocity: vector(&raw, 16),
                cone_angles: [u32::from_le_bytes(raw[28..32].try_into().unwrap()), u32::from_le_bytes(raw[32..36].try_into().unwrap())],
                cone_orientation: vector(&raw, 36),
                cone_outside_db: i32::from_le_bytes(raw[48..52].try_into().unwrap()) as f32 / 100.,
                min_distance: f32::from_le_bytes(raw[52..56].try_into().unwrap()),
                max_distance: f32::from_le_bytes(raw[56..60].try_into().unwrap()),
                mode,
                mute_at_max: false,
            };
            set_source(vm, id, apply, |x| *x = n)?
        }
        "SetConeAngles" => {
            let (i, o, apply) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            set_source(vm, id, apply, |x| x.cone_angles = [i, o])?
        }
        "SetConeOrientation" | "SetPosition" | "SetVelocity" => {
            let v = [f(vm, 0)?, f(vm, 1)?, f(vm, 2)?];
            let apply = a(vm, 3)?;
            set_source(vm, id, apply, |x| match method {
                "SetConeOrientation" => x.cone_orientation = v,
                "SetPosition" => x.position = v,
                _ => x.velocity = v,
            })?
        }
        "SetConeOutsideVolume" => {
            let (v, apply) = (a(vm, 0)? as i32, a(vm, 1)?);
            set_source(vm, id, apply, |x| x.cone_outside_db = v as f32 / 100.)?
        }
        "SetMaxDistance" | "SetMinDistance" => {
            let (v, apply) = (f(vm, 0)?, a(vm, 1)?);
            set_source(vm, id, apply, |x| if method == "SetMaxDistance" { x.max_distance = v } else { x.min_distance = v })?
        }
        "SetMode" => {
            let (m, apply) = (a(vm, 0)?, a(vm, 1)?);
            let Some(mode) = mode_of(m) else { return Ok(DSERR_INVALIDPARAM) };
            set_source(vm, id, apply, |x| x.mode = mode)?
        }
        _ => DSERR_UNSUPPORTED,
    })
}

/// DS3DLISTENER (64 bytes).
fn listener_bytes(l: &Listener3d) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[..4].copy_from_slice(&64u32.to_le_bytes());
    put_vector(&mut b, 4, l.position);
    put_vector(&mut b, 16, l.velocity);
    put_vector(&mut b, 28, l.front);
    put_vector(&mut b, 40, l.top);
    b[52..56].copy_from_slice(&l.distance_factor.to_le_bytes());
    b[56..60].copy_from_slice(&l.rolloff.to_le_bytes());
    b[60..64].copy_from_slice(&l.doppler.to_le_bytes());
    b
}
fn valid_listener(l: &Listener3d) -> bool {
    let finite = |v: [f32; 3]| v.iter().all(|x| x.is_finite());
    finite(l.position) && finite(l.velocity) && finite(l.front) && finite(l.top)
        && l.distance_factor > 0. && l.distance_factor.is_finite()
        && (0. ..=10.).contains(&l.rolloff) && (0. ..=10.).contains(&l.doppler)
}

/// Remix every playing 3D buffer of a device.
fn remix_device(vm: &mut Vm, device: u32) -> Result<()> {
    let ids: Vec<u32> = dx(vm)?
        .states
        .iter()
        .filter(|(_, (k, _))| matches!(k, Kind::Buffer(b) if b.device == device && b.flags & CTRL3D != 0 && b.playing))
        .map(|(&i, _)| i)
        .collect();
    for i in ids {
        remix(vm, i)?;
    }
    Ok(())
}

fn listener(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let Some(b) = sound(vm, id)? else { return Ok(DSERR_INVALIDCALL) };
    let Some(dev) = device_of(vm, b.device)? else { return Ok(DSERR_INVALIDCALL) };
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let l = dev.listener;
    let set = |vm: &mut Vm, apply: u32, f: &dyn Fn(&mut Listener3d)| -> Result<u32> {
        if apply > 1 {
            return Ok(DSERR_INVALIDPARAM);
        }
        let mut n = dev.pending.unwrap_or(dev.listener);
        f(&mut n);
        if !valid_listener(&n) {
            return Ok(DSERR_INVALIDPARAM);
        }
        if let Some((Kind::Sound(d), _)) = dx(vm)?.states.get_mut(&b.device) {
            if apply == 1 {
                d.pending = Some(n);
            } else {
                d.listener = n;
                d.pending = None;
            }
        }
        if apply == 0 {
            remix_device(vm, b.device)?;
        }
        Ok(DS_OK)
    };
    Ok(match method {
        "GetAllParameters" => {
            let p = a(vm, 0)?;
            if r(vm, p)? != 64 {
                return Ok(DSERR_INVALIDPARAM);
            }
            write_bytes(vm, p, &listener_bytes(&l))?;
            DS_OK
        }
        "GetDistanceFactor" | "GetDopplerFactor" | "GetRolloffFactor" => {
            let p = a(vm, 0)?;
            let v = match method { "GetDistanceFactor" => l.distance_factor, "GetDopplerFactor" => l.doppler, _ => l.rolloff };
            w(vm, p, v.to_bits())?;
            DS_OK
        }
        "GetOrientation" => {
            let (fr, top) = (a(vm, 0)?, a(vm, 1)?);
            put_vec_at(vm, fr, l.front)?;
            put_vec_at(vm, top, l.top)?;
            DS_OK
        }
        "GetPosition" | "GetVelocity" => {
            let p = a(vm, 0)?;
            put_vec_at(vm, p, if method == "GetPosition" { l.position } else { l.velocity })?;
            DS_OK
        }
        "SetAllParameters" => {
            let (p, apply) = (a(vm, 0)?, a(vm, 1)?);
            let raw = read_bytes(vm, p, 64)?;
            if u32::from_le_bytes(raw[..4].try_into().unwrap()) != 64 {
                return Ok(DSERR_INVALIDPARAM);
            }
            let fl = |at: usize| f32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
            let n = Listener3d {
                position: vector(&raw, 4),
                velocity: vector(&raw, 16),
                front: vector(&raw, 28),
                top: vector(&raw, 40),
                distance_factor: fl(52),
                rolloff: fl(56),
                doppler: fl(60),
            };
            set(vm, apply, &|x| *x = n)?
        }
        "SetDistanceFactor" | "SetDopplerFactor" | "SetRolloffFactor" => {
            let (v, apply) = (f(vm, 0)?, a(vm, 1)?);
            set(vm, apply, &|x| match method {
                "SetDistanceFactor" => x.distance_factor = v,
                "SetDopplerFactor" => x.doppler = v,
                _ => x.rolloff = v,
            })?
        }
        "SetOrientation" => {
            let fr = [f(vm, 0)?, f(vm, 1)?, f(vm, 2)?];
            let top = [f(vm, 3)?, f(vm, 4)?, f(vm, 5)?];
            let apply = a(vm, 6)?;
            set(vm, apply, &|x| {
                x.front = fr;
                x.top = top;
            })?
        }
        "SetPosition" | "SetVelocity" => {
            let v = [f(vm, 0)?, f(vm, 1)?, f(vm, 2)?];
            let apply = a(vm, 3)?;
            set(vm, apply, &|x| if method == "SetPosition" { x.position = v } else { x.velocity = v })?
        }
        "CommitDeferredSettings" => {
            if let Some((Kind::Sound(d), _)) = dx(vm)?.states.get_mut(&b.device)
                && let Some(p) = d.pending.take()
            {
                d.listener = p;
            }
            let ids: Vec<u32> = dx(vm)?
                .states
                .iter_mut()
                .filter_map(|(&i, (k, _))| match k {
                    Kind::Buffer(s) if s.device == b.device => {
                        if let Some(p) = s.pending3d.take() {
                            s.d3 = p;
                        }
                        Some(i)
                    }
                    _ => None,
                })
                .collect();
            for i in ids {
                remix(vm, i)?;
            }
            DS_OK
        }
        _ => DSERR_UNSUPPORTED,
    })
}

/// IDirectSoundNotify::SetNotificationPositions on a buffer or capture
/// buffer (stopped).
fn set_notify(vm: &mut Vm, id: u32) -> Result<u32> {
    let (count, list) = (arg(vm, 1)?, arg(vm, 2)?);
    if count > 0 && list == 0 || count > 1024 {
        return Ok(DSERR_INVALIDPARAM);
    }
    let raw = if count > 0 { read_bytes(vm, list, count as usize * 8)? } else { Vec::new() };
    let positions: Vec<(u32, u32)> = raw.chunks_exact(8).map(|c| (u32::from_le_bytes(c[..4].try_into().unwrap()), u32::from_le_bytes(c[4..].try_into().unwrap()))).collect();
    if let Some(b) = sound(vm, id)? {
        if b.playing {
            return Ok(DSERR_INVALIDCALL);
        }
        if positions.iter().any(|(o, e)| (*o != DSBPN_OFFSETSTOP && *o >= b.size) || *e == 0) {
            return Ok(DSERR_INVALIDPARAM);
        }
        with_sound(vm, id, |s| s.notify = positions)?;
        return Ok(DS_OK);
    }
    if let Some(c) = capture_buf(vm, id)? {
        if c.capturing {
            return Ok(DSERR_INVALIDCALL);
        }
        if positions.iter().any(|(o, e)| (*o != DSBPN_OFFSETSTOP && *o >= c.size) || *e == 0) {
            return Ok(DSERR_INVALIDPARAM);
        }
        with_capture(vm, id, |s| s.notify = positions)?;
        return Ok(DS_OK);
    }
    Ok(DSERR_INVALIDCALL)
}

/// IDirectSoundCapture::CreateCaptureBuffer core.
fn create_capture_buffer(vm: &mut Vm, v8: bool, desc: u32) -> Result<Result<u32, u32>> {
    let size_field = r(vm, desc)?;
    if size_field != 20 && size_field != 28 {
        return Ok(Err(DSERR_INVALIDPARAM));
    }
    let (flags, bytes, fmt) = (r(vm, desc + 4)?, r(vm, desc + 8)?, r(vm, desc + 16)?);
    if fmt == 0 {
        return Ok(Err(DSERR_INVALIDPARAM));
    }
    let mut format = [0u8; 16];
    format.copy_from_slice(&read_bytes(vm, fmt, 16)?);
    if !valid_format(&format, true) {
        return Ok(Err(DSERR_BADFORMAT));
    }
    if size_field == 28 && r(vm, desc + 20)? != 0 {
        // capture effects (echo cancellation, noise suppression)
        return Ok(Err(DSERR_FXUNAVAILABLE));
    }
    let align = block_align(&format);
    if bytes < align || bytes > 0x0fff_ffff {
        return Ok(Err(DSERR_INVALIDPARAM));
    }
    let size = bytes - bytes % align;
    let bits = state(vm)?.win32_memory.alloc(0, size, 0x3000, 4).map_err(|e| anyhow::anyhow!("capture buffer ({e})"))?;
    let c = CaptureBuf { format, size, bits, flags, v8, capturing: false, looping: false, stream: None, written: 0, notify: Vec::new() };
    Ok(Ok(object(vm, "IDirectSoundCaptureBuffer", Some(Kind::CaptureBuffer(Box::new(c))), None)?))
}

fn capture(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let v8 = matches!(dx(vm)?.states.get(&id), Some((Kind::Capture(true), _)));
    Ok(match method {
        "CreateCaptureBuffer" => {
            let (desc, out, outer) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            if outer != 0 {
                return Ok(DSERR_NOAGGREGATION);
            }
            match create_capture_buffer(vm, v8, desc)? {
                Ok(o) => {
                    w(vm, out, o)?;
                    DS_OK
                }
                Err(e) => {
                    w(vm, out, 0)?;
                    e
                }
            }
        }
        "GetCaps" => {
            // DSCCAPS: every WAVE_FORMAT_* 8/16-bit mono/stereo rate, two channels
            let p = a(vm, 0)?;
            if r(vm, p)? != 16 {
                return Ok(DSERR_INVALIDPARAM);
            }
            for (k, v) in [16u32, 0, 0x000f_ffff, 2].iter().enumerate() {
                w(vm, p + k as u32 * 4, *v)?;
            }
            DS_OK
        }
        "Initialize" => DSERR_ALREADYINITIALIZED,
        _ => DSERR_UNSUPPORTED,
    })
}

fn capture_buffer(vm: &mut Vm, id: u32, method: &str) -> Result<u32> {
    let Some(c) = capture_buf(vm, id)? else { return Ok(DSERR_INVALIDCALL) };
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let position = |c: &CaptureBuf| -> u32 {
        if !c.looping && c.written >= u64::from(c.size) && !c.capturing { 0 } else { (c.written % u64::from(c.size.max(1))) as u32 }
    };
    Ok(match method {
        "GetCaps" => {
            let p = a(vm, 0)?;
            if r(vm, p)? != 16 {
                return Ok(DSERR_INVALIDPARAM);
            }
            for (k, v) in [16u32, c.flags, c.size, 0].iter().enumerate() {
                w(vm, p + k as u32 * 4, *v)?;
            }
            DS_OK
        }
        "GetCurrentPosition" => {
            let (cap, read) = (a(vm, 0)?, a(vm, 1)?);
            let p = position(&c);
            if cap != 0 {
                w(vm, cap, p)?;
            }
            if read != 0 {
                w(vm, read, p)?;
            }
            DS_OK
        }
        "GetFormat" => {
            let (out, size, written) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let mut fmt = c.format.to_vec();
            fmt.extend_from_slice(&[0, 0]);
            if out != 0 {
                if size < 16 {
                    return Ok(DSERR_INVALIDPARAM);
                }
                write_bytes(vm, out, &fmt[..(size as usize).min(18)])?;
            }
            if written != 0 {
                w(vm, written, if out != 0 { size.min(18) } else { 18 })?;
            }
            DS_OK
        }
        "GetStatus" => {
            let p = a(vm, 0)?;
            w(vm, p, if c.capturing { 1 | if c.looping { 2 } else { 0 } } else { 0 })?;
            DS_OK
        }
        "Lock" => {
            let (offset, mut bytes, p1, n1, p2, n2, flags) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?, a(vm, 5)?, a(vm, 6)?);
            if flags & 1 != 0 {
                bytes = c.size;
            }
            if offset >= c.size || bytes > c.size || bytes == 0 {
                return Ok(DSERR_INVALIDPARAM);
            }
            let first = bytes.min(c.size - offset);
            w(vm, p1, c.bits + offset)?;
            w(vm, n1, first)?;
            if p2 != 0 {
                w(vm, p2, if bytes > first { c.bits } else { 0 })?;
            }
            if n2 != 0 {
                w(vm, n2, bytes - first)?;
            }
            DS_OK
        }
        "Unlock" => DS_OK,
        "Start" => {
            let looping = a(vm, 0)? & 1 != 0;
            if c.capturing {
                with_capture(vm, id, |s| s.looping = looping)?;
                return Ok(DS_OK);
            }
            let rate = u32::from_le_bytes(c.format[4..8].try_into().unwrap());
            let (reply, result) = std::sync::mpsc::sync_channel(1);
            state(vm)?.exchange(Event::CaptureOpen(rate, reply))?;
            let Some(stream) = result.recv()? else { return Ok(DSERR_NODRIVER) };
            // a one-shot buffer that filled up starts over
            let restart = !c.looping && c.written >= u64::from(c.size);
            with_capture(vm, id, |s| {
                s.capturing = true;
                s.looping = looping;
                s.stream = Some(stream);
                if restart || !looping && s.written >= u64::from(s.size) {
                    s.written = 0;
                }
            })?;
            DS_OK
        }
        "Stop" => {
            if c.capturing {
                capture_poll(vm, id, c.clone())?;
                let c = capture_buf(vm, id)?.unwrap_or(c);
                if let Some(s) = c.stream {
                    state(vm)?.exchange(Event::CaptureClose(s))?;
                }
                if c.capturing {
                    signal(vm, stop_events(&c.notify))?;
                }
                with_capture(vm, id, |s| {
                    s.capturing = false;
                    s.stream = None;
                })?;
            }
            DS_OK
        }
        "Initialize" => DSERR_ALREADYINITIALIZED,
        "GetObjectInPath" => DSERR_OBJECTNOTFOUND,
        "GetFXStatus" => DSERR_INVALIDCALL,
        _ => DSERR_UNSUPPORTED,
    })
}

/// DirectSoundCaptureCreate[8]: a capture device when the host granted an
/// audio input.
pub(super) fn create_capture(vm: &mut Vm, v8: bool) -> Result<Result<u32, u32>> {
    if !capture_available(vm)? {
        return Ok(Err(DSERR_NODRIVER));
    }
    let interface = "IDirectSoundCapture";
    Ok(Ok(object(vm, interface, Some(Kind::Capture(v8)), None)?))
}

/// DirectSoundCreate[8].
pub(super) fn create_device(vm: &mut Vm, v8: bool) -> Result<u32> {
    object(vm, if v8 { "IDirectSound8" } else { "IDirectSound" }, Some(device_kind(v8)), None)
}

/// GetDeviceID: a device GUID for a default-device id or a device GUID.
pub(super) fn device_id(vm: &mut Vm, src: u32, dest: u32) -> Result<u32> {
    if dest == 0 {
        return Ok(DSERR_INVALIDPARAM);
    }
    let g = if src == 0 { default_device_id(0) } else { read_guid(vm, src)? };
    let capture = if g == default_device_id(0) || g == default_device_id(2) || g == device_guid(false) {
        false
    } else if g == default_device_id(1) || g == default_device_id(3) || g == device_guid(true) {
        true
    } else {
        return Ok(DSERR_NODRIVER);
    };
    if capture && !capture_available(vm)? {
        return Ok(DSERR_NODRIVER);
    }
    write_bytes(vm, dest, &device_guid(capture))?;
    Ok(DS_OK)
}

/// DirectSoundFullDuplexCreate: a capture buffer and a secondary buffer on
/// new devices, and the full-duplex object.
pub(super) fn full_duplex(vm: &mut Vm, args: [u32; 10]) -> Result<u32> {
    let [_capture_dev, _render_dev, capture_desc, render_desc, _hwnd, level, out, out_capture, out_render, outer] = args;
    if outer != 0 {
        return Ok(DSERR_NOAGGREGATION);
    }
    if out == 0 || out_capture == 0 || out_render == 0 || capture_desc == 0 || render_desc == 0 || !(1..=4).contains(&level) {
        return Ok(DSERR_INVALIDPARAM);
    }
    if !capture_available(vm)? {
        return Ok(DSERR_NODRIVER);
    }
    let capture_buffer = match create_capture_buffer(vm, true, capture_desc)? {
        Ok(o) => o,
        Err(e) => return Ok(e),
    };
    let device = create_device(vm, true)?;
    let device_id = dx(vm)?.objects[&device];
    if let Some((Kind::Sound(d), _)) = dx(vm)?.states.get_mut(&device_id) {
        d.coop = level;
    }
    let buffer = match create_buffer(vm, device_id, render_desc)? {
        Ok(o) => o,
        Err(e) => return Ok(e),
    };
    // hand out the 8 interfaces of the two buffers
    let cb = dx(vm)?.objects[&capture_buffer];
    let sb = dx(vm)?.objects[&buffer];
    let cb8 = object(vm, "IDirectSoundCaptureBuffer8", None, Some(cb))?;
    let sb8 = object(vm, "IDirectSoundBuffer8", None, Some(sb))?;
    let fd = object(vm, "IDirectSoundFullDuplex", Some(Kind::FullDuplex), None)?;
    w(vm, out, fd)?;
    w(vm, out_capture, cb8)?;
    w(vm, out_render, sb8)?;
    Ok(DS_OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_ranges_wrap() {
        let n = [(0, 1), (100, 2), (DSBPN_OFFSETSTOP, 3)];
        assert_eq!(passed(&n, 50, 150, 200), vec![2]);
        assert_eq!(passed(&n, 150, 50, 200), vec![1]);
        assert_eq!(stop_events(&n), vec![3]);
    }

    #[test]
    fn pcm_round_trip() {
        let fmt = [1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16, 0];
        let bytes = pcm_bytes(&fmt, &[[0.5, 0.5], [-0.25, -0.25]]);
        let back = pcm_frames(&fmt, &bytes);
        assert!((back[0][0] - 0.5).abs() < 1e-3 && (back[1][1] + 0.25).abs() < 1e-3);
        assert!(valid_format(&fmt, true) && valid_format(&fmt, false));
    }
}
