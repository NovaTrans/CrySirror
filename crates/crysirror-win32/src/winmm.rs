// SPDX-License-Identifier: MPL-2.0
//! WINMM services of the guest: the MCI command-string language and device
//! table, wave-out buffer queues, multimedia timers, joystick records and a
//! single mixer. Playback itself is performed by the host audio service.
use std::collections::BTreeMap;

pub const MMSYSERR_ERROR: u32 = 1;
pub const MMSYSERR_BADDEVICEID: u32 = 2;
pub const MMSYSERR_INVALHANDLE: u32 = 5;
pub const MMSYSERR_NOTSUPPORTED: u32 = 8;
pub const MMSYSERR_BADERRNUM: u32 = 9;
pub const MMSYSERR_INVALFLAG: u32 = 10;
pub const MMSYSERR_INVALPARAM: u32 = 11;
pub const WAVERR_BADFORMAT: u32 = 32;
pub const WAVERR_STILLPLAYING: u32 = 33;
pub const WAVERR_UNPREPARED: u32 = 34;
pub const TIMERR_NOCANDO: u32 = 97;
pub const JOYERR_PARMS: u32 = 165;
pub const JOYERR_UNPLUGGED: u32 = 167;

pub mod mcierr {
    pub const INVALID_DEVICE_ID: u32 = 257;
    pub const UNRECOGNIZED_KEYWORD: u32 = 259;
    pub const UNRECOGNIZED_COMMAND: u32 = 261;
    pub const INVALID_DEVICE_NAME: u32 = 263;
    pub const DEVICE_OPEN: u32 = 265;
    pub const MISSING_COMMAND_STRING: u32 = 267;
    pub const MISSING_STRING_ARGUMENT: u32 = 269;
    pub const BAD_INTEGER: u32 = 270;
    pub const MISSING_PARAMETER: u32 = 273;
    pub const UNSUPPORTED_FUNCTION: u32 = 274;
    pub const FILE_NOT_FOUND: u32 = 275;
    pub const OUTOFRANGE: u32 = 282;
    pub const DUPLICATE_ALIAS: u32 = 289;
    pub const BAD_TIME_FORMAT: u32 = 293;
    pub const NO_CLOSING_QUOTE: u32 = 294;
    pub const EXTENSION_NOT_FOUND: u32 = 281;
    pub const CANNOT_LOAD_DRIVER: u32 = 266;
}

/// mciGetErrorString text (US English).
pub fn mci_error_text(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "The specified command was carried out.",
        257 => "Invalid MCI device ID. Use the ID returned when opening the MCI device.",
        259 => "The driver cannot recognize the specified command parameter.",
        261 => "The driver cannot recognize the specified command.",
        263 => "The specified device is not open or is not recognized by MCI.",
        265 => "The device name is already being used as an alias by this application. Use a unique alias.",
        266 => "There is an undetectable problem in loading the specified device driver.",
        267 => "No command was specified.",
        269 => "The specified command requires a character-string parameter. Please provide one.",
        270 => "The specified integer is invalid for this command.",
        273 => "The specified command requires a parameter. Please supply one.",
        274 => "The MCI device you are using does not support the specified command.",
        275 => "Cannot find the specified file. Make sure the path and filename are correct.",
        281 => "The specified extension has no device type associated with it. Specify a device when opening the file.",
        282 => "The specified parameter is out of range for the specified command.",
        289 => "The specified alias is already being used in this application. Use a unique alias.",
        293 => "The specified MCI time format is invalid.",
        294 => "A closing quotation mark is missing.",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    WaveAudio,
    Sequencer,
    MpegVideo,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::WaveAudio => "waveaudio",
            Self::Sequencer => "sequencer",
            Self::MpegVideo => "mpegvideo",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "waveaudio" => Self::WaveAudio,
            "sequencer" => Self::Sequencer,
            "mpegvideo" | "mpegvideo2" => Self::MpegVideo,
            _ => return None,
        })
    }
    pub fn from_extension(path: &str) -> Option<Self> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "wav" => Self::WaveAudio,
            "mid" | "midi" | "rmi" => Self::Sequencer,
            "mp3" | "wma" | "ogg" | "m4a" | "aac" => Self::MpegVideo,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub id: u32,
    pub alias: String,
    pub kind: Kind,
    pub element: String,
    pub channel: u32,
    pub mode: Mode,
    pub repeat: bool,
    /// Position the current playback started from, in milliseconds.
    pub from_ms: u64,
    pub to_ms: Option<u64>,
    pub volume: u32,
    pub notify: Option<u32>,
    pub frames: bool,
}

/// One parsed MCI command string.
#[derive(Debug, PartialEq)]
pub struct Command {
    pub verb: String,
    pub device: String,
    pub words: Vec<String>,
}

/// Tokenize "verb device args...", honouring double-quoted names.
pub fn parse(text: &str) -> Result<Command, u32> {
    let mut tokens = Vec::new();
    let mut chars = text.trim().chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut token = String::new();
        if c == '"' {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some(ch) => token.push(ch),
                    None => return Err(mcierr::NO_CLOSING_QUOTE),
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() {
                    break;
                }
                token.push(ch);
                chars.next();
            }
        }
        tokens.push(token);
    }
    let mut it = tokens.into_iter();
    let verb = it.next().ok_or(mcierr::MISSING_COMMAND_STRING)?.to_ascii_lowercase();
    let device = it.next().unwrap_or_default();
    Ok(Command { verb, device, words: it.collect() })
}

/// Value following a keyword ("from 100", "to 2000", "alias x", "type y").
pub fn keyword<'a>(words: &'a [String], key: &str) -> Option<&'a str> {
    words.iter().position(|w| w.eq_ignore_ascii_case(key)).and_then(|i| words.get(i + 1)).map(|s| s.as_str())
}
pub fn flag(words: &[String], key: &str) -> bool {
    words.iter().any(|w| w.eq_ignore_ascii_case(key))
}

pub const CHANNEL_BASE: u32 = 0x4000;

#[derive(Default)]
pub struct Mci {
    pub devices: BTreeMap<u32, Device>,
    next: u32,
}
impl Mci {
    pub fn find(&self, name: &str) -> Option<u32> {
        if name.eq_ignore_ascii_case("all") {
            return None;
        }
        self.devices
            .values()
            .find(|d| d.alias.eq_ignore_ascii_case(name) || d.element.eq_ignore_ascii_case(name))
            .map(|d| d.id)
    }
    pub fn open(&mut self, kind: Kind, element: &str, alias: Option<&str>) -> Result<u32, u32> {
        let alias = alias.unwrap_or(element);
        if self.find(alias).is_some() {
            return Err(if alias == element { mcierr::DEVICE_OPEN } else { mcierr::DUPLICATE_ALIAS });
        }
        if self.devices.len() >= 256 {
            return Err(mcierr::CANNOT_LOAD_DRIVER);
        }
        self.next += 1;
        let id = self.next;
        self.devices.insert(id, Device {
            id, alias: alias.into(), kind, element: element.into(), channel: CHANNEL_BASE + id,
            mode: Mode::Stopped, repeat: false, from_ms: 0, to_ms: None, volume: 1000, notify: None, frames: false,
        });
        Ok(id)
    }
}

/// WAVEFORMATEX validation for the wave mapper: PCM 8/16/24/32-bit and IEEE
/// float, 1-8 channels, 1-384 kHz.
pub fn valid_wave_format(tag: u16, channels: u16, rate: u32, bits: u16, align: u16) -> bool {
    let pcm = tag == 1 && matches!(bits, 8 | 16 | 24 | 32);
    let float = tag == 3 && bits == 32;
    (pcm || float) && (1..=8).contains(&channels) && (1000..=384_000).contains(&rate)
        && u32::from(align) == u32::from(channels) * u32::from(bits) / 8
}

/// A RIFF/WAVE image around raw PCM for the host decoder.
pub fn wav(format: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(format);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// A queued WAVEHDR: its own guest address and its lpData buffer.
pub struct WaveHeader {
    pub address: u32,
    pub data: u32,
    pub length: u32,
    pub loops: u32,
}
pub struct WaveOut {
    pub handle: u32,
    pub format: [u8; 16],
    pub callback: u32,
    pub instance: u32,
    pub flags: u32,
    pub queue: std::collections::VecDeque<WaveHeader>,
    pub playing: Option<WaveHeader>,
    pub played_bytes: u64,
    pub paused: bool,
    pub volume: u32,
    pub channel: u32,
}

/// Multimedia timers that set or pulse an event handle.
pub struct MmTimer {
    pub id: u32,
    pub delay: u32,
    pub event: u32,
    pub periodic: bool,
    pub pulse: bool,
    pub due: u64,
    /// dwUser of a TIME_CALLBACK_FUNCTION timer (`event` is then the procedure).
    pub callback: Option<u32>,
}

pub struct Winmm {
    pub mci: Mci,
    pub waves: BTreeMap<u32, WaveOut>,
    pub midis: BTreeMap<u32, MidiOut>,
    pub timers: Vec<MmTimer>,
    pub periods: Vec<u32>,
    next: u32,
    pub mixer_open: Vec<u32>,
    pub master: [u32; 2],
    pub mute: bool,
    pub sound_channel: u32,
}
impl Default for Winmm {
    fn default() -> Self {
        Self {
            mci: Mci::default(),
            waves: BTreeMap::new(),
            midis: BTreeMap::new(),
            timers: Vec::new(),
            periods: Vec::new(),
            next: 0,
            mixer_open: Vec::new(),
            master: [0xffff, 0xffff],
            mute: false,
            sound_channel: 0,
        }
    }
}
impl Winmm {
    pub fn handle(&mut self) -> u32 {
        self.next += 1;
        0x4f00_0000 + self.next * 4
    }
    /// Due timers: (event or procedure, pulse, Some((id, dwUser)) for
    /// callbacks); periodic timers are rescheduled.
    pub fn due_timers(&mut self, now: u64) -> Vec<(u32, bool, Option<(u32, u32)>)> {
        let mut fired = Vec::new();
        for t in &mut self.timers {
            if t.due <= now {
                fired.push((t.event, t.pulse, t.callback.map(|u| (t.id, u))));
                t.due = if t.periodic { now + u64::from(t.delay.max(1)) } else { u64::MAX };
            }
        }
        self.timers.retain(|t| t.due != u64::MAX);
        fired
    }
}

/// JOYINFOEX from a controller sample: axes -1..1 map to 0..65535 and the
/// D-pad to a POV angle in hundredths of a degree.
pub fn joy_info(axes: &[f32; 8], buttons: &[f32; 17]) -> [u32; 13] {
    let axis = |v: f32| (((v.clamp(-1., 1.) + 1.) * 32767.5).round() as u32).min(65535);
    let pressed = |i: usize| buttons.get(i).is_some_and(|&p| p > 0.5);
    let mut mask = 0u32;
    let mut count = 0;
    for i in 0..13usize {
        if pressed(i) {
            mask |= 1 << i;
            count += 1;
        }
    }
    let (up, down, left, right) = (pressed(13), pressed(14), pressed(15), pressed(16));
    let pov = match (up, right, down, left) {
        (true, false, _, false) => 0,
        (true, true, _, _) => 4500,
        (false, true, false, _) => 9000,
        (_, true, true, _) => 13500,
        (false, false, true, false) => 18000,
        (_, _, true, true) => 22500,
        (false, _, false, true) => 27000,
        (true, _, _, true) => 31500,
        _ => 0xffff,
    };
    [52, 0xff, axis(axes[0]), axis(axes[1]), axis(axes[4]), axis(axes[2]), axis(axes[3]), axis(axes[5]), mask, count, pov, 0, 0]
}

// ------------------------------------------------------------------ MIDI out

pub const MIDIERR_UNPREPARED: u32 = 64;
pub const MIDIERR_STILLPLAYING: u32 = 65;
pub const MIDI_MAPPER: u32 = u32::MAX;
/// MHDR_DONE, MHDR_PREPARED, MHDR_INQUEUE, MHDR_ISSTRM.
pub const MHDR_DONE: u32 = 1;
pub const MHDR_PREPARED: u32 = 2;
pub const MHDR_INQUEUE: u32 = 4;
pub const MHDR_ISSTRM: u32 = 8;
pub const MOM_OPEN: u32 = 0x3c7;
pub const MOM_CLOSE: u32 = 0x3c8;
pub const MOM_DONE: u32 = 0x3c9;
pub const MOM_POSITIONCB: u32 = 0x3ca;

/// MIDIOUTCAPS for device 0 (the General MIDI software synthesizer) or the
/// MIDI mapper: (wMid, wPid, name, wTechnology, voices).
fn midi_device(mapper: bool) -> (u16, u16, &'static str, u16, u16) {
    if mapper {
        (1, 1, "Microsoft MIDI Mapper", 5, 0) // MM_MIDI_MAPPER, MOD_MAPPER
    } else {
        (1, 27, "Microsoft GS Wavetable Synth", 7, 32) // MM_MSFT_GENERIC_MIDISYNTH, MOD_SWSYNTH
    }
}

/// MIDIOUTCAPSA (52 bytes) or MIDIOUTCAPSW (84 bytes).
pub fn midi_out_caps(mapper: bool, wide: bool) -> Vec<u8> {
    let (mid, pid, name, technology, voices) = midi_device(mapper);
    let mut b = Vec::with_capacity(84);
    b.extend_from_slice(&mid.to_le_bytes());
    b.extend_from_slice(&pid.to_le_bytes());
    b.extend_from_slice(&0x0a00u32.to_le_bytes());
    if wide {
        let mut units: Vec<u16> = name.encode_utf16().collect();
        units.resize(32, 0);
        units.iter().for_each(|u| b.extend_from_slice(&u.to_le_bytes()));
    } else {
        let mut bytes = name.as_bytes().to_vec();
        bytes.resize(32, 0);
        b.extend_from_slice(&bytes);
    }
    for v in [technology, voices, voices, 0xffff] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&1u32.to_le_bytes()); // MIDICAPS_VOLUME
    b
}

/// The bytes of a midiOutShortMsg word, with running status.
pub fn short_message(msg: u32, running: &mut u8) -> Option<Vec<u8>> {
    let b = msg.to_le_bytes();
    let (status, data) = if b[0] & 0x80 != 0 { (b[0], &b[1..]) } else { (*running, &b[..]) };
    let size = match status {
        0x80..=0xbf | 0xe0..=0xef => 2,
        0xc0..=0xdf => 1,
        0xf1 | 0xf3 => 1,
        0xf2 => 2,
        0xf6 | 0xf8..=0xff => 0,
        _ => return None,
    };
    if status < 0xf0 {
        *running = status;
    }
    let mut out = vec![status];
    out.extend(data.iter().take(size).map(|d| d & 0x7f));
    Some(out)
}

/// Controller resets midiOutReset sends on every channel: all notes off,
/// sustain off.
pub fn reset_messages() -> Vec<Vec<u8>> {
    (0..16u8).flat_map(|c| [vec![0xb0 | c, 64, 0], vec![0xb0 | c, 123, 0]]).collect()
}

/// A MIDIHDR given to midiOutLongMsg or midiStreamOut.
#[derive(Clone, Debug)]
pub struct MidiHeader {
    pub address: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Short(u32),
    Tempo(u32),
    Long(Vec<u8>),
    Nop,
}

/// A parsed MIDIEVENT: delta ticks, event, MEVT_F_CALLBACK, byte offset.
#[derive(Clone, Debug)]
pub struct Timed {
    pub delta: u32,
    pub event: StreamEvent,
    pub callback: bool,
    pub offset: u32,
}

/// MIDIEVENT records of a stream buffer (dwStreamID ignored, single stream).
pub fn stream_events(buf: &[u8]) -> Result<Vec<Timed>, u32> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 12 <= buf.len() {
        let word = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
        let (delta, event) = (word(at), word(at + 8));
        let kind = (event >> 24) & 0x3f;
        let long = event & 0x8000_0000 != 0;
        let callback = event & 0x4000_0000 != 0;
        let mut next = at + 12;
        let e = if long {
            let len = (event & 0x00ff_ffff) as usize;
            let end = next.checked_add(len).filter(|&e| e <= buf.len()).ok_or(MMSYSERR_INVALPARAM)?;
            let bytes = buf[next..end].to_vec();
            next = next + (len + 3) / 4 * 4;
            match kind {
                0 => StreamEvent::Long(bytes),         // MEVT_LONGMSG
                _ => StreamEvent::Nop,                   // MEVT_COMMENT, MEVT_VERSION
            }
        } else {
            match kind {
                0 => StreamEvent::Short(event & 0x00ff_ffff),
                1 => StreamEvent::Tempo(event & 0x00ff_ffff),
                _ => StreamEvent::Nop,
            }
        };
        out.push(Timed { delta, event: e, callback, offset: at as u32 });
        at = next;
    }
    Ok(out)
}

/// What a stream produces while time advances.
#[derive(Debug, PartialEq, Eq)]
pub enum StreamOutput {
    Message(Vec<u8>),
    /// MEVT_F_CALLBACK reached: (header address, event offset).
    Position(u32, u32),
    /// A buffer finished (MOM_DONE).
    Done(u32),
}

pub struct MidiStream {
    /// MIDIPROP_TIMEDIV: PPQN, or SMPTE when the high byte is negative.
    pub time_division: u32,
    /// MIDIPROP_TEMPO: microseconds per quarter note.
    pub tempo: u32,
    pub paused: bool,
    queue: std::collections::VecDeque<(MidiHeader, Vec<Timed>, usize)>,
    /// Ticks elapsed since the last event of the current buffer.
    pending: f64,
    /// Ticks played since the stream was (re)started.
    pub ticks: f64,
    pub millis: f64,
    running: u8,
}
impl Default for MidiStream {
    fn default() -> Self {
        Self {
            time_division: 96,
            tempo: 500_000,
            paused: true,
            queue: Default::default(),
            pending: 0.,
            ticks: 0.,
            millis: 0.,
            running: 0,
        }
    }
}
impl MidiStream {
    pub fn queue(&mut self, header: MidiHeader) -> Result<(), u32> {
        let events = stream_events(&header.data)?;
        self.queue.push_back((header, events, 0));
        Ok(())
    }
    pub fn queued(&self) -> impl Iterator<Item = u32> + '_ {
        self.queue.iter().map(|(h, ..)| h.address)
    }
    fn ticks_per_ms(&self) -> f64 {
        let div = self.time_division;
        if div & 0x8000 != 0 {
            // SMPTE: -frames per second in the high byte, ticks per frame low.
            let fps = f64::from(-((div >> 8) as u8 as i8) as i32);
            let fps = if fps == 29. { 29.97 } else { fps };
            fps * f64::from(div & 0xff) / 1000.
        } else {
            f64::from(div & 0x7fff) * 1000. / f64::from(self.tempo.max(1))
        }
    }
    /// Advance the stream clock by `ms` and return what became due.
    pub fn advance(&mut self, ms: f64) -> Vec<StreamOutput> {
        let mut out = Vec::new();
        if self.paused {
            return out;
        }
        let mut budget = ms * self.ticks_per_ms();
        self.millis += ms;
        loop {
            let Some((header, events, index)) = self.queue.front_mut() else {
                self.pending = 0.;
                break;
            };
            if *index >= events.len() {
                let address = header.address;
                self.queue.pop_front();
                out.push(StreamOutput::Done(address));
                continue;
            }
            let e = events[*index].clone();
            let wait = f64::from(e.delta) - self.pending;
            if wait > budget {
                self.pending += budget;
                self.ticks += budget;
                break;
            }
            budget -= wait.max(0.);
            self.ticks += wait.max(0.);
            self.pending = 0.;
            *index += 1;
            let address = header.address;
            match e.event {
                StreamEvent::Short(m) => {
                    if let Some(bytes) = short_message(m, &mut self.running) {
                        out.push(StreamOutput::Message(bytes));
                    }
                }
                StreamEvent::Long(bytes) => out.push(StreamOutput::Message(bytes)),
                StreamEvent::Tempo(t) => {
                    // Remaining time is re-measured at the new tempo.
                    let ms_left = budget / self.ticks_per_ms();
                    self.tempo = t.max(1);
                    budget = ms_left * self.ticks_per_ms();
                }
                StreamEvent::Nop => {}
            }
            if e.callback {
                out.push(StreamOutput::Position(address, e.offset));
            }
        }
        out
    }
    /// midiStreamStop: return every buffer, rewind the position.
    pub fn stop(&mut self) -> Vec<u32> {
        let done = self.queue.drain(..).map(|(h, ..)| h.address).collect();
        self.pending = 0.;
        self.ticks = 0.;
        self.millis = 0.;
        self.paused = true;
        done
    }
}

pub struct MidiOut {
    pub handle: u32,
    pub channel: u32,
    pub callback: u32,
    pub instance: u32,
    pub flags: u32,
    pub volume: u32,
    pub running: u8,
    pub stream: Option<MidiStream>,
    /// Multimedia clock (ms) at the last stream advance.
    pub clock_ms: f64,
}
