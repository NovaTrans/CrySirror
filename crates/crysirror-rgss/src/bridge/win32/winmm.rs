// SPDX-License-Identifier: MPL-2.0
//! WINMM exports: MCI strings and commands, PlaySound, wave-out queues,
//! multimedia timers, joysticks and the mixer over the host audio service.
//! MIDI devices are in `midi`.
use super::{
    kernel::{R, encode, game_image, put32, text, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
};
use crate::{Event, sound::Action};
use anyhow::{Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioParameters, AudioPlaybackInfo, AudioRequest, PcmBus},
};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    pe,
    winmm::{self as mm, Kind, Mode, mcierr},
};

pub(super) const EXPORTS: &[&str] = &[
    "PlaySoundW", "PlaySoundA", "sndPlaySoundA", "joyGetDevCapsA", "joyGetNumDevs", "joyGetPosEx", "joyGetPos",
    "mciGetErrorStringA", "mciSendCommandA", "mciSendStringA",
    "mixerClose", "mixerGetControlDetailsA", "mixerGetLineControlsA", "mixerGetLineInfoA", "mixerOpen",
    "mixerSetControlDetails", "mixerGetNumDevs", "timeBeginPeriod", "timeEndPeriod", "timeGetDevCaps", "timeKillEvent",
    "timeSetEvent", "waveOutClose", "waveOutGetDevCapsA", "waveOutGetNumDevs", "waveOutGetPosition",
    "waveOutGetVolume", "waveOutOpen", "waveOutPause", "waveOutPrepareHeader", "waveOutReset", "waveOutRestart",
    "waveOutSetVolume", "waveOutUnprepareHeader", "waveOutWrite",
];

fn info(vm: &mut Vm, channel: u32) -> Result<Option<AudioPlaybackInfo>> {
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    state(vm)?.exchange(Event::AudioInfo(channel, reply))?;
    Ok(result.recv()?)
}
fn request(vm: &mut Vm, r: AudioRequest) -> Result<()> {
    state(vm)?.exchange(Event::Sound(Action::Request(r)))
}

/// A guest file name resolved in the save mirror, then the game files.
fn find_file(vm: &mut Vm, name: &str) -> R<VfsPath> {
    let b = state(vm).map_err(|_| 8u32)?;
    let p = b.win32_files.disk_name(name)?;
    let storage = b.assets.storage.clone();
    for mount in [Mount::Save, Mount::Asset] {
        let req = VfsPath::new(mount, p.relative()).map_err(|_| 123u32)?;
        if let Ok(Some(found)) = crysirror_resource::capability_lookup::resolve_ascii_case_insensitive(storage.as_ref(), &req)
            && storage.metadata(found.mount(), found.relative()).ok().flatten().is_some_and(|m| !m.is_directory)
        {
            return Ok(found);
        }
    }
    Err(2)
}

/// Play a file: game assets stream from the asset mount; files the guest
/// wrote are read from the save mirror and played from memory.
fn play_path(vm: &mut Vm, channel: u32, path: VfsPath, params: AudioParameters) -> Result<()> {
    if path.mount() == Mount::Asset {
        return state(vm)?.exchange(Event::Sound(Action::Play { channel, path, params }));
    }
    let bytes = state(vm)?.assets.storage.read(&path)?;
    state(vm)?.exchange(Event::Sound(Action::PlayEncoded { channel, bytes: bytes.into(), params }))
}

fn params(gain: f32, looping: bool, start_ms: u64, paused: bool) -> AudioParameters {
    AudioParameters { gain, looping, start_ms, paused, bus: PcmBus::Sfx, rate: 1., ..Default::default() }
}

fn ms_of(info: &AudioPlaybackInfo, frames: u64) -> u64 {
    if info.source_rate == 0 { 0 } else { frames * 1000 / u64::from(info.source_rate) }
}

fn device_position(vm: &mut Vm, id: u32) -> Result<(u64, Option<u64>, bool)> {
    let d = state(vm)?.win32_winmm.mci.devices[&id].clone();
    let i = info(vm, d.channel)?;
    Ok(match i {
        Some(i) => {
            let len = i.source_frames.map(|f| ms_of(&i, f));
            let pos = ms_of(&i, i.position_frames);
            (pos, len, i.source_playing && !i.paused)
        }
        None => (d.from_ms, None, false),
    })
}

/// Execute one MCI command string, returning the result text.
fn mci_string(vm: &mut Vm, text_: &str) -> Result<R<String>> {
    let cmd = match mm::parse(text_) {
        Ok(c) => c,
        Err(e) => return Ok(Err(e)),
    };
    let w = &cmd.words;
    match cmd.verb.as_str() {
        "open" => {
            if cmd.device.is_empty() {
                return Ok(Err(mcierr::MISSING_STRING_ARGUMENT));
            }
            let (kind_name, element) = match cmd.device.split_once('!') {
                Some((k, e)) => (Some(k.to_owned()), e.to_owned()),
                None => (mm::keyword(w, "type").map(str::to_owned), cmd.device.clone()),
            };
            let kind = match kind_name.as_deref().map(Kind::parse) {
                Some(Some(k)) => k,
                Some(None) => return Ok(Err(mcierr::INVALID_DEVICE_NAME)),
                None => match Kind::from_extension(&element) {
                    Some(k) => k,
                    None => return Ok(Err(mcierr::EXTENSION_NOT_FOUND)),
                },
            };
            let path = match find_file(vm, &element) {
                Ok(p) => p,
                Err(_) => return Ok(Err(mcierr::FILE_NOT_FOUND)),
            };
            let alias = mm::keyword(w, "alias").map(str::to_owned);
            let id = match state(vm)?.win32_winmm.mci.open(kind, &element, alias.as_deref()) {
                Ok(id) => id,
                Err(e) => return Ok(Err(e)),
            };
            // Prepare the source paused so status length/ready are known.
            let channel = state(vm)?.win32_winmm.mci.devices[&id].channel;
            play_path(vm, channel, path, params(1., false, 0, true))?;
            Ok(Ok(id.to_string()))
        }
        "close" => {
            let ids: Vec<u32> = if cmd.device.eq_ignore_ascii_case("all") {
                state(vm)?.win32_winmm.mci.devices.keys().copied().collect()
            } else {
                match state(vm)?.win32_winmm.mci.find(&cmd.device) {
                    Some(id) => vec![id],
                    None => return Ok(Err(mcierr::INVALID_DEVICE_NAME)),
                }
            };
            for id in ids {
                let d = state(vm)?.win32_winmm.mci.devices.remove(&id).unwrap();
                request(vm, AudioRequest::Stop { channel: d.channel, fade_ms: 0. })?;
            }
            Ok(Ok(String::new()))
        }
        "sysinfo" => {
            let quantity = mm::flag(w, "quantity");
            Ok(Ok(if quantity {
                if mm::flag(w, "open") { state(vm)?.win32_winmm.mci.devices.len().to_string() } else { "3".into() }
            } else {
                let n: usize = mm::keyword(w, "name").and_then(|n| n.parse().ok()).unwrap_or(1);
                ["waveaudio", "sequencer", "mpegvideo"].get(n.saturating_sub(1)).copied().unwrap_or("").into()
            }))
        }
        verb => {
            let mut id = state(vm)?.win32_winmm.mci.find(&cmd.device);
            if id.is_none() && verb == "play" {
                // Auto-open by file name; a name without a media extension is
                // an unknown device.
                if Kind::from_extension(&cmd.device).is_none() {
                    return Ok(Err(mcierr::INVALID_DEVICE_NAME));
                }
                match mci_string(vm, &format!("open \"{}\"", cmd.device))? {
                    Ok(_) => id = state(vm)?.win32_winmm.mci.find(&cmd.device),
                    Err(e) => return Ok(Err(e)),
                }
            }
            let Some(id) = id else { return Ok(Err(mcierr::INVALID_DEVICE_NAME)) };
            let d = state(vm)?.win32_winmm.mci.devices[&id].clone();
            let number = |s: Option<&str>| -> R<Option<u64>> {
                s.map(|v| v.parse::<u64>().map_err(|_| mcierr::BAD_INTEGER)).transpose()
            };
            match verb {
                "play" => {
                    let from = match number(mm::keyword(w, "from")) { Ok(v) => v, Err(e) => return Ok(Err(e)) };
                    let to = match number(mm::keyword(w, "to")) { Ok(v) => v, Err(e) => return Ok(Err(e)) };
                    let repeat = mm::flag(w, "repeat");
                    let gain = d.volume as f32 / 1000.;
                    if from.is_some() || d.mode == Mode::Stopped || repeat != d.repeat {
                        let start = from.unwrap_or(if d.mode == Mode::Stopped { d.from_ms } else { 0 });
                        let path = match find_file(vm, &d.element) { Ok(p) => p, Err(_) => return Ok(Err(mcierr::FILE_NOT_FOUND)) };
                        play_path(vm, d.channel, path, params(gain, repeat, start, false))?;
                    } else {
                        request(vm, AudioRequest::Pause { channel: d.channel, paused: false, fade_ms: 0. })?;
                    }
                    {
                        let dev = state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap();
                        dev.mode = Mode::Playing;
                        dev.repeat = repeat;
                        dev.to_ms = to;
                        if let Some(f) = from {
                            dev.from_ms = f;
                        }
                    }
                    if mm::flag(w, "wait") {
                        loop {
                            let (pos, _, playing) = device_position(vm, id)?;
                            if !playing || to.is_some_and(|t| pos >= t) {
                                break;
                            }
                            state(vm)?.exchange(Event::Slice)?;
                        }
                        request(vm, AudioRequest::Stop { channel: d.channel, fade_ms: 0. })?;
                        state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap().mode = Mode::Stopped;
                    }
                    Ok(Ok(String::new()))
                }
                "stop" | "pause" => {
                    request(vm, AudioRequest::Pause { channel: d.channel, paused: true, fade_ms: 0. })?;
                    let (pos, _, _) = device_position(vm, id)?;
                    let dev = state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap();
                    dev.mode = if verb == "stop" { Mode::Stopped } else { Mode::Paused };
                    dev.from_ms = pos;
                    Ok(Ok(String::new()))
                }
                "resume" => {
                    if d.mode != Mode::Paused {
                        return Ok(Ok(String::new()));
                    }
                    request(vm, AudioRequest::Pause { channel: d.channel, paused: false, fade_ms: 0. })?;
                    state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap().mode = Mode::Playing;
                    Ok(Ok(String::new()))
                }
                "seek" => {
                    let target = mm::keyword(w, "to").unwrap_or("");
                    let (_, len, _) = device_position(vm, id)?;
                    let ms = match target.to_ascii_lowercase().as_str() {
                        "start" => 0,
                        "end" => len.unwrap_or(0),
                        n => match n.parse() { Ok(v) => v, Err(_) => return Ok(Err(mcierr::MISSING_PARAMETER)) },
                    };
                    if len.is_some_and(|l| ms > l) {
                        return Ok(Err(mcierr::OUTOFRANGE));
                    }
                    request(vm, AudioRequest::Stop { channel: d.channel, fade_ms: 0. })?;
                    let path = match find_file(vm, &d.element) { Ok(p) => p, Err(_) => return Ok(Err(mcierr::FILE_NOT_FOUND)) };
                    play_path(vm, d.channel, path, params(d.volume as f32 / 1000., false, ms, true))?;
                    let dev = state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap();
                    dev.mode = Mode::Stopped;
                    dev.from_ms = ms;
                    Ok(Ok(String::new()))
                }
                "status" => {
                    let item = w.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                    let (pos, len, playing) = device_position(vm, id)?;
                    let mode = match d.mode {
                        Mode::Playing if !playing && !d.repeat => "stopped",
                        Mode::Playing => "playing",
                        Mode::Paused => "paused",
                        Mode::Stopped => "stopped",
                    };
                    Ok(Ok(match item.as_str() {
                        "mode" => mode.into(),
                        "position" => pos.to_string(),
                        "length" => len.unwrap_or(0).to_string(),
                        "ready" => "true".into(),
                        "time" => if d.frames { "frames".into() } else { "milliseconds".into() },
                        "volume" => d.volume.to_string(),
                        "media" => "true".into(),
                        "device" => d.kind.name().into(),
                        _ => return Ok(Err(mcierr::UNRECOGNIZED_KEYWORD)),
                    }))
                }
                "set" => {
                    if let Some(f) = mm::keyword(w, "format") {
                        let ms = matches!(f.to_ascii_lowercase().as_str(), "milliseconds" | "ms");
                        if !ms {
                            return Ok(Err(mcierr::BAD_TIME_FORMAT));
                        }
                    }
                    Ok(Ok(String::new()))
                }
                "setaudio" => {
                    let Some(v) = mm::keyword(w, "to").and_then(|v| v.parse::<u32>().ok()) else {
                        return Ok(Err(mcierr::MISSING_PARAMETER));
                    };
                    let v = v.min(1000);
                    state(vm)?.win32_winmm.mci.devices.get_mut(&id).unwrap().volume = v;
                    request(vm, AudioRequest::SetGain { channel: d.channel, gain: v as f32 / 1000., fade_ms: 0. })?;
                    Ok(Ok(String::new()))
                }
                "info" => Ok(Ok(if mm::flag(w, "file") { d.element.clone() } else { format!("CrySirror {}", d.kind.name()) })),
                "capability" => {
                    let item = w.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                    Ok(Ok(match item.as_str() {
                        "can" => "true".into(),
                        "has" => if mm::flag(w, "audio") { "true".into() } else { "false".into() },
                        "device" => d.kind.name().into(),
                        "compound" | "uses" => "true".into(),
                        _ => "false".into(),
                    }))
                }
                "window" | "put" | "where" => Ok(Err(mcierr::UNSUPPORTED_FUNCTION)),
                _ => Ok(Err(mcierr::UNRECOGNIZED_COMMAND)),
            }
        }
    }
}

fn m(vm: &mut Vm) -> Result<&mut mm::Winmm> {
    Ok(&mut state(vm)?.win32_winmm)
}

/// PlaySound / sndPlaySound core.
fn play_sound(vm: &mut Vm, sound: Value, module: u32, flags: u32, wide: bool) -> Result<u32> {
    let channel = 0x3f00;
    if null(sound) || flags & 0x40 != 0 {
        request(vm, AudioRequest::Stop { channel, fade_ms: 0. })?;
        return Ok(1);
    }
    let looping = flags & 8 != 0;
    let gain = 1.;
    if flags & 4 != 0 {
        // SND_MEMORY: a RIFF image in guest memory or a Ruby buffer.
        let head = read_bytes(vm, sound, 8).map_err(|_| anyhow::anyhow!("PlaySound memory"))?;
        if &head[..4] != b"RIFF" {
            return Ok(0);
        }
        let size = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize + 8;
        let bytes = read_bytes(vm, sound, size).map_err(|_| anyhow::anyhow!("PlaySound memory"))?;
        state(vm)?.exchange(Event::Sound(Action::PlayEncoded { channel, bytes: bytes.into(), params: params(gain, looping, 0, false) }))?;
    } else if flags & 0x40004 == 0x40004 {
        let key = match sound {
            Value::Int(n) if (0..0x10000).contains(&n) => pe::Key::Id(n as u16),
            v => pe::Key::name(&super::memory::units(vm, v, wide).unwrap_or_default()),
        };
        let _ = module;
        let Ok(image) = game_image(vm) else { return Ok(0) };
        let Ok(img) = pe::Image::parse(&image) else { return Ok(0) };
        let wave: Vec<u16> = "WAVE".encode_utf16().collect();
        let Ok(r) = img.find(&pe::Key::name(&wave), &key, None) else { return Ok(0) };
        let Ok(bytes) = img.data(r.rva, r.size) else { return Ok(0) };
        state(vm)?.exchange(Event::Sound(Action::PlayEncoded { channel, bytes: bytes.into(), params: params(gain, looping, 0, false) }))?;
    } else {
        let name = match text(vm, sound, wide) {
            Ok(n) => n,
            Err(_) => return Ok(0),
        };
        // System sound aliases have no sound files in this guest.
        let path = if flags & 0x10000 != 0 { Err(2) } else { find_file(vm, &name) };
        let Ok(path) = path else {
            return Ok(0);
        };
        play_path(vm, channel, path, params(gain, looping, 0, false))?;
    }
    if flags & 1 == 0 && !looping {
        // SND_SYNC waits for the end of the sound.
        // The voice appears once the host has prepared the source.
        let mut started = false;
        for _ in 0..600 {
            state(vm)?.exchange(Event::Slice)?;
            match info(vm, channel)? {
                Some(i) if i.source_playing => started = true,
                Some(_) => break,
                None if started => break,
                None => {}
            }
        }
    }
    Ok(1)
}

/// Advance wave-out queues: finished buffers become WHDR_DONE and notify.
pub(super) fn poll_waves(vm: &mut Vm) -> Result<()> {
    super::midi::poll(vm)?;
    super::dsound::poll(vm)?;
    let handles: Vec<u32> = state(vm)?.win32_winmm.waves.keys().copied().collect();
    for h in handles {
        loop {
            let (channel, playing, paused) = {
                let w = &state(vm)?.win32_winmm.waves[&h];
                (w.channel, w.playing.is_some(), w.paused)
            };
            if paused {
                break;
            }
            if playing {
                let done = info(vm, channel)?.is_none_or(|i| !i.source_playing);
                if !done {
                    break;
                }
                let w = state(vm)?.win32_winmm.waves.get_mut(&h).unwrap();
                let header = w.playing.take().unwrap();
                w.played_bytes += u64::from(header.length) * u64::from(header.loops.max(1));
                let (callback, instance, flags) = (w.callback, w.instance, w.flags);
                // WHDR_DONE, clear WHDR_INQUEUE.
                let mut f = [0u8; 4];
                if state(vm)?.win32_memory.read(header.address + 16, &mut f).is_ok() {
                    let v = (u32::from_le_bytes(f) | 1) & !0x10;
                    let _ = state(vm)?.win32_memory.write(header.address + 16, &v.to_le_bytes());
                }
                notify_wave(vm, flags, callback, instance, h, 0x3bd, header.address)?;
            }
            let next = state(vm)?.win32_winmm.waves.get_mut(&h).unwrap().queue.pop_front();
            let Some(header) = next else { break };
            let mut data = vec![0u8; header.length as usize];
            let _ = state(vm)?.win32_memory.read(header.data, &mut data);
            let w = state(vm)?.win32_winmm.waves.get_mut(&h).unwrap();
            let bytes = mm::wav(&w.format, &data);
            let gain = (w.volume & 0xffff) as f32 / 65535.;
            let looping = header.loops > 1;
            w.playing = Some(header);
            state(vm)?.exchange(Event::Sound(Action::PlayEncoded { channel, bytes: bytes.into(), params: params(gain, looping, 0, false) }))?;
        }
    }
    let now = state(vm)?.win32_clock.counter() / 10_000;
    let fired = state(vm)?.win32_winmm.due_timers(now);
    for (event, pulse, callback) in fired {
        match callback {
            // TimeProc(uTimerID, uMsg, dwUser, dw1, dw2)
            Some((id, user)) => {
                super::guest::call(vm, event, &[id, 0, user, 0, 0])?;
            }
            None => {
                let e = &mut state(vm)?.win32_events;
                let _ = if pulse { e.pulse(event) } else { e.set(event) };
            }
        }
    }
    Ok(())
}

fn notify_wave(vm: &mut Vm, flags: u32, callback: u32, instance: u32, h: u32, msg: u32, header: u32) -> Result<()> {
    notify_device(vm, flags, callback, instance, h, msg, header)
}

/// Driver callback of a wave or MIDI device (CALLBACK_WINDOW, THREAD,
/// FUNCTION or EVENT).
pub(super) fn notify_device(vm: &mut Vm, flags: u32, callback: u32, instance: u32, h: u32, msg: u32, header: u32) -> Result<()> {
    let _ = instance;
    match flags & 0x70000 {
        0x10000 => {
            let t = (state(vm)?.win32_clock.counter() / 10_000) as u32;
            let _ = state(vm)?.win32_ui.user.post(crysirror_win32::user32::Msg { hwnd: callback, message: msg, wparam: h, lparam: header, time: t, pt: [0, 0] });
        }
        0x50000 => {
            let _ = state(vm)?.win32_events.set(callback);
        }
        0x20000 => {
            let t = (state(vm)?.win32_clock.counter() / 10_000) as u32;
            let _ = state(vm)?.win32_ui.user.post(crysirror_win32::user32::Msg { hwnd: 0, message: msg, wparam: h, lparam: header, time: t, pt: [0, 0] });
        }
        0x30000 => {
            // CALLBACK_FUNCTION: waveOutProc(hwo, uMsg, dwInstance, dwParam1, dwParam2).
            super::guest::call(vm, callback, &[h, msg, instance, header, 0])?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W');
    match (name, args) {
        ("PlaySoundW" | "PlaySoundA", [s, module, flags]) => {
            let r = play_sound(vm, *s, word(*module).unwrap_or(0), word(*flags).unwrap_or(0), wide)?;
            return Ok(Value::Int(r.into()));
        }
        ("sndPlaySoundA", [s, flags]) => {
            // SND_SYNC/ASYNC/NODEFAULT/MEMORY/LOOP/NOSTOP share PlaySound's bits.
            let flags = word(*flags).unwrap_or(0) & 0x1f | 0x20000;
            let r = play_sound(vm, *s, 0, flags, false)?;
            return Ok(Value::Int(r.into()));
        }
        ("mciSendStringA", [command, out, cap, _callback]) => {
            let command = text(vm, *command, false).map_err(|e| anyhow::anyhow!("mciSendString command ({e})"))?;
            let r = mci_string(vm, &command)?;
            let code = match r {
                Ok(s) => {
                    let cap = word(*cap).unwrap_or(0) as usize;
                    if !null(*out) && cap > 0 {
                        let mut b = encode(&s, false);
                        b.truncate(cap - 1);
                        b.push(0);
                        store(vm, *out, &b);
                    }
                    0
                }
                Err(e) => e,
            };
            return Ok(Value::Int(code.into()));
        }

        _ => {}
    }
    poll_waves(vm)?;
    let run = |vm: &mut Vm| -> Result<u32> {
        let rw = |r: R<u32>| r.unwrap_or_else(|e| e);
        Ok(match (name, args) {
            ("mciGetErrorStringA", [code, buf, cap]) => {
                let Some(t) = mm::mci_error_text(word(*code).unwrap_or(0)) else { return Ok(0) };
                let cap = word(*cap).unwrap_or(0) as usize;
                if cap == 0 {
                    return Ok(0);
                }
                let mut b = t.as_bytes().to_vec();
                b.truncate(cap - 1);
                b.push(0);
                u32::from(store(vm, *buf, &b))
            }
            ("mciSendCommandA", [device, msg, flags, parms]) => {
                let (device, msg, flags) = (word(*device).unwrap_or(0), word(*msg).unwrap_or(0), word(*flags).unwrap_or(0));
                let alias = |vm: &mut Vm| state(vm).ok().and_then(|b| b.win32_winmm.mci.devices.get(&device).map(|d| d.alias.clone()));
                let words;
                let read = |vm: &mut Vm, off: u32| -> u32 { read_bytes(vm, *parms, off as usize + 4).map(|b| u32::from_le_bytes(b[off as usize..].try_into().unwrap())).unwrap_or(0) };
                let r = match msg {
                    0x803 => {
                        // MCI_OPEN_PARMS: callback, wDeviceID, lpstrDeviceType, lpstrElementName, lpstrAlias.
                        let (ty, el, al) = (read(vm, 8), read(vm, 12), read(vm, 16));
                        let ty = if flags & 0x2000 != 0 && ty != 0 {
                            if flags & 0x1000 != 0 && ty < 0x10000 { Some(["waveaudio", "sequencer", "mpegvideo"].get(ty as usize).copied().unwrap_or("mpegvideo").to_owned()) } else { text(vm, Value::Int(ty.into()), false).ok() }
                        } else { None };
                        let el = if flags & 0x200 != 0 { text(vm, Value::Int(el.into()), false).ok() } else { None };
                        let al = if flags & 0x400 != 0 { text(vm, Value::Int(al.into()), false).ok() } else { None };
                        words = format!("open \"{}\"{}{}", el.unwrap_or_default(), ty.map(|t| format!(" type {t}")).unwrap_or_default(), al.map(|a| format!(" alias \"{a}\"")).unwrap_or_default());
                        match mci_string(vm, &words)? {
                            Ok(id) => {
                                let id: u32 = id.parse().unwrap_or(0);
                                super::memory::store_at(vm, *parms, 4, &id.to_le_bytes()).ok();
                                Ok(0)
                            }
                            Err(e) => Err(e),
                        }
                    }
                    0x804 | 0x806 | 0x807 | 0x808 | 0x809 | 0x855 | 0x814 | 0x80d => {
                        let Some(a) = alias(vm) else { return Ok(mcierr::INVALID_DEVICE_ID) };
                        let q = format!("\"{a}\"");
                        words = match msg {
                            0x804 => format!("close {q}"),
                            0x806 => {
                                let mut s = format!("play {q}");
                                if flags & 4 != 0 { s += &format!(" from {}", read(vm, 4)); }
                                if flags & 8 != 0 { s += &format!(" to {}", read(vm, 8)); }
                                if flags & 2 != 0 { s += " wait"; }
                                s
                            }
                            0x807 => format!("seek {q} to {}", if flags & 0x100 != 0 { "start".into() } else if flags & 0x200 != 0 { "end".into() } else { read(vm, 4).to_string() }),
                            0x808 => format!("stop {q}"),
                            0x809 => format!("pause {q}"),
                            0x855 => format!("resume {q}"),
                            0x80d => format!("set {q} time format milliseconds"),
                            _ => {
                                let item = match read(vm, 8) { 1 => "length", 2 => "position", 4 => "mode", 7 => "ready", 6 => "time format", _ => "media" };
                                format!("status {q} {item}")
                            }
                        };
                        match mci_string(vm, &words)? {
                            Ok(s) if msg == 0x814 => {
                                let v: u32 = match s.as_str() {
                                    "stopped" => 525, "playing" => 526, "paused" => 529, "true" => 1, "false" => 0,
                                    "milliseconds" => 0, n => n.parse().unwrap_or(0),
                                };
                                super::memory::store_at(vm, *parms, 4, &v.to_le_bytes()).ok();
                                Ok(0)
                            }
                            Ok(_) => Ok(0),
                            Err(e) => Err(e),
                        }
                    }
                    _ => Err(mcierr::UNRECOGNIZED_COMMAND),
                };
                rw(r)
            }
            ("timeBeginPeriod" | "timeEndPeriod", [p]) => {
                let p = word(*p).unwrap_or(0);
                if !(1..=1_000_000).contains(&p) {
                    return Ok(mm::TIMERR_NOCANDO);
                }
                let periods = &mut m(vm)?.periods;
                if name == "timeBeginPeriod" {
                    periods.push(p);
                } else if let Some(i) = periods.iter().position(|&x| x == p) {
                    periods.remove(i);
                } else {
                    return Ok(mm::TIMERR_NOCANDO);
                }
                0
            }
            ("timeGetDevCaps", [caps, size]) => {
                if word(*size).unwrap_or(0) < 8 {
                    return Ok(mm::TIMERR_NOCANDO);
                }
                if store(vm, *caps, &[1, 0, 0, 0, 0x40, 0x42, 0x0f, 0]) { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("timeSetEvent", [delay, _res, event, user, flags]) => {
                let (delay, event, flags) = (word(*delay).unwrap_or(0), word(*event).unwrap_or(0), word(*flags).unwrap_or(0));
                let callback = flags & 0x30 == 0;
                if !(1..=1_000_000).contains(&delay) || event == 0 || !callback && !state(vm)?.win32_events.handles(event) {
                    return Ok(0);
                }
                let _ = user;
                let now = state(vm)?.win32_clock.counter() / 10_000;
                let w = m(vm)?;
                let id = w.handle() & 0xffff;
                w.timers.push(mm::MmTimer { id, delay, event, periodic: flags & 1 != 0, pulse: flags & 0x20 != 0, due: now + u64::from(delay),
                    callback: callback.then(|| word(*user).unwrap_or(0)) });
                id
            }
            ("timeKillEvent", [id]) => {
                let id = word(*id).unwrap_or(0);
                let w = m(vm)?;
                let n = w.timers.len();
                w.timers.retain(|t| t.id != id);
                if w.timers.len() == n { mm::MMSYSERR_INVALPARAM } else { 0 }
            }
            ("joyGetNumDevs", []) => 16,
            ("joyGetDevCapsA" | "joyGetPosEx" | "joyGetPos", [id, out, rest @ ..]) => {
                let id = word(*id).unwrap_or(0);
                let sample = {
                    let b = state(vm)?;
                    b.keys.as_ref().and_then(|k| k.lock().ok().and_then(|k| k.controllers().get(id as usize).cloned()))
                };
                if id >= 16 {
                    return Ok(mm::JOYERR_PARMS);
                }
                let Some(sample) = sample else { return Ok(if name == "joyGetDevCapsA" { mm::JOYERR_PARMS } else { mm::JOYERR_UNPLUGGED }) };
                let v = mm::joy_info(&sample.axes, &sample.buttons);
                match name {
                    "joyGetPosEx" => {
                        let head: [u8; 4] = read_fixed(vm, *out).unwrap_or([0; 4]);
                        if u32::from_le_bytes(head) != 52 {
                            return Ok(mm::MMSYSERR_INVALPARAM);
                        }
                        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
                        if store(vm, *out, &bytes) { 0 } else { mm::MMSYSERR_INVALPARAM }
                    }
                    "joyGetPos" => {
                        let bytes: Vec<u8> = [v[2], v[3], v[4], v[8] & 0xf].iter().flat_map(|x| x.to_le_bytes()).collect();
                        if store(vm, *out, &bytes) { 0 } else { mm::MMSYSERR_INVALPARAM }
                    }
                    _ => {
                        let size = rest.first().and_then(|v| word(*v).ok()).unwrap_or(0) as usize;
                        if size < 404 && size != 0x194 {
                            return Ok(mm::MMSYSERR_INVALPARAM);
                        }
                        let mut caps = vec![0u8; 404];
                        caps[..2].copy_from_slice(&0x045eu16.to_le_bytes());
                        caps[2..4].copy_from_slice(&0x028eu16.to_le_bytes());
                        caps[4..21].copy_from_slice(b"CrySirror Gamepad");
                        let fields: [u32; 13] = [0, 65535, 0, 65535, 0, 65535, 13, 10, 1000, 0, 65535, 0, 65535];
                        for (i, f) in fields.iter().enumerate() {
                            caps[36 + i * 4..40 + i * 4].copy_from_slice(&f.to_le_bytes());
                        }
                        caps[88..92].copy_from_slice(&0x3fu32.to_le_bytes()); // JOYCAPS_HASZ|R|U|V|POV|POV4DIR
                        caps[92..96].copy_from_slice(&32u32.to_le_bytes());
                        caps[96..100].copy_from_slice(&6u32.to_le_bytes());
                        caps[100..104].copy_from_slice(&13u32.to_le_bytes());
                        if store(vm, *out, &caps) { 0 } else { mm::MMSYSERR_INVALPARAM }
                    }
                }
            }
            ("mixerGetNumDevs", []) => 1,
            ("mixerOpen", [out, id, _, _, _]) => {
                if word(*id).unwrap_or(0) != 0 {
                    return Ok(mm::MMSYSERR_BADDEVICEID);
                }
                let h = m(vm)?.handle();
                m(vm)?.mixer_open.push(h);
                if put32(vm, *out, h).is_ok() { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("mixerClose", [h]) => {
                let h = word(*h).unwrap_or(0);
                let w = m(vm)?;
                let n = w.mixer_open.len();
                w.mixer_open.retain(|&x| x != h);
                if w.mixer_open.len() == n { mm::MMSYSERR_INVALHANDLE } else { 0 }
            }
            ("mixerGetLineInfoA", [_h, line, _flags]) => {
                // One destination: the speakers (MIXERLINE_COMPONENTTYPE_DST_SPEAKERS).
                let size = u32::from_le_bytes(read_fixed(vm, *line).unwrap_or([0; 4]));
                if size < 168 {
                    return Ok(mm::MMSYSERR_INVALPARAM);
                }
                let mut l = vec![0u8; 168];
                l[..4].copy_from_slice(&168u32.to_le_bytes());
                l[20..24].copy_from_slice(&1u32.to_le_bytes()); // MIXERLINE_LINEF_ACTIVE
                l[24..28].copy_from_slice(&4u32.to_le_bytes()); // MIXERLINE_COMPONENTTYPE_DST_SPEAKERS
                l[28..32].copy_from_slice(&2u32.to_le_bytes());
                l[36..40].copy_from_slice(&2u32.to_le_bytes());
                l[40..48].copy_from_slice(b"Speakers");
                l[56..64].copy_from_slice(b"Speakers");
                l[120..124].copy_from_slice(&4u32.to_le_bytes()); // MIXERLINE_TARGETTYPE_WAVEOUT
                l[132..140].copy_from_slice(b"Speakers");
                if store(vm, *line, &l) { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("mixerGetLineControlsA", [_h, lc, _flags]) => {
                // Volume (0x50030001) and mute (0x20010002) controls.
                let b = read_bytes(vm, *lc, 24).map_err(|_| anyhow::anyhow!("MIXERLINECONTROLS"))?;
                let ctrls = u32::from_le_bytes(b[20..24].try_into().unwrap());
                let mut out = Vec::new();
                for (id, ty, label, max) in [(1u32, 0x5003_0001u32, &b"Volume"[..], 65535u32), (2, 0x2001_0002, &b"Mute"[..], 1)] {
                    let mut c = vec![0u8; 148];
                    c[..4].copy_from_slice(&148u32.to_le_bytes());
                    c[4..8].copy_from_slice(&id.to_le_bytes());
                    c[8..12].copy_from_slice(&ty.to_le_bytes());
                    c[12..16].copy_from_slice(&1u32.to_le_bytes()); // MIXERCONTROL_CONTROLF_UNIFORM
                    c[20..20 + label.len()].copy_from_slice(label);
                    c[36..36 + label.len()].copy_from_slice(label);
                    c[104..108].copy_from_slice(&max.to_le_bytes());
                    out.extend(c);
                }
                if super::memory::can_write(vm, Value::Int(ctrls.into()), out.len() as u32) {
                    let _ = state(vm)?.win32_memory.write(ctrls, &out);
                }
                let mut head = b.clone();
                head[12..16].copy_from_slice(&2u32.to_le_bytes());
                head[16..20].copy_from_slice(&148u32.to_le_bytes());
                store(vm, *lc, &head);
                0
            }
            ("mixerGetControlDetailsA" | "mixerSetControlDetails", [_h, details, _flags]) => {
                let b = read_bytes(vm, *details, 24).map_err(|_| anyhow::anyhow!("MIXERCONTROLDETAILS"))?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                let (control, channels, ptr) = (w(1), w(2).max(1), w(5));
                let get = name == "mixerGetControlDetailsA";
                match control {
                    1 => {
                        if get {
                            let master = m(vm)?.master;
                            let vals: Vec<u8> = (0..channels.min(2)).flat_map(|i| master[i as usize].to_le_bytes()).collect();
                            let _ = state(vm)?.win32_memory.write(ptr, &vals);
                        } else {
                            let mut vals = vec![0u8; channels.min(2) as usize * 4];
                            let _ = state(vm)?.win32_memory.read(ptr, &mut vals);
                            let l = u32::from_le_bytes(vals[..4].try_into().unwrap()).min(65535);
                            let r = vals.get(4..8).map_or(l, |x| u32::from_le_bytes(x.try_into().unwrap()).min(65535));
                            m(vm)?.master = [l, r];
                        }
                        0
                    }
                    2 => {
                        if get {
                            let v = u32::from(m(vm)?.mute);
                            let _ = state(vm)?.win32_memory.write(ptr, &v.to_le_bytes());
                        } else {
                            let mut v = [0u8; 4];
                            let _ = state(vm)?.win32_memory.read(ptr, &mut v);
                            m(vm)?.mute = u32::from_le_bytes(v) != 0;
                        }
                        0
                    }
                    _ => mm::MMSYSERR_INVALPARAM,
                }
            }
            ("waveOutGetNumDevs", []) => 1,
            ("waveOutGetDevCapsA", [id, caps, size]) => {
                let id = word(*id).unwrap_or(0);
                if id != 0 && id != u32::MAX {
                    return Ok(mm::MMSYSERR_BADDEVICEID);
                }
                if word(*size).unwrap_or(0) < 52 {
                    return Ok(mm::MMSYSERR_INVALPARAM);
                }
                let mut c = vec![0u8; 52];
                c[..2].copy_from_slice(&1u16.to_le_bytes());
                c[2..4].copy_from_slice(&if id == u32::MAX { 2u16 } else { 100u16 }.to_le_bytes());
                c[4..8].copy_from_slice(&0x0500u32.to_le_bytes());
                let name_: &[u8] = if id == u32::MAX { b"Microsoft Sound Mapper" } else { b"Speakers" };
                c[8..8 + name_.len()].copy_from_slice(name_);
                c[40..44].copy_from_slice(&0x000f_ffffu32.to_le_bytes());
                c[44..46].copy_from_slice(&2u16.to_le_bytes());
                c[48..52].copy_from_slice(&0x2cu32.to_le_bytes());
                if store(vm, *caps, &c) { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("waveOutOpen", [out, id, format, callback, instance, flags]) => {
                let (id, callback, instance, flags) = (word(*id).unwrap_or(0), word(*callback).unwrap_or(0), word(*instance).unwrap_or(0), word(*flags).unwrap_or(0));
                if id != 0 && id != u32::MAX {
                    return Ok(mm::MMSYSERR_BADDEVICEID);
                }
                let f = read_bytes(vm, *format, 16).map_err(|_| anyhow::anyhow!("WAVEFORMATEX"))?;
                let g = |i: usize| u16::from_le_bytes([f[i], f[i + 1]]);
                let rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
                if !mm::valid_wave_format(g(0), g(2), rate, g(14), g(12)) {
                    return Ok(mm::WAVERR_BADFORMAT);
                }
                if flags & 1 != 0 {
                    return Ok(0); // WAVE_FORMAT_QUERY
                }

                let h = m(vm)?.handle();
                let channel = 0x3e00 + (h & 0xff);
                let format: [u8; 16] = f[..16].try_into().unwrap();
                m(vm)?.waves.insert(h, mm::WaveOut { handle: h, format, callback, instance, flags, queue: Default::default(),
                    playing: None, played_bytes: 0, paused: false, volume: 0xffff_ffff, channel });
                if put32(vm, *out, h).is_err() {
                    return Ok(mm::MMSYSERR_INVALPARAM);
                }
                notify_wave(vm, flags, callback, instance, h, 0x3bb, 0)?;
                0
            }
            ("waveOutPrepareHeader" | "waveOutUnprepareHeader", [h, hdr, size]) => {
                let h = word(*h).unwrap_or(0);
                if !m(vm)?.waves.contains_key(&h) {
                    return Ok(mm::MMSYSERR_INVALHANDLE);
                }
                if word(*size).unwrap_or(0) < 32 {
                    return Ok(mm::MMSYSERR_INVALPARAM);
                }
                let b = read_bytes(vm, *hdr, 32).map_err(|_| anyhow::anyhow!("WAVEHDR"))?;
                let mut flags = u32::from_le_bytes(b[16..20].try_into().unwrap());
                if name == "waveOutPrepareHeader" {
                    flags = (flags | 2) & !1;
                } else {
                    if flags & 0x10 != 0 {
                        return Ok(mm::WAVERR_STILLPLAYING);
                    }
                    flags &= !2;
                }
                let _ = super::memory::store_at(vm, *hdr, 16, &flags.to_le_bytes());
                0
            }
            ("waveOutWrite", [h, hdr, _size]) => {
                let h = word(*h).unwrap_or(0);
                if !m(vm)?.waves.contains_key(&h) {
                    return Ok(mm::MMSYSERR_INVALHANDLE);
                }
                let Some(address) = super::dword(*hdr) else {
                    bail!("waveOutWrite needs a WAVEHDR in guest memory");
                };
                let b = read_bytes(vm, *hdr, 32).map_err(|_| anyhow::anyhow!("WAVEHDR"))?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                if w(4) & 2 == 0 {
                    return Ok(mm::WAVERR_UNPREPARED);
                }
                let flags = (w(4) | 0x10) & !1;
                let _ = super::memory::store_at(vm, *hdr, 16, &flags.to_le_bytes());
                let loops = if w(4) & 4 != 0 { w(5).max(1) } else { 1 };
                m(vm)?.waves.get_mut(&h).unwrap().queue.push_back(mm::WaveHeader { address, data: w(0), length: w(1), loops });
                poll_waves(vm)?;
                0
            }
            ("waveOutPause" | "waveOutRestart" | "waveOutReset" | "waveOutClose", [h]) => {
                let h = word(*h).unwrap_or(0);
                let Some(w) = m(vm)?.waves.get(&h) else { return Ok(mm::MMSYSERR_INVALHANDLE) };
                let (channel, busy) = (w.channel, w.playing.is_some() || !w.queue.is_empty());
                match name {
                    "waveOutPause" => {
                        m(vm)?.waves.get_mut(&h).unwrap().paused = true;
                        request(vm, AudioRequest::Pause { channel, paused: true, fade_ms: 0. })?;
                    }
                    "waveOutRestart" => {
                        m(vm)?.waves.get_mut(&h).unwrap().paused = false;
                        request(vm, AudioRequest::Pause { channel, paused: false, fade_ms: 0. })?;
                    }
                    "waveOutReset" => {
                        request(vm, AudioRequest::Stop { channel, fade_ms: 0. })?;
                        let w = m(vm)?.waves.get_mut(&h).unwrap();
                        let mut all: Vec<mm::WaveHeader> = w.queue.drain(..).collect();
                        all.extend(w.playing.take());
                        w.played_bytes = 0;
                        let (flags, cb, inst) = (w.flags, w.callback, w.instance);
                        for hd in all {
                            let mut f = [0u8; 4];
                            if state(vm)?.win32_memory.read(hd.address + 16, &mut f).is_ok() {
                                let v = (u32::from_le_bytes(f) | 1) & !0x10;
                                let _ = state(vm)?.win32_memory.write(hd.address + 16, &v.to_le_bytes());
                            }
                            notify_wave(vm, flags, cb, inst, h, 0x3bd, hd.address)?;
                        }
                    }
                    _ => {
                        if busy {
                            return Ok(mm::WAVERR_STILLPLAYING);
                        }
                        let w = m(vm)?.waves.remove(&h).unwrap();
                        notify_wave(vm, w.flags, w.callback, w.instance, h, 0x3bc, 0)?;
                    }
                }
                0
            }
            ("waveOutGetPosition", [h, mmt, size]) => {
                let h = word(*h).unwrap_or(0);
                let Some(w) = m(vm)?.waves.get(&h) else { return Ok(mm::MMSYSERR_INVALHANDLE) };
                if word(*size).unwrap_or(0) < 12 {
                    return Ok(mm::MMSYSERR_INVALPARAM);
                }
                let (channel, played, fmt) = (w.channel, w.played_bytes, w.format);
                let align = u64::from(u16::from_le_bytes([fmt[12], fmt[13]])).max(1);
                let rate = u64::from(u32::from_le_bytes(fmt[4..8].try_into().unwrap())).max(1);
                let current = info(vm, channel)?.filter(|_| m(vm).is_ok_and(|x| x.waves[&h].playing.is_some())).map_or(0, |i| i.position_frames);
                let bytes = played + current * align;
                let wanted = u32::from_le_bytes(read_fixed(vm, *mmt).unwrap_or([4, 0, 0, 0]));
                let (kind, value) = match wanted {
                    1 => (1u32, (bytes / align * 1000 / rate) as u32),
                    2 => (2, (bytes / align) as u32),
                    _ => (4, bytes as u32),
                };
                let mut out = [0u8; 12];
                out[..4].copy_from_slice(&kind.to_le_bytes());
                out[4..8].copy_from_slice(&value.to_le_bytes());
                if store(vm, *mmt, &out) { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("waveOutGetVolume", [h, out]) => {
                let h = word(*h).unwrap_or(0);
                let mm_ = m(vm)?;
                let v = mm_.waves.get(&h).map_or(mm_.master[0] | mm_.master[1] << 16, |w| w.volume);
                if put32(vm, *out, v).is_ok() { 0 } else { mm::MMSYSERR_INVALPARAM }
            }
            ("waveOutSetVolume", [h, v]) => {
                let (h, v) = (word(*h).unwrap_or(0), word(*v).unwrap_or(0));
                match m(vm)?.waves.get_mut(&h) {
                    Some(w) => {
                        w.volume = v;
                        let channel = w.channel;
                        request(vm, AudioRequest::SetGain { channel, gain: (v & 0xffff) as f32 / 65535., fade_ms: 0. })?;
                    }
                    None => m(vm)?.master = [v & 0xffff, v >> 16],
                }
                0
            }
            _ => mm::MMSYSERR_NOTSUPPORTED,
        })
    };
    let n = run(vm)?;
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}
