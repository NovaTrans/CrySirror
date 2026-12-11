// SPDX-License-Identifier: MPL-2.0
//! Publish Unity AudioSources through the client's mixer. Archive/codec
//! preparation runs on workers; scene destruction cancels unpublished voices.
use super::{Engine, Voice, props};
use anyhow::{Context, Result, ensure};
use crysirror_audio::fsb5;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage, EncodedAudio,
        HostServices, PcmAudio,
    },
    state::ClientId,
};
use crysirror_tasks::{Cancellation, Task, TaskPool};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(super) enum Source {
    Encoded(EncodedAudio),
    Bank(Arc<dyn AssetReader>),
    Pcm(i32, i32, Arc<Vec<f32>>),
}
enum Prepared {
    Encoded(EncodedAudio),
    Pcm(PcmAudio),
}
enum Stage {
    AwaitClip(i32),
    Queued(Source),
    Converting(Task<Prepared>),
    Publishing(u64),
    Live,
}
struct Channel {
    id: u32,
    owner: i32,
    revision: u64,
    one_shot: bool,
    level: f32,
    stage: Stage,
    controls: Option<Controls>,
}
#[derive(Default)]
pub(crate) struct Output {
    next: u32,
    channels: Vec<Channel>,
    primary: HashMap<i32, u64>,
}

fn source(e: &Engine, clip: i32) -> Result<Source> {
    if let Some(pcm) = e.audio()?.runtime_clips.get(&clip) {
        return Ok(Source::Pcm(pcm.channels, pcm.rate, pcm.samples.clone()));
    }
    if let Some(src) = e
        .audio()?
        .imported
        .get(&clip)
        .and_then(super::loading::State::source)
    {
        return Ok(src);
    }
    bank_source(e, clip)
}
fn bank_source(e: &Engine, clip: i32) -> Result<Source> {
    let (f, index) = props::component_fields(e, clip)?;
    let res = f.fields("m_Resource").context("AudioClip.m_Resource")?;
    let path = res.string("m_Source").context("AudioClip.m_Source")?;
    let offset = u64::try_from(res.int("m_Offset").context("AudioClip resource offset")?)?;
    let size = u64::try_from(res.int("m_Size").context("AudioClip resource size")?)?;
    let files = e.files()?;
    let file = files
        .files
        .get(index.context("AudioClip serialized file")?)
        .context("AudioClip file")?;
    let key = crate::native::assets::key(path);
    let reader = match file
        .streams
        .get(&key)
        .or_else(|| file.streams.get(key.rsplit('/').next()?))
    {
        Some(r) => r.clone(),
        None if file.bundle.is_none() => e.storage.open_asset(&VfsPath::new(
            Mount::Asset,
            &format!("{}/{}", e.data_dir, path),
        )?)?,
        None => anyhow::bail!("AudioClip resource {path} absent from {}", file.name),
    };
    Ok(Source::Bank(crysirror_resource::subrange(
        reader, offset, size,
    )?))
}
fn convert(
    src: Source,
    storage: &dyn ClientStorage,
    setups: &Mutex<HashMap<u32, Vec<u8>>>,
    cancel: &Cancellation,
) -> Result<Prepared> {
    match src {
        Source::Encoded(encoded) => Ok(Prepared::Encoded(encoded)),
        Source::Pcm(ch, rate, pcm) => {
            ensure!(
                matches!(ch, 1 | 2),
                "multichannel runtime AudioClip output ({ch} channels)"
            );
            let mut frames = Vec::new();
            frames.try_reserve_exact(pcm.len() / ch as usize)?;
            for block in pcm.chunks(65536 * ch as usize) {
                cancel.check()?;
                frames.extend(
                    block
                        .chunks_exact(ch as usize)
                        .map(|p| [p[0], p[ch as usize - 1]]),
                );
            }
            Ok(Prepared::Pcm(PcmAudio::new(rate as u32, frames)?))
        }
        Source::Bank(r) => {
            let data = crysirror_resource::io::read_all_checked(&*r, 64 << 20, &|| cancel.check())?;
            let bank = fsb5::Bank::parse(&data)?;
            let mut setup = None;
            if let Some(crc) = bank.samples.first().and_then(|s| s.vorbis_crc) {
                setup = setups
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Vorbis setup lock"))?
                    .get(&crc)
                    .cloned();
                if setup.is_none() {
                    let dll =
                        storage.open_asset(&VfsPath::new(Mount::Asset, "UnityPlayer.dll")?)?;
                    let bytes =
                        crysirror_resource::io::read_all_checked(&*dll, 256 << 20, &|| {
                            cancel.check()
                        })?;
                    let header = fsb5::find_vorbis_setup(&bytes, crc)
                        .with_context(|| format!("missing UnityPlayer Vorbis setup {crc:08x}"))?;
                    setups
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Vorbis setup lock"))?
                        .insert(crc, header.clone());
                    setup = Some(header);
                }
            }
            cancel.check()?;
            let bytes = fsb5::to_stream(&data, &|_| setup.clone())?;
            Ok(Prepared::Encoded(EncodedAudio {
                bytes: bytes.into(),
                frame_limit: None,
            }))
        }
    }
}

/// GetData and SetData expose interleaved source PCM for imported
/// DecompressOnLoad clips. Keep the source channel count through readback.
pub(super) fn load_imported(
    e: &Engine,
    id: i32,
    permit: crysirror_tasks::TaskPermit,
) -> Result<Task<super::loading::Data>> {
    let (fields, _) = props::component_fields(e, id)?;
    let channels = fields
        .int("m_Channels")
        .context("AudioClip channel count")?;
    let mode = fields.int("m_LoadType").context("AudioClip load type")?;
    let rate = fields.int("m_Frequency").context("AudioClip sample rate")?;
    let src = bank_source(e, id)?;
    let storage = e.storage.clone();
    let setups = e.audio()?.vorbis_setups.clone();
    permit.spawn(move |cancel| {
        cancel.check()?;
        if mode == 2 {
            return Ok(super::loading::Data::Source(src));
        }
        ensure!(mode == 0 || mode == 1, "unknown AudioClip load type {mode}");
        let Prepared::Encoded(encoded) = convert(src, &*storage, &setups, &cancel)? else {
            anyhow::bail!("imported AudioClip has no encoded source");
        };
        if mode == 1 {
            return Ok(super::loading::Data::Source(Source::Encoded(encoded)));
        }
        ensure!(
            (1..=2).contains(&channels),
            "readback of {channels}-channel AudioClip requires unprojected decoder output"
        );
        let mut decoder = crysirror_audio::decoder::open_memory(encoded.bytes, None)?;
        ensure!(
            i64::from(decoder.sample_rate()) == rate,
            "AudioClip encoded sample rate differs"
        );
        if let Some(actual) = decoder.channel_count() {
            ensure!(
                i64::from(actual) == channels,
                "AudioClip encoded channel count differs"
            );
        }
        let channels = channels as usize;
        let mut samples = Vec::new();
        let mut block = [[0.; 2]; 4096];
        let mut count = 0usize;
        loop {
            cancel.check()?;
            let n = decoder.read(&mut block)?;
            if n == 0 {
                break;
            }
            count = count.checked_add(n).context("AudioClip frame overflow")?;
            ensure!(
                count <= crysirror_core::service::MAX_PCM_FRAMES,
                "AudioClip readback exceeds PCM capacity"
            );
            samples.try_reserve(n * channels)?;
            for frame in &block[..n] {
                samples.extend_from_slice(&frame[..channels]);
            }
        }
        ensure!(count != 0, "empty AudioClip");
        Ok(super::loading::Data::Pcm(super::clip::Resident {
            frames: i32::try_from(count)?,
            channels: channels as i32,
            rate: i32::try_from(rate)?,
            samples: Arc::new(samples),
        }))
    })
}

#[derive(Clone, Copy, PartialEq)]
struct Controls {
    gain: f32,
    pan: f32,
    rate: f32,
    paused: bool,
    looping: bool,
}
impl Controls {
    fn read(e: &Engine, id: i32, level: f32, shot: bool, v: &Voice) -> Result<Self> {
        let (f, _) = props::component_fields(e, id)?;
        let n = |key: &str, d: f32| f.float(key).map_or(d, |v| v as f32);
        let a = e.audio()?;
        let gain = if f.bool("Mute") == Some(true) {
            0.
        } else {
            n("m_Volume", 1.)
                * level
                * if f.bool("crysirror.ignoreListenerVolume") == Some(true) {
                    1.
                } else {
                    a.listener_volume
                }
        };
        let rate = n("m_Pitch", 1.);
        ensure!(
            rate >= 0.,
            "reverse AudioSource playback requires reverse sample transport"
        );
        drop(a);
        let mut gain = gain;
        let mut pan = (0.5 + 0.5 * n("Pan2D", 0.)).clamp(0., 1.);
        let blend = spatial_blend(&f);
        if blend > 0.
            && let Some((attenuation, pan3)) = spatial(e, id, &f)?
        {
            gain *= 1. + (attenuation - 1.) * blend;
            pan += ((0.5 + 0.5 * pan3) - pan) * blend;
        }
        let a = e.audio()?;
        Ok(Self {
            gain: gain.clamp(0., 16.),
            pan: pan.clamp(0., 1.),
            rate: if rate == 0. { 1. } else { rate },
            paused: rate == 0.
                || v.paused_at.is_some()
                || (a.listener_paused && f.bool("crysirror.ignoreListenerPause") != Some(true)),
            looping: !shot && f.bool("Loop") == Some(true),
        })
    }
}
/// The 2D/3D blend: an explicit `spatialBlend`, else the spatial-blend
/// curve's value at distance 0.
fn spatial_blend(f: &crate::managed::Fields) -> f32 {
    if let Some(v) = f.float("crysirror.spatialBlend") {
        return (v as f32).clamp(0., 1.);
    }
    f.fields("panLevelCustomCurve").and_then(|c| crate::particles::curve(c, 0.)).unwrap_or(0.).clamp(0., 1.)
}

/// Distance attenuation and listener-relative pan (-1 left .. 1 right) of
/// source `id` for the enabled AudioListener: logarithmic (min/d),
/// linear or custom rolloff (curve over distance / max distance) between
/// min and max distance; spread narrows the pan. Doppler is not applied.
fn spatial(e: &Engine, id: i32, f: &crate::managed::Fields) -> Result<Option<(f32, f32)>> {
    use crate::native::world::Kind;
    let w = e.world()?;
    let listener = w.order.iter().copied().find(|&c| {
        w.objects.get(&c).is_some_and(|o| o.class == 81 && matches!(&o.kind, Kind::Component(rc) if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) && w.active_in_hierarchy(rc.go)))
    });
    let Some(listener) = listener else { return Ok(None) };
    let lm = w.world_matrix(w.transform_of(w.owner(listener)?)?)?;
    let sm = w.world_matrix(w.transform_of(w.owner(id)?)?)?;
    drop(w);
    let delta = sm.w_axis.truncate() - lm.w_axis.truncate();
    let d = delta.length();
    let n = |key: &str, def: f32| f.float(key).map_or(def, |v| v as f32);
    let (min, max) = (n("MinDistance", 1.).max(1e-4), n("MaxDistance", 500.).max(1e-4));
    let attenuation = match f.int("rolloffMode").unwrap_or(0) {
        1 => 1. - ((d - min) / (max - min).max(1e-4)).clamp(0., 1.),
        2 => f.fields("rolloffCustomCurve").and_then(|c| crate::particles::curve(c, (d / max).clamp(0., 1.))).unwrap_or(1.),
        _ => min / d.clamp(min, max),
    };
    let (_, rot, _) = lm.to_scale_rotation_translation();
    let local = rot.inverse() * delta;
    // Spread in degrees: a script override, else the curve (fraction of 360).
    let spread = f.float("crysirror.spread").map(|v| v as f32).unwrap_or_else(|| f.fields("spreadCustomCurve").and_then(|c| crate::particles::curve(c, (d / max).clamp(0., 1.))).unwrap_or(0.) * 360.);
    let pan = if d > 1e-5 { (local.x / d) * (1. - spread.clamp(0., 360.).min(180.) / 180.) } else { 0. };
    Ok(Some((attenuation.clamp(0., 1.), pan.clamp(-1., 1.))))
}

impl Output {
    fn start(
        &mut self,
        e: &Engine,
        owner: i32,
        clip: i32,
        revision: u64,
        level: f32,
        one_shot: bool,
    ) -> Result<()> {
        if super::loading::state(e, clip)? == 0 {
            super::loading::request(e, clip, false)?;
        }
        let stage = match super::loading::state(e, clip)? {
            2 => Stage::Queued(source(e, clip)?),
            1 => Stage::AwaitClip(clip),
            _ => anyhow::bail!("AudioClip {clip} failed to load"),
        };
        self.next = self
            .next
            .checked_add(1)
            .context("Unity audio channel space exhausted")?;
        self.channels.push(Channel {
            id: self.next,
            owner,
            revision,
            one_shot,
            level,
            stage,
            controls: None,
        });
        Ok(())
    }

    pub(crate) fn sync(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let now = e.clock()?.realtime;
        let voices: BTreeMap<i32, (Voice, Vec<(i32, f64, f32)>)> = e
            .audio()?
            .voices
            .iter_mut()
            .map(|(&id, v)| {
                if v.scheduled_end.is_some_and(|end| now >= end) {
                    v.playing = false;
                    v.cursor = 0.;
                    v.scheduled_end = None;
                }
                let shots = std::mem::take(&mut v.one_shots);
                (id, (v.clone(), shots))
            })
            .collect();
        self.primary.retain(|id, _| voices.contains_key(id));
        for (&owner, (v, shots)) in &voices {
            if v.playing
                && v.started <= now
                && let Some(clip) = v.clip
                && self.primary.get(&owner) != Some(&v.revision)
            {
                self.start(e, owner, clip, v.revision, 1., false)?;
                self.primary.insert(owner, v.revision);
            }
            for &(clip, _, level) in shots {
                self.start(e, owner, clip, v.stop_shots, level, true)?;
            }
        }
        let mut i = 0;
        while i < self.channels.len() {
            let c = &mut self.channels[i];
            let current = voices.get(&c.owner).map(|x| &x.0).filter(|v| {
                if c.one_shot {
                    c.revision == v.stop_shots
                } else {
                    v.playing && v.revision == c.revision
                }
            });
            let Some(v) = current else {
                if let Stage::Publishing(ticket) = c.stage {
                    host.release_audio(client, ticket)?;
                }
                if matches!(c.stage, Stage::Live | Stage::Publishing(_)) {
                    host.submit_audio(
                        client,
                        AudioRequest::Stop {
                            channel: c.id,
                            fade_ms: 0.,
                        },
                    )?;
                }
                self.channels.swap_remove(i);
                continue;
            };
            let settings = Controls::read(e, c.owner, c.level, c.one_shot, v)?;
            match &mut c.stage {
                Stage::AwaitClip(id) => match super::loading::state(e, *id)? {
                    1 => {}
                    2 => c.stage = Stage::Queued(source(e, *id)?),
                    0 => {
                        // An explicit unload occurred before this voice reached the mixer.
                        if c.one_shot && let Some(v) = e.audio()?.voices.get_mut(&c.owner) {
                            v.outstanding_shots = v.outstanding_shots.saturating_sub(1);
                        }
                        self.channels.swap_remove(i);
                        continue;
                    }
                    _ => anyhow::bail!("AudioClip {id} failed to load"),
                },
                Stage::Queued(source) => match pool.reserve() {
                    Ok(permit) => {
                        let src = source.clone();
                        let storage = e.storage.clone();
                        let setups = e.audio()?.vorbis_setups.clone();
                        c.stage = Stage::Converting(
                            permit
                                .spawn(move |cancel| convert(src, &*storage, &setups, &cancel))?,
                        );
                    }
                    Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => {}
                    Err(e) => return Err(e),
                },
                Stage::Converting(job) => {
                    if let Some(source) = job.poll_owner()? {
                        let parameters = AudioParameters {
                            start_ms: if c.one_shot {
                                0
                            } else {
                                (v.cursor * 1000.).round() as u64
                            },
                            gain: settings.gain,
                            rate: settings.rate,
                            pan: settings.pan,
                            paused: settings.paused,
                            looping: settings.looping,
                            ..Default::default()
                        };
                        c.stage = match source {
                            Prepared::Encoded(source) => Stage::Publishing(host.begin_audio(
                                client,
                                AudioRequest::Play {
                                    channel: c.id,
                                    source,
                                    intro: None,
                                    parameters,
                                },
                            )?),
                            Prepared::Pcm(source) => {
                                host.submit_audio(
                                    client,
                                    AudioRequest::PlayPcm {
                                        channel: c.id,
                                        source,
                                        parameters,
                                    },
                                )?;
                                Stage::Live
                            }
                        };
                        c.controls = Some(settings);
                    }
                }
                Stage::Publishing(ticket) => {
                    let status = host.audio_preparation(client, *ticket)?;
                    if status.phase != AudioPreparePhase::Pending {
                        host.release_audio(client, *ticket)?;
                        ensure!(
                            status.phase == AudioPreparePhase::Ready,
                            "Unity AudioSource {}: {}",
                            c.owner,
                            status.error.as_deref().unwrap_or("preparation failed")
                        );
                        c.stage = Stage::Live;
                    }
                }
                Stage::Live => {
                    let old = c.controls.context("Unity audio controls")?;
                    if old.paused != settings.paused {
                        host.submit_audio(
                            client,
                            AudioRequest::Pause {
                                channel: c.id,
                                paused: settings.paused,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    if old.gain != settings.gain {
                        host.submit_audio(
                            client,
                            AudioRequest::SetGain {
                                channel: c.id,
                                gain: settings.gain,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    if old.rate != settings.rate {
                        host.submit_audio(
                            client,
                            AudioRequest::SetRate {
                                channel: c.id,
                                rate: settings.rate,
                            },
                        )?;
                    }
                    if old.looping != settings.looping {
                        host.submit_audio(
                            client,
                            AudioRequest::SetLooped {
                                channel: c.id,
                                looping: settings.looping,
                                loop_start: None,
                            },
                        )?;
                    }
                    if old.pan != settings.pan {
                        host.submit_audio(
                            client,
                            AudioRequest::SetPan {
                                channel: c.id,
                                pan: settings.pan,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    c.controls = Some(settings);
                    if !settings.paused && !host.audio_playing(client, c.id)? {
                        if c.one_shot
                            && let Some(v) = e.audio()?.voices.get_mut(&c.owner)
                            && c.revision == v.stop_shots
                        {
                            v.outstanding_shots = v
                                .outstanding_shots
                                .checked_sub(1)
                                .context("AudioSource retired an untracked one-shot")?;
                        }
                        self.channels.swap_remove(i);
                        continue;
                    }
                }
            }
            i += 1;
        }
        Ok(())
    }
}

/// A decoder kept per clip for sample taps (GetOutputData/GetSpectrumData
/// of clips without readable PCM). Reads seek only when the window moves
/// backwards or jumps ahead.
struct Tap {
    decoder: Box<dyn crysirror_audio::decoder::AudioSource>,
    next: u64,
}

fn taps() -> Result<std::sync::MutexGuard<'static, HashMap<i32, Tap>>> {
    static TAPS: std::sync::OnceLock<Mutex<HashMap<i32, Tap>>> = std::sync::OnceLock::new();
    TAPS.get_or_init(Default::default).lock().map_err(|_| anyhow::anyhow!("audio tap lock"))
}

/// `n` stereo frames of a clip ending at `seconds`, and the clip rate.
pub(crate) fn tap_window(e: &Engine, clip: i32, seconds: f64, n: usize) -> Result<(u32, Vec<[f32; 2]>)> {
    let mut map = taps()?;
    if !map.contains_key(&clip) {
        static SETUPS: std::sync::OnceLock<Mutex<HashMap<u32, Vec<u8>>>> = std::sync::OnceLock::new();
        let src = source(e, clip)?;
        let decoder: Box<dyn crysirror_audio::decoder::AudioSource> = match convert(src, &*e.storage, SETUPS.get_or_init(Default::default), &Default::default())? {
            Prepared::Encoded(stream) => crysirror_audio::decoder::open_memory(stream.bytes, None)?,
            Prepared::Pcm(pcm) => crysirror_audio::decoder::open_pcm(pcm),
        };
        if map.len() >= 8 {
            map.clear();
        }
        map.insert(clip, Tap { decoder, next: 0 });
    }
    let tap = map.get_mut(&clip).context("audio tap")?;
    let rate = tap.decoder.sample_rate();
    let end = (seconds.max(0.0) * f64::from(rate)) as u64;
    let start = end.saturating_sub(n as u64);
    if start < tap.next || start > tap.next + u64::from(rate) {
        tap.decoder.seek(start.min(tap.decoder.frame_count().unwrap_or(u64::MAX)))?;
        tap.next = start;
    }
    let mut skip = vec![[0.0f32; 2]; 4096];
    while tap.next < start {
        let want = ((start - tap.next) as usize).min(skip.len());
        let got = tap.decoder.read(&mut skip[..want])?;
        if got == 0 {
            break;
        }
        tap.next += got as u64;
    }
    let mut out = vec![[0.0f32; 2]; n];
    let lead = n - (end - start) as usize;
    let mut done = lead;
    while done < n {
        let got = tap.decoder.read(&mut out[done..])?;
        if got == 0 {
            break;
        }
        done += got;
    }
    tap.next += (done - lead) as u64;
    Ok((rate, out))
}

#[cfg(test)]
pub(crate) fn decoded_clip_sample(e: &Engine, clip: i32) -> Result<(u32, usize, f32)> {
    let src = bank_source(e, clip)?;
    let Prepared::Encoded(stream) =
        convert(src, &*e.storage, &Default::default(), &Default::default())?
    else {
        anyhow::bail!("expected encoded audio");
    };
    let mut decoder = crysirror_audio::decoder::open_memory(stream.bytes, None)?;
    let mut buffer = [[0.; 2]; 2048];
    let mut count = 0;
    let mut peak = 0f32;
    while count < 96000 {
        let n = decoder.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        peak = buffer[..n]
            .iter()
            .flatten()
            .fold(peak, |a, b| a.max(b.abs()));
        count += n;
    }
    Ok((decoder.sample_rate(), count, peak))
}
