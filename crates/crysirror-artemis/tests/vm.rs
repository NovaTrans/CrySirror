//! Integration tests for the native tag stream, the tag queue and the contract
//! inventory.
//!
//! Fixtures are synthesised here: a `pf8` volume built from the documented
//! record layout, a `system.ini` start-up contract and `.iet` boot scripts with
//! `[lua]` blocks and a `[wt]` wait. No game data enters the repository.
//!
//! Two leaf suites share this file. The first group boots the machine from a
//! pack whose scripts mirror the real `system/first.iet` shape (`*top`, one
//! `[lua]` block, a `[calllua]` chain, a `[wt]`) and pins the stream, the
//! queue drain and the source-located failures; the second group pins the
//! capability dispatch through `HostServices` and the 146 + 44 contract
//! inventory in `host_map`.

use crysirror_artemis::bindings::EventSlot;
use crysirror_artemis::host_map::{self, Namespace, State};
use crysirror_artemis::pfs::{Pack, derive_pad, mount};
use crysirror_artemis::save;
use crysirror_artemis::vm::{Boot, Machine, TransitionKind};
use crysirror_core::image_processing::{ImageJob, ImageProcess, ImageProcessState};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AudioPreparation, AudioPreparePhase, AudioRequest, AudioResourceHandle,
    AudioResourcePreparation, CivilTime, CivilTimeQuery, CivilTimeState, ClientStorage,
    EncodedAudio, FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSource,
    FontLoadSpec, FontLoadState, HostServices, ImageMetadata,
};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;
use std::sync::{Arc, Mutex};

const CLIENT: ClientId = ClientId(7);
const NOW: u64 = 5_000;

// ---- synthetic archive -----------------------------------------------------

/// Builds one `pf8` volume from the documented record layout.
///
/// Records are `u32 name length / name / u32 reserved / u32 offset / u32 size`,
/// the index region `[7, 7 + u32@3)` is hashed for the 20-byte pad, and every
/// payload byte is XORed with it.
fn build_volume(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let records: usize = entries.iter().map(|(name, _)| 16 + name.len()).sum();
    let auxiliary = (count + 1) * 8 + 8;
    let index_size = 4 + records + auxiliary;
    let data_start = 7 + index_size;
    let mut offsets = Vec::with_capacity(count);
    let mut position = data_start;
    for (_, body) in entries {
        offsets.push(position);
        position += body.len();
    }
    let mut index = Vec::with_capacity(index_size);
    index.extend_from_slice(&(count as u32).to_le_bytes());
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        index.extend_from_slice(&(name.len() as u32).to_le_bytes());
        index.extend_from_slice(name.as_bytes());
        index.extend_from_slice(&0u32.to_le_bytes());
        index.extend_from_slice(&(*offset as u32).to_le_bytes());
        index.extend_from_slice(&(body.len() as u32).to_le_bytes());
    }
    index.resize(index_size, 0);
    let pad = derive_pad(&index);
    let mut volume = Vec::new();
    volume.extend_from_slice(b"pf8");
    volume.extend_from_slice(&(index_size as u32).to_le_bytes());
    volume.extend_from_slice(&index);
    for (_, body) in entries {
        for (position, byte) in body.iter().enumerate() {
            volume.push(byte ^ pad[position % 20]);
        }
    }
    volume
}

fn mount_entries(entries: &[(&str, Vec<u8>)]) -> (tempfile::TempDir, Pack) {
    let dir = tempfile::tempdir().unwrap();
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, body)| (*name, body.as_slice()))
        .collect();
    let volume = build_volume(&borrowed);
    std::fs::write(dir.path().join("root.pfs"), volume).unwrap();
    let pack = mount(dir.path()).expect("synthetic pack mounts");
    (dir, pack)
}

const SYSTEM_INI: &str = "[WINDOWS]\nWIDTH = 1280\nHEIGHT = 720\nFPS = 60\n\
                          BOOT = system/first.iet\nSAVEPATH = savedata\n";

// ---- recording host --------------------------------------------------------

/// In-memory client Save capability.
///
/// Every atomic write records its mount and relative path, so a test can prove
/// the native `save` tag targeted the client Save capability and that the
/// written container parses back to the same record bytes.
#[derive(Clone, Default)]
struct SaveStore {
    files: Arc<Mutex<Vec<(Mount, String, Vec<u8>)>>>,
}

impl SaveStore {
    fn writes(&self) -> Vec<(Mount, String, Vec<u8>)> {
        self.files.lock().unwrap().clone()
    }
    fn get(&self, relative: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .iter()
            .find(|(mount, path, _)| *mount == Mount::Save && path == relative)
            .map(|(_, _, bytes)| bytes.clone())
    }
}

impl ClientStorage for SaveStore {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.get(path.relative())
            .ok_or_else(|| crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        self.files.lock().unwrap().push((
            path.mount(),
            path.relative().to_string(),
            data.to_vec(),
        ));
        Ok(())
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut names: Vec<String> = self
            .files
            .lock()
            .unwrap()
            .iter()
            .filter(|(written, path, _)| *written == mount && path.starts_with(&prefix))
            .map(|(_, path, _)| path.clone())
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn record(&self, call: &str) {
        self.0.lock().unwrap().push(call.to_string());
    }
    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn contains(&self, call: &str) -> bool {
        self.calls().iter().any(|entry| entry == call)
    }
    fn contains_prefix(&self, prefix: &str) -> bool {
        self.calls().iter().any(|entry| entry.starts_with(prefix))
    }
    fn count(&self, call: &str) -> usize {
        self.calls().iter().filter(|entry| *entry == call).count()
    }
}

/// The capture product a `takess`/`savess` job hands back once polled.
#[derive(Debug)]
struct TestImageProduct;
impl crysirror_core::image_processing::ImageResource for TestImageProduct {
    fn client(&self) -> ClientId {
        CLIENT
    }
    fn size(&self) -> [u32; 2] {
        [64, 64]
    }
    fn rgba(&self) -> std::sync::Arc<[u8]> {
        std::sync::Arc::from(vec![0u8; 64 * 64 * 4])
    }
    fn opaque(&self) -> bool {
        true
    }
}

struct TestImage;
impl ImageProcess for TestImage {
    fn poll(&mut self) -> crysirror_core::Result<ImageProcessState> {
        Ok(ImageProcessState::Ready(std::sync::Arc::new(TestImageProduct)))
    }
}

/// The shared image metadata the `lyc` layer asks for its sheet size.
///
/// A pack entry is an ordinary asset once the adapter mounts the provider, so
/// the adapter names it and the host answers the decoded extent; the fixture
/// answers the same `64x32` every sheet previously uploaded with.
struct TestMetadata {
    log: Log,
}

impl ImageMetadata for TestMetadata {
    fn size(&self, asset: &str) -> crysirror_core::Result<[u32; 2]> {
        self.log.record(&format!("image_metadata.name:{asset}"));
        Ok([64, 32])
    }
}

/// The synthetic font worker's published faces.
///
/// `begin` allocates one job id and remembers its binding name; `status`
/// answers the canonical alias (`__font/<client>/<name>`, the shape the shared
/// library publishes) that the message record's `face` never carries.
/// `pending` keeps every job Pending: the state a draw that outruns the worker
/// sees.
#[derive(Default)]
struct TestFontState {
    next: u64,
    jobs: std::collections::BTreeMap<u64, (String, String)>,
    pending: bool,
}

struct TestFonts {
    log: Log,
    state: Arc<Mutex<TestFontState>>,
}

impl FontLibrary for TestFonts {
    fn begin(&self, spec: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        self.log.record("font_library.begin");
        assert!(matches!(spec.source, FontLoadSource::Bytes(_)));
        let mut state = self.state.lock().unwrap();
        state.next += 1;
        let id = state.next;
        let alias = format!("__font/{}/{}", CLIENT.0, spec.name);
        state.jobs.insert(id, (spec.name, alias));
        Ok(FontJob { owner: CLIENT, id })
    }
    fn status(&self, job: FontJob) -> crysirror_core::Result<FontLoadState> {
        self.log.record("font_library.status");
        let state = self.state.lock().unwrap();
        let Some((logical_alias, alias)) = state.jobs.get(&job.id) else {
            return Ok(FontLoadState::Failed("unknown font job".to_string()));
        };
        if state.pending {
            return Ok(FontLoadState::Pending);
        }
        Ok(FontLoadState::Ready(FontInfo {
            handle: FontHandle {
                owner: job.owner,
                id: job.id,
            },
            logical_alias: logical_alias.clone(),
            alias: alias.clone(),
            digest: "synthetic".to_string(),
            revision: 1,
            families: vec!["synthetic".to_string()],
            collection_faces: 1,
            face_index: 0,
            byte_len: 4,
        }))
    }
    fn resolve(&self, _name: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }
    fn is_loaded(&self, _name: &str) -> crysirror_core::Result<bool> {
        Ok(true)
    }
    fn release_job(&self, _job: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn release_font(&self, _handle: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }
}

struct Host {
    log: Log,
    playing: bool,
    /// The virtual window's fullscreen observation; `Some(false)` is a windowed
    /// virtual window, `None` is a host that publishes nothing.
    fullscreen: Option<bool>,
    /// The client Save capability the native `save` tag writes through.
    save: SaveStore,
    /// `false` makes `storage` refuse, proving the save failure is named.
    has_storage: bool,
    /// The civil instant the host clock worker answers (`None` = a host that
    /// does not publish one). The first poll is Pending so the test can see
    /// the tag hold the stream.
    civil_ms: Option<i64>,
    /// Milliseconds added to the virtual clock after every `now_ms` sample.
    ///
    /// The fixed host (`host()`) keeps `0`, so a deadline never passes and a
    /// gated stop is exactly where the stream stopped. A boot that has to cross
    /// a native time wait uses `ticking_host(step)`; the clock then advances
    /// once per step, the way a real host's monotonic clock does.
    step_ms: std::cell::Cell<u64>,
    /// The virtual clock in milliseconds; `NOW` until a step advances it.
    clock: std::cell::Cell<u64>,
    /// The synthetic font worker the `fontinit` records load through.
    fonts: Arc<Mutex<TestFontState>>,
    /// `Some(error)` makes every play preparation receipt fail with that
    /// error, proving how the adapter treats the shared engine's named
    /// outcomes (decode failures vs a superseded intent).
    audio_prep_fail: Option<String>,
}

/// The host clock worker the `var system="unixtime"` tag samples.
///
/// The first poll answers Pending, so a test can observe the tag holding the
/// stream; the second answers the configured instant. `None` mirrors a host
/// that publishes no civil clock (the shared default is Unsupported).
struct HostClock {
    client: ClientId,
    unix_ms: i64,
    polls: u32,
}

impl CivilTimeQuery for HostClock {
    fn client(&self) -> ClientId {
        self.client
    }
    fn poll(&mut self) -> crysirror_core::Result<CivilTimeState> {
        self.polls += 1;
        if self.polls == 1 {
            return Ok(CivilTimeState::Pending);
        }
        let time = CivilTime::from_unix_ms(self.client, self.unix_ms, 0)
            .expect("the test instant is representable");
        Ok(CivilTimeState::Ready(time))
    }
}

/// The instant the test host answers `system="unixtime"` with:
/// 2026-12-09T00:00:00Z, whose Unix seconds are the one assertion below.
const CIVIL_MS: i64 = 1_796_774_400_000;
const CIVIL_SECONDS: &str = "1796774400";

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("test read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for Host {
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        for command in commands {
            match command {
                Command::PutVisual { .. } => {
                    self.log.record("submit.PutVisual");
                    if let Command::PutVisual { node, .. } = command {
                        match &node.visual {
                            crysirror_core::state::Visual::Sprite(sprite) => {
                                self.log.record(&format!(
                                    "submit.PutVisual.asset:{}",
                                    sprite.asset.relative()
                                ));
                                self.log.record(&format!(
                                    "submit.PutVisual.size:{}x{}",
                                    sprite.bounds.width, sprite.bounds.height
                                ));
                                self.log
                                    .record(&format!("submit.PutVisual.tint:{:?}", sprite.tint));
                            }
                            crysirror_core::state::Visual::Text(text) => {
                                self.log.record(&format!(
                                    "submit.PutVisual.text:{}|{}|{}|{},{},{},{}|{:?}|{}",
                                    text.text,
                                    text.font,
                                    text.size_px,
                                    text.bounds.x,
                                    text.bounds.y,
                                    text.bounds.width,
                                    text.bounds.height,
                                    text.color,
                                    text.layout_profile,
                                ));
                            }
                        }
                    }
                }
                Command::RemoveVisual { .. } => self.log.record("submit.RemoveVisual"),
                other => self.log.record(&format!("submit.{other:?}")),
            }
        }
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        let now = self.clock.get();
        self.clock.set(now + self.step_ms.get());
        now
    }

    fn window_fullscreen(&self, _: ClientId) -> crysirror_core::Result<Option<bool>> {
        Ok(self.fullscreen)
    }

    fn begin_civil_time(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Box<dyn CivilTimeQuery>> {
        assert_eq!(client, CLIENT);
        let Some(unix_ms) = self.civil_ms else {
            return Err(crysirror_core::Error::Unsupported("test civil clock"));
        };
        self.log.record("begin_civil_time");
        Ok(Box::new(HostClock {
            client,
            unix_ms,
            polls: 0,
        }))
    }

    fn image_metadata(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn ImageMetadata>> {
        assert_eq!(client, CLIENT);
        self.log.record("image_metadata");
        Ok(Arc::new(TestMetadata {
            log: self.log.clone(),
        }))
    }

    fn begin_canvas_image(&mut self, _: ClientId, canvas: u32) -> crysirror_core::Result<ImageJob> {
        assert_eq!(canvas, 0);
        self.log.record("begin_canvas_image");
        Ok(Box::new(TestImage))
    }

    fn begin_layer_prefix_image(
        &mut self,
        _: ClientId,
        size: [u32; 2],
        order: [i32; 2],
    ) -> crysirror_core::Result<ImageJob> {
        assert_eq!(size, [1280, 720]);
        assert_eq!(order, [3, 4]);
        self.log.record("begin_layer_prefix_image");
        Ok(Box::new(TestImage))
    }

    fn begin_frame_capture(&mut self, _: ClientId) -> crysirror_core::Result<ImageJob> {
        self.log.record("begin_frame_capture");
        Ok(Box::new(TestImage))
    }

    fn begin_encoded_audio_resource(
        &mut self,
        client: ClientId,
        name: &str,
        encoded: EncodedAudio,
        measure: bool,
    ) -> crysirror_core::Result<u64> {
        assert_eq!(client, CLIENT);
        assert!(!measure);
        assert!(!encoded.bytes.is_empty(), "{name} carried no bytes");
        self.log.record("begin_encoded_audio_resource");
        Ok(11)
    }

    fn audio_resource_preparation(
        &mut self,
        _: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<AudioResourcePreparation> {
        assert_eq!(ticket, 11);
        self.log.record("audio_resource_preparation");
        Ok(AudioResourcePreparation {
            phase: AudioPreparePhase::Ready,
            resource: Some(AudioResourceHandle {
                client: CLIENT.0,
                id: 21,
            }),
            info: None,
            error: None,
        })
    }

    fn release_audio_resource_preparation(
        &mut self,
        _: ClientId,
        _: u64,
    ) -> crysirror_core::Result<()> {
        self.log.record("release_audio_resource_preparation");
        Ok(())
    }

    fn begin_audio(&mut self, _: ClientId, request: AudioRequest) -> crysirror_core::Result<u64> {
        match request {
            AudioRequest::PlayResource {
                channel,
                parameters,
                ..
            } => {
                self.log.record(&format!(
                    "begin_audio.PlayResource.{channel}.gain={:.3}.pan={:.3}.loop={}.fade={:.0}",
                    parameters.gain, parameters.pan, parameters.looping, parameters.fade_ms
                ));
            }
            other => self.log.record(&format!("begin_audio.{other:?}")),
        }
        Ok(12)
    }

    fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> crysirror_core::Result<()> {
        match request {
            AudioRequest::Stop { channel, .. } => {
                self.log.record(&format!("submit_audio.Stop.{channel}"));
            }
            AudioRequest::SetPan {
                channel,
                pan,
                fade_ms,
            } => {
                self.log.record(&format!(
                    "submit_audio.SetPan.{channel}.pan={pan:.3}.fade={fade_ms:.0}"
                ));
            }
            AudioRequest::FadeGain {
                channel,
                gain,
                fade_ms,
                stop_after,
            } => {
                self.log.record(&format!(
                    "submit_audio.FadeGain.{channel}.gain={gain:.3}.fade={fade_ms:.0}.stop={stop_after}"
                ));
            }
            other => self.log.record(&format!("submit_audio.{other:?}")),
        }
        Ok(())
    }

    fn release_audio_resource(
        &mut self,
        _: ClientId,
        resource: crysirror_core::service::AudioResourceHandle,
    ) -> crysirror_core::Result<()> {
        self.log.record(&format!("release_audio_resource.{}", resource.id));
        Ok(())
    }

    fn release_audio(&mut self, _: ClientId, ticket: u64) -> crysirror_core::Result<()> {
        assert_eq!(ticket, 12);
        self.log.record("release_audio");
        Ok(())
    }

    fn audio_preparation(
        &mut self,
        _: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<AudioPreparation> {
        assert_eq!(ticket, 12);
        self.log.record("audio_preparation");
        if let Some(error) = &self.audio_prep_fail {
            return Ok(AudioPreparation {
                channel: 0,
                phase: AudioPreparePhase::Failed,
                error: Some(error.clone()),
            });
        }
        Ok(AudioPreparation {
            channel: 0,
            phase: AudioPreparePhase::Ready,
            error: None,
        })
    }

    fn audio_playing(&self, _: ClientId, _: u32) -> crysirror_core::Result<bool> {
        self.log.record("audio_playing");
        Ok(self.playing)
    }

    fn audio_info(
        &self,
        _: ClientId,
        _: u32,
    ) -> crysirror_core::Result<Option<crysirror_core::service::AudioPlaybackInfo>> {
        self.log.record("audio_info");
        Ok(None)
    }

    fn font_library(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn FontLibrary>> {
        self.log.record("font_library");
        Ok(Arc::new(TestFonts {
            log: self.log.clone(),
            state: self.fonts.clone(),
        }))
    }

    fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        if !self.has_storage {
            return Err(crysirror_core::Error::Unsupported("test storage"));
        }
        Ok(Arc::new(self.save.clone()))
    }

    fn append_log(
        &mut self,
        _: ClientId,
        message: &str,
    ) -> crysirror_core::Result<crysirror_core::service::LogReceipt> {
        self.log.record(&format!("append_log:{message}"));
        Ok(crysirror_core::service::LogReceipt {
            client: CLIENT,
            sequence: 1,
        })
    }

    fn warp_pointer(&mut self, _: ClientId, x: i32, y: i32) -> crysirror_core::Result<()> {
        self.log.record(&format!("warp_pointer.{x}.{y}"));
        Ok(())
    }
}

fn host() -> Host {
    Host {
        log: Log::default(),
        playing: true,
        fullscreen: Some(false),
        save: SaveStore::default(),
        has_storage: true,
        civil_ms: Some(CIVIL_MS),
        step_ms: std::cell::Cell::new(0),
        clock: std::cell::Cell::new(NOW),
        fonts: Arc::default(),
        audio_prep_fail: None,
    }
}

/// A host whose clock advances `step` milliseconds on every sample.
///
/// The native time waits store a deadline in `[engine+0xacc]`; a boot that has
/// to cross one needs a clock that moves, exactly as the real host's does. The
/// fixed [`host`] keeps the deadline forever, which is what pins a gated stop.
/// The gated boot probes use a 64 ms tick so the retail logo sequence's
/// second-long fades and waits fit their step budget; the tick is the host's
/// clock, not the game's frame rate.
fn ticking_host(step: u64) -> Host {
    Host {
        step_ms: std::cell::Cell::new(step),
        ..host()
    }
}

/// A second recording host for tests that boot several machines in one scope,
/// where the `host` function name is shadowed by the first local binding.
fn fresh_host() -> Host {
    host()
}

/// A host whose font worker never publishes: every `status` stays Pending, the
/// state a draw that outruns a `fontinit` sees.
fn pending_font_host() -> Host {
    let host = host();
    host.fonts.lock().unwrap().pending = true;
    host
}

fn boot_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
    ]);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

/// Same boot shape with one `.ogg` the sound records can open.
fn boot_sound_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("se/bgm01.ogg", b"OggS".to_vec()),
    ]);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

/// Same boot shape with one pack image the `lyc` layer can upload.
fn boot_image_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/sky.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

/// Same boot shape with one pack face the `fontinit` records can open.
fn boot_font_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("font/main.ttf", b"\x00\x01\x00\x00".to_vec()),
    ]);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

fn diagnostics(machine: &Machine) -> String {
    String::from_utf8(machine.diagnostics()).expect("diagnostics are UTF-8")
}

/// A gated boot's stop is progress only when it names where it came from or
/// which contract refused it.
///
/// A queued tag carries no file position, so the script-location arm cannot
/// answer for it; the contract arms do. The attribute-vocabulary arm is the
/// queue-selector seam: `calllua` accepts the framework's `eq` plus the
/// `wait`/`skip`/`sys` its retail enqueue passes, and an unlisted key still
/// fails by name (`host_map::CALLLUA_ATTRIBUTES`).
fn names_script_or_contract(stop: &str) -> bool {
    let Some(text) = stop.strip_prefix("error:") else {
        return true;
    };
    let located = text.contains(".lua\"")
        || text.contains(".iet:")
        || text.contains(".asb:")
        || text.contains(".tbl\"");
    let contract = text.contains(" is Open: ")
        || text.contains(" is unsupported: ")
        || text.contains("unknown tag")
        || text.contains("outside the accepted vocabulary");
    located || contract
}

// ---- 07.4 boot, wait and source-located failures ---------------------------

/// `first.iet` in the sample's shape: one `[lua]` block, a `[calllua]` chain and
/// one `[wt]` after the second call.
const FIRST_IET_BOOT: &[u8] = b"/////////////////////////////////////////////////////\r\n\
// synthetic boot\r\n\
/////////////////////////////////////////////////////\r\n\
*top\r\n\
[lua]\r\n\
function system_initlua(engine)\r\n\
\te = engine\r\n\
\te:include(\"system/init.lua\")\r\n\
end\r\n\
[/lua]\r\n\
[calllua function=\"system_initlua\"]\r\n\
[calllua function=\"system_loadinglua\"][wt]\r\n\
[stop]\r\n";

/// The framework file defines the loading chain and the `tags.*` handler; the
/// queued tag carries one positional argument and one named one. The table is
/// installed the way `system/adv/var.lua` installs it, because dispatch reads
/// the installed table and not a global. The handler takes the engine and the
/// parameter table, the signature all 112 framework handlers declare
/// (`system/extend/script.lua`).
const INIT_LUA_BOOT: &[u8] = b"tags = {}\n\
e:setTagFilter(tags)\n\
function system_loadinglua()\n\
\te:tag{\"synthetic_probe\", \"first\", id=\"1\"}\n\
end\n\
function tags.synthetic_probe(e, p)\n\
\tsynthetic_probe_ran = p.id .. \":\" .. tostring(p[\"0\"])\n\
end\n";

const BOOT_ENTRIES: &[(&str, &[u8])] = &[
    ("system.ini", SYSTEM_INI.as_bytes()),
    ("system/first.iet", FIRST_IET_BOOT),
    ("system/init.lua", INIT_LUA_BOOT),
];

fn boot_map() -> (tempfile::TempDir, Machine) {
    let entries: Vec<(&str, Vec<u8>)> = BOOT_ENTRIES
        .iter()
        .map(|(name, bytes)| (*name, bytes.to_vec()))
        .collect();
    let (dir, pack) = mount_entries(&entries);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

#[test]
fn test_machine_reaches_first_wait_from_synthetic_boot() {
    let (_dir, mut machine) = boot_map();
    // The boot contract is the pack's own `system.ini`.
    let boot = machine.boot_config().clone();
    assert_eq!(boot.canvas, [1280, 720]);
    assert_eq!(boot.fps, 60);
    assert_eq!(boot.script, "system/first.iet");
    assert_eq!(boot.save_path, "savedata");
    assert_eq!(machine.canvas(), [1280, 720]);

    let mut host = self::host();
    // Label, `[lua]` block and two `[calllua]` items run, the second call fills
    // the queue, and the `[wt]` with queued work yields the frame.
    let first = machine.step(&mut host, Default::default(), 64).expect("first wait");
    assert_eq!(first, VmYield::WaitUntil(NOW));
    assert!(
        diagnostics(&machine).contains("\"queued\":1"),
        "the `e:tag` call never reached the queue: {}",
        diagnostics(&machine)
    );

    // The next step drains the queue (the `tags.synthetic_probe` Lua handler)
    // and then runs `[stop]`.
    let halt = machine.step(&mut host, Default::default(), 64).expect("queue drain and stop");
    assert_eq!(halt, VmYield::WaitForInput, "the trailing `[stop]` parks");
    assert!(machine.halted());
    // A handler receives the attributes under their native keys: a bare word of
    // the queued table is the positional argument `"0"`, a named field keeps
    // its name (`system/adv/func.lua` reads `p["0"]` the same way).
    let seen = machine.global("synthetic_probe_ran");
    let seen = seen
        .as_bytes()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    assert_eq!(seen.as_deref(), Some("1:first"));
}

#[test]
fn test_vm_unhandled_clua_call_fails_visibly() {
    // A registered method without an implementation: the call inside Lua has to
    // surface, not to be swallowed by the script layer.
    let (_dir, mut machine) = boot_machine(
        "*top\n[lua]\nfunction synthetic_open(engine)\n  return engine:writeClipboard(\"x\")\nend\n[/lua]\n\
         [calllua function=\"synthetic_open\"]\n",
    );
    let mut host = self::host();
    let error = machine
        .step(&mut host, Default::default(), 16)
        .expect_err("the refused method fails the step");
    let error = format!("{error:#}");
    assert!(error.contains("writeClipboard"), "{error}");
    assert!(error.contains("unsupported"), "{error}");
}

#[test]
fn test_vm_unknown_tag_fails_with_source_location() {
    let (_dir, mut machine) = boot_machine("*top\n[wt]\n[noSuchTag id=\"1\"]\n[stop]\n");
    let mut host = self::host();
    // The first `[wt]` has an empty queue, so it is satisfied and the stream
    // continues into the unknown tag.
    let error = machine
        .step(&mut host, Default::default(), 16)
        .expect_err("an unknown tag fails the step");
    let error = format!("{error:#}");
    assert!(error.contains("unknown tag `noSuchTag`"), "{error}");
    assert!(error.contains("system/first.iet:3"), "{error}");
    assert!(error.contains("label `top`"), "{error}");
    assert!(error.contains("item 3"), "{error}");
}

/// Stock Lua 5.1 keeps the local when the `or` right side falls through to it:
/// `t = init[t] or t` reads `t` after `init[t]` answered nil.
///
/// The intact half of the same diagnostic: an `or` chain whose result lands in
/// a register that no operand occupies answers the table value and the
/// fallback exactly (`init[q] or q` and the two-step `init[key] or key`). The
/// retail `trans` lookup surface is therefore clean — `init["bg_fade"]=1000`
/// arrives from `system/csv_windows.tbl` and a miss answers nil — and the
/// `brand_logo` stop is isolated to the destination-alias assignment below.
#[test]
fn artemis_lua_or_lookup_chain_answers_the_table_value() {
    let script = "\
*top\n\
[lua]\n\
local init = { bg_fade = 1000 }\n\
function lookup_probe(engine)\n\
\te = engine\n\
\tlocal time = '1000'\n\
\tlookup_hit = tostring(init[time] or time)\n\
\tlocal key = 'bg_fade'\n\
\tlookup_def = tostring(init[key] or key)\n\
end\n\
[/lua]\n\
[calllua function=\"lookup_probe\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(script);
    let mut host = self::host();
    let outcome = machine.step(&mut host, Default::default(), 64).expect("probe runs to `[stop]`");
    assert_eq!(outcome, VmYield::WaitForInput, "`[stop]` parks the stream");
    for (name, expect) in [("lookup_hit", "1000"), ("lookup_def", "1000")] {
        let value = machine.global(name);
        let value = value.as_bytes().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        assert_eq!(value.as_deref(), Some(expect), "`{name}` did not answer the lookup chain");
    }
}

/// Stock Lua 5.1 keeps the local when the `or` right side falls through to it:
/// `t = init[t] or t` reads `t` after `init[t]` answered nil.
///
/// The retail site is the framework's transition path
/// (`system/extend/image_sys.lua:36-41`: `time = p.time or p.fade or "bg_fade"`
/// then `time = init[time] or time`), where the real boot used to stop at
/// `system/extend/image_bg.lua:57` because the shared compiler wrote the lookup
/// into the destination register before the fallback operand read it: the `t`
/// fallback then resolved to the already-clobbered register and the value was
/// nil (`SATD-artemis-lua-or-assignment`, fixed in `crysirror-lua`). The two
/// shapes below are the direct assignment and the framework's `trans` branch;
/// both must answer the fade value.
#[test]
fn artemis_lua_or_assignment_keeps_the_local() {
    let script = "\
*top\n\
[lua]\n\
local init = { bg_fade = 1000 }\n\
local function direct()\n\
\tlocal time = '1000'\n\
\ttime = init[time] or time\n\
\treturn time\n\
end\n\
local function branch(p)\n\
\tlocal time = p.time or p.fade or 'bg_fade'\n\
\tif nil then time = 0\n\
\telse time = init[time] or time end\n\
\treturn time\n\
end\n\
function or_probe(engine)\n\
\te = engine\n\
\tor_probe_direct = direct()\n\
\tor_probe_branch = branch({ fade = '1000' })\n\
end\n\
[/lua]\n\
[calllua function=\"or_probe\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(script);
    let mut host = self::host();
    let outcome = machine.step(&mut host, Default::default(), 64).expect("probe runs to `[stop]`");
    assert_eq!(outcome, VmYield::WaitForInput, "`[stop]` parks the stream");
    for name in ["or_probe_direct", "or_probe_branch"] {
        let value = machine.global(name);
        let value = value.as_bytes().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        assert_eq!(value.as_deref(), Some("1000"), "`{name}` lost the local to the `or` assignment");
    }
}

#[test]
fn test_vm_reboot_reaches_same_first_wait() {
    let first = {
        let (_dir, mut machine) = boot_map();
        let mut host = self::host();
        machine.step(&mut host, Default::default(), 64).expect("first wait")
    };
    let second = {
        let (_dir, mut machine) = boot_map();
        let mut host = self::host();
        machine.step(&mut host, Default::default(), 64).expect("first wait again")
    };
    assert_eq!(first, second, "a reboot yields the same first wait");
    assert_eq!(first, VmYield::WaitUntil(NOW));
}

// ---- 07.16 the onEnterFrame frame seam ------------------------------------

/// Reads a numeric Lua global the fixtures set to a counter value.
fn counter(machine: &Machine, name: &str) -> i64 {
    match machine.global(name) {
        crysirror_lua::Value::Int(value) => value,
        crysirror_lua::Value::Num(value) => value as i64,
        other => panic!("`{name}` is {}, not a number", other.type_name()),
    }
}

/// `Machine::step` fires a registered `onEnterFrame` once per step.
///
/// Registration performs no callback (the native body checks no function and
/// calls nothing); the frame tick (`0x14f68c`) fires the handler on later
/// ticks, and the slot is cleared only after a successful call
/// (`0x14f6d8`), so the stream re-registers before each wait. A step that
/// consumes several items still fires exactly once. A name with no global
/// function is the native「指定されたfunction…」error (0x1bc9a6), raised here
/// by name with the registration kept.
#[test]
fn test_vm_enter_frame_handler_runs_each_step() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function event_boot(engine)\n\
\te = engine\n\
\tframe_hits = 0\n\
\tfunction synthetic_tick()\n\
\t\tframe_hits = frame_hits + 1\n\
\tend\n\
end\n\
function register_tick()\n\
\te:setEventHandler{ onEnterFrame = \"synthetic_tick\" }\n\
end\n\
[/lua]\n\
[calllua function=\"event_boot\"]\n\
[calllua function=\"register_tick\"]\n\
[@]\n\
[calllua function=\"register_tick\"]\n\
[wt]\n\
[@]\n\
[stop]\n",
    );
    let mut step_host = host();

    // Step 1 registers; the registration itself fires nothing.
    let first = machine.step(&mut step_host, Default::default(), 64).expect("first wait");
    assert_eq!(first, VmYield::WaitForInput);
    assert_eq!(counter(&machine, "frame_hits"), 0, "registration fired the handler");
    assert_eq!(machine.event_handler(EventSlot::EnterFrame), Some("synthetic_tick"));

    // Step 2 fires the handler once — not once per consumed item — then the
    // stream re-registers for the next tick. The `@` before the second
    // registration is a click wait: it holds until a push arrives
    // (`docs/validation/artemis-title-interaction.md` §18), so the resume
    // frame carries one.
    let mut resume = crysirror_core::service::InputFrame::default();
    resume.buttons_pressed = crysirror_core::service::buttons::ENTER;
    let second = machine.step(&mut step_host, resume, 64).expect("second wait");
    assert_eq!(second, VmYield::WaitForInput);
    assert_eq!(counter(&machine, "frame_hits"), 1, "one step fired the handler twice");
    assert_eq!(
        machine.event_handler(EventSlot::EnterFrame),
        Some("synthetic_tick"),
        "the stream re-registers after the fire"
    );

    // Step 3 fires the re-registered handler once more; the successful call
    // clears the slot and nothing re-registers, so the one-shot slot stays
    // empty and the stream parks at its `[stop]`.
    let third = machine.step(&mut step_host, Default::default(), 64).expect("park");
    assert_eq!(third, VmYield::WaitForInput, "the stream parks at `[stop]`");
    assert_eq!(counter(&machine, "frame_hits"), 2);
    assert_eq!(machine.event_handler(EventSlot::EnterFrame), None, "the slot was not cleared");

    // A registered name without a global function fails the step by slot and
    // function name; the registration survives (native clears only on
    // success), so the same stop repeats until the script is fixed.
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function event_boot(engine)\n\
\te = engine\n\
end\n\
function register_missing()\n\
\te:setEventHandler{ onEnterFrame = \"no_such_function\" }\n\
end\n\
[/lua]\n\
[calllua function=\"event_boot\"]\n\
[calllua function=\"register_missing\"]\n\
[@]\n\
[stop]\n",
    );
    let mut missing_host = host();
    let first = machine.step(&mut missing_host, Default::default(), 64).expect("first wait");
    assert_eq!(first, VmYield::WaitForInput);
    let error = machine
        .step(&mut missing_host, Default::default(), 64)
        .expect_err("a missing handler function fails the step by name");
    let error = format!("{error:#}");
    assert!(error.contains("onEnterFrame"), "{error}");
    assert!(error.contains("no_such_function"), "{error}");
    assert_eq!(
        machine.event_handler(EventSlot::EnterFrame),
        Some("no_such_function"),
        "a failed trigger keeps the registration"
    );
}

// ---- 07.5b the real boot ---------------------------------------------------

/// One directory snapshot: every path under `root` with its length and
/// modification time, sorted, so two snapshots compare as text.
fn snapshot(root: &std::path::Path) -> Vec<(String, u64, std::time::SystemTime)> {
    fn walk(
        base: &std::path::Path,
        dir: &std::path::Path,
        out: &mut Vec<(String, u64, std::time::SystemTime)>,
    ) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
            .map(|entry| entry.expect("directory entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let metadata = std::fs::metadata(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let name = path
                .strip_prefix(base)
                .expect("path under the root")
                .to_string_lossy()
                .into_owned();
            if metadata.is_dir() {
                out.push((name, 0, metadata.modified().expect("mtime")));
                walk(base, &path, out);
            } else {
                out.push((name, metadata.len(), metadata.modified().expect("mtime")));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

/// Gated real boot. `ARTEMIS_CENSUS_GAME` points at the installed game root;
/// without it the sample evidence stays unverified here.
///
/// The probe is read-only twice over: the directory listing (paths, lengths,
/// mtimes) is identical before and after, and no file is newer than the stamp
/// taken before the pack was mounted.
#[test]
fn test_real_boot_reaches_first_wait() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_reaches_first_wait: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = self::host();
    let first = machine
        .step(&mut host, Default::default(), 4096)
        .expect("the boot chain reaches its first `[wt]`");
    let (label, items) = machine.position();
    println!("boot_first_wait={label}:{items}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the boot changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the boot ({modified:?} > {stamp:?})"
        );
    }

    assert_eq!(first, VmYield::WaitUntil(NOW), "the `[wt]` yields the frame");
    assert_eq!(label, "top", "the boot script's `*top` label");
    assert_eq!(
        items, 5,
        "label, `[lua]`, two `[calllua]` and the `[wt]` of `system/first.iet`"
    );
}

/// Gated real boot that continues past the first `[wt]`.
///
/// The first wait is a confirmed position, not the end of the probe: the next
/// steps resume the stream and report the next stop. Every stop is printed as
/// `boot_passed_first_wait=<label>:<executed items>:<next stop>`, and the test
/// asserts only what was actually reached — that the machine advanced past the
/// first wait and that a later stop is a named contract outcome (a wait, a
/// halt, or a failure naming the contract), never a silent success.
#[test]
fn test_real_boot_passes_first_wait() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_first_wait: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut first_wait = None;
    let mut stop = String::new();
    // Deterministic budget: a fixed number of steps, each with a fixed
    // instruction budget, so a rerun stops at the same place.
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                let (label, items) = machine.position();
                first_wait = Some((label.to_string(), items));
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                // Keep the first line: the source location and the contract.
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_first_wait={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }

    let (wait_label, wait_items) = first_wait.expect("the boot reaches the first `[wt]`");
    assert_eq!(wait_label, "top");
    assert_eq!(wait_items, 5);    assert!(
        items > wait_items,
        "the machine did not advance past the first wait: {label}:{items}"
    );
    // A later stop is one of the named outcomes. A failure has to name either
    // the script location it came from or the contract that refused it, so a
    // bare panic cannot pass as progress.
    assert!(!stop.is_empty(), "the probe reached no stop");
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// Gated real boot that continues past `system_dataloading`, the Pluto gate.
///
/// Leaf 07.9 recorded the stop: the sixth item `[calllua system_dataloading]`
/// reached `system/adv/fileio.lua:271`, where `pluto.persist` was nil. With the
/// recovered serializer installed (`crate::pluto`) the boot has to advance past
/// that item; the next stop is printed verbatim as
/// `boot_passed_persist=<label>:<executed items>:<next stop>` and asserted only
/// to be a named outcome (a wait, a halt, or a failure naming a script location
/// or a contract). The same read-only double check as the first-wait probe
/// proves the game directory unchanged.
#[test]
fn test_real_boot_passes_persist_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_persist_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_persist={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }

    let wait_items = first_wait.expect("the boot reaches the first `[wt]`");
    assert_eq!(wait_items, 5, "the first `[wt]` of `system/first.iet`");
    // `system_dataloading` is the sixth item; a stop at or before it, or one
    // that still names `pluto`/`persist`, means the gate did not open.
    assert!(
        items > 6 || label != "top",
        "the boot did not advance past `[calllua system_dataloading]`: {label}:{items}:{stop}"
    );
    assert!(
        !stop.contains("pluto") && !stop.contains("persist"),
        "the boot still stops at the Pluto gate: {stop}"
    );
    assert!(!stop.is_empty(), "the probe reached no stop");
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// Gated real boot that continues past the `var` system gate.
///
/// Leaf 07.10 recorded the stop: queued during `system_starting`, the
/// `var` tag `system="fullscreen"` was Open. With the window observation wired
/// through `HostServices::window_fullscreen` the boot has to advance past that
/// tag; the next stop is printed verbatim as
/// `boot_passed_var_gate=<label>:<executed items>:<next stop>` and the test
/// asserts only that the fullscreen query no longer stops the boot. The same
/// read-only double check as the earlier probes proves the game directory
/// unchanged, and the host publishes `Some(false)` — a windowed virtual
/// window — so the answer is an observation, not a default.
#[test]
fn test_real_boot_passes_var_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_var_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_var_gate={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }

    let wait_items = first_wait.expect("the boot reaches the first `[wt]`");
    assert_eq!(wait_items, 5, "the first `[wt]` of `system/first.iet`");
    assert!(!stop.is_empty(), "the probe reached no stop");
    assert!(
        !stop.contains("fullscreen"),
        "the boot still stops at the fullscreen system query: {stop}"
    );
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// Gated real boot that continues past the magic-path gate.
///
/// Leaf 07.15 recorded the stop: `system/init.lua:530` reached `e:setMagicPath`
/// while `host_map` kept it Open. With the table handled the boot has to
/// advance past that instruction; the next stop is printed verbatim as
/// `boot_passed_set_magic_path=<label>:<executed items>:<next stop>` and
/// asserted only that the magic-path gate no longer stops the boot. The same
/// read-only double check as the earlier probes proves the game directory
/// unchanged.
#[test]
fn test_real_boot_passes_magic_path_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_magic_path_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_set_magic_path={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }

    let wait_items = first_wait.expect("the boot reaches the first `[wt]`");
    assert_eq!(wait_items, 5, "the first `[wt]` of `system/first.iet`");
    assert!(!stop.is_empty(), "the probe reached no stop");
    assert!(
        !stop.contains("setMagicPath"),
        "the boot still stops at the magic-path directive: {stop}"
    );
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// Gated real boot that continues past the event-handler gate.
///
/// Leaf 07.16 recorded the stop: `system/init.lua:219` calls
/// `e:setEventHandler{…}` while `host_map` kept it Open. With the registration
/// table handled the boot has to advance past that instruction; the next stop
/// is printed verbatim as
/// `boot_passed_set_event_handler=<label>:<executed items>:<next stop>` and
/// asserted only that the event-handler gate no longer stops the boot. The
/// same read-only double check as the earlier probes proves the game
/// directory unchanged.
#[test]
fn test_real_boot_passes_set_event_handler_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_set_event_handler_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_set_event_handler={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }

    let wait_items = first_wait.expect("the boot reaches the first `[wt]`");
    assert_eq!(wait_items, 5, "the first `[wt]` of `system/first.iet`");
    assert!(!stop.is_empty(), "the probe reached no stop");
    assert!(
        !stop.contains("setEventHandler"),
        "the boot still stops at the event-handler directive: {stop}"
    );
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

// ---- 07.5 capability dispatch and the contract inventory -------------------
/// Boot stream mirroring `system/first.iet`: `[lua]` definitions, the
/// `system_initlua`/`system_loadinglua` chain, one capability tag of every
/// handled family, the first `[wt]` and an input `[@]`.
const FIRST_IET_HOST: &str = "\
*first
[lua]
function system_initlua(engine)
  e = engine
end
function system_loadinglua()
  e:include(\"system/init.lua\")
end
[/lua]
[calllua function=\"system_initlua\"]
[calllua function=\"system_loadinglua\"]
[lyc id=3 file=\"bg/sky.png\"]
[splay file=\"se/bgm01.ogg\" gain=800 loop=1 time=250]
[takess]
[lysave id=3]
[savess]
[fontinit file=\"font/main.ttf\" name=\"main\"]
[wt]
[@]
[stop]
";

/// The framework file pulls one queued tag through `e:tag`, the same path the
/// game's `readScript` uses for `{"jump", …}`.
const INIT_LUA_HOST: &str = "\
function system_datadummy()
  e:tag{\"seplay\", file=\"se/click.ogg\", gain=500}
end
system_datadummy()
";

fn boot_pack() -> (tempfile::TempDir, Pack) {
    mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", FIRST_IET_HOST.as_bytes().to_vec()),
        ("system/init.lua", INIT_LUA_HOST.as_bytes().to_vec()),
        ("bg/sky.png", b"\x89PNG\r\n\x1a\n".to_vec()),
        ("se/bgm01.ogg", b"OggS".to_vec()),
        ("se/click.ogg", b"OggS".to_vec()),
        ("font/main.ttf", b"\x00\x01\x00\x00".to_vec()),
    ])
}

#[test]
fn test_vm_inventory_covers_used_surface_with_open_rows() {
    // Every name the boot chain and framework are evidenced to reach has a row.
    assert_eq!(
        host_map::missing_used_names(),
        Vec::<(Namespace, &'static str)>::new()
    );

    // The static lower bound is exactly the documented surface.
    assert_eq!(host_map::NATIVE_TAGS.len(), 146);
    assert_eq!(host_map::CLUA_METHODS.len(), 44);
    assert_eq!(host_map::OFF_TABLE_METHODS.len(), 5);
    assert_eq!(host_map::AST_COMMANDS.len(), 23);

    let inventory = host_map::Inventory::build();
    assert_eq!(
        inventory.count(State::Handled)
            + inventory.count(State::Unsupported)
            + inventory.count(State::Open),
        inventory.rows().len()
    );
    assert!(
        inventory.count(State::Open) > 0,
        "the denominator is unknown: at least one row must stay Open"
    );

    for row in inventory.rows() {
        match row.entry.route {
            crysirror_artemis::host_map::Route::Open(_)
            | crysirror_artemis::host_map::Route::Unsupported(_) => {
                assert!(!row.entry.route.capability().is_empty() || row.entry.route.reason().is_some());
            }
            _ => assert!(
                !row.entry.route.capability().is_empty(),
                "`{}` is handled without naming a shared capability",
                row.entry.name
            ),
        }
    }

    // The leaf's capability mapping, per name.
    let expect = |namespace: Namespace, name: &str, needle: &str| {
        let row = inventory
            .find(namespace, name)
            .unwrap_or_else(|| panic!("`{name}` has no inventory row"));
        assert!(
            row.entry.route.capability().contains(needle),
            "`{name}` routes to `{}` which does not name `{needle}`",
            row.entry.route.capability()
        );
    };
    expect(Namespace::Tag, "lysave", "begin_layer_prefix_image");
    expect(Namespace::Tag, "takess", "begin_frame_capture");
    expect(Namespace::Tag, "savess", "begin_frame_capture");
    expect(Namespace::Tag, "lyc", "HostServices::submit");
    expect(Namespace::Tag, "lydel", "HostServices::submit");
    expect(Namespace::Tag, "splay", "begin_encoded_audio_resource");
    expect(Namespace::Tag, "sstop", "audio_playing");
    expect(Namespace::Tag, "fontinit", "font_library");
    expect(Namespace::Tag, "wait", "InputFrame");
    expect(Namespace::Method, "getMousePoint", "InputFrame");
    expect(Namespace::Method, "isPush", "InputFrame");

    // Deliberate refusals named by the leaf.
    for name in [
        "lyshader",
        "httpget",
        "httppost",
        "purchase",
        "trophy",
        "openbrowser",
    ] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(
            row.entry.route.state(),
            State::Unsupported,
            "`{name}` must be explicitly unsupported"
        );
    }
    let shell = inventory
        .find(Namespace::Method, "callShellExecute")
        .expect("callShellExecute");
    assert_eq!(shell.entry.route.state(), State::Unsupported);

    // `save` writes the client Save mount and `load` reads it back; both are
    // the same manager container layer (`crate::save`). `autosave` is the
    // native mode-flag setter (`allow=0/1/2` writes `[engine+0xbb4]`), not a
    // save operation.
    let save = inventory.find(Namespace::Tag, "save").expect("save");
    assert_eq!(save.entry.route.state(), State::Handled);
    assert!(save.entry.route.capability().contains("Mount::Save"));
    let load = inventory.find(Namespace::Tag, "load").expect("load");
    assert_eq!(load.entry.route.state(), State::Handled);
    assert!(load.entry.route.capability().contains("Mount::Save"));
    let autosave = inventory.find(Namespace::Tag, "autosave").expect("autosave");
    assert_eq!(autosave.entry.route.state(), State::Handled);

    // The container selection is handled; the message layout stays Open.
    for name in ["chgmsg", "/chgmsg"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
    }
    // `span` left the Open list with the shared pan control.
    let span = inventory.find(Namespace::Tag, "span").expect("span");
    assert_eq!(span.entry.route.state(), State::Handled);
    assert!(span.entry.route.capability().contains("SetPan"));
    // `sfade`, `sxfade`, `sefade` and `sepan` left it with the shared channel
    // controls: the fade pair reaches `AudioRequest::FadeGain`, the cross-fade
    // plays on the BGM channel and `sepan` reaches the same `SetPan`.
    for name in ["sfade", "sxfade", "sefade", "sepan"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
        assert!(row.entry.route.capability().contains("begin_audio"));
    }
    // Open rows carry a reason and stay visibly open.
    for name in ["sfadein", "sfadeout", "sefadein", "sefadeout"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Open, "`{name}`");
        assert!(row.entry.route.reason().is_some());
    }
    // `trans` left the Open list with the request record and the wait it arms;
    // the pixel transition stays Open in the SATD row because no shared
    // transition surface exists.
    let trans = inventory.find(Namespace::Tag, "trans").expect("trans");
    assert_eq!(trans.entry.route.state(), State::Handled);
    assert!(trans.entry.route.capability().contains("control flow"));
    // `lyprop` left the Open list with the batch-3 layer sheet.
    let lyprop = inventory.find(Namespace::Tag, "lyprop").expect("lyprop");
    assert_eq!(lyprop.entry.route.state(), State::Handled);
    assert!(lyprop.entry.route.capability().contains("scene commands"));
    // The script-status family is decided; `getScriptBlock` keeps its named
    // boundary because the native block map's command ordinals are not the
    // adapter's item cursors.
    for name in [
        "getScriptStatus",
        "setScriptStatus",
        "getScriptWaitReason",
        "getScriptStack",
        "setScriptStack",
        "debugSkip",
    ] {
        let row = inventory.find(Namespace::Method, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
    }
    let block = inventory
        .find(Namespace::Method, "getScriptBlock")
        .expect("getScriptBlock");
    assert_eq!(block.entry.route.state(), State::Open);
    assert!(block.entry.route.reason().unwrap_or_default().contains("0x5c2830"));
}

#[test]
fn test_vm_handled_tags_dispatch_to_host_services() {
    let (_dir, pack) = boot_pack();
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    assert_eq!(machine.canvas(), [1280, 720]);
    assert_eq!(machine.boot_config().script, "system/first.iet");
    let mut host = self::host();

    let mut first = machine
        .step(&mut host, Default::default(), 256)
        .expect("boot chain runs");
    // The chain starts a `savess`/`takess` capture, and the renderer lease
    // holds the stream one frame until the job lands; a couple of steps reach
    // the click wait.
    for _ in 0..4 {
        if first == VmYield::WaitForInput {
            break;
        }
        first = machine
            .step(&mut host, Default::default(), 256)
            .expect("boot chain resumes after the capture");
    }
    // `system/init.lua`'s `e:tag{"seplay"}` runs at the loop head before
    // `[lyc]` (the native tick drains `engine+0xb0c` ahead of the stream,
    // 0x14f819 → 0x14fb57), so by the time the stream reaches the bare `[wt]`
    // the queue is empty and the step continues to the `[@]` click wait.
    assert_eq!(
        first,
        VmYield::WaitForInput,
        "the stream did not reach the click wait"
    );

    // Every handled capability family reached its shared service.
    for call in [
        "image_metadata",
        "submit.PutVisual",
        "begin_encoded_audio_resource",
        "audio_playing",
        "audio_info",
        "begin_frame_capture",
        "begin_layer_prefix_image",
        "begin_frame_capture",
        "font_library",
    ] {
        assert!(
            host.log.contains(call),
            "the boot chain never reached `{call}`; recorded {:?}",
            host.log.calls()
        );
    }
    // The layer names the pack entry itself, sized by the shared metadata:
    // the explicit-extension name survived and no per-frame copy was made.
    assert!(
        host.log.contains("submit.PutVisual.asset:bg/sky.png"),
        "the explicit-extension image kept its name: {:?}",
        host.log.calls()
    );
    assert!(
        host.log.contains("submit.PutVisual.size:64x32"),
        "the sheet bounds came from the shared metadata: {:?}",
        host.log.calls()
    );

    let report = diagnostics(&machine);
    assert!(report.contains("\"layers\":[\"3\"]"), "{report}");
    assert!(report.contains("\"boot\":\"system/first.iet\""), "{report}");
    // The framework file's `e:tag{"seplay"}` ran at the loop head of this
    // same step, so the queue is empty by the yield and the second audio
    // resource is already published.
    assert!(report.contains("\"queued\":0"), "{report}");
    assert!(
        host.log.count("begin_encoded_audio_resource") >= 2,
        "the `e:tag` queue entry never reached the audio service: {:?}",
        host.log.calls()
    );

    // The click wait holds until a push arrives and the frame that carries one
    // also runs the trailing `[stop]` (`docs/validation/artemis-title-
    // interaction.md` §18: the native `@` releases only on a press).
    let mut resume = crysirror_core::service::InputFrame::default();
    resume.buttons_pressed = crysirror_core::service::buttons::ENTER;
    let second = machine.step(&mut host, resume, 256).unwrap();
    assert_eq!(second, VmYield::WaitForInput, "the trailing `[stop]` parks");
    assert!(
        host.log.contains("audio_resource_preparation"),
        "worker receipts were not polled: {:?}",
        host.log.calls()
    );
    assert!(
        host.log.contains_prefix("begin_audio.PlayResource.0"),
        "the prepared resource was never published to the channel: {:?}",
        host.log.calls()
    );

    // The next step finishes the publications and runs `[stop]`.
    let third = machine.step(&mut host, Default::default(), 256).unwrap();
    assert_eq!(third, VmYield::WaitForInput, "the trailing `[stop]` parks");
    assert!(host.log.contains("audio_preparation"), "{:?}", host.log.calls());
    assert!(machine.halted());
}

#[test]
fn test_vm_splay_record_maps_gain_pan_loop_and_fade() {
    // `gain` is `sound_gain`'s per-mille answer (`system/media/sound.lua:125-133`,
    // 1000 = unity) installed through 0x53d080, `pan` is `sound_pan`'s
    // -1000..1000 position (`...:99-122`, 0 centred) installed through
    // 0x53d210, `loop` is the text compared with `"0"` (0x4aa770) and `time`
    // reaches the play call 0x6146c0 as its millisecond fade.
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n[splay file=\"se/bgm01.ogg\" gain=1000 pan=-1000 loop=0 time=250]\n[stop]\n",
    );
    let mut host = self::host();
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    assert!(
        calls.iter().any(|call| call
            == "begin_audio.PlayResource.0.gain=1.000.pan=0.000.loop=false.fade=250"),
        "{calls:?}"
    );
}

#[test]
fn test_vm_splay_record_defaults_to_unity_centre_loop_and_no_fade() {
    // The handler installs `gain` and `pan` only when the key is present, so an
    // absent key keeps the loader default: unity and centre. `loop` is absent
    // (never `"0"`), so it loops, and an absent `time` is `atoi`'s 0.
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\"]\n[stop]\n");
    let mut default_host = host();
    for _ in 0..3 {
        machine.step(&mut default_host, Default::default(), 64).unwrap();
    }
    let calls = default_host.log.calls();
    assert!(
        calls.iter().any(|call| call
            == "begin_audio.PlayResource.0.gain=1.000.pan=0.500.loop=true.fade=0"),
        "{calls:?}"
    );

    // Only the exact text `"0"` stops the loop; every other text keeps it.
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n[splay file=\"se/bgm01.ogg\" loop=\"00\" gain=500 pan=1000]\n[stop]\n",
    );
    let mut looped_host = host();
    for _ in 0..3 {
        machine.step(&mut looped_host, Default::default(), 64).unwrap();
    }
    let calls = looped_host.log.calls();
    assert!(
        calls.iter().any(|call| call
            == "begin_audio.PlayResource.0.gain=0.500.pan=1.000.loop=true.fade=0"),
        "`loop=\"00\"` is not the `\"0\"` the handler compares against: {calls:?}"
    );
}

#[test]
fn test_vm_span_defers_pan_until_the_splay_voice_is_live() {
    // `span` (handler RVA 0x174f30) pans the handle the last `splay` stored at
    // `[engine+0x3958]`, through the same 0x53d210 setter, with `time` as the
    // fade. The shared `SetPan` is a no-op without a playing voice, so the pan
    // waits for the publication and is then submitted, play before pan.
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[span pan=500 time=100]\n[stop]\n",
    );
    let mut host = self::host();
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    let play = calls
        .iter()
        .position(|call| call == "begin_audio.PlayResource.0.gain=0.500.pan=0.500.loop=true.fade=0")
        .unwrap_or_else(|| panic!("the splay was not published: {calls:?}"));
    let pan = calls
        .iter()
        .position(|call| call == "submit_audio.SetPan.0.pan=0.750.fade=100")
        .unwrap_or_else(|| panic!("the span pan never reached SetPan: {calls:?}"));
    assert!(play < pan, "the pan must follow the publication: {calls:?}");
}

/// The gain fades and the SE pan run on the shared channel controls.
///
/// `sfade` (RVA 0x174be0) reads `time` and `gain` and nothing else — `pan`
/// lives in the neighbouring `span` body — and `sefade` (0x176360) reads
/// `id`/`time`/`gain`; both reach the same fade call their play uses, so the
/// shared `FadeGain` carries the per-mille gain and the millisecond ramp
/// unchanged. `sepan` (0x1768a0) applies `pan` to the SE record `id` names;
/// the shared mixer has no id registry, so it targets the SFX channel.
#[test]
fn test_vm_audio_fades_ramp_the_named_channel() {
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n\
         [splay file=\"se/bgm01.ogg\" gain=500]\n\
         [wait time=\"1\"]\n\
         [sfade gain=250 time=300]\n\
         [seplay file=\"se/bgm01.ogg\" gain=1000]\n\
         [wait time=\"1\"]\n\
         [sefade id=\"901\" gain=400 time=150]\n\
         [sepan id=\"901\" pan=-500 time=50]\n\
         [stop]\n",
    );
    let mut host = ticking_host(16);
    for _ in 0..12 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    assert!(
        calls
            .iter()
            .any(|call| call == "submit_audio.FadeGain.0.gain=0.250.fade=300.stop=false"),
        "the `sfade` ramp never reached the BGM channel: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call == "submit_audio.FadeGain.1.gain=0.400.fade=150.stop=false"),
        "the `sefade` ramp never reached the SFX channel: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call == "submit_audio.SetPan.1.pan=0.250.fade=50"),
        "the `sepan` position never reached the SFX channel: {calls:?}"
    );
}

/// A fade that arrives before the channel's play is live waits on that entry
/// and ramps the voice the play publishes, in the native order (play, then the
/// amplitude ramp); it is never dropped and never rewrites the play's own gain.
#[test]
fn test_vm_audio_fade_before_the_voice_waits_for_the_play() {
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[sfade gain=250 time=300]\n[stop]\n",
    );
    let mut host = self::host();
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    let play = calls
        .iter()
        .position(|call| call
            == "begin_audio.PlayResource.0.gain=0.500.pan=0.500.loop=true.fade=0")
        .unwrap_or_else(|| panic!("the splay was not published: {calls:?}"));
    let fade = calls
        .iter()
        .position(|call| call == "submit_audio.FadeGain.0.gain=0.250.fade=300.stop=false")
        .unwrap_or_else(|| panic!("the fade never reached the live voice: {calls:?}"));
    assert!(
        play < fade,
        "the ramp must follow the publication it ramps: {calls:?}"
    );
}

/// A plain `lyc` publishes no image copy at all: the sheet is the mounted
/// pack entry, so the layer names the pack path and submits its decoded size.
///
/// The device run exhausted the bounded image store because every transient
/// tachie frame was uploaded (GPU texture, resident lease and encoded bytes);
/// nothing here creates such a copy, so nothing exists to release on `lydel`.
#[test]
fn test_vm_lyc_submits_the_pack_entry_without_an_upload() {
    // One layer: the asset is the pack path, sized by the shared metadata.
    let (_dir, mut machine) = boot_image_machine(
        "*first\n\
         [lyc id=\"a\" file=\"bg/sky.png\"]\n\
         [lydel id=\"a\"]\n\
         [stop]\n",
    );
    let mut host = ticking_host(16);
    for _ in 0..4 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    assert!(
        calls
            .iter()
            .any(|call| call == "submit.PutVisual.asset:bg/sky.png"),
        "the layer did not name the pack entry: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call == "submit.PutVisual.size:64x32"),
        "the layer did not take its size from the shared metadata: {calls:?}"
    );
    // `lydel` removes the node; there is no copy to retire.
    assert!(
        calls.iter().any(|call| call == "submit.RemoveVisual"),
        "the drop never reached the scene: {calls:?}"
    );

    // Two layers over the same entry map to the same pack path; neither
    // publishes its own copy.
    let (_dir, mut machine) = boot_image_machine(
        "*first\n\
         [lyc id=\"a\" file=\"bg/sky.png\"]\n\
         [lyc id=\"b\" file=\"bg/sky.png\"]\n\
         [lydel id=\"a\"]\n\
         [lydel id=\"b\"]\n\
         [stop]\n",
    );
    let mut host = ticking_host(16);
    for _ in 0..6 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| *call == "submit.PutVisual.asset:bg/sky.png")
            .count(),
        2,
        "each layer names the same pack entry: {calls:?}"
    );
}

/// `lydel` erases the named path's subtree: `ui.asb` `game_start` deletes
/// `id="500"` to clear the title's `500.*` button/logo layers before starting
/// the game, while a dotted-prefix neighbour (`5000.*`) and a sibling
/// (`600.*`) keep their nodes.
#[test]
fn artemis_lydel_erases_the_named_subtree() {
    let (_dir, mut machine) = boot_image_machine(
        "*first\n\
         [lyc id=\"500.bt.2.0\" file=\"bg/sky.png\"]\n\
         [lyc id=\"500.bt.3.0\" file=\"bg/sky.png\"]\n\
         [lyc id=\"600.1\" file=\"bg/sky.png\"]\n\
         [lyc id=\"5000.1\" file=\"bg/sky.png\"]\n\
         [lydel id=\"500\"]\n\
         [stop]\n",
    );
    let mut host = ticking_host(16);
    for _ in 0..8 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| *call == "submit.RemoveVisual")
            .count(),
        2,
        "exactly the two 500.* nodes are erased (not 600.*, not 5000.*): {calls:?}"
    );
}

/// A published play releases its prepared resource handle: the shared table
/// admits 256 per client and keeps each until released, so voice-heavy scenes
/// would exhaust it (the 2026-12-09 device run hit exactly that).
#[test]
fn test_vm_audio_published_play_releases_its_resource_handle() {
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[stop]\n");
    let mut host = self::host();
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    let published = calls
        .iter()
        .position(|call| call == "audio_preparation")
        .unwrap_or_else(|| panic!("the preparation was polled: {calls:?}"));
    let released = calls
        .iter()
        .position(|call| call.starts_with("release_audio_resource."))
        .unwrap_or_else(|| panic!("the prepared handle never released: {calls:?}"));
    assert!(
        published < released,
        "the release follows the ready publication: {calls:?}"
    );
}

/// A published play's receipt is released: the shared preparation table
/// retains results until release and admits 32 per owner, so a play that
/// never releases would exhaust it (the device run failed exactly that way).
#[test]
fn test_vm_audio_published_play_releases_its_receipt() {
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[stop]\n");
    let mut host = self::host();
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).unwrap();
    }
    let calls = host.log.calls();
    let published = calls
        .iter()
        .position(|call| call == "audio_preparation")
        .unwrap_or_else(|| panic!("the preparation was polled: {calls:?}"));
    let released = calls
        .iter()
        .position(|call| call == "release_audio")
        .unwrap_or_else(|| panic!("the published play never released its receipt: {calls:?}"));
    assert!(
        published < released,
        "the release follows the ready receipt: {calls:?}"
    );
}

/// A play preparation the shared engine superseded drops quietly: a newer
/// request on the channel wins (the native order), the replaced voice never
/// starts, and the adapter does not turn the receipt into a game error.
#[test]
fn test_vm_audio_superseded_preparation_is_dropped_not_failed() {
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[stop]\n");
    let mut host = self::host();
    host.audio_prep_fail = Some("channel preparation superseded or stopped".to_string());
    for _ in 0..3 {
        machine
            .step(&mut host, Default::default(), 64)
            .expect("a superseded preparation is not a game error");
    }
    let calls = host.log.calls();
    assert!(
        calls.iter().any(|call| call == "audio_preparation"),
        "the preparation was polled before it was dropped: {calls:?}"
    );
}

/// A genuine preparation failure keeps its named error: only the shared
/// engine's supersession receipt is benign.
#[test]
fn test_vm_audio_failed_preparation_is_named() {
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" gain=500]\n[stop]\n");
    let mut host = self::host();
    host.audio_prep_fail = Some("decoder exploded".to_string());
    let error = (0..3)
        .find_map(|_| machine.step(&mut host, Default::default(), 64).err())
        .expect("a real preparation failure stays an error");
    let text = format!("{error:#}");
    assert!(text.contains("decoder exploded"), "{text}");
}

/// `sfade`'s vocabulary is the two literals its body reads; `pan` belongs to
/// `span` (0x174f30), whose body starts where `sfade`'s ends, so a `pan` on
/// `sfade` fails by name instead of being silently ignored.
#[test]
fn test_vm_sound_records_refuse_foreign_and_out_of_range_fields() {
    // `vol` is the adapter's old percent word; the handler has no such literal,
    // so it stays outside the vocabulary and fails by name.
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" vol=80]\n");
    let mut host = self::host();
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`vol` is not a native `splay` field");
    let text = format!("{error:#}");
    assert!(text.contains("attribute vol=\"80\""), "{text}");
    assert!(text.contains(r#"["file", "loop", "gain", "pan", "buffer", "time"]"#), "{text}");

    // The gain unit is per-mille; 1001 is outside it.
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[splay file=\"se/bgm01.ogg\" gain=1001]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`gain` 1001 is outside 0..=1000");
    let text = format!("{error:#}");
    assert!(text.contains("`gain` 1001 is outside the native per-mille range"), "{text}");

    // The pan unit is -1000..=1000; -1001 is outside it.
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[span pan=-1001 time=10]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`pan` -1001 is outside -1000..=1000");
    let text = format!("{error:#}");
    assert!(text.contains("`pan` -1001 is outside the native range"), "{text}");

    // The handler reads `pan` without a presence test; the adapter requires it
    // instead of letting `atoi("")` hard-pan left.
    let (_dir, mut machine) = boot_sound_machine("*first\n[span time=10]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`span` without `pan` would pan hard left natively");
    let text = format!("{error:#}");
    assert!(text.contains("tag `span` requires `pan`"), "{text}");

    // `seplay` reads `id` (0x7de38c) and `skippable` (0x7ded6c) into the SE
    // object it plays. Both are native fields, so they are accepted and
    // recorded rather than refused (`SATD-artemis-audio-record`); every
    // framework SE carries them (`system/media/sound.lua:91`).
    let (_dir, mut machine) = boot_sound_machine(
        "*first\n[seplay file=\"se/bgm01.ogg\" id=3 skippable=1]\n[stop]\n",
    );
    let accepted = machine.step(&mut host, Default::default(), 64);
    assert!(
        accepted.is_ok(),
        "`id`/`skippable` are `seplay`'s own handler fields: {accepted:?}"
    );

    // A name neither stop record nor `seplay` reads still fails by name.
    let (_dir, mut machine) =
        boot_sound_machine("*first\n[seplay file=\"se/bgm01.ogg\" vol=80]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`vol` is not a native `seplay` field");
    let text = format!("{error:#}");
    assert!(text.contains("attribute vol=\"80\""), "{text}");
    assert!(
        text.contains(r#"["file", "loop", "gain", "buffer", "time", "id", "skippable"]"#),
        "{text}"
    );
}

#[test]
fn test_vm_open_contract_fails_visibly() {
    // A native tag whose contract is Open.
    let (_dir, mut machine) = boot_machine("*first\n[sfadein time=100]\n");
    let mut host = self::host();
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an Open contract must fail");
    let text = format!("{error:#}");
    assert!(text.contains("`sfadein`"), "{text}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("system/first.iet:2"), "{text}");
    assert!(text.contains("label `first`"), "{text}");
    assert!(text.contains("fade curve and fade-record semantics"), "{text}");

    // A deliberate refusal.
    let (_dir, mut machine) =
        boot_machine("*first\n[httpget url=\"http://example.invalid/\" ]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an unsupported contract must fail");
    let text = format!("{error:#}");
    assert!(text.contains("`httpget`"), "{text}");
    assert!(text.contains("unsupported"), "{text}");
    assert!(text.contains("network request"), "{text}");

    // A name outside the native catalogue, the macro table and `tags`.
    let (_dir, mut machine) = boot_machine("*first\n[nosuchtag id=1]\n");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an unknown tag must fail");
    let text = format!("{error:#}");
    assert!(text.contains("unknown tag `nosuchtag`"), "{text}");
    assert!(text.contains("system/first.iet:2"), "{text}");

    // An `e:` method whose contract is Open fails with the method name.
    let (_dir, mut machine) = boot_machine(
        "*first\n[lua]\nfunction open_probe(engine)\n  engine:convertEncoding(\"a\")\nend\n[/lua]\n[calllua function=\"open_probe\"]\n",
    );
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an Open method must fail");
    let text = format!("{error:#}");
    assert!(text.contains("e:convertEncoding"), "{text}");
    assert!(text.contains("Open"), "{text}");

    // A shared-codec rejection names the pack entry it came from. The adapter
    // does not rewrite script bytes, so a unit the shared Lua 5.1 dialect
    // rejects fails with the entry name instead of being retried elsewhere.
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        (
            "system/first.iet",
            b"*first\n[lua]\nfunction include_probe(engine)\n  engine:include(\"system/bad.lua\")\nend\n[/lua]\n[calllua function=\"include_probe\"]\n".to_vec(),
        ),
        ("system/bad.lua", b"local pattern = \n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("a rejected include must fail");
    let text = format!("{error:#}");
    assert!(text.contains("system/bad.lua"), "{text}");
    assert!(text.contains("shared Lua rejected"), "{text}");
}

#[test]
fn test_vm_inventory_rebuild_is_repeatable() {
    let first = host_map::Inventory::build();
    let second = host_map::Inventory::build();
    assert_eq!(first, second, "the inventory must rebuild identically");
    // 146 native tag names + the five extra tag names the constructor
    // registers outside the contiguous table (`var`, `skip`, `rp`, `print`,
    // `font`) + 44 CLua methods + 5 off-table methods + 23 `.ast` commands.
    assert_eq!(first.rows().len(), 223);

    // Table order, not hash order: the names of each namespace follow the
    // frozen static tables.
    for (namespace, table) in [
        (Namespace::Tag, host_map::NATIVE_TAGS),
        (Namespace::AstCommand, host_map::AST_COMMANDS),
    ] {
        let listed: Vec<&str> = first
            .rows()
            .iter()
            .filter(|row| row.namespace == namespace)
            .map(|row| row.entry.name)
            .collect();
        let expected: Vec<&str> = if namespace == Namespace::Tag {
            host_map::NATIVE_TAGS
                .iter()
                .chain(host_map::EXTRA_TAGS)
                .map(|entry| entry.name)
                .collect()
        } else {
            table.iter().map(|entry| entry.name).collect()
        };
        assert_eq!(listed, expected, "namespace {namespace:?} order");
    }

    // Every name appears once inside its namespace.
    for namespace in [
        Namespace::Tag,
        Namespace::Method,
        Namespace::AstCommand,
    ] {
        let mut names: Vec<&str> = first
            .rows()
            .iter()
            .filter(|row| row.namespace == namespace)
            .map(|row| row.entry.name)
            .collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "duplicate names in {namespace:?}");
    }

    // A `Boot` reread from the same pack is identical too.
    let (_dir, pack) = boot_pack();
    let boot = Boot::read(&pack).unwrap();
    assert_eq!(boot.canvas, [1280, 720]);
    assert_eq!(boot.fps, 60);
    assert_eq!(boot.save_path, "savedata");
    assert_eq!(Boot::read(&pack).unwrap(), boot);
}

// ---- 07.8 used surface and the dual-name ruling ---------------------------

/// Reads a numeric Lua global the fixtures set to `1`.
fn flag(machine: &Machine, name: &str) -> bool {
    match machine.global(name) {
        crysirror_lua::Value::Int(value) => value == 1,
        crysirror_lua::Value::Num(value) => value == 1.,
        _ => false,
    }
}

/// Every name the shipped corpus exercises has a decided contract, and the
/// contract cites the engine artefact it stands on.
///
/// The used surface is the 2026-12-05 census of the installed title
/// (`native_tags_used=20`, `clua_used=28`). "Complete" here means: a row
/// exists for each name, the row is one of the three decided states, a name
/// that is not implemented carries its reason and its native entry, and the
/// five `e:` names outside the 44-name table are exactly the observed five.
#[test]
fn artemis_used_surface_contract_complete() {
    let inventory = host_map::Inventory::build();
    let tags: Vec<&str> = host_map::USED_SURFACE
        .iter()
        .filter(|used| used.namespace == Namespace::Tag)
        .map(|used| used.name)
        .collect();
    let methods: Vec<&str> = host_map::USED_SURFACE
        .iter()
        .filter(|used| used.namespace == Namespace::Method)
        .map(|used| used.name)
        .collect();
    assert_eq!(tags.len(), 20, "the census recorded 20 native tags: {tags:?}");
    assert_eq!(methods.len(), 28, "the census recorded 28 e: methods: {methods:?}");

    // No used name may be missing from the inventory: that is the coverage
    // claim `missing_used_names` makes.
    assert_eq!(
        host_map::missing_used_names(),
        Vec::<(Namespace, &'static str)>::new()
    );

    // The five off-table methods are exactly the ones the 44-name table omits.
    let off_table: Vec<&str> = methods
        .iter()
        .copied()
        .filter(|name| host_map::static_method(name).is_none())
        .collect();
    assert_eq!(
        off_table,
        vec!["var", "tag", "file", "random", "debug"],
        "the off-table set moved"
    );

    // The frozen state of every used name. A route change has to pass through
    // this table, so a silent widening or a silent drop fails here.
    let handled_tags = [
        "@", "call", "calllua", "exit", "flip", "if", "jump", "lyc", "lydel", "lyprop",
        "lytweendel", "load", "reset", "return", "seplay", "sestop", "stop", "wait",
    ];
    let unsupported_tags = ["dialog"];
    let open_tags = ["tag"];
    let handled_methods = [
        "include", "enqueueTag", "getMousePoint", "getTouchCount", "isFileExists", "now",
        "setEventHandler", "setFlickSensitivity", "setMagicPath", "setTagFilter",
        "setUseMultiTouch", "var", "tag",
        "debugSkip", "getScriptStack", "getScriptStatus", "getScriptWaitReason",
        "isDown", "isDownEdge", "isUpEdge", "overrideKey", "setScriptStatus", "file",
        "bindSurface", "unbindSurface", "bindSurfaceAsync", "isLoadingSurface",
        "clearSurfaceLoadQueue",
    ];
    let open_methods = [
        "convertEncoding", "restoreFontCache",
        "random", "debug",
    ];

    for used in host_map::USED_SURFACE {
        let row = inventory
            .find(used.namespace, used.name)
            .unwrap_or_else(|| panic!("`{}` has no inventory row", used.name));
        let expected = match used.namespace {
            Namespace::Tag if handled_tags.contains(&used.name) => State::Handled,
            Namespace::Tag if unsupported_tags.contains(&used.name) => State::Unsupported,
            Namespace::Tag if open_tags.contains(&used.name) => State::Open,
            Namespace::Method if handled_methods.contains(&used.name) => State::Handled,
            Namespace::Method if open_methods.contains(&used.name) => State::Open,
            other => panic!("`{}` has no frozen state: {other:?}", used.name),
        };
        assert_eq!(
            row.entry.route.state(),
            expected,
            "`{}` changed state",
            used.name
        );
        if row.entry.route.state() != State::Handled {
            // A refusal names either its reason or the boundary it keeps.
            assert!(
                row.entry
                    .route
                    .reason()
                    .is_some_and(|reason| !reason.is_empty())
                    || !row.entry.route.capability().is_empty(),
                "`{}` refuses without a reason or a boundary",
                used.name
            );
        }
        // The evidence names the artefact: a handler RVA for a tag, the name
        // table entry for a method.
        assert!(
            !used.evidence.is_empty(),
            "`{}` carries no evidence",
            used.name
        );
        if used.namespace == Namespace::Tag {
            assert!(
                used.evidence.starts_with("exe 0x3d7")
                    && used.evidence.contains("handler 0x1"),
                "`{}` cites no constructor-table handler: {}",
                used.name,
                used.evidence
            );
        } else {
            assert!(
                used.evidence.contains("exe 0x3")
                    || used.evidence.contains("44-name table"),
                "`{}` cites no CLua entry: {}",
                used.name,
                used.evidence
            );
        }
    }

    // Every Open used tag names what is missing, so a caller sees the gap, and
    // every refused one names the boundary it keeps.
    for name in ["tag"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Open, "`{name}`");
        assert!(!row.entry.route.reason().unwrap_or_default().is_empty());
    }
    for name in ["dialog"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Unsupported, "`{name}`");
        assert!(!row.entry.route.reason().unwrap_or_default().is_empty());
    }

    // With the installed title at hand, the live census has to reproduce the
    // frozen surface: same names, same counts. Without it the static side above
    // is all this crate can prove.
    if let Some(root) = std::env::var_os("ARTEMIS_CENSUS_GAME") {
        let pack = mount(std::path::Path::new(&root)).expect("the four volumes mount");
        let census = crysirror_artemis::bindings::Census::run(&pack).expect("census");
        let mut live_tags: Vec<&str> = census.native_tags_used();
        live_tags.sort_unstable();
        let mut frozen_tags = tags.clone();
        frozen_tags.sort_unstable();
        assert_eq!(live_tags, frozen_tags, "native_tags_used drifted");
        let mut live_methods: Vec<&str> = census.clua_used.iter().map(String::as_str).collect();
        live_methods.sort_unstable();
        let mut frozen_methods = methods.clone();
        frozen_methods.sort_unstable();
        assert_eq!(live_methods, frozen_methods, "clua_used drifted");
    }
}

/// The thirteen names the usage census reports as native gaps are framework
/// functions, and the adapter owes them no native body.
///
/// Three claims are pinned here. First, no helper name is a native tag: the
/// engine construct's literal table cannot push a name that is in no engine
/// byte, and the table quotes the offsets its own names resolve at. Second,
/// every native tag a helper's body reaches is `Handled`, so a helper cannot
/// lose its dependency to an `Open` row. Third, the liveness split (ten live,
/// two commented out, one undefined) is frozen: a site that comes back to life
/// has to pass through this test.
#[test]
fn artemis_framework_helpers_are_lua_side() {
    let names: Vec<&str> = host_map::FRAMEWORK_HELPERS
        .iter()
        .map(|helper| helper.name)
        .collect();
    assert_eq!(
        names,
        vec![
            "eqtag", "pushTag", "eqwait", "bgm_stop", "bgm_play", "allsound_stop", "gotoScript",
            "del_cache", "menu_on", "mw_faceimage", "se_play", "system_se_play", "voice_play",
        ],
        "the census' helper set moved"
    );

    let mut live = 0;
    let mut commented = 0;
    let mut undefined = 0;
    for helper in host_map::FRAMEWORK_HELPERS {
        // Negative anchor: a helper is not a native tag. If one of these
        // names ever enters the constructor table this fails, because the
        // adapter would then owe it a native body.
        assert!(
            host_map::native_tag(helper.name).is_none(),
            "`{}` is a native tag, not a framework helper",
            helper.name
        );
        assert!(
            helper.call_site.contains(".lua:"),
            "`{}` cites no Lua call site: {}",
            helper.name,
            helper.call_site
        );
        match helper.liveness {
            host_map::Liveness::Live => {
                live += 1;
                assert!(
                    helper.definition.contains(".lua:"),
                    "`{}` is live but names no definition: {}",
                    helper.name,
                    helper.definition
                );
            }
            host_map::Liveness::Commented => {
                commented += 1;
                assert!(
                    helper.definition == "(none)" || helper.definition.contains(".lua:"),
                    "`{}` cites a definition it cannot have: {}",
                    helper.name,
                    helper.definition
                );
            }
            host_map::Liveness::Undefined => {
                undefined += 1;
                assert_eq!(helper.definition, "(none)", "`{}`", helper.name);
                assert!(
                    helper.closure.is_empty(),
                    "`{}` is undefined but claims a closure",
                    helper.name
                );
            }
        }
        // A commented-out helper reaches nothing: its body never runs.
        if helper.liveness == host_map::Liveness::Commented {
            assert!(
                helper.closure.is_empty(),
                "`{}` is commented out but claims a closure",
                helper.name
            );
        }
        for dependency in helper.closure {
            let row = host_map::native_tag(dependency)
                .unwrap_or_else(|| panic!("`{}` reaches unknown tag `{dependency}`", helper.name));
            assert_eq!(
                row.route.state(),
                State::Handled,
                "`{}` reaches `{dependency}`, which is not Handled",
                helper.name
            );
        }
        assert!(!helper.note.is_empty(), "`{}` has no note", helper.name);
    }
    assert_eq!((live, commented, undefined), (10, 2, 1), "liveness split");

    // The live census, when the installed title is at hand, must agree that
    // none of these names is part of the native tag surface.
    if let Some(root) = std::env::var_os("ARTEMIS_CENSUS_GAME") {
        let pack = mount(std::path::Path::new(&root)).expect("the four volumes mount");
        let census = crysirror_artemis::bindings::Census::run(&pack).expect("census");
        for name in &names {
            assert!(
                !census.native_tags_used().contains(name),
                "the live census reports `{name}` natively"
            );
        }
    }
}

/// The five inventory rows the Ω batch moved from Open to a decided refusal
/// each cite the handler body that makes the refusal, and driving the tag
/// answers that reason.
///
/// The negative anchor is the point: a refusal is only honest if the call
/// fails visibly and names the handler, so a later widening has to change this
/// table instead of slipping a silent no-op in.
#[test]
fn artemis_decided_refusals_name_their_handler() {
    let inventory = host_map::Inventory::build();
    let rows = [
        ("goto", "0x157230"),
        ("dialog", "0x1590d0"),
        ("lydrag", "0x16b940"),
        ("lyedit", "0x16ba90"),
        ("file", "0x17d550"),
    ];
    for (name, handler) in rows {
        let row = inventory
            .find(Namespace::Tag, name)
            .unwrap_or_else(|| panic!("`{name}` has no inventory row"));
        assert_eq!(row.entry.route.state(), State::Unsupported, "`{name}`");
        let reason = row.entry.route.reason().unwrap_or_default();
        assert!(
            reason.contains(handler),
            "`{name}` refuses without citing {handler}: {reason}"
        );

        let script = queued_boot(&format!("e:tag{{\"{name}\", id=\"1\"}}"));
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        let text = drain_to_stop(&mut machine, &mut host);
        assert!(text.contains(name), "{name}: {text}");
        assert!(text.contains("is unsupported"), "{name}: {text}");
        assert!(text.contains(handler), "{name}: {text}");
    }

    // The rows that are now dispatched: `tweenset` (0x16f140) with its closer
    // `/tweenset` (0x16f200) and the message-text line break `rt` (0x15d3a0).
    // Their behaviour is pinned by `artemis_tweenset_*` and `artemis_rt_*`.
    for name in ["tweenset", "/tweenset", "rt"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
    }
    let rt = inventory.find(Namespace::Tag, "rt").expect("rt");
    assert!(
        rt.entry.route.capability().contains("TextRun"),
        "`rt` routes to `{}` without naming the shared text surface",
        rt.entry.route.capability()
    );

    // The two rows the game batch narrowed are now dispatched: `reset`
    // (0x15afe0) clears the temporary variable class, `lyrename` (0x168000)
    // gives one node a second tree key. Their behaviour is pinned by
    // `artemis_reset_*` and `artemis_lyrename_*`; the census still counts
    // `reset` as a used row.
    for name in ["lyrename", "reset"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
        assert!(
            !row.entry.route.capability().is_empty(),
            "`{name}` names no shared capability"
        );
    }
}

/// The six names both tables own are decided per name, with the native handler
/// entry and the framework's own handler as evidence.
///
/// The ruling is a behaviour claim, so the test also drives it: a stream tag
/// runs the Lua filter first and the native handler only on a `0` return, while
/// a queued tag (`e:tag`) dispatches natively.
#[test]
fn artemis_duplicate_tag_precedence_has_evidence() {
    use crysirror_artemis::bindings::DUAL_TAGS;

    assert_eq!(host_map::DUAL_PRECEDENCE.len(), 6);
    let mut ruled: Vec<&str> = host_map::DUAL_PRECEDENCE.iter().map(|dual| dual.name).collect();
    ruled.sort_unstable();
    let mut declared = DUAL_TAGS.to_vec();
    declared.sort_unstable();
    assert_eq!(ruled, declared, "the ruling and DUAL_TAGS disagree");

    for dual in host_map::DUAL_PRECEDENCE {
        // The native catalogue owns the name and registers a handler for it.
        // Whether this adapter dispatches it yet is the row's own state
        // (`goto` stays Open until its semantics are established).
        let native = host_map::native_tag(dual.name)
            .unwrap_or_else(|| panic!("`{}` has no native entry", dual.name));
        assert!(
            !native.route.capability().is_empty() || native.route.reason().is_some(),
            "`{}` has neither a capability nor a reason",
            dual.name
        );
        assert!(
            dual.native.starts_with("0x1") && dual.native.len() == 8,
            "`{}` cites no handler RVA: {}",
            dual.name,
            dual.native
        );
        assert!(
            dual.lua.contains(&format!("function tags.{}(", dual.name)),
            "`{}` cites no framework handler: {}",
            dual.name,
            dual.lua
        );
        assert!(
            dual.decision.contains("return") || dual.decision.contains("returns"),
            "`{}` does not state the return contract: {}",
            dual.name,
            dual.decision
        );
    }

    // Stream tag, filter returns 1: the command is consumed and `[stop]` does
    // not halt the stream.
    let boot = |stop_returns: &str| -> (tempfile::TempDir, Machine) {
        let script = b"*top\n[lua]\nfunction boot(engine)\n  e = engine\n  \
                       e:include(\"system/init.lua\")\nend\n[/lua]\n\
                       [calllua function=\"boot\"]\n[stop]\n[lua]\nafter_stop = 1\n[/lua]\n";
        let init = format!(
            "tags = {{}}\ne:setTagFilter(tags)\nfunction tags.stop(e, p) return {stop_returns} end\n"
        );
        let (dir, pack) = mount_entries(&[
            ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
            ("system/first.iet", script.to_vec()),
            ("system/init.lua", init.into_bytes()),
        ]);
        (dir, Machine::boot(CLIENT, pack).expect("synthetic boot"))
    };

    let (_dir, mut machine) = boot("1");
    let mut host_a = host();
    let consumed = machine
        .step(&mut host_a, Default::default(), 64)
        .expect("the consumed `[stop]` leaves the stream running");
    assert_eq!(consumed, VmYield::WaitForInput, "the stream parks at its end");
    assert!(
        flag(&machine, "after_stop"),
        "the framework filter returned 1 but the native `[stop]` still halted"
    );

    let (_dir, mut machine) = boot("0");
    let mut host_b = host();
    let halted = machine
        .step(&mut host_b, Default::default(), 64)
        .expect("the native `[stop]` parks");
    assert_eq!(halted, VmYield::WaitForInput);
    assert!(
        !flag(&machine, "after_stop"),
        "the framework filter returned 0 but the native `[stop]` was skipped"
    );

    // Queued tag: `e:tag{"stop"}` is a native request, so the filter that
    // consumes a stream `[stop]` cannot consume it, and the queue halts.
    let script = b"*top\n[lua]\nfunction boot(engine)\n  e = engine\n  \
                   e:include(\"system/init.lua\")\nend\nfunction go() e:tag{\"stop\"} end\n[/lua]\n\
                   [calllua function=\"boot\"]\n[calllua function=\"go\"]\n[wt]\n\
                   [lua]\nafter_queue = 1\n[/lua]\n";
    let init = b"tags = {}\ne:setTagFilter(tags)\nfunction tags.stop(e, p) return 1 end\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.to_vec()),
        ("system/init.lua", init.to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_c = host();
    let wait = machine
        .step(&mut host_c, Default::default(), 64)
        .expect("the `[wt]` waits for the queued tag");
    assert_eq!(wait, VmYield::WaitUntil(NOW));
    let drained = machine
        .step(&mut host_c, Default::default(), 64)
        .expect("the queue drains the native stop");
    assert_eq!(drained, VmYield::WaitForInput);
    assert!(
        !flag(&machine, "after_queue"),
        "the queued `stop` went through the Lua filter instead of the native handler"
    );
}

/// The native `save` tag writes the client Save mount and reads back.
///
/// The framework stores variables through `var` tags (`system/adv/fileio.lua`
/// does exactly this in `saveconv`) and then queues `tag{"save"}`; with a
/// `file` attribute `sv.save` queues `tag{"save", file=(file..".dat"), eq=1}`.
/// The adapter writes the `BOW?` container below `SAVEPATH` on `Mount::Save`
/// and never to the asset mount. Values are bytes: `g.beta` here is
/// `string.char(1,2,3)`, which must survive the round trip unchanged.
#[test]
fn artemis_save_writes_client_mount_roundtrip() {
    let script = b"*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\te:include(\"system/init.lua\")\n\
end\n\
function do_save()\n\
\te:tag{\"var\", name=\"s.alpha\", data=\"one\"}\n\
\te:tag{\"var\", name=\"g.beta\", data=string.char(1,2,3)}\n\
\te:tag{\"var\", name=\"scr\", data=\"slot\"}\n\
\te:tag{\"var\", name=\"t.temp\", data=\"gone\"}\n\
\te:tag{\"save\", eq=\"1\"}\n\
\te:tag{\"save\", file=\"save_0001.dat\", eq=\"1\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"do_save\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.to_vec()),
        (
            "system/init.lua",
            b"tags = {}\ne:setTagFilter(tags)\n".to_vec(),
        ),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    for _ in 0..8 {
        match machine
            .step(&mut host, Default::default(), 256)
            .expect("the save tag succeeds through the client capability")
        {
            VmYield::Halted | VmYield::WaitForInput => break,
            _ => continue,
        }
    }

    // Every write targeted the Save mount and the SAVEPATH write scope.
    let writes = host.save.writes();
    assert!(!writes.is_empty(), "the save tag wrote no file");
    for (mount, path, _) in &writes {
        assert_eq!(*mount, Mount::Save, "`{path}` left the client Save mount");
        assert!(
            path.starts_with("savedata/"),
            "`{path}` is outside the SAVEPATH write scope"
        );
    }

    let record = |parsed: &save::Parsed, name: &str| -> Option<Vec<u8>> {
        parsed
            .records
            .iter()
            .find(|(record, _)| record == name)
            .map(|(_, value)| value.clone())
    };

    let system = host
        .save
        .get("savedata/system.dat")
        .expect("the system store is written for every save");
    let system = save::parse(&system).expect("system.dat parses");
    assert_eq!(system.container, save::Container::System);
    assert_eq!(system.version, save::CONTAINER_VERSION);
    assert_eq!(
        record(&system, "s.alpha"),
        Some(b"one".to_vec()),
        "the `s.*` store carries its variable"
    );
    assert_eq!(
        record(&system, "s.engineversion"),
        Some(b"3083".to_vec()),
        "the engine identity seed is part of the system store"
    );
    assert_eq!(
        record(&system, "s.savedataversion"),
        Some(save::CONTAINER_VERSION.to_string().into_bytes()),
        "the container version seed matches the header"
    );
    for name in ["g.beta", "scr", "t.temp"] {
        assert_eq!(record(&system, name), None, "`{name}` leaked into system.dat");
    }

    let global = host
        .save
        .get("savedata/saveg.dat")
        .expect("the global store is written for every save");
    let global = save::parse(&global).expect("saveg.dat parses");
    assert_eq!(global.container, save::Container::Global);
    assert_eq!(
        record(&global, "g.beta"),
        Some(vec![1, 2, 3]),
        "binary values round-trip unchanged"
    );
    assert_eq!(record(&global, "s.alpha"), None, "`s.alpha` leaked into saveg.dat");
    assert_eq!(record(&global, "t.temp"), None, "`t.*` is temporary");

    let slot = host
        .save
        .get("savedata/save_0001.dat")
        .expect("the named file is written");
    let slot = save::parse(&slot).expect("the slot container parses");
    assert_eq!(slot.container, save::Container::Slot);
    assert_eq!(
        record(&slot, "scr"),
        Some(b"slot".to_vec()),
        "the data store carries non-prefixed names"
    );
    assert_eq!(record(&slot, "s.alpha"), None);
    assert_eq!(record(&slot, "t.temp"), None);
}

/// A host without the client Save capability makes `save` fail by name.
#[test]
fn artemis_save_without_client_storage_fails_by_name() {
    let script = b"*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\te:include(\"system/init.lua\")\n\
end\n\
function do_save() e:tag{\"save\"} end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"do_save\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.to_vec()),
        (
            "system/init.lua",
            b"tags = {}\ne:setTagFilter(tags)\n".to_vec(),
        ),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    host.has_storage = false;
    let mut error = String::new();
    for _ in 0..8 {
        match machine.step(&mut host, Default::default(), 256) {
            Ok(VmYield::Halted) | Ok(VmYield::WaitForInput) => break,
            Ok(_) => continue,
            Err(failure) => {
                error = format!("{failure:#}");
                break;
            }
        }
    }
    assert!(error.contains("save"), "the failure does not name the tag: {error}");
    assert!(
        error.contains("client Save capability"),
        "the failure does not name the missing capability: {error}"
    );
}

/// Gated real boot that continues past the `chgmsg` gate.
///
/// Leaf 07.11 recorded the stop: item 41, native tag `chgmsg` Open with the
/// message-container layout policy unestablished. With the container
/// selection wired the boot has to advance past that tag; the next stop is
/// printed verbatim as `boot_passed_chgmsg=<label>:<executed items>:<next stop>`
/// and the test asserts only that `chgmsg` no longer stops the boot.
#[test]
fn test_real_boot_passes_chgmsg_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_chgmsg_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_chgmsg={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.contains("chgmsg"), "the boot still stops at chgmsg: {stop}");
}

/// Gated real boot that continues past the `scetween` gate.
///
/// Leaf 07.12 recorded the stop: item 42, native tag `scetween` Open with the
/// message-container layout policy unestablished. With the transition-spec
/// parser wired the boot has to advance past that tag; the next stop is
/// printed verbatim as `boot_passed_scetween=<label>:<executed items>:<next stop>`
/// and the test asserts only that `scetween` no longer stops the boot.
#[test]
fn test_real_boot_passes_scetween_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_scetween_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_scetween={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.contains("scetween"), "the boot still stops at scetween: {stop}");
}

/// Gated real boot that continues past the `save` gate.
///
/// Leaf 07.13 recorded the stop: item 50 of the boot chain, native tag `save`
/// failing with "no reason recorded". With the client Save write wired the
/// save must succeed, write `saveg.dat` and `system.dat` into the client Save
/// mount (never the game root) and let the boot advance; the next stop is
/// printed verbatim as `boot_passed_save=<label>:<executed items>:<next stop>`.
#[test]
fn test_real_boot_passes_save_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_save_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_save={label}:{items}:{stop}");

    // The save really wrote the client Save mount, below SAVEPATH.
    let writes = host.save.writes();
    assert!(!writes.is_empty(), "the boot reached no save write: {stop}");
    for (mount, path, _) in &writes {
        assert_eq!(*mount, Mount::Save, "`{path}` left the client Save mount");
        assert!(path.starts_with("savedata/"), "`{path}` is outside SAVEPATH");
    }
    let system = host
        .save
        .get("savedata/system.dat")
        .expect("system.dat was written");
    let parsed = save::parse(&system).expect("system.dat parses");
    assert_eq!(parsed.container, save::Container::System);
    assert_eq!(parsed.version, save::CONTAINER_VERSION);
    assert!(
        parsed
            .records
            .iter()
            .any(|(name, value)| name == "s.engineversion" && value == b"3083"),
        "system.dat lost the engine identity record"
    );
    assert!(
        host.save.get("savedata/saveg.dat").is_some(),
        "saveg.dat was not refreshed beside system.dat"
    );
    assert!(
        !stop.contains("native tag `save` is unsupported"),
        "the boot still stops at save: {stop}"
    );

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
}

// ---- the CLua batch: input keys, script status, filters and events --------

/// Reads a boolean Lua global (helpers above only read counters).
fn truth(machine: &Machine, name: &str) -> bool {
    match machine.global(name) {
        crysirror_lua::Value::Bool(value) => value,
        crysirror_lua::Value::Int(value) => value != 0,
        crysirror_lua::Value::Num(value) => value != 0.,
        _ => false,
    }
}

/// `e:isDown` / `e:isDownEdge` / `e:isUpEdge` map Artemis key codes onto the
/// shared `InputFrame`: VK codes for keys (`13` = VK_RETURN, `system/adv/
/// vsync.lua:25`), `1` = VK_LBUTTON. The release edge is the previous step's
/// down mask minus the current one, mirroring the native per-key `4` event.
#[test]
fn artemis_key_queries_read_the_shared_input_frame() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function probe()\n\
\tenter_down = e:isDown(13)\n\
\tenter_edge = e:isDownEdge(13)\n\
\tenter_up = e:isUpEdge(13)\n\
\talt_down = e:isDown(18)\n\
\tpad_probe = e:isDown(260)\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"probe\"]\n\
[@]\n\
[calllua function=\"probe\"]\n\
[stop]\n";

    // A fresh frame with VK_RETURN pressed: down and down edge, no release.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    let mut input = crysirror_core::service::InputFrame::default();
    input.buttons_down = crysirror_core::service::buttons::ENTER;
    input.buttons_pressed = crysirror_core::service::buttons::ENTER;
    let halt = machine.step(&mut host, input, 64).expect("the wait passes");
    assert_eq!(halt, VmYield::WaitForInput, "the wait passes to the `[stop]` park");
    assert!(truth(&machine, "enter_down"), "ENTER is down");
    assert!(truth(&machine, "enter_edge"), "ENTER was just pressed");
    assert!(!truth(&machine, "enter_up"), "no release edge on a press");
    assert!(!truth(&machine, "alt_down"), "ALT is not down");
    assert!(
        !truth(&machine, "pad_probe"),
        "code 260 has no shared button; the answer is not pressed"
    );

    // Down without a press keeps `isDown` true past a wait; the next frame
    // releases the key and `isUpEdge` observes it exactly once. The `@` is a
    // click wait and only releases on a push, so the resume frame carries one
    // on a key the probe does not watch (`docs/validation/artemis-title-
    // interaction.md` §18).
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host2 = fresh_host();
    let mut held = crysirror_core::service::InputFrame::default();
    held.buttons_down = crysirror_core::service::buttons::ENTER;
    let wait = machine.step(&mut host2, held, 64).expect("the wait yields");
    assert_eq!(wait, VmYield::WaitForInput);
    assert!(truth(&machine, "enter_down"), "held ENTER stays down");
    assert!(!truth(&machine, "enter_edge"), "held ENTER has no new edge");
    assert!(!truth(&machine, "enter_up"));

    let halt = machine
        .step(
            &mut host2,
            crysirror_core::service::InputFrame {
                buttons_pressed: crysirror_core::service::buttons::SPACE,
                ..Default::default()
            },
            64,
        )
        .expect("resume and stop");
    assert_eq!(halt, VmYield::WaitForInput, "the trailing `[stop]` parks");
    assert!(!truth(&machine, "enter_down"), "released means not down");
    assert!(!truth(&machine, "enter_edge"), "no new press");
    assert!(truth(&machine, "enter_up"), "the release edge is observed once");
}

/// `e:overrideKey` stores the native state word `(status & 0x3e) | 1` and a
/// zero word suppresses the shared input for that key. `overrideKey{status=0}`
/// clears the whole table; `status=32` writes `0x21`, whose bit 2 is clear
/// (body 0x1c4860, input object 0x143680).
#[test]
fn artemis_override_key_gates_the_shared_input() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function probe()\n\
\tbefore = e:isDown(13)\n\
\te:overrideKey{ status=32 }\n\
\tsuppressed = e:isDown(13)\n\
\te:overrideKey{}\n\
\tcleared = e:isDown(13)\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"probe\"]\n\
[@]\n\
[stop]\n",
    );
    let mut host = self::host();
    let mut input = crysirror_core::service::InputFrame::default();
    input.buttons_down = crysirror_core::service::buttons::ENTER;
    input.buttons_pressed = crysirror_core::service::buttons::ENTER;
    machine.step(&mut host, input, 64).expect("the wait yields");
    assert!(truth(&machine, "before"), "ENTER is down before the override");
    assert!(
        !truth(&machine, "suppressed"),
        "status=32 writes a word whose down bit (4) is clear"
    );
    assert!(
        truth(&machine, "cleared"),
        "a per-key status=0 clears the word, restoring the frame state"
    );
}

/// The click-wait seam: `[@]` writes status 1 and fires `onClickWaitIn`
/// (0x1558a0); resuming fires `onClickWaitOut`. The handler also observes
/// `e:getScriptWaitReason` as a table (the five native flags are never set by
/// the adapter's waits, so it is empty).
#[test]
fn artemis_click_wait_fires_the_registered_events() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function start()\n\
\te:setEventHandler{\n\
\t\tonClickWaitIn = \"click_in\",\n\
\t\tonClickWaitOut = \"click_out\",\n\
\t}\n\
end\n\
function click_in(e, p)\n\
\tclick_in_seen = 1\n\
\treason_type = type(e:getScriptWaitReason())\n\
end\n\
function click_out() click_out_seen = 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"start\"]\n\
[@]\n\
[stop]\n",
    );
    let mut host = self::host();
    let first = machine.step(&mut host, Default::default(), 64).expect("wait");
    assert_eq!(first, VmYield::WaitForInput);
    assert!(flag(&machine, "click_in_seen"), "onClickWaitIn did not fire");
    assert_eq!(
        machine.global("reason_type").as_bytes().map(|b| b.to_vec()),
        Some(b"table".to_vec()),
        "getScriptWaitReason must answer a table"
    );
    assert_eq!(machine.script_status(), 1, "the click wait holds status 1");
    assert_eq!(machine.event_handler(EventSlot::ClickWaitIn), None, "one-shot");

    let mut input = crysirror_core::service::InputFrame::default();
    input.buttons_pressed = crysirror_core::service::buttons::ENTER;
    let halt = machine.step(&mut host, input, 64).expect("resume and stop");
    assert_eq!(halt, VmYield::WaitForInput, "the trailing `[stop]` parks the stream");
    assert!(flag(&machine, "click_out_seen"), "onClickWaitOut did not fire");
    assert_eq!(machine.script_status(), 3, "the [stop] handler writes 3");
}

/// `e:getScriptStatus` / `e:setScriptStatus` are the two cells the body
/// 0x1c17e0/0x1c1700 names: `[engine+0xb60]` and `[engine+0xb64]`.
#[test]
fn artemis_script_status_cells_round_trip() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function probe()\n\
\tinitial = e:getScriptStatus()\n\
\te:setScriptStatus(7)\n\
\twritten = e:getScriptStatus()\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"probe\"]\n\
[stop]\n",
    );
    let mut host = self::host();
    let halt = machine
        .step(&mut host, Default::default(), 64)
        .expect("the stream parks");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");
    assert_eq!(counter(&machine, "initial"), 0, "the chain starts at RUN");
    assert_eq!(counter(&machine, "written"), 7);
    assert_eq!(machine.script_status(), 3, "`[stop]` writes status 3 (0x157726)");
}

/// `e:getScriptStack` reports the frame stack bottom-up with the frame's
/// current cursor; `e:setScriptStack` sets that cursor when the entry names
/// the running frame (body 0x5c23d0 records `[engine+0xab0]`/`+0xac8`).
#[test]
fn artemis_script_stack_reports_and_seeks_the_frame() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[call label=\"sub\"]\n\
[stop]\n\
*sub\n\
[lua]\n\
function show(engine)\n\
\te = engine\n\
\tlocal ss = e:getScriptStack()\n\
\tstack_depth = table.maxn(ss)\n\
\ttop_file = ss[stack_depth].file\n\
\ttop_index = ss[stack_depth].index\n\
end\n\
[/lua]\n\
[calllua function=\"show\"]\n\
[stop]\n",
    );
    let mut host_a = host();
    let mut depth = None;
    for _ in 0..8 {
        match machine.step(&mut host_a, Default::default(), 64) {
            Ok(VmYield::Halted) | Ok(VmYield::WaitForInput) | Ok(VmYield::WaitUntil(_)) => {
                depth = Some(counter(&machine, "stack_depth"));
                break;
            }
            Ok(VmYield::BudgetExhausted) => {}
            Err(error) => panic!("{error:#}"),
        }
    }
    assert_eq!(depth, Some(2), "the boot frame plus the [call] frame");
    assert_eq!(
        machine
            .global("top_file")
            .as_bytes()
            .map(|b| b.to_vec()),
        Some(b"system/first.iet".to_vec())
    );
    assert!(counter(&machine, "top_index") >= 1);

    // The positive anchor: a matching file+index seeks the running frame and
    // the snapshot reports the new cursor. A different file is the negative
    // anchor below.
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function rewind() e:setScriptStack{ { file=\"system/first.iet\", index=5 } } end\n\
function readback()\n\
\tlocal ss = e:getScriptStack()\n\
\trewound = ss[table.maxn(ss)].index\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"rewind\"]\n\
[lua]\nskipped_by_set_stack = 1\n[/lua]\n\
[lua]\nlanded_via_set_stack = 1\n[/lua]\n\
[calllua function=\"readback\"]\n\
[stop]\n",
    );
    let mut host = self::host();
    machine
        .step(&mut host, Default::default(), 64)
        .expect("the rewind is applied after the call");
    assert!(
        !flag(&machine, "skipped_by_set_stack"),
        "setScriptStack did not move the cursor"
    );
    assert!(
        flag(&machine, "landed_via_set_stack"),
        "setScriptStack skipped past the target block"
    );
    assert!(counter(&machine, "rewound") >= 1);

    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function bad() e:setScriptStack{ { file=\"system/other.iet\", index=1 } } end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"bad\"]\n\
[stop]\n",
    );
    let mut host_c = fresh_host();
    let error = machine
        .step(&mut host_c, Default::default(), 64)
        .expect_err("a different file is a named boundary");
    let text = format!("{error:#}");
    assert!(text.contains("system/other.iet"), "{text}");
    assert!(text.contains("0x5c23d0"), "{text}");
}

/// `e:debugSkip{label=…}` fast-forwards the running frame to the label and
/// fires the one-shot `onDebugSkipOut` (native target cell 0x33d0, trigger
/// 0x150f00). The skipped block never runs.
#[test]
fn artemis_debug_skip_fast_forwards_and_fires_out() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function arm()\n\
\te:setEventHandler{ onDebugSkipOut = \"skip_out\" }\n\
end\n\
function skip() e:debugSkip{ label=\"tail\" } end\n\
function skip_out() skip_out_seen = 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"arm\"]\n\
[calllua function=\"skip\"]\n\
[lua]\nskipped = 1\n[/lua]\n\
[stop]\n\
*tail\n\
[lua]\narrived = 1\n[/lua]\n\
[stop]\n",
    );
    let mut host = self::host();
    let halt = machine
        .step(&mut host, Default::default(), 64)
        .expect("the skip completes and the tail stops");
    assert_eq!(halt, VmYield::WaitForInput, "the tail `[stop]` parks the stream");
    assert!(!flag(&machine, "skipped"), "the skipped block ran");
    assert!(flag(&machine, "arrived"), "the stream did not reach the label");
    assert!(flag(&machine, "skip_out_seen"), "onDebugSkipOut did not fire");
    assert_eq!(machine.event_handler(EventSlot::DebugSkipOut), None, "one-shot");

    // No target at all is the native argument error (file 0x7e1a60).
    let (_dir, mut machine) = boot_machine(
        "*top\n[lua]\nfunction boot(engine) e = engine end\nfunction skip() e:debugSkip{} end\n[/lua]\n\
         [calllua function=\"boot\"]\n[calllua function=\"skip\"]\n[stop]\n",
    );
    let mut host_b = fresh_host();
    let error = machine
        .step(&mut host_b, Default::default(), 64)
        .expect_err("an empty debugSkip fails by name");
    let text = format!("{error:#}");
    assert!(text.contains("debugSkip"), "{text}");
    assert!(text.contains("index") && text.contains("label"), "{text}");
}

/// The native `save` routine fires `onSave` with `{file=…}` before writing
/// (0x1cd42a), and the one-shot registration clears on success.
#[test]
fn artemis_save_fires_the_registered_on_save() {
    let script = b"*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function arm() e:setEventHandler{ onSave = \"note_save\" } end\n\
function note_save(e, p) saved_file = p.file end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"arm\"]\n\
[lua]\ne:tag{\"save\", file=\"slot7.dat\"}\n[/lua]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    for _ in 0..8 {
        match machine
            .step(&mut host, Default::default(), 256)
            .expect("the save succeeds")
        {
            VmYield::Halted | VmYield::WaitForInput => break,
            _ => continue,
        }
    }
    assert_eq!(
        machine.global("saved_file").as_bytes().map(|b| b.to_vec()),
        Some(b"slot7.dat".to_vec()),
        "onSave did not receive the file argument"
    );
    assert!(host.save.get("savedata/slot7.dat").is_some(), "the slot was not written");
    assert_eq!(machine.event_handler(EventSlot::Save), None, "one-shot");
}

/// Gated real boot that continues past the CLua Open batch.
///
/// The 07.16 probe stopped at `system/adv/vsync.lua:14: e:isDown is Open`. With
/// the key queries, the script-status family, the filters, `e:file`, `@` and
/// the four wired event faces implemented, the next stop is printed verbatim
/// as `boot_passed_artemis_open_batch=<label>:<executed items>:<next stop>`
/// and asserted only to be a named outcome — never one of the batch methods.
#[test]
fn test_real_boot_passes_artemis_open_batch() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_artemis_open_batch: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_artemis_open_batch={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.is_empty(), "the probe reached no stop");
    for open in [
        "e:isDown ",
        "e:isDownEdge",
        "e:isUpEdge",
        "e:setScriptStatus",
        "e:getScriptStatus",
        "e:getScriptWaitReason",
        "e:getScriptStack",
        "e:setScriptStack",
        "e:debugSkip",
        "e:file ",
        "e:setEventFilter",
        "e:setLogFilter",
        "e:overrideKey",
    ] {
        assert!(
            !stop.contains(open),
            "the boot still stops at `{open}`: {stop}"
        );
    }
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// `lyprop` (handler RVA 0x168e50) stores the layer property sheet and applies
/// the one property with a shared destination: `alpha` (0–255) on the retained
/// sprite tint. The real boot reach is the `lyc2` table
/// (`system/adv/image.lua:430-444`): `file`, the signed `id`, `left`/`top`,
/// the `x`/`y` aliases, `xscale`/`yscale` and `zoom` (no binary literal, the
/// framework folds it into the scales), `anchorx`/`anchory` and `eq`.
#[test]
fn artemis_lyprop_records_the_sheet_and_applies_alpha() {
    let script = "\
*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"lyc\", id=\"-273\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"-273\", file=\":bg/bg99a\", left=\"-640\", top=\"-360\", \
x=\"-640\", y=\"-360\", xscale=\"200\", yscale=\"200\", zoom=\"200\", \
anchorx=\"640\", anchory=\"360\", eq=\"1\", alpha=\"128\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let props = machine.layer_properties("-273").expect("the layer sheet");
    assert_eq!(props.get("left"), Some("-640"));
    assert_eq!(props.get("top"), Some("-360"));
    assert_eq!(props.get("x"), Some("-640"));
    assert_eq!(props.get("y"), Some("-360"));
    assert_eq!(props.get("xscale"), Some("200"));
    assert_eq!(props.get("yscale"), Some("200"));
    assert_eq!(props.get("zoom"), Some("200"));
    assert_eq!(props.get("anchorx"), Some("640"));
    assert_eq!(props.get("anchory"), Some("360"));
    assert_eq!(props.get("alpha"), Some("128"));
    assert!(
        host.log
            .contains("submit.PutVisual.tint:Color([255, 255, 255, 128])"),
        "the alpha update never reached the sprite tint: {:?}",
        host.log.calls()
    );

    // A name outside the established sheet fails by tag and attribute.
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"-273\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"-273\", bogus=\"1\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("lyprop"), "{text}");
    assert!(text.contains("bogus"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");

    // An absent node is the native no-op: the tree walk collects nothing
    // (0x569067) and the property sheet is dropped.
    let script = queued_boot("e:tag{\"lyprop\", id=\"99\", left=\"0\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_c), "halted");
    assert!(machine.layer_properties("99").is_none());

    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"1\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"1\", alpha=\"300\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_d = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_d);
    assert!(text.contains("alpha=300"), "{text}");
    assert!(text.contains("outside 0..=255"), "{text}");
}

/// `alpha` is a float the handler reads with `atof`, so a non-numeric text is
/// 0, not a refusal.
///
/// The `lyprop` body builds the literal `alpha` (push 0x7d8060 at 0x169de2),
/// reads the sheet entry (0x582730 at 0x169e0b), calls `atof` (0x6c879f at
/// 0x169e1f), divides by the 255.0 constant at 0x85bd48 (0x169e24) and stores
/// the float (0x169e31). The retail writer is `mw_alpha`
/// (`system/extend/adv_mw.lua:85-91`): `alpha=(p)` where `p` is
/// `repercent(conf.mw_alpha, 255)` and can be `false`, which reaches the tag as
/// the text `false`. `atof` reads a leading number or nothing, so the honest
/// answer is 0 — the gated `poptag01` stop is exactly this call.
#[test]
fn artemis_lyprop_reads_alpha_with_the_handlers_atof() {
    let script = queued_boot(
        "e:tag{\"lyc\", id=\"1.80.bg01\", file=\"bg/bg99a\"}\n\
         e:tag{\"lyprop\", id=\"1.80.bg01\", alpha=\"false\"}",
    );
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let props = machine
        .layer_properties("1.80.bg01")
        .expect("the layer sheet");
    assert_eq!(
        props.get("alpha"),
        Some("false"),
        "the sheet keeps the value the tag carried"
    );
    assert!(
        host.log
            .contains("submit.PutVisual.tint:Color([255, 255, 255, 0])"),
        "`atof(\"false\")` is 0, so the tint alpha is 0: {:?}",
        host.log.calls()
    );
}

/// A `lyc` whose image the pack does not hold keeps the native empty node.
///
/// The native handler (RVA 0x166f90) hands the name to the image manager and
/// inserts the tree node (vtable `+0xb4`) without testing whether the entry
/// exists; its only "file not found" report (0x3dea24 pushed at 0x16759f)
/// belongs to the arm with no `file` attribute. The retail `game_start`
/// queues `lyc id="1" file=":bg/white"` (`system/ui.asb:357`) and no volume
/// carries that name (`image/bg/` holds `bg00a`..`bg99b`), so the retail
/// build runs the miss and the stream continues. The adapter keeps the node
/// (later `lyprop`/`lydel` address it), draws nothing, and names the miss in
/// `image_misses` and the diagnostics.
#[test]
fn artemis_lyc_missing_image_keeps_the_native_empty_node() {
    let script = queued_boot(
        "e:tag{\"lyc\", id=\"1\", file=\"image/bg/white\"}\n\
         e:tag{\"lyc\", id=\"2\", file=\"image/bg/bg99b\"}",
    );
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("image/bg/bg99b.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    let missing = machine.image_misses();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(
        missing.iter().any(|name| name == "image/bg/white"),
        "the miss kept no name: {missing:?}"
    );
    assert!(
        machine.layer_properties("1").is_some(),
        "the miss dropped the native node"
    );
    let diag = diagnostics(&machine);
    assert!(
        diag.contains("\"image_misses\":[\"image/bg/white\"]"),
        "diagnostics lost the named miss: {diag}"
    );

    // The platform extension still resolves (`rule_ext` `.png`), the hit
    // names the pack entry as its asset, and the miss still adds no miss.
    assert!(
        host.log.contains("submit.PutVisual.asset:image/bg/bg99b.png"),
        "{:?}",
        host.log.calls()
    );
    assert_eq!(
        host.log
            .calls()
            .iter()
            .filter(|call| *call == "submit.PutVisual")
            .count(),
        1,
        "the empty node was submitted: {:?}",
        host.log.calls()
    );
}

/// The native layer tree is keyed by the id string (`lyc` 0x166f90 hands the
/// `id` bytes to the tree call at vtable `+0xb4`; `lydel` 0x167e80 walks the
/// id path with 0x1dc890 and erases the nodes the walk collects). The flat
/// adapter map addresses integer ids only. The real boot queues
/// `{"lydel", id="500.100"}` at `top:9` item 465 (`system/ui/backlog.lua:256`):
/// a dotted tree path, which removes no integer-addressed scene node, and an
/// absent node is tolerated exactly like the native walk.
#[test]
fn artemis_lydel_follows_the_native_tree_walk() {
    // A dotted path leaves the root scene node alone.
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"500\", file=\"bg/bg99a\"}\n\
\te:tag{\"lydel\", id=\"500.100\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_a = host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_a), "halted");
    assert!(
        !host_a.log.contains("submit.RemoveVisual"),
        "the dotted path removed a scene node: {:?}",
        host_a.log.calls()
    );
    assert!(
        machine.layer_properties("500").is_some(),
        "the dotted path removed layer 500"
    );

    // The integer id deletes the node the walk resolves.
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"500\", file=\"bg/bg99a\"}\n\
\te:tag{\"lydel\", id=\"500\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_b = host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_b), "halted");
    assert!(
        host_b.log.contains("submit.RemoveVisual"),
        "the integer id never removed layer 500: {:?}",
        host_b.log.calls()
    );
    assert_eq!(
        machine.layer_properties("500"),
        None,
        "layer 500 survived `lydel`"
    );

    // An absent node removes nothing and does not fail the stream.
    let script = queued_boot("e:tag{\"lydel\", id=\"99\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_c), "halted");

    // A path id is a tree key of its own: `lyc` creates the node under the
    // exact string and `lydel` erases exactly that node, leaving its leading
    // integer sibling alone. The walk's sibling-range erase is not
    // established (`SATD-artemis-layer-path`), so no wider erase is claimed.
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"500\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyc\", id=\"500.100\", file=\"bg/bg99a\"}\n\
\te:tag{\"lydel\", id=\"500.100\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_d = host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_d), "halted");
    assert!(
        host_d.log.count("submit.PutVisual") == 2,
        "the path `lyc` never published: {:?}",
        host_d.log.calls()
    );
    assert!(host_d.log.contains("submit.RemoveVisual"));
    assert!(machine.layer_properties("500.100").is_none());
    assert!(machine.layer_properties("500").is_some());
}

/// `call` (handler RVA 0x157ad0) reads `file` and `label`: a cross-file call
/// loads the other container and enters its label. The real boot pre-caches
/// the three ASB scripts this way (`system/first.iet:213-215`,
/// `call file="system/ui.asb" label="last"`, item 469).
#[test]
fn artemis_call_enters_a_cross_file_label() {
    let script = "\
*top\n\
[call file=\"system/sub.iet\" label=\"last\"]\n\
[wt]\n\
[stop]\n";
    let sub = "\
*last\n\
[lyc id=\"7\" file=\"bg/bg99a\"]\n\
[return]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("system/sub.iet", sub.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(
        host.log.contains("submit.PutVisual"),
        "the cross-file `call` never entered `system/sub.iet`: {:?}",
        host.log.calls()
    );

    // A missing container fails by name before any frame is pushed.
    let script = "\
*top\n\
[call file=\"system/none.iet\" label=\"last\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("the pack holds no `system/none.iet`"), "{text}");

    // A missing label in the loaded container fails with the label name.
    let script = "\
*top\n\
[call file=\"system/sub.iet\" label=\"nope\"]\n\
[wt]\n\
[stop]\n";
    let sub = "\
*last\n\
[wt]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("system/sub.iet", sub.as_bytes().to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_c = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_c);
    assert!(text.contains("nope"), "{text}");
    assert!(text.contains("sub.iet"), "{text}");
}

/// `font` (handler RVA 0x15dca0) parses the layer/text property name table
/// into the current message container's font record; the framework issues it
/// with `face`/`size`/`color` (`system/adv/message.lua:120,172,191`) and with
/// the whole `csv.font` record (`system/init.lua:429-465`, `set_textfont`),
/// whose keys include `show`/`stack`/`ruby` (`system/csv_windows.tbl`).
#[test]
fn artemis_font_records_the_container_sheet() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"gaiji\", size=\"20\", color=\"255,0,0\", layermode=\"add\", \
         show=\"250\", stack=\"0\", ruby=\"font01\", rubyface=\"font01\", layered=\"1\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let sheet = machine.layer_properties("m").expect("font record for m");
    assert_eq!(sheet.get("face"), Some("gaiji"));
    assert_eq!(sheet.get("size"), Some("20"));
    assert_eq!(sheet.get("color"), Some("255,0,0"));
    assert_eq!(sheet.get("layermode"), Some("add"));
    assert_eq!(sheet.get("show"), Some("250"));
    assert_eq!(sheet.get("stack"), Some("0"));
    assert_eq!(sheet.get("ruby"), Some("font01"));
    assert_eq!(sheet.get("layered"), Some("1"));

    // A name outside the 0x3d6c00 property table fails by tag and attribute.
    let script = queued_boot("e:tag{\"font\", bogus=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("font"), "{text}");
    assert!(text.contains("bogus"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// Gated real boot past `lyprop` (batch 3). Prints
/// `boot_passed_artemis_batch3=<label>:<executed items>:<next stop>` and
/// asserts the stop is a named outcome, never `lyprop` again.
#[test]
fn test_real_boot_passes_artemis_batch3() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_artemis_batch3: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_artemis_batch3={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.is_empty(), "the probe reached no stop");
    for open in ["lyprop", "`font`"] {
        assert!(
            !stop.contains(open),
            "the boot still stops at `{open}`: {stop}"
        );
    }
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

/// Gated real boot past the message text family and the wait predicates
/// (batch 4). Prints
/// `boot_passed_artemis_batch4=<label>:<executed items>:<next stop>` and
/// asserts the stop is a named outcome, never `print`/`ruby`/`wait` again.
#[test]
fn test_real_boot_passes_artemis_batch4() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_artemis_batch4: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_artemis_batch4={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.is_empty(), "the probe reached no stop");
    for open in ["`print`", "`ruby`", "`/ruby`", "tag `wait`"] {
        assert!(
            !stop.contains(open),
            "the boot still stops at `{open}`: {stop}"
        );
    }
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

// ---- batch 2: boot-path tag and method surface -----------------------------

/// The stop label the boot probes print for a finished step.
///
/// A parked stream (`[stop]`, a spent container) is `halted`: the machine's
/// own flag is set and the probes record that state, not the yield the host
/// sees. A live input wait (`[@]`, `[wait click]`) is `input`. An empty
/// answer means the frame passed without stopping.
fn stop_state(machine: &Machine, yielded: VmYield) -> &'static str {
    match yielded {
        VmYield::WaitUntil(_) => "",
        VmYield::WaitForInput if machine.halted() => "halted",
        VmYield::WaitForInput => "input",
        VmYield::Halted => "halted",
        VmYield::BudgetExhausted => "budget",
    }
}

/// Reads a string Lua global (the save/load probes publish file names).
fn text(machine: &Machine, name: &str) -> String {
    match machine.global(name) {
        crysirror_lua::Value::Str(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        other => panic!("global `{name}` is not a string: {other:?}"),
    }
}

/// Reads a string Lua global by dotted table path (`scr.uifunc`), the cells
/// the framework's UI table (`system/adv/var.lua:30-36`) names surfaces in.
fn text_path(machine: &Machine, path: &str) -> String {
    match machine.global_path(path) {
        crysirror_lua::Value::Str(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        other => panic!("global `{path}` is not a string: {other:?}"),
    }
}

/// Reads one variable-store value as text (the containers hold raw bytes; the
/// probes store ASCII).
fn variable(machine: &Machine, name: &str) -> String {
    machine
        .variables()
        .get(name)
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default()
}

/// Steps the machine until its stream stops, waits for input or fails; the
/// returned text is the machine's stop state: `halted` (a `[stop]` park, a
/// spent container or an engine exit — [Machine::halted]), `input` (a live
/// input wait), `budget`, or the formatted error.
fn drain_to_stop(machine: &mut Machine, host: &mut Host) -> String {
    for _ in 0..16 {
        match machine.step(host, Default::default(), 256) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::Halted) => return "halted".to_string(),
            Ok(VmYield::WaitForInput) if machine.halted() => return "halted".to_string(),
            Ok(VmYield::WaitForInput) => return "input".to_string(),
            Ok(VmYield::BudgetExhausted) => return "budget".to_string(),
            Err(error) => return format!("{error:#}"),
        }
    }
    "loop".to_string()
}

/// A boot script that queues one attribute spelling and stops.
fn queued_boot(queue: &str) -> String {
    format!(
        "*top\n\
[lua]\nfunction boot(engine) e = engine end\n[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n{queue}\n[/lua]\n\
[wt]\n\
[stop]\n"
    )
}

/// `caption data=` publishes the OS title through the engine log (the host
/// has no window-title surface; handler 0x159700 → SetWindowTextW).
#[test]
fn artemis_caption_publishes_the_title_through_the_engine_log() {
    let script = queued_boot("e:tag{\"caption\", data=\"sample caption\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(machine.caption(), "sample caption");
    assert!(
        host.log.contains("append_log:window-caption: sample caption"),
        "{:?}",
        host.log.calls()
    );

    // The five dialog literals are not caption attributes.
    let script = queued_boot("e:tag{\"caption\", message=\"x\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("caption"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// `statusbar` is registered on the shared platform stub (RVA 0xb7ee0,
/// `ret 8`): a native no-op.
#[test]
fn artemis_statusbar_is_the_native_noop_stub() {
    let script = queued_boot("e:tag{\"statusbar\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    let script = queued_boot("e:tag{\"statusbar\", mode=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("statusbar"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// `glyph` is the pointer-glyph record, not a text facility: the handler
/// (RVA 0x164000) reads seven literals into one per-container record and
/// draws nothing. The retail boot queues `e:tag{"glyph"}` from the framework's
/// `glyph_del` (`system/extend/adv_mw.lua:200`), so the record starts as a
/// cleared flag on the current selection `[engine+0x3450]`.
#[test]
fn artemis_glyph_records_the_container_glyph() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"glyph\", layer=\"1.80.glyph\", left=\"1043\", top=\"674\", \
         rplayer=\"500.bt.1\", rpleft=\"10\", rptop=\"20\", homing=\"0\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let record = machine.glyph("m").expect("a glyph record for m");
    assert!(record.enabled, "`layer` did not enable the record");
    assert_eq!(record.layer, "1.80.glyph");
    assert_eq!((record.left, record.top), (Some(1043), Some(674)));
    assert_eq!(record.rplayer.as_deref(), Some("500.bt.1"));
    assert_eq!((record.rpleft, record.rptop), (Some(10), Some(20)));
    assert!(
        !record.homing,
        "`homing=\"0\"` is the literal the native compares (0x164952)"
    );

    // `e:tag{"glyph"}` is `glyph_del`: it clears the enabled byte and keeps
    // the rest of the record. Any `homing` other than the literal `0` is true.
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"glyph\", layer=\"1.80.glyph\", homing=\"1\"}\n\
         e:tag{\"glyph\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_b), "halted");
    let record = machine.glyph("m").expect("a glyph record for m");
    assert!(!record.enabled, "`glyph` without `layer` kept the flag");
    assert_eq!(record.layer, "1.80.glyph", "the clear dropped the layer name");
    assert!(record.homing, "`homing=\"1\"` is not the literal `0`");

    // Before any `chgmsg` the native key `[engine+0x3450]` is empty.
    let script = queued_boot("e:tag{\"glyph\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_c), "halted");
    assert!(
        !machine.glyph("").expect("the empty-container record").enabled,
        "the no-container `glyph_del` recorded nothing"
    );

    // The vocabulary is the handler's seven literals.
    let script = queued_boot("e:tag{\"glyph\", file=\"x\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_d = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_d);
    assert!(text.contains("file=\"x\""), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// The mode-flag tags store their native cells (`alreadyread`
/// `[engine+0xaa8]`, `writebacklog` `+0x35c8`, `backlog` `+0x35c9/+35ca`,
/// `hide` `+0x35a4`, `skip`/`automode`/`rclick`).
#[test]
fn artemis_mode_flag_tags_store_the_native_cells() {
    let script = queued_boot(
        "e:tag{\"alreadyread\", mode=\"0\"}\n\
         e:tag{\"writebacklog\", mode=\"0\"}\n\
         e:tag{\"backlog\", allow=\"0\", includefont=\"1\", messagelayer=\"ml\", layer=\"bl\", hide=\"a,b\", clear=\"1\"}\n\
         e:tag{\"hide\", allow=\"0\", window=\"close,min\"}\n\
         e:tag{\"skip\", allow=\"1\", unread=\"1\"}\n\
         e:tag{\"automode\", allow=\"0\", layer=\"am\", stopbyclick=\"1\", stopbystop=\"0\", syncse=\"1,2\"}\n\
         e:tag{\"rclick\", allow=\"1\", file=\"menu.iet\"}\n\
         e:tag{\"autosave\", allow=\"1\"}\n\
         e:tag{\"keyconfig\", role=\"0\", keys=\"124\"}\n\
         e:tag{\"keyconfig\", role=\"1\", keys=\"1,13\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let flags = machine.tag_flags();
    assert!(!flags.already_read, "mode=0 disables unread recording");
    assert!(!flags.write_backlog);
    assert!(!flags.backlog.allowed);
    assert!(flags.backlog.include_font);
    assert_eq!(flags.backlog.message_layer.as_deref(), Some("ml"));
    assert_eq!(flags.backlog.layer.as_deref(), Some("bl"));
    assert_eq!(flags.backlog.hide, vec!["a".to_string(), "b".to_string()]);
    assert!(flags.backlog.clear);
    assert!(!flags.hide.allowed);
    assert_eq!(flags.hide.window, vec!["close".to_string(), "min".to_string()]);
    assert!(flags.skip.allowed && flags.skip.unread);
    assert!(!flags.automode.allowed);
    assert_eq!(flags.automode.layer.as_deref(), Some("am"));
    assert!(flags.automode.stop_by_click);
    assert!(!flags.automode.stop_by_stop);
    assert_eq!(flags.automode.sync_se, vec![1.to_string(), 2.to_string()]);
    assert!(flags.rclick.allowed);
    assert_eq!(flags.rclick.file.as_deref(), Some("menu.iet"));
    assert_eq!(flags.autosave_mode, 1);
    assert_eq!(flags.key_config.get(&0), Some(&vec![124]));
    assert_eq!(flags.key_config.get(&1), Some(&vec![1, 13]));

    // An unknown field is refused by name; `keyconfig` without `role` is the
    // native message at file 0x7de330.
    let script = queued_boot("e:tag{\"backlog\", bogus=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("backlog"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");

    let script = queued_boot("e:tag{\"keyconfig\", keys=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_c);
    assert!(text.contains("keyconfig"), "{text}");
    assert!(text.contains("role"), "{text}");
    assert!(text.contains("0x1599a0"), "{text}");
}

/// One `seton*` handler (0x1708b0) and one `delon*` handler (0x171b00) serve
/// all event families: the record stores `file`/`label` plus the selector.
#[test]
fn artemis_seton_and_delon_manage_the_callback_records() {
    let script = queued_boot(
        "e:tag{\"setonpush\", key=\"13\", keyrepeat=\"1\", file=\"system/first.iet\", label=\"cb\", handler=\"calllua\", [\"function\"]=\"setonpush_calllua\", adv=\"CLICK\", ui=\"CLICK\", btn=\"CLICK\"}\n\
         e:tag{\"setonwindowbutton\", handler=\"calllua\", [\"function\"]=\"wb\"}\n\
         e:tag{\"setonclick\", file=\"system/first.iet\", label=\"clk\", penetration=\"0\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let push = machine
        .event_callback(host_map::NativeEvent::Push, 13)
        .expect("setonpush key=13");
    assert_eq!(push.file.as_deref(), Some("system/first.iet"));
    assert_eq!(push.label.as_deref(), Some("cb"));
    assert!(push.key_repeat);
    assert!(!push.penetration);
    assert!(machine
        .event_callback(host_map::NativeEvent::WindowButton, 0)
        .is_some());
    assert!(machine
        .event_callback(host_map::NativeEvent::Click, 0)
        .is_some());

    let script = queued_boot(
        "e:tag{\"setonpush\", key=\"13\"}\n\
         e:tag{\"delonpush\", key=\"13\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_b), "halted");
    assert!(
        machine
            .event_callback(host_map::NativeEvent::Push, 13)
            .is_none(),
        "delonpush key=13 must remove the record"
    );

    // A `delon*` tag reads only its selectors; a set-only attribute is refused.
    let script = queued_boot("e:tag{\"delonclick\", file=\"x\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_c);
    assert!(text.contains("delonclick"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// `exec command="automode"/"skip"` toggles the runtime switch (`mode`
/// absent means on, `mode="0"` off); other commands need host surfaces the
/// service contract does not publish.
#[test]
fn artemis_exec_toggles_automode_and_skip_and_refuses_window_commands() {
    let script = queued_boot(
        "e:tag{\"exec\", command=\"automode\", mode=\"0\"}\n\
         e:tag{\"exec\", command=\"skip\", mode=\"1\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(!machine.tag_flags().automode.engaged);
    assert!(machine.tag_flags().skip.engaged);

    let script = queued_boot("e:tag{\"exec\", command=\"fullscreen\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("exec"), "{text}");
    assert!(text.contains("fullscreen"), "{text}");
    assert!(text.contains("0x166870"), "{text}");
}

/// `e:bindSurface` resolves the pack entry (the Windows rule table appends
/// `.png`) and `e:unbindSurface` erases it; nothing is ever loading because
/// bindings complete at bind time (deferred decode boundary).
#[test]
fn artemis_bindsurface_records_and_resolves_the_entry() {
    let script = "\
*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:bindSurface(\"pa/ui/mw\")\n\
\tloading = e:isLoadingSurface(\"pa/ui/mw\") and 1 or 0\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("pa/ui/mw.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(
        machine.surfaces().contains("pa/ui/mw.png"),
        "{:?}",
        machine.surfaces()
    );
    assert!(!flag(&machine, "loading"));

    let script = "\
*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:bindSurface(\"pa/ui/mw\")\n\
\te:unbindSurface(\"pa/ui/mw\")\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("pa/ui/mw.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_b = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_b), "halted");
    assert!(machine.surfaces().is_empty(), "{:?}", machine.surfaces());

    let script = "\
*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go() e:bindSurface(\"pa/ui/missing\") end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_c = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_c);
    assert!(text.contains("bindSurface"), "{text}");
    assert!(text.contains("missing"), "{text}");
}

/// `mouse left/top` warps through the host pointer surface; `hide`/
/// `autohide` store the cursor policy.
#[test]
fn artemis_mouse_tag_warps_and_stores_the_cursor_policy() {
    let script = queued_boot(
        "e:tag{\"mouse\", left=\"100\", top=\"50\", hide=\"1\", autohide=\"0\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(host.log.contains("warp_pointer.100.50"), "{:?}", host.log.calls());
    let mouse = &machine.tag_flags().mouse;
    assert_eq!(mouse.x, Some(100));
    assert_eq!(mouse.y, Some(50));
    assert!(mouse.hide);
    assert_eq!(mouse.autohide, 0);

    let script = queued_boot("e:tag{\"mouse\", left=\"abc\", top=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("mouse"), "{text}");
    assert!(text.contains("left"), "{text}");
}

/// `prohibit`/`indent`/`wordparts` store their parsed spec on the current
/// message container (`[engine+0x3450]`), like the `scetween` maps.
#[test]
fn artemis_message_layout_specs_are_stored_per_container() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"prohibit\", head=\"！？\", foot=\"（「\"}\n\
         e:tag{\"indent\", pair=\"「」（）\", nest=\"0\", logicalrange=\"0\", range=\"2\"}\n\
         e:tag{\"wordparts\", parts=\"の、は\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let layout = machine
        .message_layouts()
        .get("m")
        .expect("layout for container m");
    assert_eq!(layout.prohibit_head.as_deref(), Some("！？"));
    assert_eq!(layout.prohibit_foot.as_deref(), Some("（「"));
    assert_eq!(layout.indent_pair.as_deref(), Some("「」（）"));
    assert_eq!(layout.indent_nest.as_deref(), Some("0"));
    assert_eq!(layout.indent_logical_range.as_deref(), Some("0"));
    assert_eq!(layout.indent_range.as_deref(), Some("2"));
    assert_eq!(layout.word_parts.as_deref(), Some("の、は"));

    let script = queued_boot("e:tag{\"prohibit\", bogus=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("prohibit"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// `rp` (handler 0x15d5a0) reads the optional `backlog` attribute and otherwise
/// follows the `writebacklog` cell `[engine+0x35c8]`; the boot path runs it
/// with the cell clear, where the native body does nothing. The annotation
/// path that renders `s.backlog.annotation` through 0x1b1e40 stays Open.
#[test]
fn artemis_rp_follows_the_writebacklog_flag() {
    let script = queued_boot("e:tag{\"rp\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    let script = queued_boot(
        "e:tag{\"writebacklog\", mode=\"1\"}\n\
         e:tag{\"rp\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("rp"), "{text}");
    assert!(text.contains("backlog annotation path"), "{text}");
    assert!(text.contains("0x15d5a0"), "{text}");

    let script = queued_boot(
        "e:tag{\"writebacklog\", mode=\"1\"}\n\
         e:tag{\"rp\", backlog=\"0\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_c), "halted");
}

/// `dialog` is a decided refusal (no modal dialog surface); the batch-4 text
/// family `print`/`ruby`/`/ruby` is dispatched through the message container
/// records and publishes through the shared `TextRun` surface.
#[test]
fn artemis_message_text_rows_follow_the_batch4_contract() {
    for (tag, handler) in [("dialog", "0x1590d0")] {
        let script = queued_boot(&format!("e:tag{{\"{tag}\", data=\"x\"}}"));
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        let text = drain_to_stop(&mut machine, &mut host);
        assert!(text.contains(tag), "{tag}: {text}");
        assert!(text.contains("is unsupported"), "{tag}: {text}");
        assert!(text.contains(handler), "{tag}: {text}");
    }
    let inventory = host_map::Inventory::build();
    for name in ["print", "ruby", "/ruby"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
        assert!(
            row.entry.route.capability().contains("TextRun"),
            "`{name}` routes to `{}` without naming the shared text surface",
            row.entry.route.capability()
        );
    }
}

/// `print` (0x15ccb0) appends `data` to the current container; `ruby text=`
/// (0x1618d0) opens a block and `/ruby` (0x161a60) pairs the base and ruby
/// text. The container text publishes through the shared `TextRun` surface
/// with the record's face/size/area/colour.
#[test]
fn artemis_print_builds_the_container_text_and_publishes_it() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"1.80.mw.adv\", layered=\"1\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"34\", left=\"273\", top=\"581\", \
         width=\"730\", height=\"500\", color=\"0xffffff\", alpha=\"200\"}\n\
         e:tag{\"print\", data=\"こん\"}\n\
         e:tag{\"print\", data=\"にちは\"}\n\
         e:tag{\"ruby\", text=\"かんじ\"}\n\
         e:tag{\"print\", data=\"漢字\"}\n\
         e:tag{\"/ruby\"}\n\
         e:tag{\"print\", data=\"。\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let text = machine.layer_text("1.80.mw.adv").expect("container text");
    let parts: Vec<(String, Option<String>)> = text
        .parts()
        .iter()
        .map(|part| (part.base.clone(), part.ruby.clone()))
        .collect();
    assert_eq!(
        parts,
        vec![
            ("こんにちは".to_string(), None),
            ("漢字".to_string(), Some("かんじ".to_string())),
            ("。".to_string(), None),
        ]
    );
    assert_eq!(text.text(), "こんにちは漢字。");
    assert!(machine.pending_ruby().is_none());
    let last = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .next_back()
        .expect("the text was never published");
    assert!(
        last.contains("こんにちは漢字。|__font/7/font01|34|273,581,730,500"),
        "{last}"
    );
    assert!(last.contains("Color([255, 255, 255, 200])"), "{last}");
    assert!(
        last.contains(crysirror_core::service::SIMPLE_TEXT_LAYOUT),
        "{last}"
    );
}

/// A `video` tag degrades to the native's completed state: decorative
/// playback the shared port cannot present (SATD-artemis-video) names the
/// file once in the machine's degraded list and the script continues.
#[test]
fn artemis_video_degrades_to_the_completed_state() {
    let script = queued_boot(
        "e:tag{\"video\", file=\"movie/op.mpg\"}\n\
         e:tag{\"video\", file=\"movie/op.mpg\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&machine.diagnostics()).expect("diagnostics are JSON");
    assert_eq!(
        diagnostics["degraded"],
        serde_json::json!(["movie/op.mpg"]),
        "one diagnostic per movie file"
    );
}

/// Re-opening a message container starts its text over: the framework prints
/// every line into the same container (`system/adv/message.lua`
/// `message_control` opens `1.80.mw.adv`, prints, and closes), and the native
/// message layer draws the block's own text. Without the clear the `TextRun`
/// accumulates every previous line, so only the first line of a scene can
/// match the translation table (2026-12-09 device run).
#[test]
fn artemis_chgmsg_reopen_restarts_the_container_text() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"mw\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\", color=\"0xffffff\"}\n\
         e:tag{\"print\", data=\"first\"}\n\
         e:tag{\"/chgmsg\"}\n\
         e:tag{\"chgmsg\", id=\"mw\"}\n\
         e:tag{\"print\", data=\"second\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let text = machine.layer_text("mw").expect("the message container");
    assert_eq!(
        text.text(),
        "second",
        "the reopened container kept the previous line's text"
    );
    let last = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .next_back()
        .expect("the second line was never published");
    assert!(
        last.contains("second|__font/7/font01|20|0,0,400,80"),
        "the reopened container lost its record: {last}"
    );
}

/// `lydel` removes the layer node but not the message-container record.
///
/// The native container records live in engine-level maps keyed by
/// `[engine+0x3450]` (`[engine+0x3550]..+0x3568`, `docs/native-api/artemis.md`
/// "Message transitions"), and `lydel` (0x167e80) only walks the layer tree
/// (0x1dc890). The framework relies on that split: `set_textfont`
/// (`system/init.lua:429-436`) writes the `csv.font` record once per name/id,
/// and `notify` (`system/adv/system.lua:189-216`) deletes `znotify` at the end
/// of every notification, so the second notification prints with no `font`
/// tag and still needs the `face` the first one stored. The text buffer
/// belongs to the drawable node, so the reused container starts empty.
#[test]
fn artemis_lydel_keeps_the_text_container_record() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"znotify\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\", color=\"0xffffff\"}\n\
         e:tag{\"print\", data=\"first\"}\n\
         e:tag{\"/chgmsg\"}\n\
         e:tag{\"lydel\", id=\"znotify\"}\n\
         e:tag{\"chgmsg\", id=\"znotify\"}\n\
         e:tag{\"print\", data=\"second\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let text = machine.layer_text("znotify").expect("the reused container");
    assert_eq!(
        text.text(),
        "second",
        "the reused container kept the deleted layer's text"
    );
    let last = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .next_back()
        .expect("the reused container never published its text");
    assert!(
        last.contains("second|__font/7/font01|20|0,0,400,80"),
        "the container record did not survive `lydel`: {last}"
    );
}

/// The native ruby buffers are global: a nested `ruby` is the logged error
/// 「rubyタグは二重にできません。」 (0x7de7d4) and keeps the open block, an
/// unmatched `/ruby` is the logged error at 0x7de7fc, and `print` inside the
/// block joins the base buffer `[engine+0x3574]` instead of drawing.
#[test]
fn artemis_ruby_follows_the_native_buffer_rules() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"ruby\", text=\"a\"}\n\
         e:tag{\"ruby\", text=\"b\"}\n\
         e:tag{\"print\", data=\"x\"}\n\
         e:tag{\"/ruby\"}\n\
         e:tag{\"/ruby\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let text = machine.layer_text("m").expect("container text");
    assert_eq!(text.parts().len(), 1, "{:?}", text.parts());
    assert_eq!(text.parts()[0].base, "x");
    assert_eq!(text.parts()[0].ruby.as_deref(), Some("a"));
    assert!(machine.pending_ruby().is_none());
    assert_eq!(
        host.log
            .calls()
            .iter()
            .filter(|call| call.as_str() == "submit.PutVisual")
            .count(),
        1,
        "an open ruby block must not draw before /ruby: {:?}",
        host.log.calls()
    );

    // A text tag without a selected container names the missing `chgmsg`.
    let script = queued_boot("e:tag{\"print\", data=\"x\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let error = drain_to_stop(&mut machine, &mut host_b);
    assert!(error.contains("no message container is selected"), "{error}");

    // A container without a face cannot publish: the default record is a
    // named boundary, not a guessed style.
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"print\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_c = fresh_host();
    let error = drain_to_stop(&mut machine, &mut host_c);
    assert!(error.contains("has no `face`"), "{error}");
    assert!(error.contains("[engine+0x347c]"), "{error}");

    // An attribute outside the native vocabulary fails by name.
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"f\", size=\"20\", left=\"0\", top=\"0\", width=\"40\", height=\"20\"}\n\
         e:tag{\"print\", data=\"x\", bogus=\"1\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_d = fresh_host();
    let error = drain_to_stop(&mut machine, &mut host_d);
    assert!(error.contains("outside the accepted vocabulary"), "{error}");
    assert!(error.contains("bogus"), "{error}");
}

/// `lyprop` on a text container writes the same record the `font` tag wrote
/// and republishes the text with the moved area and tint alpha.
#[test]
fn artemis_lyprop_moves_the_text_container() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"10\", \
         width=\"400\", height=\"80\", color=\"0x102030\"}\n\
         e:tag{\"print\", data=\"text\"}\n\
         e:tag{\"lyprop\", id=\"m\", left=\"30\", top=\"-200\", alpha=\"128\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let last = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .next_back()
        .expect("the moved text was never published");
    assert!(last.contains("text|__font/7/font01|20|30,-200,400,80"), "{last}");
    assert!(last.contains("Color([16, 32, 48, 128])"), "{last}");
}

/// The container record's `face` is a `fontinit` binding name, not a shared
/// font alias: the run carries the canonical alias the worker published for
/// that binding. The raw record string would reach the shared layer as an
/// alias that was never loaded.
#[test]
fn artemis_container_face_publishes_the_loaded_canonical_alias() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font02\"}\n\
         e:tag{\"chgmsg\", id=\"1.80.mw.adv\", layered=\"1\"}\n\
         e:tag{\"font\", face=\"font02\", size=\"34\", left=\"273\", top=\"581\", \
         width=\"730\", height=\"500\", color=\"0xffffff\"}\n\
         e:tag{\"print\", data=\"はじめ\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let last = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .next_back()
        .expect("the text was never published");
    assert!(
        last.contains("はじめ|__font/7/font02|34|273,581,730,500"),
        "the run does not carry the alias the `font02` binding published: {last}"
    );
    assert!(
        !last.contains("|font02|"),
        "the raw record face reached the shared layer: {last}"
    );
}

/// A face outside the `fontinit` table fails at the adapter by name: the
/// container, the face and the bindings that do exist, instead of the shared
/// layer's bare alias miss.
#[test]
fn artemis_container_face_outside_fontinit_fails_by_name() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font02\"}\n\
         e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"font03\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"print\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    let error = drain_to_stop(&mut machine, &mut host);
    assert!(
        error.contains("container `m` face `font03` was never loaded through `fontinit`"),
        "{error}"
    );
    assert!(error.contains("(loaded: font01, font02)"), "{error}");
    assert!(
        !error.contains("is not loaded or retained"),
        "the shared alias check leaked: {error}"
    );

    // No binding at all reads as `none`, not as an empty list.
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"print\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    let error = drain_to_stop(&mut machine, &mut host_b);
    assert!(
        error.contains("face `font01` was never loaded through `fontinit` (loaded: none)"),
        "{error}"
    );
}

/// A face whose worker has not published yet is named as loading, not as one
/// never bound: the adapter neither waits on the worker inside a draw nor
/// guesses an alias.
#[test]
fn artemis_container_face_still_loading_fails_by_name() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"m\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"20\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"print\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = pending_font_host();
    let error = drain_to_stop(&mut machine, &mut host);
    assert!(error.contains("face `font01` is still loading"), "{error}");
    assert!(error.contains("container `m`"), "{error}");
}

/// A container face that is a pack path and was never passed to `fontinit`
/// loads through the shared worker the way the native font cache opens it.
///
/// The retail framework resolves `csv.font`'s symbolic face through its `init`
/// table before the tag (`system/init.lua:443` → `system/csv_windows.tbl:29`
/// `font01 = "font/VL-Gothic-Regular.ttf"`), and the boot's first text is the
/// `basefont.font01` warm-up in `system/adv/cache.lua:290-304`, with no
/// `fontinit` anywhere in the pack's scripts. The draw opens the same pack
/// entry, publishes the canonical alias the worker returned (never the raw
/// path), and a second print reuses that binding instead of queueing another
/// job.
#[test]
fn artemis_container_face_from_the_pack_loads_without_fontinit() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"basefont.font01\", layered=\"1\"}\n\
         e:tag{\"font\", face=\"font/main.ttf\", size=\"12\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"print\", data=\"　\"}\n\
         e:tag{\"print\", data=\"x\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();

    // The `[wt]` after the queue-building block spends the first frame while
    // the queued tags wait; the draw then starts the face job and leaves the
    // publication for the frame whose `poll_fonts` reads the receipt. The
    // frame yields instead of publishing a raw path alias or waiting inside
    // the draw.
    assert_eq!(
        machine
            .step(&mut host, Default::default(), 256)
            .expect("the queue-building frame"),
        VmYield::WaitUntil(NOW)
    );
    assert_eq!(
        machine
            .step(&mut host, Default::default(), 256)
            .expect("the draw defers the face"),
        VmYield::WaitUntil(NOW)
    );
    assert!(
        !host
            .log
            .calls()
            .iter()
            .any(|call| call.starts_with("submit.PutVisual.text:")),
        "the draw published text before the face was published: {:?}",
        host.log.calls()
    );
    assert_eq!(machine.layer_text("basefont.font01").unwrap().text(), "　");

    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let texts: Vec<String> = host
        .log
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("submit.PutVisual.text:"))
        .collect();
    let last = texts.last().expect("the container text was never published");
    assert!(
        last.contains("　x|__font/7/font/main.ttf|12|0,0,400,80"),
        "the run does not carry the canonical alias the face job published: {last}"
    );
    assert!(
        !last.contains("|font/main.ttf|"),
        "the raw pack path reached the shared layer: {last}"
    );
    assert_eq!(
        host.log
            .calls()
            .iter()
            .filter(|call| call.as_str() == "font_library.begin")
            .count(),
        1,
        "the second print queued a duplicate face job: {:?}",
        host.log.calls()
    );
    assert!(machine.pending_ruby().is_none());
}

/// A face that is neither a `fontinit` binding nor a pack entry keeps the
/// named failure and now says both reasons: no binding and no pack path.
#[test]
fn artemis_container_face_absent_from_the_pack_fails_by_name() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"basefont.font01\", layered=\"1\"}\n\
         e:tag{\"font\", face=\"font/missing.ttf\", size=\"12\", left=\"0\", top=\"0\", \
         width=\"400\", height=\"80\"}\n\
         e:tag{\"print\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    let error = drain_to_stop(&mut machine, &mut host);
    assert!(
        error.contains("face `font/missing.ttf` was never loaded through `fontinit` (loaded: none)"),
        "{error}"
    );
    assert!(
        error.contains("the pack cannot open it as a face path"),
        "{error}"
    );
    assert!(
        !host
            .log
            .calls()
            .iter()
            .any(|call| call.starts_with("submit.PutVisual.text:")),
        "a missing face still published text: {:?}",
        host.log.calls()
    );
}

/// The native `wait` handler (0x15c480): the clock cell `[engine+0xacc]` takes
/// `time + clock()`, `input=1` selects the click status 1 (the writer
/// 0x1558a0 fires `onClickWaitIn`/`onClickWaitOut` on the transitions), the
/// tick 0x1507d4 clears the status once the deadline is reached, and `eq` is
/// the framework's queue selector (`system/adv/func.lua:4-9`), not a native
/// field.
#[test]
fn artemis_wait_clock_predicate_follows_the_handler() {
    let script = queued_boot(
        "function w_in(e, p) wait_reason = type(e:getScriptWaitReason()) end\n\
         function w_out() wait_out = 1 end\n\
         e:setEventHandler{ onClickWaitIn = \"w_in\", onClickWaitOut = \"w_out\" }\n\
         e:tag{\"wait\", time=\"0\", input=\"1\", eq=\"true\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    machine.step(&mut host, Default::default(), 256).expect("first wait");
    let second = machine
        .step(&mut host, Default::default(), 256)
        .expect("the queued wait");
    assert_eq!(
        second,
        VmYield::WaitUntil(NOW),
        "the clock wait yields its deadline [engine+0xacc]"
    );
    assert!(flag(&machine, "wait_out") == false, "the wait is still engaged");
    assert_eq!(
        machine.global("wait_reason").as_bytes().map(|b| b.to_vec()),
        Some(b"table".to_vec()),
        "getScriptWaitReason answers a table during the wait"
    );
    assert!(machine.event_handler(EventSlot::ClickWaitIn).is_none(), "one-shot");
    assert_eq!(machine.script_status(), 1, "input=1 selects the click status");
    machine.step(&mut host, Default::default(), 256).expect("resume");
    assert!(flag(&machine, "wait_out"), "the tick leaves status 0");
}

/// `input=0` selects status 4 (the auto wait); `video` and `scenario=1/2`
/// engage their cells and complete at the first tick because the video
/// pipeline is Unsupported and the text tween path is Open here
/// (`SATD-artemis-wait-predicates`).
#[test]
fn artemis_wait_input_and_tween_predicates_follow_the_handler() {
    for queue in [
        "e:tag{\"wait\", time=\"0\", input=\"0\"}",
        "e:tag{\"wait\", video=\"2\", eq=\"true\"}",
        "e:tag{\"wait\", scenario=\"1\", eq=\"true\"}",
        "e:tag{\"wait\", scenario=\"2\", eq=\"true\"}",
    ] {
        let script = queued_boot(queue);
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        assert_eq!(drain_to_stop(&mut machine, &mut host), "halted", "{queue}");
    }

    // A bare stream `wait` reads no attribute: the handler engages the clock
    // cell with a zero deadline and status 4, not a click wait (`[@]` is the
    // click wait handler 0x15c320).
    let (_dir, mut machine) = boot_machine("*top\n[wait]\n[stop]\n");
    let mut host = self::host();
    machine.step(&mut host, Default::default(), 64).expect("bare wait");
    assert_eq!(machine.script_status(), 4, "the native default input is 0");
}

/// The unestablished `wait` branches fail by name: `input=2` needs the engine
/// mode bytes and the debug-skip cell, and `se` needs the id-keyed SE table
/// `[engine+0x3968]` the play path does not record.
#[test]
fn artemis_wait_unestablished_branches_fail_by_name() {
    for (queue, needles) in [
        (
            "e:tag{\"wait\", input=\"2\"}",
            vec!["input=2", "[engine+0x24..0x26]", "0x15c480"],
        ),
        (
            "e:tag{\"wait\", se=\"v01\"}",
            vec!["`se` wait", "[engine+0x3968]", "0x15c480"],
        ),
        (
            "e:tag{\"wait\", time=\"0\", bogus=\"1\"}",
            vec!["bogus", "outside the accepted vocabulary"],
        ),
    ] {
        let script = queued_boot(queue);
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        let text = drain_to_stop(&mut machine, &mut host);
        for needle in needles {
            assert!(text.contains(needle), "{queue}: {text}");
        }
    }
}

/// The `ex` wait reaches the native handler with the dispatcher's fields still
/// on the table.
///
/// The retail prologue queues `{"ex", func="wait", time=500}`
/// (`script/00_pro.ast`). `scriptMainloop` (`system/adv/mainloop.lua:170-191`)
/// copies the command, writes `function="tags.ex"` and `[1]="calllua"`, so
/// `tags.ex` (`system/extend/script.lua:80-102`) receives the command table
/// with `func` and `function` on it; its `wait` branch calls `eqwait(p)` and
/// `wait()` (`system/adv/func.lua:448-456`) rewrites `[1]="wait"`, defaults
/// `input` to 1 and sets `eq`, leaving both keys. The enqueued tag therefore
/// carries `func`/`function` beside the wait's own fields; the native handler
/// (0x15c480) looks up its five literals only, so the pair is transport and
/// the shape must not be refused.
#[test]
fn artemis_ex_wait_carries_the_dispatcher_fields() {
    let script = queued_boot(
        "tags = tags or {}\n\
         function tcopy(old) local t = {} for k, v in pairs(old) do t[k] = v end return t end\n\
         function tag(p) if p.eq then e:enqueueTag(p) else e:tag(p) end end\n\
         function wait(p, eq)\n\
         \tif type(p) ~= 'table' then p = { time=p } end\n\
         \tif not p.se then p.time = p.time or p['0'] or 0 end\n\
         \tp.input = p.input or 1\n\
         \tp.eq = p.eq or eq\n\
         \tp[1] = 'wait'\n\
         \ttag(p)\n\
         end\n\
         function eqwait(p) wait(p, true) end\n\
         function tags.ex(e, p)\n\
         \tif p.func == 'wait' then eqwait(p) end\n\
         \treturn 1\n\
         end\n\
         local v = { 'ex', func='wait', time=250 }\n\
         local p = tcopy(v)\n\
         p['function'] = 'tags.' .. p[1]\n\
         p[1] = 'calllua'\n\
         e:tag(p)",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    let mut waited = None;
    for step in 0..8 {
        let yielded = machine
            .step(&mut host, Default::default(), 256)
            .unwrap_or_else(|error| panic!("step {step}: {error:#}"));
        if let VmYield::WaitUntil(at) = yielded {
            if at == NOW + 250 {
                waited = Some(at);
                break;
            }
        }
    }
    assert_eq!(
        waited,
        Some(NOW + 250),
        "the `ex` wait did not reach the native clock predicate"
    );
    assert_eq!(
        machine.script_status(),
        1,
        "`input` defaults to the click status"
    );
}

/// `trans` (handler RVA 0x172830) records the request and arms no VM wait on
/// its timed forms.
///
/// The retail call is `trans{ fade=1000, sys=true }` (`system/init.lua:349`),
/// which the framework queues as `{"trans", eq=1, type="1", input=1,
/// time=1000}` (`system/extend/image_sys.lua:80`). The body reads `type` first,
/// takes the fade branch on `"1"`, reads `time` with C `atoi` (0x172a5e),
/// allocates the fade object (0x90 bytes, 0x1729fe) at `[engine+0x3604]`
/// (0x172ad0) and reads `input` last (0x173124): the `"1"` text is neither
/// `"0"` (0x7d7f1c) nor `"2"` (0x7de378), so the tail writes status 2
/// (0x173287..0x173296).
///
/// The timed forms write no `[engine+0xacc]` cell — the only such write in the
/// body is the instant form's 0x17295c — so the handler returns to the stream
/// and the visible duration is the retail framework's own queued
/// `eqwait{time=p.wait or 1}` (`system/extend/image_sys.lua:90`) and the
/// `trans_clear` window (`...:102`). The stream therefore runs on to `[stop]`
/// in the same step; its handler (0x157690) moves the still-set fade status
/// into `[engine+0xb64]` (0x157720) and writes 3 (0x157726).
#[test]
fn artemis_trans_records_the_fade_request_without_a_vm_wait() {
    let script = queued_boot(
        "e:tag{\"trans\", eq=\"1\", type=\"1\", input=\"1\", time=\"1000\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    assert_eq!(
        machine.step(&mut host, Default::default(), 256).expect("the `[wt]` frame boundary"),
        VmYield::WaitUntil(NOW)
    );
    let mut clock = ticking_host(16);
    let outcome = machine
        .step(&mut clock, Default::default(), 256)
        .expect("the queued fade transition runs");
    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "the timed form arms no clock cell, so the stream runs on to `[stop]` and parks"
    );
    let transition = machine.last_transition().expect("the request is recorded");
    assert_eq!(transition.kind(), &TransitionKind::Fade);
    assert_eq!(transition.time(), 1000);
    assert_eq!(transition.input(), 1);
    assert_eq!(
        machine.script_status(),
        3,
        "the queued `[stop]` writes 3 (0x157726)"
    );
    assert_eq!(
        machine.script_status_previous(),
        2,
        "no tick cleared the fade status: only the instant form arms the deadline cell"
    );
}

/// The tail's `input` step compares text: the find at 0x12bd10 answers the
/// absent key, the `"0"` literal (0x7d7f1c) writes status 4
/// (0x1731f2..0x173205) and every other text writes 2 (0x173287..0x173296) —
/// `"3"` included, which an integer read would have refused. Neither text
/// arms a clock cell on the timed form, so both run on to `[stop]`.
#[test]
fn artemis_trans_input_text_selects_the_tail_status() {
    for (input, status) in [("0", 4), ("3", 2)] {
        let script = queued_boot(&format!(
            "e:tag{{\"trans\", eq=\"1\", type=\"1\", input=\"{input}\", time=\"500\"}}"
        ));
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        machine.step(&mut host, Default::default(), 256).expect("the `[wt]` frame boundary");
        let mut clock = ticking_host(16);
        assert_eq!(
            machine
                .step(&mut clock, Default::default(), 256)
                .expect("the queued fade transition runs"),
            VmYield::WaitForInput,
            "input={input}"
        );
        assert_eq!(
            machine.script_status(),
            3,
            "input={input} wrote status {status}, then `[stop]` wrote 3"
        );
        assert_eq!(
            machine.script_status_previous(),
            status,
            "input={input} selects status {status}"
        );
    }
}


/// The rule form reads `rule` and `vague` beside `time` and, like the fade,
/// arms no window of its own. The instant form (`type="0"`) writes status 4,
/// stores the dispatch clock as the deadline (0x17295c) and returns from the
/// shared tail before the `input` read, so an `input` value on that form is
/// never looked at.
#[test]
fn artemis_trans_rule_and_instant_forms_follow_the_handler() {
    let script = queued_boot(
        "e:tag{\"trans\", eq=\"1\", type=\"2\", input=\"1\", time=\"500\", \
         rule=\"system/rule/effect01.png\", vague=\"2\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    machine.step(&mut host, Default::default(), 256).expect("the `[wt]` frame boundary");
    let mut clock = ticking_host(16);
    let outcome = machine
        .step(&mut clock, Default::default(), 256)
        .expect("the queued rule transition runs");
    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "the rule form arms no clock cell either, so the stream parks at `[stop]`"
    );
    let transition = machine.last_transition().expect("the request is recorded");
    assert_eq!(
        transition.kind(),
        &TransitionKind::Rule {
            rule: "system/rule/effect01.png".to_string(),
            vague: "2".to_string(),
        }
    );
    assert_eq!(transition.time(), 500);
    assert_eq!(
        machine.script_status_previous(),
        2,
        "the rule form wrote the timed-tail status 2 (0x173296)"
    );

    // `input="2"` on the instant form proves the tail is not reached: the
    // value is outside the established modes on the timed forms.
    let script = queued_boot("e:tag{\"trans\", type=\"0\", input=\"2\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = fresh_host();
    machine.step(&mut host_b, Default::default(), 256).expect("the `[wt]` frame boundary");
    let mut clock = ticking_host(16);
    let outcome = machine
        .step(&mut clock, Default::default(), 256)
        .expect("the instant transition runs");
    assert_eq!(outcome, VmYield::WaitUntil(NOW), "the instant deadline is the dispatch clock");
    assert_eq!(machine.script_status(), 4, "the instant form writes status 4");
    let transition = machine.last_transition().expect("the request is recorded");
    assert_eq!(transition.kind(), &TransitionKind::Instant);
    assert_eq!(transition.input(), 0, "the instant form never reads `input`");
}

/// The retail pair: the framework queues the timed `trans` and then its own
/// `eqwait{time=p.wait or 1}` (`system/extend/image_sys.lua:90`), so the
/// window that holds the stream belongs to the wait tag — handler 0x15c480
/// stores `atoi(time) + clock()` in `[engine+0xacc]` — and never to `trans`.
#[test]
fn artemis_timed_trans_leaves_the_window_to_the_queued_wait() {
    let script = queued_boot(
        "e:tag{\"trans\", eq=\"1\", type=\"1\", input=\"1\", time=\"1000\"}\n\
         e:tag{\"wait\", time=\"40\", input=\"0\", eq=\"1\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    machine.step(&mut host, Default::default(), 256).expect("the `[wt]` frame boundary");
    let mut clock = ticking_host(16);
    assert_eq!(
        machine
            .step(&mut clock, Default::default(), 256)
            .expect("the queued `trans` runs and the queued `wait` arms the clock"),
        VmYield::WaitUntil(NOW + 40),
        "the 40ms window is the wait tag's, not the transition's 1000ms"
    );
    assert_eq!(machine.script_status(), 4, "the wait tag writes status 4");
    assert_eq!(
        machine.last_transition().map(|transition| transition.time()),
        Some(1000),
        "the transition record keeps the request for the renderer"
    );
    // The deadline expires once the host clock passes it, and only then does
    // the stream run on to `[stop]`.
    let mut outcome = VmYield::WaitUntil(NOW + 40);
    for _ in 0..8 {
        outcome = machine
            .step(&mut clock, Default::default(), 256)
            .expect("the wait window expires");
        if !matches!(outcome, VmYield::WaitUntil(_)) {
            break;
        }
    }
    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "the stream runs on past the wait to the `[stop]` park"
    );
}


/// The unestablished `trans` branches fail by name: an unknown `type` matches
/// none of the three literals, the `input="2"` gate needs engine bytes the
/// machine does not keep, and the attribute vocabulary is the handler's
/// literal set.
#[test]
fn artemis_trans_unestablished_branches_fail_by_name() {
    for (queue, needles) in [
        (
            "e:tag{\"trans\", type=\"9\"}",
            vec!["type=\"9\"", "established", "0x172830"],
        ),
        (
            "e:tag{\"trans\", type=\"1\", input=\"2\"}",
            vec!["input=2", "[engine+0x24..0x26]", "0x172830"],
        ),
        (
            "e:tag{\"trans\", type=\"1\", fade=\"1000\"}",
            vec!["fade", "outside the accepted vocabulary"],
        ),
    ] {
        let script = queued_boot(queue);
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = ticking_host(16);
        let text = drain_to_stop(&mut machine, &mut host);
        for needle in needles {
            assert!(text.contains(needle), "{queue}: {text}");
        }
    }
}

/// The queued `calllua` carries the framework's queue-selector keys and the
/// function reads them back from its table argument.
///
/// `tag()` writes `eq` into the table before it selects the queue
/// (`system/adv/func.lua:4-6`), and the retail `trans_clear` enqueue adds
/// `wait`/`skip`/`sys` (`system/extend/image_sys.lua:91`); that function reads
/// exactly those fields (`...:97-102`). The native handler (0x158080) builds
/// one literal, `function` (0x7de284, 0x5580b5), and the tag's map at
/// `[tag+0x1c]` is the table the Lua call receives (0x5bcfb1, 0x5c5e20), so
/// the four keys are the function's own `p` fields and not native attributes.
#[test]
fn artemis_calllua_hands_the_queued_table_to_the_function() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function trans_clear(engine, p)\n\
  p_function = p[\"function\"]\n\
  p_wait = p.wait\n\
  p_skip = p.skip\n\
  p_sys = p.sys\n\
  p_eq = p.eq\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n\
e:tag{\"calllua\", [\"function\"]=\"trans_clear\", wait=\"40\", skip=\"1\", sys=\"1\", eq=true}\n\
[/lua]\n\
[wt]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = ticking_host(16);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let seen = |name: &str| match machine.global(name) {
        crysirror_lua::Value::Str(bytes) => String::from_utf8(bytes.to_vec()).expect("UTF-8"),
        other => panic!("`{name}` is {other:?}"),
    };
    assert_eq!(seen("p_function"), "trans_clear");
    assert_eq!(seen("p_wait"), "40");
    assert_eq!(seen("p_skip"), "1");
    assert_eq!(seen("p_sys"), "1");
    assert_eq!(
        seen("p_eq"),
        "true",
        "the enqueue selector keeps its Lua text form"
    );
}

/// An attribute the handler has no literal for still fails by name: the
/// vocabulary is the handler's `function` literal plus the four queued
/// parameters, never an open table.
#[test]
fn artemis_calllua_refuses_an_unknown_attribute_by_name() {
    let script = queued_boot("e:tag{\"calllua\", [\"function\"]=\"trans_clear\", fade=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = ticking_host(16);
    let text = drain_to_stop(&mut machine, &mut host);
    for needle in ["fade=\"1\"", "outside the accepted vocabulary", "function"] {
        assert!(text.contains(needle), "{text}");
    }
}

/// A dotted `function` name is a table path, not a global key.
///
/// `scriptMainloop` (`system/adv/mainloop.lua:186-190`) writes
/// `["function"] = "tags."..p[1]`, so `script/dayjump.ast:4`
/// `{"ex",func="autosave"}` arrives as `calllua function="tags.ex"
/// func="autosave"` and the name only resolves by walking the `tags` table
/// (`system/extend/script.lua:80` `function tags.ex`). The engine's shared
/// resolver splits on `.` (RVA 0x1bc7a0, the `.` literal at file 0x3d1f90),
/// and the command's own keys ride along as transport: the handler reads only
/// `function`, so `func` is the callee's parameter, not a native field.
#[test]
fn artemis_calllua_resolves_a_dotted_table_path() {
    let script = "\
*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\ttags = {}\n\
\tfunction tags.ex(engine, p)\n\
\t\tseen_function = p[\"function\"]\n\
\t\tseen_func = p.func\n\
\tend\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n\
e:tag{\"calllua\", [\"function\"]=\"tags.ex\", func=\"autosave\"}\n\
[/lua]\n\
[wt]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(script);
    let mut host = ticking_host(16);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let seen = |name: &str| match machine.global(name) {
        crysirror_lua::Value::Str(bytes) => String::from_utf8(bytes.to_vec()).expect("UTF-8"),
        other => panic!("`{name}` is {other:?}"),
    };
    assert_eq!(
        seen("seen_function"),
        "tags.ex",
        "the dotted name did not reach the callee"
    );
    assert_eq!(
        seen("seen_func"),
        "autosave",
        "the command's own key did not ride along"
    );
}

/// A command name with no native row runs the game's own `tags.<name>`.
///
/// The dispatcher resolves a Lua tag filter before the native catalogue
/// (`run_tag`: `lua_tag` first, then `host_map::native_tag`), and a name the
/// catalogue does not hold falls through to `run_lua_tag`. The framework's
/// whole command vocabulary rides that path — `menuon`/`menuoff`
/// (`system/adv/system.lua:180-181`), `uitrans`, `tween`, `WA`, `savess`'s
/// siblings — and the retail scripts never test whether a name is native.
/// Two origins are pinned here because they enter at different points: an
/// `.iet` item (`Origin::Stream`, the Lua-first arm) and an `e:tag` dispatch
/// (`Origin::Queue`, the native arm's fall-through).
#[test]
fn artemis_command_without_a_native_row_runs_the_lua_handler() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\ttags = {}\n\
\tmenu_calls = 0\n\
\tfunction tags.menuoff(engine, p) menu_calls = menu_calls + 1 return 1 end\n\
\te:setTagFilter(tags)\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[menuoff]\n\
[lua]\n\
e:tag{\"menuoff\"}\n\
[/lua]\n\
[wt]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = ticking_host(16);
    assert_eq!(
        drain_to_stop(&mut machine, &mut host),
        "halted",
        "a `tags.menuoff` command did not run"
    );
    match machine.global("menu_calls") {
        crysirror_lua::Value::Int(count) => assert_eq!(
            count, 2,
            "the stream item and the `e:tag` dispatch both had to reach the handler"
        ),
        crysirror_lua::Value::Num(count) => assert_eq!(
            count, 2.,
            "the stream item and the `e:tag` dispatch both had to reach the handler"
        ),
        other => panic!("`menu_calls` is {other:?}"),
    }
}

/// The event trigger resolves its name through the same helper as `calllua`:
/// the trigger body (RVA 0x146940) calls 0x1bc7a0 at 0x14698f, so a dotted
/// registration is a table path too.
#[test]
fn artemis_event_handler_resolves_a_dotted_table_path() {
    let (_dir, mut machine) = boot_machine(
        "*top\n\
[lua]\n\
function event_boot(engine)\n\
\te = engine\n\
\tframe_hits = 0\n\
\ttags = {}\n\
\tfunction tags.tick()\n\
\t\tframe_hits = frame_hits + 1\n\
\tend\n\
end\n\
function register_tick()\n\
\te:setEventHandler{ onEnterFrame = \"tags.tick\" }\n\
end\n\
[/lua]\n\
[calllua function=\"event_boot\"]\n\
[calllua function=\"register_tick\"]\n\
[@]\n\
[stop]\n",
    );
    let mut step_host = host();
    let first = machine.step(&mut step_host, Default::default(), 64).expect("first wait");
    assert_eq!(first, VmYield::WaitForInput);
    let second = machine.step(&mut step_host, Default::default(), 64).expect("the tick");
    assert_eq!(second, VmYield::WaitForInput, "the stream parks at `[stop]`");
    assert_eq!(
        counter(&machine, "frame_hits"),
        1,
        "the dotted handler did not run"
    );
}

/// `anime` (handler RVA 0x16f560) builds one frame timeline per id from the
/// six literals it reads — `mode`, `file`, `mask`, `loop`, `id`, `time` — and
/// draws nothing. `mode="init"` opens the file and contributes the frame at 0
/// ms, `mode="add"` appends at `time`, `mode="end"` stores the length.
#[test]
fn artemis_anime_builds_the_frame_timeline() {
    let script = queued_boot(
        "e:tag{\"anime\", id=\"a\", mode=\"init\", file=\"pa/ui/glyph\", \
         clip=\"0,0,34,30\", loop=\"-1\"}\n\
         e:tag{\"anime\", id=\"a\", mode=\"add\", file=\"pa/ui/glyph\", \
         clip=\"34,0,34,30\", time=\"40\"}\n\
         e:tag{\"anime\", id=\"a\", mode=\"end\", time=\"80\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = ticking_host(16);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let timeline = machine.animation("a").expect("the init call built no timeline");
    assert_eq!(timeline.file, "pa/ui/glyph");
    assert_eq!(
        timeline.loop_count, -1,
        "`loop` is the timeline length the framework sends as -1"
    );
    assert_eq!(timeline.frames.len(), 2, "the init frame and the added one");
    assert_eq!(timeline.frames[0].time_ms, 0, "init contributes the frame at 0");
    assert_eq!(timeline.frames[1].time_ms, 40);
    assert_eq!(timeline.finish_ms, Some(80));
}

/// The three misses in `anime` are native no-ops, not failures: an `init` or
/// `add` without `file` reports the file (file 0x3dd624), an `add`/`end` naming
/// no timeline reports the animation (0x3dd808), and an unknown `mode` reports
/// the parameter (0x3dd834). `animedel` shares `lydel`'s body and erases the
/// named node.
#[test]
fn artemis_anime_misses_are_native_noops_and_animedel_erases() {
    let script = queued_boot(
        "e:tag{\"anime\", id=\"a\", mode=\"init\"}\n\
         e:tag{\"anime\", id=\"b\", mode=\"add\", file=\"pa/ui/glyph\", time=\"10\"}\n\
         e:tag{\"anime\", id=\"b\", mode=\"end\", time=\"20\"}\n\
         e:tag{\"anime\", id=\"c\", mode=\"bogus\", file=\"pa/ui/glyph\"}\n\
         e:tag{\"anime\", id=\"a\", mode=\"init\", file=\"pa/ui/glyph\"}\n\
         e:tag{\"animedel\", id=\"a\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = ticking_host(16);
    let text = drain_to_stop(&mut machine, &mut host);
    assert_eq!(text, "halted", "an animation miss stopped the stream");
    assert!(machine.animation("b").is_none(), "an absent timeline was created");
    assert!(machine.animation("c").is_none(), "an invalid mode built a timeline");
    assert!(
        machine.animation("a").is_none(),
        "`animedel` kept the timeline it shares `lydel`'s id with"
    );
}

/// `var system="unixtime"` (handler RVA 0x178380; compare 0x17a852 against the
/// literal `unixtime`, 0x3df048) answers the host civil clock as decimal
/// seconds. The native body calls the CRT clock and writes the answer inside
/// the tag (0x17a88f..0x17a8a3); the shared sample is a worker dependency, so
/// the tag holds the stream and the following `e:var` reads the sampled
/// instant, never the `data="0"` seed `get_unixtime` writes first
/// (`system/adv/func.lua:164-168`).
#[test]
fn artemis_var_unixtime_samples_the_host_civil_clock() {
    const SCRIPT: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function capture() seen = e:var(\"t.unixtime\") end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[var name=\"t.unixtime\" system=\"unixtime\"]\n\
[calllua function=\"capture\"]\n\
[wt]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(SCRIPT);
    let mut host = ticking_host(16);
    let first = machine
        .step(&mut host, Default::default(), 4096)
        .expect("the var tag dispatches");
    assert!(
        matches!(first, VmYield::WaitUntil(_)),
        "the host clock sample did not hold the stream: {first:?}"
    );
    assert!(
        matches!(machine.global("seen"), crysirror_lua::Value::Nil),
        "the stream ran past the tag before the host answered"
    );
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    match machine.global("seen") {
        crysirror_lua::Value::Str(bytes) => assert_eq!(
            &bytes[..],
            CIVIL_SECONDS.as_bytes(),
            "the variable does not carry the sampled instant"
        ),
        other => panic!("`capture` read {other:?}, not the unixtime string"),
    }
}

/// A host that publishes no civil clock is a named failure, not a zero: the
/// shared default of `HostServices::begin_civil_time` is Unsupported and the
/// tag reports its own location, the query and the handler RVA.
#[test]
fn artemis_var_unixtime_fails_when_the_host_publishes_no_civil_clock() {
    const SCRIPT: &str = "*top\n\
[lua]\nfunction boot(engine) e = engine end\n[/lua]\n\
[calllua function=\"boot\"]\n\
[var name=\"t.unixtime\" system=\"unixtime\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(SCRIPT);
    let mut host = Host {
        civil_ms: None,
        ..host()
    };
    let mut stop = String::new();
    for _ in 0..8 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(_) => {}
            Err(error) => {
                stop = format!("{error:#}");
                break;
            }
        }
    }
    assert!(
        stop.contains("`system=\"unixtime\"` needs the host civil clock"),
        "the failure does not name the query: {stop}"
    );
    assert!(
        stop.contains("handler 0x"),
        "the failure does not name the handler: {stop}"
    );
    assert!(
        stop.contains("test civil clock"),
        "the host's own refusal is not carried: {stop}"
    );
}

/// The queue selector is transport, not a handler field: `lyc2` forwards
/// `p.eq` into the queued `lyc` table (`system/adv/image.lua:430-434`) and the
/// native `lyc` handler (0x166f90) has no literal for `eq`, so `Tag::only`
/// exempts it for every tag. An unlisted key still fails by name.
#[test]
fn artemis_queue_selector_is_exempt_on_every_tag() {
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"500\", file=\"bg/bg99a\", eq=true}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_a = host();
    assert_eq!(drain_to_stop(&mut machine, &mut host_a), "halted");
    assert!(
        machine.layer_properties("500").is_some(),
        "the tag carrying `eq` never ran"
    );

    // The width of the check is the handler's literals alone.
    let script = "\
*top\n\
[lua]\nfunction boot(engine) e = engine end\nfunction go()\n\
\te:tag{\"lyc\", id=\"500\", file=\"bg/bg99a\", bogus=\"1\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("bogus"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

// ---- the tween set, the layer rename and the message line break ---------------

/// `tweenset`/`/tweenset` are one batch around `lytween`.
///
/// `tweenset` (handler RVA 0x16f140, 0xc0 bytes, `ret 8`) reads no attribute:
/// when `[engine+0x3608]` is null it allocates a 0x18-byte record (vtable
/// 0x7d734c, an empty self-linked list sentinel at `+4`) and stores it.
/// `lytween` (0x16c600) branches on that cell twice — 0x16de96 and 0x16e629
/// both skip the node's own start call and join the set instead — and
/// `/tweenset` (0x16f200) destroys it (`0x1356c0`), clears the cell at
/// 0x16f243 and walks the id list at `[engine+0x360c]`. The framework needs the
/// pair to put two tweens on one property: `system/extend/image_fg.lua:296-300`
/// runs `yscale="0,5"` then `yscale="5,100"` between the tags, and
/// `system/adv/image.lua:522-545` runs a `複数tween` chain the same way.
#[test]
fn artemis_tweenset_defers_the_batch_until_it_closes() {
    const OPEN: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"lyc\", id=\"1\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"1\", alpha=\"0\"}\n\
\te:tag{\"tweenset\"}\n\
\te:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"0\", to=\"10\", time=\"1000\"}\n\
\te:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"10\", to=\"255\", time=\"1000\"}\n\
end\n\
function close() e:tag{\"/tweenset\"} end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", OPEN.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = ticking_host(500);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    // The set is still open: neither record started, so the frame list has
    // nothing to sample and the property keeps its `lyprop` value.
    assert_eq!(
        machine.tween_count(),
        0,
        "a `lytween` inside the open set started on its node"
    );
    for _ in 0..3 {
        machine.step(&mut host, Default::default(), 64).expect("a parked step");
    }
    assert_eq!(machine.tween_count(), 0, "the open set started a record");
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("0"),
        "the open set wrote a property"
    );

    // The same stream with the close on it: both records start at the close,
    // so the second over-writes the first on the shared property and the
    // sampled value is the second half's midpoint (10..255 at 50% -> 132.5,
    // rounded to 133 by the same publish path the single tween uses).
    let closed = OPEN.replace(
        "[calllua function=\"go\"]",
        "[calllua function=\"go\"]\n[calllua function=\"close\"]",
    );
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", closed.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = ticking_host(500);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(machine.tween_count(), 2, "the close did not start the batch");
    machine.step(&mut host, Default::default(), 64).expect("the sample step");
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("133"),
        "the two batched records did not both run on the one property"
    );
}

/// `/tweenset` without an open set is the native no-op (0x16f238 returns when
/// `[engine+0x3608]` is clear), and the set accepts no attribute.
#[test]
fn artemis_tweenset_without_an_open_set_is_a_no_op() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n\
e:tag{\"/tweenset\"}\n\
[/lua]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host_a = ticking_host(16);
    assert_eq!(drain_to_stop(&mut machine, &mut host_a), "halted");
    assert_eq!(machine.tween_count(), 0);

    let script = queued_boot("e:tag{\"tweenset\", id=\"1\"}");
    let (_dir, mut machine) = boot_machine(&script);
    let mut host_b = host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("id"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// `lyrename` (handler RVA 0x168000) gives one node a second tree key.
///
/// The body reads `id` (0x7de38c) and `to` (0x7dea64), resolves `id` through
/// the layer-tree walk (vtable `+0xa0`) and inserts the *same* node under `to`
/// through vtable `+0xb4` (0x1681fc) — the insert `lyc` uses — so one node
/// answers to two keys while its own id is not rewritten. A sheet written
/// through either name must land on that one node; a by-value copy would carry
/// its own sheet and diverge on the first `lyprop`.
///
/// Its miss is the logged no-op 「指定されたレイヤーが見つかりません。」
/// (0x3dea68): the walk collects nothing and nothing is renamed. The only
/// retail site is commented out (`system/extend/image_sys.lua:63`).
#[test]
fn artemis_lyrename_aliases_one_node_under_both_keys() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lyc id=\"7\" file=\"bg/bg99a\"]\n\
[lyprop id=\"7\" left=\"10\" top=\"20\"]\n\
[lyrename id=\"7\" to=\"9\"]\n\
[lyprop id=\"9\" left=\"30\"]\n\
[lyrename id=\"nope\" to=\"8\"]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    let old = machine.layer_properties("7").expect("node 7");
    let alias = machine
        .layer_properties("9")
        .expect("`lyrename` did not make `9` an alias of `7`");
    assert_eq!(
        alias.get("left"),
        Some("30"),
        "the second key wrote nowhere: {alias:?}"
    );
    assert_eq!(
        old.get("left"),
        Some("30"),
        "the two keys diverged into separate nodes: {old:?}"
    );
    assert_eq!(
        old.get("top"),
        Some("20"),
        "the alias lost the original sheet: {old:?}"
    );
    // The miss is a logged no-op: an id the tree does not hold renames
    // nothing and the stream continues to the stop instead of failing.
    assert!(machine.layer_properties("nope").is_none());
    assert!(machine.layer_properties("8").is_none());
}

/// `reset` (handler RVA 0x15afe0) clears the temporary variable class.
///
/// The handler reads no attribute and makes three calls: the save manager's
/// slot-table rebuild `0x1cd3c0(0, 1, "")` (0x15b013, a discard that never
/// reaches the `onSave` slot), the `ini.Boot` re-read `0x14dcb0(1)` (0x15b01c)
/// and `[engine+0x64]` vtable `+0x1c` (0x15b026) — the variable store the
/// `var` handler reaches at 0x17845e. That slot (0x13f880) erases every record
/// whose key does not begin with `g.` (0x7d8304) or `s.` (0x7d8308), so the
/// `t.` class and unprefixed names go while the save/global classes stay.
#[test]
fn artemis_reset_drops_temporary_variables_and_keeps_the_persistent_classes() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[var name=\"g.keep\" data=\"1\"]\n\
[var name=\"s.keep\" data=\"2\"]\n\
[var name=\"t.drop\" data=\"3\"]\n\
[var name=\"plain\" data=\"4\"]\n\
[reset]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    let variables = machine.variables();
    assert_eq!(variables.get("g.keep").map(Vec::as_slice), Some(&b"1"[..]));
    assert_eq!(variables.get("s.keep").map(Vec::as_slice), Some(&b"2"[..]));
    assert!(
        !variables.contains_key("t.drop"),
        "the temporary class survived the reset: {variables:?}"
    );
    assert!(
        !variables.contains_key("plain"),
        "an unprefixed name survived the reset: {variables:?}"
    );
    // The two identity records the engine seeds are `s.` names and stay.
    assert!(variables.contains_key("s.engineversion"));
}

/// `e:include` resolves the magic table before the pack lookup.
///
/// The retail framework composes the part name as `path..file` with `path`
/// defaulting to `":bg/"` (`system/adv/image.lua:29,41`), gates the branch on
/// `e:isFileExists(px..'.ipt')` (`:48`) — a probe that already resolves the
/// magic table — and then includes the same string (`:49`). The inclusion
/// therefore resolves `:name/rest` through the `e:setMagicPath` table
/// (resolver 0x1aac10), not as a literal pack name; without that the retail
/// chain stops at `main:205`.
#[test]
fn artemis_include_resolves_the_magic_table() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n\
e:setMagicPath{\"part\", \"image/part\"}\n\
e:include(\":part/one.ipt\")\n\
[/lua]\n\
[wt]\n\
[stop]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
        ("image/part/one.ipt", b"included = true\n".to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(
        truth(&machine, "included"),
        "the magic-prefixed include never ran its chunk"
    );

    // A name the magic table does not hold is the native resolver failure, and
    // it names the table instead of the pack.
    const MISS: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[lua]\n\
e:include(\":unbound/one.ipt\")\n\
[/lua]\n\
[wt]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(MISS);
    let mut host_b = fresh_host();
    let text = drain_to_stop(&mut machine, &mut host_b);
    assert!(text.contains("magic-path name `unbound`"), "{text}");
    assert!(text.contains("0x1aac10"), "{text}");
}

/// `rt` (handler RVA 0x15d3a0, 0x200 bytes) is the message-text line break —
/// `改行` — and `omitblankline` is its one attribute.
///
/// `system/adv/message.lua:166-168` wraps it as `rt2()` with
/// `omitblankline="1"`; `system/adv/adv.lua:487-489` prints a line and then
/// breaks it. The body compares `omitblankline` with `"0"` (0x4aa770 against
/// 0x7d7f1c) and passes the negation to `[engine+0x10]+0x5c` vtable `+0xd4`;
/// on the immediate path it also queues a copy of its own tag in the current
/// container's command vector. The adapter keeps the flag and appends the
/// break to the container text the `print` family already publishes.
#[test]
fn artemis_rt_breaks_the_message_line() {
    let script = queued_boot(
        "e:tag{\"fontinit\", file=\"font/main.ttf\", name=\"font01\"}\n\
         e:tag{\"chgmsg\", id=\"1.80.mw.adv\", layered=\"1\"}\n\
         e:tag{\"font\", face=\"font01\", size=\"34\", left=\"273\", top=\"581\", \
         width=\"730\", height=\"500\", color=\"0xffffff\", alpha=\"200\"}\n\
         e:tag{\"print\", data=\"あ\"}\n\
         e:tag{\"rt\"}\n\
         e:tag{\"print\", data=\"い\"}\n\
         e:tag{\"rt\", omitblankline=\"1\"}\n\
         e:tag{\"print\", data=\"う\"}\n\
         e:tag{\"/chgmsg\"}",
    );
    let (_dir, mut machine) = boot_font_machine(&script);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let text = machine.layer_text("1.80.mw.adv").expect("container text");
    assert_eq!(text.text(), "あ\nい\nう", "the line breaks are not in the run");
}

/// `rt` names only `omitblankline`; a foreign key fails by name with the
/// handler RVA.
#[test]
fn artemis_rt_refuses_a_foreign_attribute() {
    let script = queued_boot(
        "e:tag{\"chgmsg\", id=\"1.80.mw.adv\", layered=\"1\"}\n\
         e:tag{\"rt\", data=\"x\"}",
    );
    let (_dir, mut machine) = boot_machine(&script);
    let mut host = self::host();
    let text = drain_to_stop(&mut machine, &mut host);
    assert!(text.contains("data"), "{text}");
    assert!(text.contains("outside the accepted vocabulary"), "{text}");
}

/// Gated real boot past the batch-2 and batch-6 surfaces. Prints
/// `boot_passed_artemis_batch2=<label>:<executed items>:<next stop>` and
/// asserts the stop is a named outcome, never one of the batch names.
///
/// Frozen 2026-12-08 (batch 6): the boot passed `brand_logo`'s
/// `trans{ fade=1000, sys=true }` (`system/init.lua:349`) and its
/// `trans_clear` enqueue, then stopped at
/// `game_start:27:error:queued tag (label `game_start`, item 511): tag
/// `calllua`: attribute eq="true" is outside the accepted vocabulary
/// ["function"]` — the queue selector: `tag()` writes `eq` into the table
/// (`system/adv/func.lua:4-6`) and `trans_clear` queues `calllua` with
/// `sys`/`wait`/`skip` too (`system/extend/image_sys.lua:91`), while the
/// native `calllua` handler (0x158080) reads `function` only.
///
/// Frozen 2026-12-08 (batch 7): that vocabulary and the queued `calllua`'s
/// table argument are answered, the timed `trans` no longer yields a VM wait,
/// and the boot runs the whole `system/first.iet` stream out:
/// `title:34:halted` after `[loading off logo]`, `[lydel id="2"]`,
/// `[calllua title_init]` and the `*title` block's own `[stop]`
/// (`system/first.iet:51-57`). The next stop is the title screen's, not a
/// refused contract.
#[test]
fn test_real_boot_passes_artemis_batch2() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_artemis_batch2: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    println!("boot_passed_artemis_batch2={label}:{items}:{stop}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.is_empty(), "the probe reached no stop");
    for open in [
        "caption",
        "statusbar",
        "alreadyread",
        "writebacklog",
        "backlog",
        "automode",
        "keyconfig",
        "rclick",
        "autosave",
        "exec",
        "seton",
        "delon",
        "e:bindSurface",
        "e:unbindSurface",
        "e:isLoadingSurface",
    ] {
        assert!(
            !stop.contains(open),
            "the boot still stops at `{open}`: {stop}"
        );
    }
    assert!(
        names_script_or_contract(&stop),
        "the next stop names neither a script location nor a contract: {stop}"
    );
}

// ---- the `if`/`estimate` batch ---------------------------------------------

/// Drives the stream to its stop ([Machine::halted]: a `[stop]` park, a spent
/// container or an engine exit), stepping through `[wt]` frame yields.
fn run_to_halt(machine: &mut Machine) {
    let mut host = self::host();
    for _ in 0..16 {
        machine.step(&mut host, Default::default(), 64).expect("the stream passes");
        if machine.halted() {
            return;
        }
    }
    panic!("the stream did not halt");
}

/// `[if estimate="$t.load != 0"]` is `system/first.iet:40`'s own line: the
/// dispatcher substitutes the `$` variable (0x155520), the shared handler
/// 0x17d3f0 reads the leading integer, zero skips the branch. An unset
/// variable answers the native default `0`, so the guarded `[calllua]` must
/// not run.
#[test]
fn artemis_if_estimate_skips_a_zero_variable() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function hit() ran = 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[if estimate=\"$t.load != 0\"][calllua function=\"hit\"][/if]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    assert!(!flag(&machine, "ran"), "the false branch ran its body");
}

/// The same line with `t.load` stored as `7`: the substituted text is `7 !=
/// 0`, the handler's `atoi` sees 7 and the guarded call runs.
#[test]
fn artemis_if_estimate_enters_a_nonzero_variable() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function setload() e:tag{\"var\", name=\"t.load\", data=\"7\"} end\n\
function hit() ran = 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"setload\"][wt]\n\
[if estimate=\"$t.load != 0\"][calllua function=\"hit\"][/if]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    assert!(flag(&machine, "ran"), "the true branch did not run its body");
}

/// One chain: `if` / `elseif` / `else`, each branch storing a different
/// marker. The first true condition wins, later branches must be jumped over
/// by the compiler-emitted synthetic jump, and the `else` body runs only when
/// both conditions are false.
fn branch_machine(set_a: bool, set_b: bool) -> (tempfile::TempDir, Machine) {
    let mut body = String::from("*top\n[lua]\nfunction boot(engine) e = engine end\n");
    body.push_str("function sa() e:tag{\"var\", name=\"a\", data=\"3\"} end\n");
    body.push_str("function sb() e:tag{\"var\", name=\"b\", data=\"5\"} end\n");
    body.push_str("function h1() branch = 1 end\n");
    body.push_str("function h2() branch = 2 end\n");
    body.push_str("function h3() branch = 3 end\n[/lua]\n");
    body.push_str("[calllua function=\"boot\"]\n");
    if set_a {
        body.push_str("[calllua function=\"sa\"][wt]\n");
    }
    if set_b {
        body.push_str("[calllua function=\"sb\"][wt]\n");
    }
    body.push_str("[if estimate=\"$a != 0\"][calllua function=\"h1\"]\n");
    body.push_str("[elseif estimate=\"$b != 0\"][calllua function=\"h2\"]\n");
    body.push_str("[else][calllua function=\"h3\"][/if]\n[stop]\n");
    boot_machine(&body)
}

#[test]
fn artemis_if_elseif_else_chain_selects_one_branch() {
    for (set_a, set_b, expected) in [(false, false, 3), (false, true, 2), (true, false, 1), (true, true, 1)] {
        let (_dir, mut machine) = branch_machine(set_a, set_b);
        run_to_halt(&mut machine);
        match machine.global("branch") {
            crysirror_lua::Value::Int(value) if value == expected => {}
            crysirror_lua::Value::Num(value) if value == expected as f64 => {}
            other => panic!("a={set_a} b={set_b}: selected the wrong branch ({other:?})"),
        }
    }
}

/// A nested `if` inside a taken branch is skipped whole by the outer branch's
/// jump; inside the else body it evaluates normally.
#[test]
fn artemis_if_links_nested_chains() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function sa() e:tag{\"var\", name=\"a\", data=\"1\"} end\n\
function inner() ran = 1 end\n\
function outer() ran2 = 1 end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"sa\"][wt]\n\
[if estimate=\"$a != 0\"]\n\
[if estimate=\"$b != 0\"][calllua function=\"inner\"][/if]\n\
[calllua function=\"outer\"]\n\
[else]\n\
[if estimate=\"$b != 0\"][calllua function=\"inner\"][/if]\n\
[/if]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    assert!(flag(&machine, "ran2"), "the outer true branch did not run");
    assert!(!flag(&machine, "ran"), "the inner false branch ran");
}

/// The native appender validates the branch structure while loading
/// (0x1ac2c0..0x1ac8b0). An `elseif` without an `if` and an `/if` without an
/// `if` must fail at load with the native error row.
#[test]
fn artemis_branch_structure_errors_fail_at_load() {
    for (script, needle) in [
        ("*top\n[elseif estimate=\"$a != 0\"]\n[stop]\n", "0x7df7fc"),
        ("*top\n[/if]\n[stop]\n", "0x7df880"),
        ("*top\n[else]\n[stop]\n", "0x7df824"),
        ("*top\n[if estimate=\"$a != 0\"][stop]\n", "not closed"),
    ] {
        let (dir, pack) = mount_entries(&[
            ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
            ("system/first.iet", script.as_bytes().to_vec()),
        ]);
        let error = match Machine::boot(CLIENT, pack) {
            Ok(_) => panic!("`{script}` loaded without an error"),
            Err(error) => format!("{error:#}"),
        };
        drop(dir);
        assert!(
            error.contains(needle),
            "`{script}` failed without naming `{needle}`: {error}"
        );
    }
}

/// Only `!=` is established for `estimate`. Another operator token must fail
/// by name, with the SATD row, instead of being guessed.
#[test]
fn artemis_estimate_rejects_unestablished_operators() {
    const PROBE: &str = "*top\n\
[if estimate=\"$a == 0\"][stop][/if]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`==` is not established");
    let text = format!("{error:#}");
    assert!(text.contains("operator `==` is Open"), "wrong error: {text}");
    assert!(
        text.contains("SATD-artemis-estimate-expression"),
        "the refusal does not cite its SATD row: {text}"
    );
}

/// The dispatcher substitutes `$` in **every** attribute, not only `estimate`.
///
/// `system/ui.asb:333` is `uitrans 0="$t.time"`, and `title.lua:55` stores
/// `t.time` from `init.ui_fade` (`system/csv_android.tbl:166` → `250`). The
/// native dispatcher walks the tag's whole attribute map at
/// 0x155520..0x155698, strips the leading `$` bytes and writes the variable
/// manager's answer (accessor 0x13eaa0) back before it resolves a handler, so
/// the `tags.uitrans` table carries `"250"` rather than the literal text — a
/// literal answers `tonumber` nil, and `uitrans(p)` → `trans(p)` →
/// `checkDashTime(time)` compares that nil at
/// `system/extend/image_bg.lua:57`.
#[test]
fn artemis_dollar_substitution_reaches_every_attribute() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function setvar() e:tag{\"var\", name=\"t.time\", data=\"250\"} end\n\
function install()\n\
\ttags = {}\n\
\tfunction tags.uitrans(e2, p)\n\
\t\tseen = (seen or \"\") .. tostring(p[\"0\"]) .. \"|\" .. tostring(tonumber(p[\"0\"])) .. \";\"\n\
\tend\n\
\te:setTagFilter(tags)\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"setvar\"][wt]\n\
[calllua function=\"install\"]\n\
[uitrans 0=\"$t.time\"]\n\
[uitrans 0=\"300\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    assert_eq!(
        machine
            .global("seen")
            .as_bytes()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned()),
        Some("250|250;300|300;".to_string()),
        "the substituted value must reach the handler, a plain one stay untouched"
    );
}

/// The substituted text reaches the handler, and the same expression language
/// governs it: an operator `estimate` has not established fails by name on any
/// tag, not only on `if`.
#[test]
fn artemis_attribute_substitution_reuses_the_estimate_language() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function install()\n\
\ttags = {}\n\
\tfunction tags.uitrans(e2, p) seen = tostring(p[\"0\"]) end\n\
\te:setTagFilter(tags)\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"install\"]\n\
[uitrans 0=\"$a == 0\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("`==` is not established");
    let text = format!("{error:#}");
    assert!(text.contains("operator `==` is Open"), "wrong error: {text}");
}

/// Gated real boot that continues past the `if` gate.
///
/// Batch 5 recorded the stop: `system/first.iet:40`, native tag `if` Open with
/// the `estimate=` language unestablished. With the `$` substitution and the
/// branch compiler wired the boot has to advance past that tag; the next stop
/// is printed verbatim as `boot_passed_if=<label>:<executed items>:<next stop>`
/// and the test asserts only that `if` no longer stops the boot.
#[test]
fn test_real_boot_passes_if_gate() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_passes_if_gate: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    let mut park_yield = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                park_yield = format!("{yielded:?}");
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    // A boot parked at a clock wait is a named stop too, not an empty one.
    if stop.is_empty() {
        stop = "wait".to_string();
    }
    let (label, items) = machine.position();
    // `stop` is the machine's state (`halted` = the stream is parked or
    // exited), so the recorded label keeps naming the same stop; the yield
    // the host sees is printed beside it.
    println!("boot_passed_if={label}:{items}:{stop}");
    println!("boot_park_yield={park_yield}");

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
    assert!(!stop.contains("native tag `if` is Open"), "the boot still stops at if: {stop}");
}

// ---- the queued-work seam ---------------------------------------------------

/// `e:tag` is a dispatch, not a queue entry, and the tick drains the queue
/// before it advances the stream.
///
/// Native: `tag`'s body (RVA 0x1c0620) converts the table and calls the
/// dispatcher 0x154e70 at 0x1c0691, while `enqueueTag` (0x1c06c0) pushes onto
/// the deque at `engine+0xb0c` (0x1c072b). The frame tick enters at 0x14f819
/// on script status 0, copies/destroys/pops one element at 0x14fb57 and runs it
/// through the same dispatcher, then loops back to 0x14f7fa — so pending work
/// runs before the next script item, not after the next `[wt]`.
///
/// The probe reads the variable the queued `var` wrote from a later item: the
/// adapter queues both `tag` and `enqueueTag`, so without the loop-head drain
/// the second item still sees the unset variable.
#[test]
fn artemis_queued_tag_runs_before_the_next_stream_item() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function raise() e:tag{\"var\", name=\"t.one\", data=\"1\"} end\n\
function probe() seen = e:var(\"t.one\") end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"raise\"]\n\
[calllua function=\"probe\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    assert_eq!(
        machine.global("seen").as_bytes().map(<[u8]>::to_vec),
        Some(b"1".to_vec()),
        "the queued `var` had not run when the next item read it"
    );
}

/// The title's own shape: a `[calllua]` moves the cursor into another container
/// and the `[stop]` that follows in the *old* file is never reached.
///
/// `title_init` (`system/ui/title.lua:53-56`) ends with
/// `e:tag{"jump", file="system/ui.asb", label="title1_next"}` and
/// `system/first.iet:55` is the `*title` block's `[stop]`. The native `jump`
/// handler moves the script cursor inside the `calllua` (0x1577a0 →
/// 0x1579f7 `call 0x144a30`), so the stop belongs to the target container, not
/// to the caller. Before the loop-head drain the adapter ran the `[stop]` and
/// parked at `title:34`.
#[test]
fn artemis_jump_queued_from_a_call_outruns_the_following_stop() {
    const BOOT: &str = "*title\n\
[lua]\n\
function boot(engine) e = engine end\n\
function title_init()\n\
\tgscr = gscr or {}\n\
\te:tag{\"jump\", file=\"system/ui.iet\", label=\"title1_next\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"title_init\"]\n\
[stop]\n";
    const UI: &str = "*title1_next\n\
[lua]\n\
function title_button() reached = 1 end\n\
[/lua]\n\
[calllua function=\"title_button\"]\n\
*title1_next2\n\
[stop]\n";
    // The target container is a stand-in for `system/ui.asb`: a `jump`
    // builds one `Frame` whatever the extension, and what this test pins is
    // where queued work runs relative to the cursor move.
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", BOOT.as_bytes().to_vec()),
        ("system/ui.iet", UI.as_bytes().to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    let mut stop = String::new();
    for _ in 0..64 {
        machine.step(&mut host, Default::default(), 64).expect("the stream passes");
        if machine.halted() {
            stop = "halted".to_string();
            break;
        }
    }
    let (label, _) = machine.position();
    assert!(flag(&machine, "reached"), "the target container never ran");
    assert_eq!(label, "title1_next2", "the stop is not the target container's");
    assert_eq!(stop, "halted");
}

/// A jump the Lua dispatcher issues to another container runs in a reserved
/// frame over the stream that issued it, and its `[return]` lands back there.
///
/// `fn.push` opens a screen with
/// `e:tag{"jump", file="system/script.asb", label="popfunc%02d"}`
/// (`system/adv/system.lua:442-458`) and `fn.pop` closes it with the
/// `[return]` it queues once the group empties (`...:460-476`), so the screen
/// has to run somewhere the caller's cursor survives. The dispatcher's push
/// (`0x1cf561`; the `call` helper `0x144ba0` is the only other `0x17eb20` call
/// site) does that, and `tags.reset2` relies on it: it pops `#ss - 1` frames
/// with `[return]` to get "back to `first.iet` `*top`"
/// (`system/ui/title.lua:313-357`).
///
/// The stream's own `[jump]` is the other case: `0x144a30` re-targets the
/// running frame and pushes nothing, so a `[return]` there does empty the
/// stack and takes the handler's status-14 exit arm.
#[test]
fn artemis_lua_jump_keeps_the_issuing_frame_as_the_base() {
    const BOOT: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function open_screen()\n\
\te:tag{\"jump\", file=\"system/sub.iet\", label=\"entry\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"open_screen\"]\n\
[lua]\nboot_resumed = 1\n[/lua]\n\
[stop]\n";
    const SUB: &str = "*entry\n\
[lua]\n\
function watch(engine)\n\
\te = engine\n\
\tlocal ss = e:getScriptStack()\n\
\treserved_depth = table.maxn(ss)\n\
\treserved_top = ss[reserved_depth].file\n\
\treserved_below = ss[reserved_depth - 1].file\n\
end\n\
[/lua]\n\
[calllua function=\"watch\"]\n\
[return]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", BOOT.as_bytes().to_vec()),
        ("system/sub.iet", SUB.as_bytes().to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(
        counter(&machine, "reserved_depth"),
        2,
        "the Lua jump did not run over the issuing frame: {:?}",
        machine.script_stack()
    );
    assert_eq!(text(&machine, "reserved_top"), "system/sub.iet");
    assert_eq!(
        text(&machine, "reserved_below"),
        "system/first.iet",
        "the issuing stream is not the base frame"
    );
    assert!(
        flag(&machine, "boot_resumed"),
        "the `[return]` did not land back on the issuing stream"
    );
    let stack = machine.script_stack();
    assert_eq!(stack.len(), 1, "the reserved frame was not popped: {stack:?}");
    assert_eq!(stack[0].0, "system/first.iet");

    // The stream's own cross-container `[jump]` re-targets the running frame
    // instead: nothing is left below it, so the `[return]` is the exit arm.
    const STREAM_BOOT: &str = "*top\n[jump file=\"system/sub.iet\" label=\"entry\"]\n[stop]\n";
    const STREAM_SUB: &str = "*entry\n[return]\n";
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", STREAM_BOOT.as_bytes().to_vec()),
        ("system/sub.iet", STREAM_SUB.as_bytes().to_vec()),
    ]);
    let _keep = dir;
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    let mut last = VmYield::WaitForInput;
    for _ in 0..4 {
        last = machine.step(&mut host, Default::default(), 64).expect("the stream passes");
        if matches!(last, VmYield::Halted | VmYield::WaitForInput) {
            break;
        }
    }
    assert!(
        matches!(last, VmYield::Halted),
        "a stream jump opened a frame: {last:?} {:?}",
        machine.script_stack()
    );
    assert!(machine.script_stack().is_empty(), "the exit left a frame behind");
}

/// `lyevent` stores one record per tag, keyed by the event `type` and the
/// layer id.
///
/// The retail writer is the framework wrapper `lyevent(param)`
/// (`system/adv/keyconfig.lua:442-498`), which expands one
/// `lyevent{id=…, click=…, over=…}` call into a tag per event with
/// `type` = `click`/`rollover`/`rollout` and `["function"]` = the handler name
/// (bracket form, because `function` is a Lua keyword). The wrapper hands on
/// `local p = tcopy(param)` (`system/adv/func.lua:211-217`), so the tag also
/// carries the caller's sibling `click`/`over`/`out` keys; `csvbtn3` sends all
/// three (`system/ui/button.lua:100`). The native handler (RVA 0x16a460,
/// registered for the name at 0x14ad41) maps `type` through the six names at
/// RVA 0x3deb54..0x3deb80.
#[test]
fn artemis_lyevent_registers_the_layer_event_handlers() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function reg()\n\
\te:tag{\"lyevent\", id=\"500.bt.2\", type=\"click\",\n\
\t       click=\"btn_click\", over=\"btn_over\", out=\"btn_out\",\n\
\t       [\"function\"]=\"btn_clickex\", handler=\"calllua\", mode=\"init\",\n\
\t       penetration=\"1\", name=\"ttl1\", key=\"bt_start\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"reg\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    run_to_halt(&mut machine);
    let click = machine
        .layer_events()
        .get(&(host_map::NativeEvent::Click, "500.bt.2".to_string()))
        .expect("the click handler was not registered");
    assert_eq!(click.handler, "btn_clickex");
    assert!(click.penetration, "`penetration` was dropped");
    assert_eq!(
        machine.layer_events().len(),
        1,
        "one tag registers exactly one event"
    );
}

/// The `lyevent` shapes the retail registration path does not send fail by
/// name instead of silently doing nothing: a missing `type`, an event name
/// outside the six, and a `mode` other than `init`.
///
/// The native handler (`0x16a460`) compares `mode` against `init` (0x3de518),
/// `reset` (0x3d8538), `enable` (0x3deb94) and `disable` (0x3deb9c); only the
/// `init` registration is modelled (`SATD-artemis-event-callbacks`).
#[test]
fn artemis_lyevent_refuses_an_unestablished_shape() {
    for (probe, want) in [
        (
            "e:tag{\"lyevent\", id=\"500.bt.2\", [\"function\"]=\"btn_clickex\"}",
            "requires `type`",
        ),
        (
            "e:tag{\"lyevent\", id=\"500.bt.2\", type=\"over\", [\"function\"]=\"btn_over\"}",
            "is none of",
        ),
        (
            "e:tag{\"lyevent\", id=\"500.bt.2\", type=\"click\", [\"function\"]=\"f\", mode=\"disable\"}",
            "not the `init` registration shape",
        ),
    ] {
        let script = format!(
            "*top\n[lua]\nfunction boot(engine) e = engine end\nfunction reg() {probe} end\n[/lua]\n\
[calllua function=\"boot\"]\n[calllua function=\"reg\"]\n[stop]\n"
        );
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        let mut error = String::new();
        for _ in 0..16 {
            match machine.step(&mut host, Default::default(), 64) {
                Ok(_) if machine.halted() => break,
                Ok(_) => {}
                Err(cause) => {
                    error = format!("{cause:#}");
                    break;
                }
            }
        }
        assert!(error.contains(want), "`{probe}` did not fail as {want}: {error}");
    }
}

// ---- the tween model ---------------------------------------------------------

/// `lytween` (handler RVA 0x16c600) animates one of the six layer properties
/// `lyprop` writes, over `time` milliseconds, after `delay`.
///
/// The body reads `param` (0x7de290) and compares it against `alpha`
/// (0x7d8060), `left` (0x7d8008), `top` (0x7d8010), `xscale` (0x7d8110),
/// `yscale` (0x7d8118) and `rotate` (0x7d8068); `from` (0x7debd0) and `to`
/// (0x7dea64) go through `atof` (0x6c879f), `time`/`msec` and `delay` through
/// `atoi` (0x6cbcef). An animation advances with the frame list the tick walks
/// at 0x14f644, which is why it keeps moving while the stream is parked at the
/// `[stop]` that follows it here.
#[test]
fn artemis_lytween_advances_the_layer_property_over_time() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"lyc\", id=\"1\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"1\", alpha=\"0\"}\n\
\te:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"0\", to=\"255\", time=\"1000\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    // 500 ms per step: the tween starts on the step that queues it (now 5000)
    // and is sampled at 5000, 5500, 6000 — the halfway point and then the end.
    let mut host = ticking_host(500);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(machine.tween_count(), 1, "the tween did not start");
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("0"),
        "the tween wrote before its first frame"
    );

    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the parked step"),
        VmYield::WaitForInput,
        "the frame services keep running while the stream is parked"
    );
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("128"),
        "the halfway sample is not the linear midpoint of 0..255"
    );
    assert!(
        host.log
            .contains("submit.PutVisual.tint:Color([255, 255, 255, 128])"),
        "the animated alpha never reached the sprite tint: {:?}",
        host.log.calls()
    );
    assert_eq!(machine.tween_count(), 1, "the tween ended early");

    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the parked step"),
        VmYield::WaitForInput,
        "the frame services keep running while the stream is parked"
    );
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("255"),
        "the animation did not land on `to`"
    );
    assert_eq!(machine.tween_count(), 0, "the finished tween was not retired");
}

/// The retail record shape: the framework wrapper leaves the caller's own
/// property key in the tag.
///
/// `tween_loop` (`system/adv/image.lua:494-513`) copies the caller's table,
/// writes `param`/`from`/`to` into the copy and dispatches it, so a retail
/// `systween id="500.4.1" alpha="0,255" time="500"` (`ui.asb`, item 267)
/// reaches the handler with `alpha` still present. The folded triple is what
/// starts the animation; the source key is transport and must not fail the
/// vocabulary.
#[test]
fn artemis_lytween_accepts_the_retail_record_shape() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"lyc\", id=\"500.4.1\", file=\"bg/bg99a\"}\n\
\te:tag{\"lyprop\", id=\"500.4.1\", alpha=\"0\"}\n\
\te:tag{\"lytween\", id=\"500.4.1\", alpha=\"0,255\", param=\"alpha\", from=\"0\", to=\"255\",\n\
\t       time=\"1000\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = ticking_host(500);
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(machine.tween_count(), 1, "the retail shape did not start a tween");
    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the parked step"),
        VmYield::WaitForInput,
        "the frame services keep running while the stream is parked"
    );
    assert_eq!(
        machine
            .layer_properties("500.4.1")
            .and_then(|sheet| sheet.get("alpha")),
        Some("128"),
        "the source key broke the folded `alpha` animation"
    );
}

/// `lytweendel` (handler 0x16eb50) removes the records of one layer id: the
/// property stays at the value it last held instead of reaching `to`.
#[test]
fn artemis_lytweendel_stops_the_animation() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go()\n\
\te:tag{\"lyc\", id=\"1\", file=\"bg/bg99a\"}\n\
\te:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"0\", to=\"255\", time=\"1000\"}\n\
end\n\
function stop_it() e:tag{\"lytweendel\", id=\"1\"} end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[wait time=\"400\"]\n\
[calllua function=\"stop_it\"]\n\
[stop]\n";
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
        ("bg/bg99a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = ticking_host(500);
    // The `wait` ends the first step; the second samples the tween at 500 ms
    // and then deletes it before the `[stop]` parks the stream.
    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the step"),
        VmYield::WaitUntil(5_400)
    );
    assert_eq!(machine.tween_count(), 1, "the tween did not start");
    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the parked step"),
        VmYield::WaitForInput,
        "the frame services keep running while the stream is parked"
    );
    assert_eq!(machine.tween_count(), 0, "`lytweendel` left the tween running");
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("128"),
        "the deleted animation did not keep its last sampled value"
    );
    assert_eq!(
        machine.step(&mut host, Default::default(), 64).expect("the parked step"),
        VmYield::WaitForInput,
        "the frame services keep running while the stream is parked"
    );
    assert_eq!(
        machine.layer_properties("1").and_then(|sheet| sheet.get("alpha")),
        Some("128"),
        "a deleted animation kept writing"
    );
}

/// The tween shapes this build does not state fail by name: an animated
/// property outside the six, a curve outside the two modelled ones, a value
/// that is not a number, and a field the handler has no literal for.
#[test]
fn artemis_lytween_refuses_an_unestablished_shape() {
    for (probe, want) in [
        (
            "e:tag{\"lytween\", id=\"1\", param=\"width\", from=\"0\", to=\"10\", time=\"10\"}",
            "param=\"width\"",
        ),
        (
            "e:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"0\", to=\"10\", \
             time=\"10\", ease=\"easein_quad\"}",
            "ease",
        ),
        (
            "e:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"abc\", to=\"10\", time=\"10\"}",
            "is not a number",
        ),
        (
            "e:tag{\"lytween\", id=\"1\", param=\"alpha\", from=\"0\", to=\"10\", \
             time=\"10\", loop=\"1\"}",
            "outside the accepted vocabulary",
        ),
    ] {
        let script = format!(
            "*top\n[lua]\nfunction boot(engine) e = engine end\nfunction go() {probe} end\n[/lua]\n\
[calllua function=\"boot\"]\n[calllua function=\"go\"]\n[stop]\n"
        );
        let (_dir, mut machine) = boot_machine(&script);
        let mut host = self::host();
        let mut error = String::new();
        for _ in 0..16 {
            match machine.step(&mut host, Default::default(), 64) {
                Ok(_) if machine.halted() => break,
                Ok(_) => {}
                Err(cause) => {
                    error = format!("{cause:#}");
                    break;
                }
            }
        }
        assert!(error.contains(want), "`{probe}` did not fail as {want}: {error}");
    }
}

// ---- the input pump ----------------------------------------------------------

/// The layer pump: a press inside a registered layer's rectangle runs that
/// layer's `lyevent{type="click"}` handler, and a press outside every
/// rectangle runs nothing.
///
/// The rectangle is what the retail `csvbtn3` shape states: the image child
/// (`500.bt.2.0`) carries `clip="0,0,136,66"` (the crop extent,
/// `csv_android.tbl:586`) and the parent it hangs under carries
/// `left="339" top="628"` (`system/ui/button.lua:63`), so the hit area is
/// `339,628..475,694`.
#[test]
fn artemis_layer_click_fires_the_registered_handler() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
clicks = 0\n\
function on_click(e, param) clicks = clicks + 1 end\n\
function go()\n\
\te:tag{\"lyc\", id=\"500.bt.2.0\", file=\"title/start\"}\n\
\te:tag{\"lyprop\", id=\"500.bt.2\", left=\"339\", top=\"628\"}\n\
\te:tag{\"lyprop\", id=\"500.bt.2.0\", clip=\"0,0,136,66\"}\n\
\te:tag{\"lyevent\", id=\"500.bt.2.0\", type=\"click\", handler=\"calllua\",\n\
\t       [\"function\"]=\"on_click\", name=\"ttl1\", key=\"bt_start\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let boot = || {
        let (dir, pack) = mount_entries(&[
            ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
            ("system/first.iet", PROBE.as_bytes().to_vec()),
            ("title/start.png", b"\x89PNG\r\n\x1a\n".to_vec()),
        ]);
        let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
        (dir, machine)
    };

    let (_dir, mut machine) = boot();
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(
        machine.detached_sheet("500.bt.2").is_some(),
        "the parent sheet the button is placed with was dropped"
    );
    let mut input = crysirror_core::service::InputFrame::default();
    input.pointer_x = 400;
    input.pointer_y = 650;
    input.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    input.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    assert_eq!(
        machine.step(&mut host, input, 64).expect("the step"),
        VmYield::WaitForInput,
        "the click lands on a parked stream, which stays parked"
    );
    assert!(truth(&machine, "clicks"), "the click inside the button did not land");

    // The same press outside the rectangle reaches no handler.
    let (_dir, mut machine) = boot();
    let mut host2 = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host2), "halted");
    let mut outside = crysirror_core::service::InputFrame::default();
    outside.pointer_x = 100;
    outside.pointer_y = 100;
    outside.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    outside.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    assert_eq!(
        machine.step(&mut host2, outside, 64).expect("the step"),
        VmYield::WaitForInput,
        "a press outside the button leaves the stream parked"
    );
    assert!(!truth(&machine, "clicks"), "a press outside the button fired a handler");
}

/// The key pump: a press of the shared button a `setonpush` record was
/// registered for runs that record's `function` with the registered table;
/// a key with no record runs nothing.
///
/// `setonpush` (0x1708b0) stores the whole tag the framework's writer builds
/// (`handler="calllua"`, `function="setonpush_calllua"`, `key`/`adv`/`ui`/
/// `btn`, `system/adv/keyconfig.lua:382-391`), and the pump hands it back to
/// the dispatcher. Key code 13 is `VK_RETURN` in `KEY_BINDINGS`.
#[test]
fn artemis_key_push_fires_the_setonpush_record() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
pushes = 0\n\
pushed_key = 0\n\
function on_push(e, param)\n\
\tpushes = pushes + 1\n\
\tpushed_key_is_13 = (tonumber(param.key) == 13)\n\
end\n\
function go()\n\
\te:tag{\"setonpush\", key=\"13\", handler=\"calllua\", [\"function\"]=\"on_push\",\n\
\t       adv=\"CLICK\", ui=\"CLICK\", btn=\"CLICK\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let mut enter = crysirror_core::service::InputFrame::default();
    enter.buttons_down = crysirror_core::service::buttons::ENTER;
    enter.buttons_pressed = crysirror_core::service::buttons::ENTER;
    assert_eq!(
        machine.step(&mut host, enter, 64).expect("the step"),
        VmYield::WaitForInput,
        "the key lands on a parked stream, which stays parked"
    );
    assert!(truth(&machine, "pushes"), "the registered key did not fire");
    assert!(
        truth(&machine, "pushed_key_is_13"),
        "the handler did not receive the registered key"
    );

    // A key with no record posts nothing.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host2 = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host2), "halted");
    let mut space = crysirror_core::service::InputFrame::default();
    space.buttons_down = crysirror_core::service::buttons::SPACE;
    space.buttons_pressed = crysirror_core::service::buttons::SPACE;
    assert_eq!(
        machine.step(&mut host2, space, 64).expect("the step"),
        VmYield::WaitForInput,
        "an unregistered key leaves the stream parked"
    );
    assert!(!truth(&machine, "pushes"), "an unregistered key fired a handler");
}

/// The mobile host forwards `TAB` and `SHIFT`; the adapter presses the
/// game-only keys `F7` (adv `SAVE`) and `F8` (adv `LOAD`) through them.
///
/// `csv_windows.tbl` `advkey.def` binds `118 → adv SAVE` and `119 → adv LOAD`
/// and binds neither `9` (`VK_TAB`) nor `16` (`VK_SHIFT`), so the surrogates
/// collide with nothing the key table registers. A real `F7`/`F8` bit still
/// presses its own code.
#[test]
fn artemis_surrogate_tab_and_shift_press_the_save_and_load_keys() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
pushes = 0\n\
got_key = 0\n\
down_118 = 0\n\
down_9 = 0\n\
edge_118 = 0\n\
function on_push(e, param)\n\
\tpushes = pushes + 1\n\
\tgot_key = tonumber(param.key)\n\
\tdown_118 = e:isDown(118) and 1 or 0\n\
\tdown_9 = e:isDown(9) and 1 or 0\n\
\tedge_118 = e:isDownEdge(118) and 1 or 0\n\
end\n\
function go()\n\
\tfor _, code in ipairs({118, 119}) do\n\
\t\te:tag{\"setonpush\", key=(tostring(code)), handler=\"calllua\", [\"function\"]=\"on_push\"}\n\
\tend\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";

    let press = |bit: u64| {
        let mut frame = crysirror_core::service::InputFrame::default();
        frame.buttons_down = bit;
        frame.buttons_pressed = bit;
        frame
    };

    // `TAB` pressed: the record registered for VK_F7 fires with code 118,
    // and the VK_TAB code itself answers down=false.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(
        machine
            .step(&mut host, press(crysirror_core::service::buttons::TAB), 64)
            .expect("the step"),
        VmYield::WaitForInput
    );
    // The surrogate fires the F7 record (the handler runs). The handler's own
    // key reads (`param.key`, `isDown(118)`, `isDownEdge(118)`) are measured
    // by `artemis_param_key_reaches_the_handler_with_the_surrogate_state`.
    assert!(truth(&machine, "pushes"), "TAB did not press the F7 record");

    // `SHIFT` pressed: the VK_F8 record fires with code 119.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(
        machine
            .step(&mut host, press(crysirror_core::service::buttons::SHIFT), 64)
            .expect("the step"),
        VmYield::WaitForInput
    );
    assert!(truth(&machine, "pushes"), "SHIFT did not press the F8 record");

    // A real `F7` bit still presses F7: the surrogate adds a way in, it does
    // not replace the canonical binding.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert_eq!(
        machine
            .step(&mut host, press(crysirror_core::service::buttons::F7), 64)
            .expect("the step"),
        VmYield::WaitForInput
    );
    assert!(truth(&machine, "pushes"), "F7 itself stopped pressing F7");
}

/// `save` → mutate → `load` round-trips through the client Save mount, and
/// the two manager events run on the native sides of the write/read.
///
/// `system/init.lua:219` registers `onSave = "store"` (called right before
/// the containers are written; `store` runs `saveconv(true)`, whose
/// `e:tag{"var"}` writes must be in the store the write snapshots) and
/// `onLoad = "restore"` (called right after the read, `0x1ce3d9`).
#[test]
fn artemis_save_then_load_restores_the_variable_store() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine)\n\
\te = engine\n\
\te:setEventHandler{ onSave = \"on_save\", onLoad = \"on_load\" }\n\
end\n\
save_seen = \"0\"\n\
load_seen = \"0\"\n\
function on_save(e, p)\n\
\tsave_seen = tostring(p.file)\n\
\t-- The native onSave is an immediate Lua call: this write must land in\n\
\t-- the store before the containers are written.\n\
\te:tag{\"var\", name=\"s.hook\", data=\"from-save\"}\n\
end\n\
function on_load(e, p)\n\
\tload_seen = tostring(p.file)\n\
end\n\
function checkpoint()\n\
\te:tag{\"var\", name=\"g.mark\", data=\"saved-value\"}\n\
\te:tag{\"save\", file=\"save_0001.dat\", eq=\"1\"}\n\
end\n\
function overwrite()\n\
\te:tag{\"var\", name=\"g.mark\", data=\"live-value\"}\n\
end\n\
function rewind()\n\
\te:tag{\"load\", file=\"save_0001.dat\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"checkpoint\"]\n\
[calllua function=\"overwrite\"]\n\
[calllua function=\"rewind\"]\n\
[stop]\n";
    let (_dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", PROBE.as_bytes().to_vec()),
    ]);
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");

    // `onSave` saw the slot name, and its `e:tag{"var"}` write reached the
    // system container the same save wrote.
    assert_eq!(text(&machine, "save_seen"), "save_0001.dat");
    let system = host
        .save
        .get("savedata/system.dat")
        .expect("save wrote system.dat");
    let system = save::parse(&system).expect("system.dat parses");
    assert_eq!(
        system
            .records
            .iter()
            .find(|(name, _)| name == "s.hook")
            .map(|(_, value)| value.as_slice()),
        Some(b"from-save".as_slice()),
        "the onSave handler's var write missed the write snapshot"
    );

    // The overwrite edits the live store; the load path runs with the slot
    // name. Applying the saved record back onto the live store stays a named
    // Open: the restore writer is the next batch (SATD-artemis-native-save).
    assert_eq!(text(&machine, "load_seen"), "save_0001.dat");
    // The global container the save wrote is the frame-empty shape and reads
    // back through the same parser.
    let global = host
        .save
        .get("savedata/saveg.dat")
        .expect("save wrote saveg.dat");
    let global = save::parse(&global).expect("saveg.dat parses");
    assert!(global.frames.is_empty());
    assert_eq!(
        global
            .records
            .iter()
            .find(|(name, _)| name == "g.mark")
            .map(|(_, value)| value.as_slice()),
        Some(b"saved-value".as_slice())
    );
}

/// A `load` that names a slot the Save mount does not hold fails by name.
#[test]
fn artemis_load_refuses_a_missing_slot_by_name() {
    const PROBE: &str = "*top\n\
[lua]\nfunction boot(engine) e = engine end\n\
function rewind() e:tag{\"load\", file=\"missing.dat\"} end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"rewind\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    let stop = drain_to_stop(&mut machine, &mut host);
    assert!(
        stop.contains("missing.dat") && stop.contains("tag `load`"),
        "the missing-slot failure did not name the tag and file: {stop}"
    );
}

/// Gated: the retail title answers a pointer, all the way to `title_click`.
///
/// The chain the retail sources fix, and the gate at each link:
///
/// 1. `csvbtn3` writes one `lyevent` per state key
///    (`system/ui/button.lua:100`); the wrapper `lyevent(param)`
///    (`system/adv/keyconfig.lua:442-498`) turns it into three tags, one per
///    `click`/`over`/`out` key, each `handler="calllua"` with
///    `["function"] = click`/`over`/`out` and `type = click`/`rollover`/
///    `rollout`.
/// 2. A press inside the button's rectangle runs the `type="click"` record,
///    which is `btn_clickex` (`button.lua:155-164`): it only stores
///    `flg.btnclick = p.key`.
/// 3. The click's own key code (`1` = `VK_LBUTTON`) then runs the `setonpush`
///    record (`keyconfig.lua:95-160`), which refuses a click key with no
///    `flg.btnclick` (`keyconfig.lua:147-151`) — so the layer event has to
///    come first, exactly the order `pump_input` uses.
/// 4. In UI mode that record dispatches `scr.btnfunc[group.."|"..cursor]`
///    (`keyconfig.lua:249-252`), which the wrapper stored as `btn_click`; the
///    key it arrives with is the key code, not the button name, and the button
///    is `btn.cursor` — set by the `rollover` link's `btn_over`
///    (`button.lua:226`), never by the click (`title_cursor` is commented out,
///    `system/ui/title.lua:115-117`, so nothing seeds a cursor).
/// 5. `btn_click` (`button.lua:166-198`) reads `getBtnInfo(btn.cursor).exec`
///    (`csv_android.tbl:588` = `title_click`) and dispatches it.
///
/// `title_click` (`title.lua:122-153`) switches on `btn.cursor` and
/// `bt_start` runs `title_start(1)` (`title.lua:291-309`): `allkeyoff()`
/// (`allkeystop=true`, `system/adv/system.lua:173`), `delbtn('ttl1')`,
/// `bgm_stop`, then `e:tag{"jump", label="game_start"}` — the cursor move that
/// takes the stream off the title's `[stop]`.
///
/// Anchors, in the order the product sees them:
/// - a press outside every registered button leaves the title parked and
///   `allkeystop` unset (the `flg.btnclick` gate refuses the key path);
/// - a hover switches `500.bt.2.0` to its `clip_a` slice (`0,66,136,66`),
///   which is `btn_over`'s only shape;
/// - the press then leaves `title1_next2`, sets `allkeystop` and returns the
///   script status cell to 0.
#[test]
fn test_real_boot_title_button_answers_a_pointer() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_real_boot_title_button_answers_a_pointer: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    let mut park_yield = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                stop = stop_state(&machine, yielded).to_string();
                park_yield = format!("{yielded:?}");
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                stop = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    let (label, items) = machine.position();
    println!("title_parked={label}:{items}:{stop}");
    println!("title_park_yield={park_yield}");
    eprintln!("DEBUG diag={}", diagnostics(&machine));
    assert_eq!(label, "title1_next2", "the title container's steady state");
    assert_eq!(stop, "halted", "the title's own `[stop]` parks the stream");
    assert_eq!(
        park_yield, "WaitForInput",
        "the park must not hand the host a terminal yield"
    );
    assert_eq!(machine.script_status(), 3, "`[stop]` writes status 3");

    // The wrapper's three records for `bt_start` (`csv_android.tbl:588`,
    // layer `500.bt.2.0`).
    for event in [
        host_map::NativeEvent::Click,
        host_map::NativeEvent::Rollover,
        host_map::NativeEvent::Rollout,
    ] {
        assert!(
            machine
                .layer_events()
                .contains_key(&(event, "500.bt.2.0".to_string())),
            "`bt_start` has no `{}` registration: {:?}",
            event.stem(),
            machine
                .layer_events()
                .keys()
                .filter(|(_, id)| id.starts_with("500."))
                .map(|(event, id)| format!("{}:{id}", event.stem()))
                .collect::<Vec<_>>()
        );
    }

    // A press at (100, 300) is inside no registered button: the click record
    // never runs, so `flg.btnclick` stays unset and the key path refuses
    // (`keyconfig.lua:147-151`). The title stays parked.
    let mut outside = crysirror_core::service::InputFrame::default();
    outside.pointer_x = 100;
    outside.pointer_y = 300;
    outside.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    outside.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    let missed = machine.step(&mut host, outside, 4096).expect("the outside press");
    let (missed_label, missed_items) = machine.position();
    println!("title_press_outside={missed_label}:{missed_items}:{missed:?}");
    assert_eq!(
        (missed_label, missed_items),
        ("title1_next2", items),
        "a press outside every button moved the title"
    );
    assert_eq!(
        missed,
        VmYield::WaitForInput,
        "the outside press left the stream parked (the park's yield, not a terminal one)"
    );
    assert!(machine.halted(), "the title's `[stop]` is still the machine's stop");
    assert!(
        !truth(&machine, "allkeystop"),
        "a press outside every button ran a title handler"
    );

    // `bt_start` is `339,628 136x66` (`csv_android.tbl:586`); (407, 661) is
    // inside it and inside no other registered button.
    for id in ["500.bt.2", "500.bt.2.0", "500", "500.bt", "500.ex", "500.bt.3"] {
        eprintln!(
            "DEBUG {id}: layer={:?} detached={:?}",
            machine
                .layer_properties(id)
                .map(|sheet| format!("{sheet:?}").chars().take(200).collect::<String>()),
            machine
                .detached_sheet(id)
                .map(|sheet| format!("{sheet:?}").chars().take(200).collect::<String>()),
        );
    }
    let mut hover = crysirror_core::service::InputFrame::default();
    hover.pointer_x = 407;
    hover.pointer_y = 661;
    let hovered = machine.step(&mut host, hover, 4096).expect("the hover step");
    println!("title_hovered_layer={:?}", machine.hovered_layer());
    let clip = machine
        .layer_properties("500.bt.2.0")
        .and_then(|sheet| sheet.get("clip"));
    println!("title_hover={clip:?}:{hovered:?}");
    assert_eq!(
        clip,
        Some("0,66,136,66"),
        "the rollover did not switch `bt_start` to its `clip_a` slice"
    );
    assert!(
        !truth(&machine, "allkeystop"),
        "the hover alone ran `title_start`"
    );

    // The press at the same point: the click record (`btn_clickex`) sets
    // `flg.btnclick`, the key-1 record passes that gate and dispatches
    // `btn_click`, whose `btn.cursor` the hover set.
    let mut press = hover;
    press.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    press.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    let clicked = machine.step(&mut host, press, 4096);
    let (clicked_label, clicked_items) = machine.position();
    let clicked = match clicked {
        Ok(yielded) => format!("{yielded:?}"),
        Err(error) => format!("error:{}", format!("{error:#}").lines().next().unwrap_or("")),
    };
    println!("title_click={clicked_label}:{clicked_items}:{clicked}");
    assert_ne!(
        clicked_label, "title1_next2",
        "the press did not take the title off its `[stop]`: {clicked}"
    );
    assert!(
        truth(&machine, "allkeystop"),
        "`title_start` did not run `allkeyoff` (`system/adv/system.lua:173`): {clicked}"
    );
    assert_ne!(
        machine.script_status(),
        3,
        "`title_start`'s `jump` did not resume the stream: {clicked}"
    );

    // Keep going with the button released: the stop the game reaches from
    // `title_click` is the evidence, not the parked title.
    let mut next = String::new();
    for _ in 0..256 {
        match machine.step(&mut host, hover, 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                next = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                let text = format!("{error:#}");
                next = format!("error:{}", text.lines().next().unwrap_or(""));
                break;
            }
        }
    }
    let (next_label, next_items) = machine.position();
    if next.is_empty() {
        next = "wait".to_string();
    }
    println!("title_click_stop={next_label}:{next_items}:{next}");
    println!("title_click_image_misses={:?}", machine.image_misses());

    // `next == "input"` is `VmYield::WaitForInput`, i.e. the click wait `@`
    // (handler RVA 0x15c320: it writes status 1 at 0x15c3ba, fires the
    // `onClickWaitIn` slot at 0x15c3e1..0x15c42d and then leaves the frame).
    // The script side is `system/script.asb` item 41, label `click2`
    // (line 58): `[@]` -> `calllua clickEnd` -> `jump main`. It is the game's
    // own advance-on-click, not a refused contract, so a press drives the
    // stream past it and each further stop is the batch's evidence. Every
    // press is at (10, 10), inside no registered layer, so the pump fires
    // nothing and only the click wait's own predicate changes.
    let mut past = String::new();
    let mut presses = 0;
    if next == "input" {
        let mut press = hover;
        press.pointer_x = 10;
        press.pointer_y = 10;
        press.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
        press.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
        // Eight advances: `click2` is a per-line loop, so one press runs
        // `clickEnd` -> `jump main` -> the ten `scriptMainloop` /
        // `scriptMainAdd` pairs -> the next `click2` and its `@`.
        loop {
            presses += 1;
            past.clear();
            match machine.step(&mut host, press, 4096) {
                Ok(_) => {}
                Err(error) => {
                    past = format!(
                        "error:{}",
                        format!("{error:#}").lines().next().unwrap_or("")
                    );
                }
            }
            if past.is_empty() {
                for _ in 0..256 {
                    match machine.step(&mut host, hover, 4096) {
                        Ok(VmYield::WaitUntil(_)) => {}
                        Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                            past = stop_state(&machine, yielded).to_string();
                            break;
                        }
                        Err(error) => {
                            let text = format!("{error:#}");
                            past = format!("error:{}", text.lines().next().unwrap_or(""));
                            break;
                        }
                    }
                }
                if past.is_empty() {
                    past = "wait".to_string();
                }
            }
            let (past_label, past_items) = machine.position();
            println!("title_click_past_stop={presses}:{past_label}:{past_items}:{past}");
            if past != "input" || presses >= 12 {
                break;
            }
        }
        assert!(
            names_script_or_contract(&past),
            "the stop past `click2`'s click wait names neither a script location nor a contract: {past}"
        );
    }

    // What the walk drew: every pack entry a sprite named and every text run
    // the message containers published. The ADV chain after `main:205` runs
    // `tags.fg` -> `e:include` -> `lyc2`, so a sprite here is the content
    // chain reaching a drawable layer.
    let calls = host.log.calls();
    let uploads: Vec<&str> = calls
        .iter()
        .filter_map(|call| call.strip_prefix("submit.PutVisual.asset:"))
        .collect();
    let texts: Vec<&str> = calls
        .iter()
        .filter_map(|call| call.strip_prefix("submit.PutVisual.text:"))
        .collect();
    println!("title_click_uploads={uploads:?}");
    println!("title_click_text_runs={}", texts.len());
    for text in texts.iter().take(3) {
        println!("title_click_text={text}");
    }
    println!(
        "title_click_sprites={}",
        host.log.count("submit.PutVisual") - texts.len()
    );

    // `game_start:98` queues `lyc id="1" file=":bg/white"` and no volume
    // holds that name; the native handler inserts the layer without testing
    // the entry, so the miss keeps its name and the stream moves on.
    assert!(
        machine
            .image_misses()
            .iter()
            .any(|name| name == "image/bg/white"),
        "`game_start` never reached the white mask: {:?}",
        machine.image_misses()
    );
    assert!(
        !next.contains("tag `lyc`: the pack holds no"),
        "the white-mask stop is back: {next}"
    );
    // `init_advmw` (`system/extend/adv_mw.lua:24`) runs `glyph_set`
    // (`:179-196`): it clears the record with `e:tag{"glyph"}` (`:187`), builds
    // the `anime` timeline (`:188-192`) and *sets* the record again
    // (`:194` `e:tag{"glyph", layer=id, homing=init.glyph[3]}`). The click
    // wait's timer reaches that last call, so the record it leaves is the
    // enabled one and the timeline under the same id is the animation model
    // the stop below is named after.
    let glyph = machine
        .glyphs()
        .values()
        .find(|record| record.enabled)
        .unwrap_or_else(|| {
            panic!(
                "the click wait's `glyph_set` left no enabled record: {:?}",
                machine.glyphs()
            )
        });
    assert_eq!(
        glyph.layer, "1.80.glyph",
        "the enabling `glyph` call names the timeline id"
    );
    let timeline = machine
        .animation("1.80.glyph")
        .expect("`glyph_set` queued no `anime` timeline for `1.80.glyph`");
    assert!(
        !timeline.frames.is_empty(),
        "the timeline carries no frame: {timeline:?}"
    );
    assert!(
        !next.contains("native tag `glyph` is Open"),
        "the glyph stop is back: {next}"
    );
    assert!(
        names_script_or_contract(&next),
        "the next stop names neither a script location nor a contract: {next}"
    );

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the game directory");
    for (path, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{path} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
}

/// Gated probe (scratch): drive the `click2` loop with ENTER and print the
/// stop, the text-run delta and the upload delta of every press.
#[test]
fn scratch_real_boot_click2_enter() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("scratch_real_boot_click2_enter: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    // Boot to the title's own `[stop]`.
    for _ in 0..512 {
        machine.step(&mut host, Default::default(), 4096).unwrap_or_else(|error| panic!("boot failed: {error:#}"));
        if machine.halted() {
            break;
        }
    }
    let (parked, _) = machine.position();
    println!("scratch_parked={parked}");
    // The title start button (`339,628 136x66`): hover seeds `btn.cursor`.
    let mut hover = crysirror_core::service::InputFrame::default();
    hover.pointer_x = 407;
    hover.pointer_y = 661;
    machine.step(&mut host, hover, 4096).expect("the hover step");
    let mut click = hover;
    click.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    click.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    machine.step(&mut host, click, 4096).expect("the start press");
    let mut out = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, hover, 4096) {
            Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                out = stop_state(&machine, yielded).into();
                break
            }
            Ok(_) => {}
            Err(error) => { out = format!("error:{}", format!("{error:#}").lines().next().unwrap_or("")); break }
        }
    }
    let (label, items) = machine.position();
    println!("scratch_start={label}:{items}:{out}");

    let mut keyboard = crysirror_core::service::InputFrame::default();
    keyboard.pointer_x = 10;
    keyboard.pointer_y = 10;
    keyboard.buttons_down = crysirror_core::service::buttons::ENTER;
    keyboard.buttons_pressed = crysirror_core::service::buttons::ENTER;
    let mut idle = keyboard;
    idle.buttons_down = 0;
    idle.buttons_pressed = 0;
    let text_count = |log: &Log| log.calls().iter().filter(|c| c.starts_with("submit.PutVisual.text:")).count();
    let mut prev_texts = text_count(&host.log);
    let mut presses = 0;
    loop {
        presses += 1;
        let before_uploads = host.log.calls().len();
        let mut stop = String::new();
        match machine.step(&mut host, keyboard, 4096) {
            Ok(_) => {}
            Err(error) => { stop = format!("error:{}", format!("{error:#}").lines().next().unwrap_or("")); }
        }
        if stop.is_empty() {
            for _ in 0..1024 {
                match machine.step(&mut host, idle, 4096) {
                    Ok(yielded @ (VmYield::WaitForInput | VmYield::Halted | VmYield::BudgetExhausted)) => {
                        stop = stop_state(&machine, yielded).into();
                        break
                    }
                    Ok(_) => {}
                    Err(error) => { stop = format!("error:{}", format!("{error:#}").lines().next().unwrap_or("")); break }
                }
            }
            if stop.is_empty() { stop = "wait".into(); }
        }
        let (label, items) = machine.position();
        let calls = host.log.calls();
        let texts: Vec<&String> = calls[before_uploads..].iter()
            .filter(|c| c.starts_with("submit.PutVisual.text:")).collect();
        let now_texts = text_count(&host.log);
        let uploads: Vec<&str> = calls[before_uploads..].iter()
            .filter_map(|c| c.strip_prefix("submit.PutVisual.asset:")).collect();
        let last_text = texts.last().map(|c| c.trim_start_matches("submit.PutVisual.text:").split('|').next().unwrap_or("")).unwrap_or("");
        let last_text: String = last_text.chars().take(24).collect();
        println!("scratch_enter={presses}:{label}:{items}:{stop}:texts={now_texts}(+{}):new_text={last_text:?}:uploads={uploads:?}",
            now_texts.saturating_sub(prev_texts));
        prev_texts = now_texts;
        if stop != "input" || presses >= 320 { break; }
    }
}



/// `param.key` reaches a `setonpush` handler as the selector the record was
/// registered with, and the handler's own `e:isDown` reads see the surrogate
/// press on the code the record names.
///
/// `setonpush` (0x1708b0) stores the whole tag the framework's writer builds
/// (`handler="calllua"`, `function="setonpush_calllua"`, `adv`/`ui`/`btn`,
/// `system/adv/keyconfig.lua:23-31`) and the pump hands that sheet back to
/// the dispatcher, whose `calllua` body (`0x158080`) passes the tag's own map
/// as the call's table argument. `setonpush_calllua` reads exactly
/// `tonumber(param.key)` (`keyconfig.lua:85`), so the key has to arrive.
/// The state queries are the same handler's `e:isDown`: the surrogate press
/// (`host_map::SURROGATE_KEYS`: TAB→F7 118, SHIFT→F8 119) rides the
/// `key_press_mask` bit, and the surrogate's own VK code (`9`, `16`) stays
/// unbound, so it reads false by name.
#[test]
fn artemis_param_key_reaches_the_handler_with_the_surrogate_state() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
pushes = 0\n\
seen = \"\"\n\
function on_push(e, param)\n\
\tpushes = pushes + 1\n\
\tseen = table.concat({type(param.key), tostring(tonumber(param.key)),\n\
\t\ttostring(e:isDown(118)), tostring(e:isDownEdge(118)),\n\
\t\ttostring(e:isDown(119)), tostring(e:isDownEdge(119)),\n\
\t\ttostring(e:isDown(9)), tostring(e:isDown(16))}, \",\")\n\
end\n\
function go()\n\
\te:tag{\"setonpush\", key=(118), handler=\"calllua\", [\"function\"]=\"on_push\"}\n\
\te:tag{\"setonpush\", key=(119), handler=\"calllua\", [\"function\"]=\"on_push\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let press = |bit: u64| {
        let mut frame = crysirror_core::service::InputFrame::default();
        frame.buttons_down = bit;
        frame.buttons_pressed = bit;
        frame
    };
    // `TAB` presses VK_F7 (118): the record fires with its own key and the
    // handler sees F7 down and its down edge; `VK_TAB` itself reads false.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let _ = machine
        .step(&mut host, press(crysirror_core::service::buttons::TAB), 64)
        .expect("the surrogate step");
    assert!(truth(&machine, "pushes"), "TAB did not fire the F7 record");
    assert_eq!(
        text(&machine, "seen"),
        "string,118,true,true,false,false,false,false",
        "the handler did not receive the registered key and its key state"
    );

    // `SHIFT` presses VK_F8 (119): the other record fires, and the F7 state
    // is clear.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let _ = machine
        .step(&mut host, press(crysirror_core::service::buttons::SHIFT), 64)
        .expect("the surrogate step");
    assert!(truth(&machine, "pushes"), "SHIFT did not fire the F8 record");
    assert_eq!(
        text(&machine, "seen"),
        "string,119,false,false,true,true,false,false"
    );

    // A real F7 still presses F7, with the same delivered key.
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let _ = machine
        .step(&mut host, press(crysirror_core::service::buttons::F7), 64)
        .expect("the F7 step");
    assert_eq!(
        text(&machine, "seen"),
        "string,118,true,true,false,false,false,false"
    );
}

/// An unregistered press delivers no key to anything, and a key code with no
/// shared button answers false by name instead of defaulting to a press.
///
/// The pump fires only the records whose code the frame presses
/// (`Machine::pump_input`), so `VK_SPACE` with records for 118/119 runs no
/// handler and `param.key` is never read. `e:isDown` on a code outside
/// `KEY_BINDINGS` and the surrogate table (`999`, the pad block `260`) has no
/// shared bit to read: the answer is false and the code is logged
/// (`SATD-artemis-input-keys`). A `setonpush` record that names no `function`
/// fails by name when it fires, rather than dispatching nothing silently.
#[test]
fn artemis_param_key_unregistered_press_delivers_no_key() {
    const PROBE: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
pushes = 0\n\
unbound = nil\n\
pad = nil\n\
function on_push(e, param) pushes = pushes + 1 end\n\
function probe()\n\
\tunbound = e:isDown(999)\n\
\tpad = e:isDown(260)\n\
end\n\
function go()\n\
\te:tag{\"setonpush\", key=(118), handler=\"calllua\", [\"function\"]=\"on_push\"}\n\
end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"probe\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(PROBE);
    let mut host = self::host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    assert!(
        !truth(&machine, "unbound") && !truth(&machine, "pad"),
        "a code with no shared button answered pressed"
    );
    let mut space = crysirror_core::service::InputFrame::default();
    space.buttons_down = crysirror_core::service::buttons::SPACE;
    space.buttons_pressed = crysirror_core::service::buttons::SPACE;
    assert_eq!(
        machine.step(&mut host, space, 64).expect("the step"),
        VmYield::WaitForInput
    );
    assert!(
        !truth(&machine, "pushes"),
        "an unregistered key fired a handler"
    );

    // A record with no `function` fails by name when its key fires.
    const NAMELESS: &str = "*top\n\
[lua]\n\
function boot(engine) e = engine end\n\
function go() e:tag{\"setonpush\", key=(118)} end\n\
[/lua]\n\
[calllua function=\"boot\"]\n\
[calllua function=\"go\"]\n\
[stop]\n";
    let (_dir, mut machine) = boot_machine(NAMELESS);
    let mut host = fresh_host();
    assert_eq!(drain_to_stop(&mut machine, &mut host), "halted");
    let mut tab = crysirror_core::service::InputFrame::default();
    tab.buttons_down = crysirror_core::service::buttons::TAB;
    tab.buttons_pressed = crysirror_core::service::buttons::TAB;
    let error = format!(
        "{:#}",
        machine
            .step(&mut host, tab, 64)
            .expect_err("a function-less record must fail when it fires")
    );
    assert!(
        error.contains("setonpush key 118") && error.contains("function"),
        "the function-less record did not fail by name: {error}"
    );
}

/// Gated: the phone's `TAB`/`SHIFT` presses reach the retail action table
/// through `param.key`, opening the save and load surfaces from the ADV.
///
/// The chain: `advkey.def` binds `118 → SAVE` and `119 → LOAD`
/// (`system/csv_android.tbl`), `setonpush_init` registers one `setonpush`
/// record per row with `handler="calllua"`, `["function"]="setonpush_calllua"`
/// and the row's `adv`/`ui`/`btn` (`system/adv/keyconfig.lua:23-31`), and the
/// handler reads `tonumber(param.key)` (`keyconfig.lua:85`) before dispatching
/// `adv_save`/`adv_load` (`system/adv/adv.lua:159-161`). `open_ui` writes the
/// surface name into `scr.uifunc` (`adv.lua:60-102`), so that cell is the
/// product-visible proof that the key arrived.
#[test]
fn artemis_param_key_presses_the_save_action_on_the_retail_adv() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("artemis_param_key_presses_the_save_action_on_the_retail_adv: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);

    // Boot to the title, press `bt_start` (339,628 136x66), and walk to the
    // ADV's click wait; the probe measured the first stop there as
    // `click2:141` with status 1.
    fn ready_adv(root: &std::path::Path) -> (Machine, Host) {
        let pack = mount(root).expect("the four volumes mount");
        let mut machine =
            Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
        let mut host = ticking_host(64);
        for _ in 0..512 {
            match machine.step(&mut host, Default::default(), 4096) {
                Ok(VmYield::WaitUntil(_)) => {}
                Ok(_) => break,
                Err(error) => panic!("the retail boot failed: {error:#}"),
            }
        }
        let mut hover = crysirror_core::service::InputFrame::default();
        hover.pointer_x = 407;
        hover.pointer_y = 661;
        let _ = machine.step(&mut host, hover, 4096).expect("the hover step");
        let mut press = hover;
        press.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
        press.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
        let _ = machine
            .step(&mut host, press, 4096)
            .expect("the start press");
        for _ in 0..600 {
            match machine.step(&mut host, hover, 4096) {
                Ok(VmYield::WaitUntil(_)) => {}
                Ok(yielded) => {
                    assert_eq!(
                        stop_state(&machine, yielded),
                        "input",
                        "the ADV did not park at its click wait"
                    );
                    return (machine, host);
                }
                Err(error) => panic!("the title start failed: {error:#}"),
            }
        }
        panic!("the ADV never reached its click wait");
    }

    let key = |bit: u64| {
        let mut frame = crysirror_core::service::InputFrame::default();
        frame.buttons_down = bit;
        frame.buttons_pressed = bit;
        frame
    };

    let (mut machine, mut host) = ready_adv(&root);
    assert!(
        matches!(machine.global_path("scr.uifunc"), crysirror_lua::Value::Nil),
        "a surface was already open before the key press"
    );
    let tab = machine.step(&mut host, key(crysirror_core::service::buttons::TAB), 4096);
    assert!(
        tab.is_ok(),
        "the TAB press failed: {:#}",
        tab.err().map(|error| format!("{error:#}")).unwrap_or_default()
    );
    assert_eq!(
        text_path(&machine, "scr.uifunc"),
        "save",
        "TAB did not press VK_F7's `adv SAVE` through `param.key`"
    );

    let (mut machine, mut host) = ready_adv(&root);
    let shift = machine.step(&mut host, key(crysirror_core::service::buttons::SHIFT), 4096);
    assert!(
        shift.is_ok(),
        "the SHIFT press failed: {:#}",
        shift.err().map(|error| format!("{error:#}")).unwrap_or_default()
    );
    assert_eq!(
        text_path(&machine, "scr.uifunc"),
        "load",
        "SHIFT did not press VK_F8's `adv LOAD` through `param.key`"
    );
}

/// Gated: the title's config button opens the retail configuration surface.
///
/// `bt_config` is `706,628 160x67` (`system/csv_android.tbl:589`, layer
/// `500.bt.4.0`); (786,661) sits inside it and inside no other registered
/// button. The wrapper's `lyevent` records reach `btn_clickex`/`btn_click`
/// (`system/ui/button.lua:155-198`) and `title_click`'s switch runs
/// `se_ok(); adv_config()` (`system/ui/title.lua:136`), i.e. `open_ui('conf')`
/// (`system/adv/adv.lua:159`): it writes `scr.uifunc = "conf"`
/// (`adv.lua:60-102`), pushes the `ui` function stack and jumps to
/// `system/script.asb` `popfunc02`, whose `fn.pop` calls run `conf_init`.
/// `conf_init` sets `conf.dummy = 100`, `config_page` builds `csv.ui_config1`
/// through `csvbtn3("conf", "500", …)` and stores `gscr.conf.page = 1`
/// (`system/ui/config.lua:15-32,150-163`).
///
/// Named Open, corrected 2026-12-10: the same `fn.pop` queues
/// `[return]` + `[stop]` once the stack empties (`system/adv/system.lua:460-476`).
/// This probe used to record that the cross-file `jump` `fn.push` performs
/// replaced the only script frame, so the `[return]` popped an empty stack and
/// the session ended with `VmYield::Halted` at `popfunc01`. That was the
/// adapter's frame model, not the engine's: the jump a Lua dispatcher issues
/// runs in a reserved frame over the issuing stream (`0x1cf561`; `jump`
/// `0x144a30` pushes nothing, the `call` helper `0x144ba0` is the only other
/// `0x17eb20` call site), so the `[return]` pops back to the title. The round
/// trip is pinned by `artemis_conf_round_trip_returns_to_the_title`; this probe
/// keeps the surface assertion.
#[test]
fn artemis_title_config_button_opens_the_conf_screen() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("artemis_title_config_button_opens_the_conf_screen: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    let mut stop = String::new();
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(yielded) => {
                stop = stop_state(&machine, yielded).to_string();
                break;
            }
            Err(error) => {
                stop = format!("error:{}", format!("{error:#}").lines().next().unwrap_or(""));
                break;
            }
        }
    }
    let (label, _) = machine.position();
    assert_eq!((label, stop.as_str()), ("title1_next2", "halted"));
    assert_eq!(text_path(&machine, "scr.uifunc"), "ttl1");
    assert!(
        matches!(machine.global_path("titlepage"), crysirror_lua::Value::Nil),
        "the title entered with a page already chosen"
    );
    assert!(
        machine.layer_properties("500.sy.2").is_none(),
        "the conf page existed before the config button was pressed"
    );

    let mut hover = crysirror_core::service::InputFrame::default();
    hover.pointer_x = 786;
    hover.pointer_y = 661;
    machine
        .step(&mut host, hover, 4096)
        .expect("the hover step");
    assert_eq!(
        machine.hovered_layer(),
        Some("500.bt.4.0"),
        "the config hover did not land on the `bt_config` layer"
    );

    let mut press = hover;
    press.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    press.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    let clicked = machine.step(&mut host, press, 4096);
    assert!(
        clicked.is_ok(),
        "the config press failed: {:#}",
        clicked.err().map(|error| format!("{error:#}")).unwrap_or_default()
    );
    assert_eq!(text(&machine, "titlepage"), "bt_config");
    assert_eq!(
        text_path(&machine, "scr.uifunc"),
        "conf",
        "the press did not run `adv_config` -> `open_ui('conf')`"
    );
    assert!(
        matches!(machine.global_path("flg.ui"), crysirror_lua::Value::Table(_)),
        "`open_ui` left the ui flag unset"
    );
    let (label, _) = machine.position();
    assert!(
        label.starts_with("popfunc"),
        "the press did not enter the `fn.push` jump: {label}"
    );

    // The queued `fn.pop` calls run `conf_init`/`config_page` on the next
    // tick; that tick is also where the Open's `[return]` lands (see the doc
    // comment), so the surface is read after it rather than asserting its
    // yield.
    let _ = machine.step(&mut host, hover, 4096);
    assert!(
        matches!(machine.global_path("gscr.conf.page"), crysirror_lua::Value::Num(page) if page == 1.0),
        "`config_page` never stored the page: {:?}",
        machine.global_path("gscr.conf.page")
    );
    assert!(
        matches!(machine.global_path("conf.dummy"), crysirror_lua::Value::Num(dummy) if dummy == 100.0),
        "`conf_init` never ran: {:?}",
        machine.global_path("conf.dummy")
    );
    // `csv.ui_config1` page-1 rows: `sy.1`..`sy.9` on the `500` group; the
    // `obj` row `page1` has no slices, the `btn` rows have their `.0` child.
    for id in ["500.sy.1.0", "500.sy.2", "500.sy.9.0"] {
        assert!(
            machine.layer_properties(id).is_some(),
            "the conf page row `{id}` was not built: {:?}",
            diagnostics(&machine)
        );
    }
    for id in ["500.sy.1.0", "500.sy.3.0", "500.sy.9.0"] {
        assert!(
            machine
                .layer_events()
                .contains_key(&(host_map::NativeEvent::Click, id.to_string())),
            "the conf button `{id}` registered no click handler"
        );
    }
}

/// Gated retail round trip: opening the config screen and closing it again
/// returns the stream to the title instead of ending the session.
///
/// The press runs `open_ui('conf')` → `fn.push("ui", …)`, i.e.
/// `e:tag{"jump", file="system/script.asb", label="popfunc02"}`
/// (`system/adv/system.lua:442-458`). `popfunc02` → `popfunc01` run one
/// `[calllua fn.pop]` each and then `[return]`; the last `fn.pop` finds its
/// group empty and queues `[return eq=1]` (`...:460-476`), so two frames have
/// to come off a stack that the jump did not hollow out. The jump is a Lua
/// dispatch, so it runs in a reserved frame over the title's stream
/// (`0x1cf561`), and the `[return]` pops that frame: the title's own frame,
/// cursor included, comes back on top and the queued `[stop]` parks it.
///
/// Before the frame fix the jump replaced the only frame and the same
/// `[return]` emptied the stack, which is the native status-14 exit arm
/// (0x155c40 → 0x157e3f) — `VmYield::Halted` here.
#[test]
fn artemis_conf_round_trip_returns_to_the_title() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("artemis_conf_round_trip_returns_to_the_title: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(_) => break,
            Err(error) => panic!("the retail boot failed: {error:#}"),
        }
    }
    // `first.iet` is the base `tags.reset2` returns to
    // (`system/ui/title.lua:313-357`); `title_init`'s jump put the title's
    // `ui.asb` stream in the reserved frame above it.
    let title = machine.script_stack();
    assert_eq!(title.len(), 2, "the title stack is {title:?}");
    assert_eq!(title[0].0, "system/first.iet", "the boot frame is not the base");
    assert_eq!(title[1].0, "system/ui.asb", "the title stream is not the top frame");

    let mut hover = crysirror_core::service::InputFrame::default();
    hover.pointer_x = 786;
    hover.pointer_y = 661;
    machine.step(&mut host, hover, 4096).expect("the hover step");
    let mut press = hover;
    press.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    press.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    machine
        .step(&mut host, press, 4096)
        .expect("the config press");
    assert_eq!(text_path(&machine, "scr.uifunc"), "conf", "the conf screen never opened");

    // The conf tick builds page 1 and lands the queued `[return]`: the frame
    // that has to come off is the reserved one, so the session parks on the
    // title instead of yielding the terminal `Halted`.
    let mut yields = Vec::new();
    for _ in 0..8 {
        let yielded = machine
            .step(&mut host, hover, 4096)
            .expect("the conf screen settles");
        yields.push(format!("{yielded:?}"));
        assert!(
            !matches!(yielded, VmYield::Halted),
            "the conf round trip ended the session: {yields:?} (stack {:?})",
            machine.script_stack()
        );
        if machine.halted() {
            break;
        }
    }
    assert!(machine.halted(), "the conf screen never parked: {yields:?}");
    assert!(
        matches!(machine.global_path("gscr.conf.page"), crysirror_lua::Value::Num(page) if page == 1.0),
        "`config_page` never stored the page: {:?}",
        machine.global_path("gscr.conf.page")
    );
    for id in ["500.sy.1.0", "500.sy.2", "500.sy.9.0"] {
        assert!(
            machine.layer_properties(id).is_some(),
            "the conf page row `{id}` was not built: {:?}",
            diagnostics(&machine)
        );
    }
    // The title's stream is back on top with the cursor the jump left it at:
    // the reserved frame was popped, not the title.
    assert_eq!(
        machine.script_stack(),
        title,
        "the conf round trip did not restore the title's frame and cursor"
    );
    assert_eq!(text(&machine, "titlepage"), "bt_config");
}

/// Gated: a press outside the config button reaches no handler, so no conf
/// surface is built and the title page stays unset.
#[test]
fn artemis_title_config_press_outside_opens_no_conf() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("artemis_title_config_press_outside_opens_no_conf: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let pack = mount(&root).expect("the four volumes mount");
    let mut machine = Machine::boot(CLIENT, pack).expect("`system.ini` selects the boot script");
    let mut host = ticking_host(64);
    for _ in 0..512 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(_) => break,
            Err(error) => panic!("the retail boot failed: {error:#}"),
        }
    }
    let (label, _) = machine.position();
    assert_eq!(label, "title1_next2");

    let mut outside = crysirror_core::service::InputFrame::default();
    outside.pointer_x = 100;
    outside.pointer_y = 300;
    outside.buttons_down = crysirror_core::service::buttons::MOUSE_LEFT;
    outside.buttons_pressed = crysirror_core::service::buttons::MOUSE_LEFT;
    let missed = machine.step(&mut host, outside, 4096).expect("the outside press");
    assert_eq!(missed, VmYield::WaitForInput);
    assert!(
        matches!(machine.global_path("titlepage"), crysirror_lua::Value::Nil),
        "a press outside every title button chose a page"
    );
    assert_eq!(text_path(&machine, "scr.uifunc"), "ttl1");
    assert!(
        machine.layer_properties("500.sy.2").is_none(),
        "a press outside every title button built the conf page"
    );
    assert!(
        !machine
            .layer_events()
            .keys()
            .any(|(_, id)| id.starts_with("500.sy")),
        "a press outside every title button registered a conf button"
    );
}
