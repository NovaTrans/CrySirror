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

use crysirror_artemis::host_map::{self, Namespace, State};
use crysirror_artemis::pfs::{Pack, derive_pad, mount};
use crysirror_artemis::vm::{Boot, Machine};
use crysirror_core::image_processing::{ImageJob, ImageProcess, ImageProcessState};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AudioPreparation, AudioPreparePhase, AudioRequest, AudioResourceHandle,
    AudioResourcePreparation, ClientStorage, EncodedAudio, FileSystem, FontHandle, FontInfo,
    FontJob, FontLibrary, FontLoadSource, FontLoadSpec, FontLoadState, HostServices, UploadedImage,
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
    fn count(&self, call: &str) -> usize {
        self.calls().iter().filter(|entry| *entry == call).count()
    }
}

struct TestImage;
impl ImageProcess for TestImage {
    fn poll(&mut self) -> crysirror_core::Result<ImageProcessState> {
        Ok(ImageProcessState::Pending)
    }
}

struct TestFonts(Log);

impl FontLibrary for TestFonts {
    fn begin(&self, spec: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        self.0.record("font_library.begin");
        assert!(matches!(spec.source, FontLoadSource::Bytes(_)));
        Ok(FontJob {
            owner: CLIENT,
            id: 1,
        })
    }
    fn status(&self, job: FontJob) -> crysirror_core::Result<FontLoadState> {
        self.0.record("font_library.status");
        Ok(FontLoadState::Ready(FontInfo {
            handle: FontHandle {
                owner: job.owner,
                id: job.id,
            },
            logical_alias: "main".to_string(),
            alias: "artemis/main".to_string(),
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
}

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
                Command::PutVisual { .. } => self.log.record("submit.PutVisual"),
                Command::RemoveVisual { .. } => self.log.record("submit.RemoveVisual"),
                other => self.log.record(&format!("submit.{other:?}")),
            }
        }
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        NOW
    }

    fn window_fullscreen(&self, _: ClientId) -> crysirror_core::Result<Option<bool>> {
        Ok(self.fullscreen)
    }

    fn upload_encoded_image(
        &mut self,
        client: ClientId,
        id: u32,
        name: &str,
        bytes: &[u8],
    ) -> crysirror_core::Result<UploadedImage> {
        assert_eq!(client, CLIENT);
        self.log.record("upload_encoded_image");
        assert_eq!(name, "bg/sky.png");
        assert!(!bytes.is_empty());
        Ok(UploadedImage {
            path: VfsPath::new(Mount::Asset, &format!("artemis/upload/{id}"))?,
            size: [64, 32],
            opaque: false,
        })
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
            AudioRequest::PlayResource { channel, .. } => {
                self.log.record(&format!("begin_audio.PlayResource.{channel}"));
            }
            AudioRequest::Stop { channel, .. } => {
                self.log.record(&format!("begin_audio.Stop.{channel}"));
            }
            other => self.log.record(&format!("begin_audio.{other:?}")),
        }
        Ok(12)
    }

    fn audio_preparation(
        &mut self,
        _: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<AudioPreparation> {
        assert_eq!(ticket, 12);
        self.log.record("audio_preparation");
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
        Ok(Arc::new(TestFonts(self.log.clone())))
    }

    fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Err(crysirror_core::Error::Unsupported("test storage"))
    }
}

fn host() -> Host {
    Host {
        log: Log::default(),
        playing: true,
        fullscreen: Some(false),
    }
}

fn boot_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let (dir, pack) = mount_entries(&[
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
    ]);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

fn diagnostics(machine: &Machine) -> String {
    String::from_utf8(machine.diagnostics()).expect("diagnostics are UTF-8")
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

    let mut host = host();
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
    assert_eq!(halt, VmYield::Halted);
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
    let mut host = host();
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
    let mut host = host();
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

#[test]
fn test_vm_reboot_reaches_same_first_wait() {
    let first = {
        let (_dir, mut machine) = boot_map();
        let mut host = host();
        machine.step(&mut host, Default::default(), 64).expect("first wait")
    };
    let second = {
        let (_dir, mut machine) = boot_map();
        let mut host = host();
        machine.step(&mut host, Default::default(), 64).expect("first wait again")
    };
    assert_eq!(first, second, "a reboot yields the same first wait");
    assert_eq!(first, VmYield::WaitUntil(NOW));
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
    let mut host = host();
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
    let mut host = host();
    let mut first_wait = None;
    let mut stop = String::new();
    // Deterministic budget: a fixed number of steps, each with a fixed
    // instruction budget, so a rerun stops at the same place.
    for _ in 0..64 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                let (label, items) = machine.position();
                first_wait = Some((label.to_string(), items));
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::WaitForInput) => {
                stop = "input".to_string();
                break;
            }
            Ok(VmYield::Halted) => {
                stop = "halted".to_string();
                break;
            }
            Ok(VmYield::BudgetExhausted) => {
                stop = "budget".to_string();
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
    if let Some(text) = stop.strip_prefix("error:") {
        let located = text.contains(".lua\"")
            || text.contains(".iet:")
            || text.contains(".asb:")
            || text.contains(".tbl\"");
        let contract = text.contains(" is Open: ")
            || text.contains(" is unsupported: ")
            || text.contains("unknown tag");
        assert!(
            located || contract,
            "the next stop names neither a script location nor a contract: {stop}"
        );
    }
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
    let mut host = host();
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..64 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::WaitForInput) => {
                stop = "input".to_string();
                break;
            }
            Ok(VmYield::Halted) => {
                stop = "halted".to_string();
                break;
            }
            Ok(VmYield::BudgetExhausted) => {
                stop = "budget".to_string();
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
    if let Some(text) = stop.strip_prefix("error:") {
        let located = text.contains(".lua\"")
            || text.contains(".iet:")
            || text.contains(".asb:")
            || text.contains(".tbl\"");
        let contract = text.contains(" is Open: ")
            || text.contains(" is unsupported: ")
            || text.contains("unknown tag");
        assert!(
            located || contract,
            "the next stop names neither a script location nor a contract: {stop}"
        );
    }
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
    let mut host = host();
    let mut first_wait = None;
    let mut stop = String::new();
    for _ in 0..96 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) if first_wait.is_none() => {
                first_wait = Some(machine.position().1);
            }
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::WaitForInput) => {
                stop = "input".to_string();
                break;
            }
            Ok(VmYield::Halted) => {
                stop = "halted".to_string();
                break;
            }
            Ok(VmYield::BudgetExhausted) => {
                stop = "budget".to_string();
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
    if let Some(text) = stop.strip_prefix("error:") {
        let located = text.contains(".lua\"")
            || text.contains(".iet:")
            || text.contains(".asb:")
            || text.contains(".tbl\"");
        let contract = text.contains(" is Open: ")
            || text.contains(" is unsupported: ")
            || text.contains("unknown tag");
        assert!(
            located || contract,
            "the next stop names neither a script location nor a contract: {stop}"
        );
    }
}

// ---- 07.5 capability dispatch and the contract inventory -------------------
/// Boot stream mirroring `system/first.iet`: `[lua]` definitions, the
/// `system_initlua`/`system_loadinglua` chain, one capability tag of every
/// handled family, the first `[wt]` and an input `[wait]`.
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
[lyc id=3 file=\"bg/sky.png\" left=10 top=20 alpha=128]
[splay file=\"se/bgm01.ogg\" vol=80 loop=1]
[takess]
[lysave id=3]
[savess]
[fontinit file=\"font/main.ttf\" name=\"main\"]
[wt]
[wait]
[stop]
";

/// The framework file pulls one queued tag through `e:tag`, the same path the
/// game's `readScript` uses for `{"jump", …}`.
const INIT_LUA_HOST: &str = "\
function system_datadummy()
  e:tag{\"seplay\", file=\"se/click.ogg\", vol=50}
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
    expect(Namespace::Tag, "takess", "begin_canvas_image");
    expect(Namespace::Tag, "savess", "begin_canvas_image");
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
        "video",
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

    // Native save containers keep the default export/import contract.
    for name in ["save", "load", "autosave"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Unsupported);
        assert!(row.entry.route.capability().contains("original_save"));
    }

    // The container selection is handled; the message layout stays Open.
    for name in ["chgmsg", "/chgmsg"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Handled, "`{name}`");
    }
    // Open rows carry a reason and stay visibly open.
    for name in ["lyprop", "span", "trans"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Open, "`{name}`");
        assert!(row.entry.route.reason().is_some());
    }
    let wait_reason = inventory
        .find(Namespace::Method, "getScriptWaitReason")
        .expect("getScriptWaitReason");
    assert_eq!(wait_reason.entry.route.state(), State::Open);
}

#[test]
fn test_vm_handled_tags_dispatch_to_host_services() {
    let (_dir, pack) = boot_pack();
    let mut machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    assert_eq!(machine.canvas(), [1280, 720]);
    assert_eq!(machine.boot_config().script, "system/first.iet");
    let mut host = host();

    let first = machine
        .step(&mut host, Default::default(), 256)
        .expect("boot chain reaches the first wait");
    assert_eq!(
        first,
        VmYield::WaitUntil(NOW),
        "the first [wt] yields the frame"
    );

    // Every handled capability family reached its shared service.
    for call in [
        "upload_encoded_image",
        "submit.PutVisual",
        "begin_encoded_audio_resource",
        "audio_playing",
        "audio_info",
        "begin_canvas_image",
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

    let report = diagnostics(&machine);
    assert!(report.contains("\"layers\":[3]"), "{report}");
    assert!(report.contains("\"boot\":\"system/first.iet\""), "{report}");
    assert!(report.contains("\"queued\":1"), "{report}");

    // The queued `seplay` is dispatched on the next step, after which the
    // stream reaches the input `[wait]`.
    let second = machine.step(&mut host, Default::default(), 256).unwrap();
    assert_eq!(second, VmYield::WaitForInput);
    assert!(
        host.log.count("begin_encoded_audio_resource") >= 2,
        "the `e:tag` queue entry never reached the audio service: {:?}",
        host.log.calls()
    );
    assert!(
        host.log.contains("audio_resource_preparation"),
        "worker receipts were not polled: {:?}",
        host.log.calls()
    );
    assert!(
        host.log.contains("begin_audio.PlayResource.0"),
        "the prepared resource was never published to the channel: {:?}",
        host.log.calls()
    );

    // The next step finishes the publications and runs `[stop]`.
    let third = machine.step(&mut host, Default::default(), 256).unwrap();
    assert_eq!(third, VmYield::Halted);
    assert!(host.log.contains("audio_preparation"), "{:?}", host.log.calls());
    assert!(machine.halted());
}

#[test]
fn test_vm_open_contract_fails_visibly() {
    // A native tag whose contract is Open.
    let (_dir, mut machine) = boot_machine("*first\n[span id=1 lv=50]\n");
    let mut host = host();
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an Open contract must fail");
    let text = format!("{error:#}");
    assert!(text.contains("`span`"), "{text}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("system/first.iet:2"), "{text}");
    assert!(text.contains("label `first`"), "{text}");
    assert!(text.contains("pan has no shared channel property"), "{text}");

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
        "*first\n[lua]\nfunction open_probe(engine)\n  engine:getScriptStatus()\nend\n[/lua]\n[calllua function=\"open_probe\"]\n",
    );
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an Open method must fail");
    let text = format!("{error:#}");
    assert!(text.contains("e:getScriptStatus"), "{text}");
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
    // 146 native tag names + the two extra tag names the constructor
    // registers outside the contiguous table (`var`, `skip`) + 44 CLua methods
    // + 5 off-table methods + 23 `.ast` commands.
    assert_eq!(first.rows().len(), 220);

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
        "call", "calllua", "exit", "flip", "jump", "lyc", "lydel", "return", "seplay",
        "sestop", "stop", "wait",
    ];
    let open_tags = [
        "@", "dialog", "if", "lyprop", "lytweendel", "reset", "tag",
    ];
    let handled_methods = [
        "include", "enqueueTag", "getMousePoint", "getTouchCount", "isFileExists", "now",
        "setFlickSensitivity", "setTagFilter", "setUseMultiTouch", "var", "tag",
    ];
    let open_methods = [
        "bindSurface", "convertEncoding", "debugSkip", "getScriptStack", "getScriptStatus",
        "getScriptWaitReason", "isDown", "isDownEdge", "isUpEdge", "overrideKey",
        "restoreFontCache", "setEventHandler", "setMagicPath", "setScriptStatus", "file",
        "random", "debug",
    ];

    for used in host_map::USED_SURFACE {
        let row = inventory
            .find(used.namespace, used.name)
            .unwrap_or_else(|| panic!("`{}` has no inventory row", used.name));
        let expected = match used.namespace {
            Namespace::Tag if handled_tags.contains(&used.name) => State::Handled,
            Namespace::Tag if used.name == "load" => State::Unsupported,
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

    // Every Open used tag names what is missing, so a caller sees the gap.
    for name in ["@", "dialog", "if", "lyprop", "lytweendel", "reset", "tag"] {
        let row = inventory.find(Namespace::Tag, name).expect(name);
        assert_eq!(row.entry.route.state(), State::Open, "`{name}`");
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
        // (`goto`/`trans` stay Open until their semantics are established).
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
    assert_eq!(consumed, VmYield::Halted, "the stream reaches its end");
    assert!(
        flag(&machine, "after_stop"),
        "the framework filter returned 1 but the native `[stop]` still halted"
    );

    let (_dir, mut machine) = boot("0");
    let mut host_b = host();
    let halted = machine
        .step(&mut host_b, Default::default(), 64)
        .expect("the native `[stop]` halts");
    assert_eq!(halted, VmYield::Halted);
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
    assert_eq!(drained, VmYield::Halted);
    assert!(
        !flag(&machine, "after_queue"),
        "the queued `stop` went through the Lua filter instead of the native handler"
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
    let mut host = host();
    let mut stop = String::new();
    for _ in 0..96 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::WaitForInput) => {
                stop = "input".to_string();
                break;
            }
            Ok(VmYield::Halted) => {
                stop = "halted".to_string();
                break;
            }
            Ok(VmYield::BudgetExhausted) => {
                stop = "budget".to_string();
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
    let mut host = host();
    let mut stop = String::new();
    for _ in 0..96 {
        match machine.step(&mut host, Default::default(), 4096) {
            Ok(VmYield::WaitUntil(_)) => {}
            Ok(VmYield::WaitForInput) => {
                stop = "input".to_string();
                break;
            }
            Ok(VmYield::Halted) => {
                stop = "halted".to_string();
                break;
            }
            Ok(VmYield::BudgetExhausted) => {
                stop = "budget".to_string();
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
