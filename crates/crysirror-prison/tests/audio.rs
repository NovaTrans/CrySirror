// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! WAV playback over the shared channel model, through a recording host.
//! Game audio never enters the repository: every fixture is synthesised here,
//! and the installed files are read (read-only) only when `PRISON_GAME_DIR` is
//! set.

use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AudioPlaybackInfo, ClientStorage, FileSystem, HostServices},
    state::{AudioVoice, ClientId, Command, Limits, ObjectId, SceneState},
};
use crysirror_prison::audio::{self, Group, INSTALLED_WAVS, Play, SITES, TRIGGER_SITE_COUNT};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

const CLIENT: ClientId = ClientId(7);
const RATE: u32 = 22_050;
const FRAMES: usize = 800;

/// 16-bit mono PCM RIFF/WAVE: the installed set is RIFF PCM (domain design,
/// audio row), synthesised here so no game byte is stored.
fn wav(rate: u32, frames: usize) -> Vec<u8> {
    let size = frames as u32 * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    for frame in 0..frames {
        bytes.extend((((frame as i32 * 97) % 3000) as i16).to_le_bytes());
    }
    bytes
}

/// Read-only asset namespace; a write anywhere fails the test.
struct Assets(BTreeMap<String, Vec<u8>>);

impl ClientStorage for Assets {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Asset);
        self.0.get(path.relative()).cloned().ok_or(Error::NotFound)
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Host double over the real shared scene model: every submitted command is
/// applied by `SceneState`, so the assertions read the same voice map the
/// runtime would hold. Direct owner file I/O is refused.
struct Host {
    scene: SceneState,
    assets: BTreeMap<String, Vec<u8>>,
}

impl Host {
    fn new(assets: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            scene: SceneState::default(),
            assets,
        }
    }

    fn voice(&self, group: Group) -> Option<&AudioVoice> {
        self.scene.voices().get(&ObjectId {
            client: CLIENT,
            local: group.channel(),
        })
    }
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("audio test owner read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("audio test owner write"))
    }
}

impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.scene.apply_batch(client, commands, Limits::default())
    }
    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(Arc::new(Assets(self.assets.clone())))
    }
    fn audio_playing(&self, client: ClientId, channel: u32) -> crysirror_core::Result<bool> {
        Ok(self.scene.voices().contains_key(&ObjectId {
            client,
            local: channel,
        }))
    }
    fn audio_info(
        &self,
        client: ClientId,
        channel: u32,
    ) -> crysirror_core::Result<Option<AudioPlaybackInfo>> {
        Ok(self
            .scene
            .voices()
            .get(&ObjectId {
                client,
                local: channel,
            })
            .map(playback))
    }
}

/// Transport report for a voice this host accepted; the port only reads it back.
fn playback(voice: &AudioVoice) -> AudioPlaybackInfo {
    AudioPlaybackInfo {
        source_peak: 0.0,
        source_taps: [0.0; 4],
        balance: Default::default(),
        source_playing: true,
        first_pass_complete: false,
        paused: false,
        retain_on_finish: false,
        transport_active: true,
        looping: voice.looping,
        loop_passes: None,
        swap_channels: false,
        age_frames: 0,
        transport_frames: 0,
        stopping: false,
        pausing: false,
        position_frames: 0,
        source_rate: RATE,
        source_frames: Some(FRAMES as u64),
        output_rate: RATE,
        fade_out_frames: 0,
        resume_delay_frames: 0,
        gain: f32::from(voice.gain_milli) / 1000.0,
        gain_target: f32::from(voice.gain_milli) / 1000.0,
        gain_fade_frames: 0,
        gain_stop_after_fade: false,
    }
}

/// One file per group at the `%d` the tests request.
fn sample_host() -> Host {
    Host::new(BTreeMap::from([
        ("sound/bgm/12.wav".to_owned(), wav(RATE, FRAMES)),
        ("sound/se/3.wav".to_owned(), wav(RATE, FRAMES)),
        ("sound/voice/1001.wav".to_owned(), wav(RATE, FRAMES)),
    ]))
}

fn request(group: Group, index: u32) -> Play {
    Play {
        site: 0x1240,
        group,
        index,
        looping: group == Group::Bgm,
        gain_milli: 640,
    }
}

#[test]
fn test_wav_plays_through_shared_channel() {
    let mut host = sample_host();
    // The three native `printf` groups reach three distinct shared channels.
    assert_eq!(
        [
            Group::Bgm.channel(),
            Group::Se.channel(),
            Group::Voice.channel()
        ],
        [0, 1, 2]
    );
    for (group, index) in [(Group::Bgm, 12), (Group::Se, 3), (Group::Voice, 1001)] {
        let clip = audio::play(&mut host, CLIENT, &request(group, index)).unwrap();
        // The shared decoder read every frame of the file named by the form.
        assert_eq!(clip.sample_rate, RATE);
        assert_eq!(clip.channels, Some(1));
        assert_eq!(clip.frames, FRAMES as u64);
        assert_eq!(clip.duration_ms(), 36);
    }
    assert_eq!(host.scene.voices().len(), 3);
    for (group, index) in [(Group::Bgm, 12), (Group::Se, 3), (Group::Voice, 1001)] {
        let voice = host.voice(group).unwrap();
        assert_eq!(
            voice.asset.relative(),
            format!("sound/{}/{index}.wav", group.dir())
        );
        assert_eq!(voice.looping, group == Group::Bgm);
        assert_eq!(voice.gain_milli, 640);
        let state = audio::state(&host, CLIENT, group).unwrap();
        assert!(state.playing, "{group:?}");
        let info = state.info.unwrap();
        assert!(info.source_playing);
        assert_eq!(info.looping, group == Group::Bgm);
        assert_eq!(info.source_rate, RATE);
    }
}

#[test]
fn test_group_transport_stops_and_regains_without_restart() {
    let mut host = sample_host();
    audio::play(&mut host, CLIENT, &request(Group::Se, 3)).unwrap();
    audio::set_gain(&mut host, CLIENT, Group::Se, 250).unwrap();
    // The shared model keeps one voice and only its gain moved.
    assert_eq!(host.scene.voices().len(), 1);
    assert_eq!(host.voice(Group::Se).unwrap().gain_milli, 250);
    assert_eq!(
        host.voice(Group::Se).unwrap().asset.relative(),
        "sound/se/3.wav"
    );
    audio::stop(&mut host, CLIENT, Group::Se).unwrap();
    let state = audio::state(&host, CLIENT, Group::Se).unwrap();
    assert!(!state.playing);
    assert!(state.info.is_none());
    // The other groups were never touched.
    assert!(!audio::state(&host, CLIENT, Group::Bgm).unwrap().playing);
}

#[test]
fn test_corrupt_wav_fails_visibly() {
    let mut host = Host::new(BTreeMap::from([
        ("sound/se/9.wav".to_owned(), b"RIFFxxxxWAVEfmt ".to_vec()),
        ("sound/se/10.wav".to_owned(), b"not a riff file".to_vec()),
    ]));
    let cases = [(9u32, "decode RIFF/WAVE"), (10, "not a RIFF/WAVE")];
    for (index, expected) in cases {
        let mut request = request(Group::Se, index);
        request.site = 0x1d9e;
        let error = audio::play(&mut host, CLIENT, &request).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains(expected), "{index}: {text}");
        // The failure names the trigger site and the file it could not decode.
        assert!(text.contains("0x001d9e"), "{index}: {text}");
        assert!(
            text.contains(&format!("sound/se/{index}.wav")),
            "{index}: {text}"
        );
    }
    // A failed decode leaves no reserved channel behind.
    assert!(host.scene.voices().is_empty());

    // The gate itself names the exact byte count of a non-RIFF payload.
    let error = audio::open_wav(b"RIFF").unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("4 bytes"), "{text}");
    assert!(text.contains("RIFF/WAVE"), "{text}");

    // A data chunk shorter than its header claims is truncated, not playable.
    let mut short = wav(RATE, FRAMES);
    short.truncate(short.len() - 400);
    let error = audio::open_wav(&short).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("decoded 600 of 800"), "{text}");
}

#[test]
fn test_audio_trigger_is_repeatable() {
    let mut first = sample_host();
    let mut second = sample_host();
    let request = Play {
        site: 0x28259,
        group: Group::Se,
        index: 3,
        looping: false,
        gain_milli: 1000,
    };
    let once = audio::play(&mut first, CLIENT, &request).unwrap();
    let twice = audio::play(&mut first, CLIENT, &request).unwrap();
    // Re-decoding the same bytes reports the same clip and submits the same
    // voice; nothing accumulates per trigger.
    assert_eq!(once, twice);
    assert_eq!(first.scene.voices().len(), 1);
    // A second host reaches the identical state from the same input.
    assert_eq!(audio::play(&mut second, CLIENT, &request).unwrap(), once);
    assert_eq!(first.scene.voices(), second.scene.voices());

    // The probe counts 186 inline loader sites and names four of them.
    assert_eq!(TRIGGER_SITE_COUNT, 186);
    assert_eq!(SITES.len(), 4);
    assert!(SITES.contains(&0x1240) && SITES.contains(&0x1d9e));
    assert!(SITES.contains(&0x26f17) && SITES.contains(&0x28259));

    // An unregistered site fails by name instead of playing nothing.
    let unknown = Play {
        site: 0x99_9999,
        ..request
    };
    let error = audio::play(&mut first, CLIENT, &unknown).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("0x999999"), "{text}");
    assert!(text.contains("186"), "{text}");
    assert_eq!(first.scene.voices().len(), 1);
}

#[test]
#[ignore = "reads the installed game directory named by PRISON_GAME_DIR"]
fn test_open_wav_decodes_installed_files() {
    let dir = std::env::var_os("PRISON_GAME_DIR").expect("PRISON_GAME_DIR");
    let root = Path::new(&dir).join("sound");
    let mut files = 0usize;
    let mut frames = 0u64;
    let mut rates = BTreeSet::new();
    for group in Group::ALL {
        let dir = root.join(group.dir());
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display()));
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            let Some(stem) = name.strip_suffix(".wav") else {
                continue;
            };
            let index: u32 = stem.parse().unwrap_or_else(|_| panic!("{name}"));
            // The native form addresses the file the port builds.
            assert_eq!(
                group.asset_path(index).unwrap().relative(),
                format!("sound/{}/{}", group.dir(), name)
            );
            let path = dir.join(&name);
            let bytes =
                std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let clip = audio::open_wav(&bytes)
                .unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            frames += clip.frames;
            files += 1;
            rates.insert(clip.sample_rate);
        }
    }
    eprintln!("wav_files={files} wav_frames={frames} rates={rates:?}");
    assert_eq!(files, INSTALLED_WAVS);
}
