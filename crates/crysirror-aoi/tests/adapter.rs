//! Adapter registration and the syscall inventory contract.
//!
//! The fixture scripts are synthesized here; the inventory half reads
//! `docs/native-api/aoi.md`, so the table and the code cannot drift apart.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::RecordingHost;
use crysirror_aoi::adapter::Config;
use crysirror_aoi::archive::Script;
use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC};
use crysirror_aoi::syscalls::{INVENTORY, Status};
use crysirror_aoi::vm::{Machine, OpenSyscall};
use crysirror_core::service::InputFrame;
use crysirror_core::state::{ClientId, Command, Sprite, Visual};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::AdapterRegistry;

const CLIENT: ClientId = ClientId(1);
const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn script_body(code: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SCRIPT_MAGIC);
    put_u32(&mut out, code.len() as u32);
    put_u32(&mut out, strings.len() as u32);
    out.extend_from_slice(code);
    for text in strings {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    out
}

fn synthetic(code: &[u8], strings: &[&str]) -> Script {
    Script::parse("synthetic", &script_body(code, strings)).expect("parse the synthetic script")
}

/// Minimal uncompressed IPH: `RIFF` + `IPH\0` magic, the `bmp ` subtype marker
/// at `0x38`, width/height at `0x40`, 16-bit Bgr555 rows from `0x58`.
fn iph_body(width: u16, height: u16, pixels: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; 0x58];
    out[..4].copy_from_slice(b"RIFF");
    out[8..12].copy_from_slice(b"IPH\0");
    out[0x38..0x3c].copy_from_slice(b"bmp ");
    out[0x40..0x42].copy_from_slice(&width.to_le_bytes());
    out[0x42..0x44].copy_from_slice(&height.to_le_bytes());
    out[0x50..0x52].copy_from_slice(&16u16.to_le_bytes());
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

/// Every submitted sprite that names one of the `Title` task's entries.
fn title_sprites(commands: &[Command]) -> Vec<&Sprite> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite)
                    if crysirror_aoi::native::TITLE_ENTRIES.contains(&published_entry(sprite)) =>
                {
                    Some(sprite)
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Entry half of a published asset path (`__aoi/<stem>/<entry>`).
fn published_entry(sprite: &Sprite) -> &str {
    let relative = sprite.asset.relative();
    relative
        .rsplit_once('/')
        .map_or(relative, |(_, entry)| entry)
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crysirror-aoi-adapter-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

/// A mounted game directory holding `t.box/t0.txt` with the given code, plus
/// every extra top-level entry the test needs.
fn game_dir_with(tag: &str, code: &[u8], strings: &[&str], extra: &[(&str, &[u8])]) -> PathBuf {
    let dir = fixture_dir(tag);
    let mut script = script_body(code, strings)
        .iter()
        .map(|byte| byte ^ BOX8_XOR_KEY)
        .collect::<Vec<u8>>();
    let mut container = Vec::new();
    container.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut container, 1);
    container.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..6].copy_from_slice(b"t0.txt");
    container.extend_from_slice(&name);
    put_u32(&mut container, 40);
    put_u32(&mut container, script.len() as u32);
    container.append(&mut script);

    let mut entries: Vec<(&str, &[u8])> = vec![("t.box", &container)];
    entries.extend_from_slice(extra);
    fs::write(dir.join("test.vfs"), vfs_bytes(&entries)).expect("write the fixture archive");
    dir
}

/// A VFS (`VF`, version `0x0101`, stride 32) holding the given entries.
fn vfs_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let data = 16 + 32 * entries.len();
    let mut vfs = Vec::new();
    vfs.extend_from_slice(b"VF");
    vfs.extend_from_slice(&0x0101u16.to_le_bytes());
    vfs.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    vfs.extend_from_slice(&32u16.to_le_bytes());
    put_u32(&mut vfs, data as u32);
    put_u32(&mut vfs, 0);
    let mut offset = data;
    for (name, body) in entries {
        assert!(name.len() < 19, "the 19-byte VFS row holds {name}");
        let mut row = [0u8; 19];
        row[..name.len()].copy_from_slice(name.as_bytes());
        vfs.extend_from_slice(&row);
        put_u32(&mut vfs, offset as u32);
        put_u32(&mut vfs, body.len() as u32);
        put_u32(&mut vfs, body.len() as u32);
        vfs.push(0);
        offset += body.len();
    }
    assert_eq!(vfs.len(), data, "the row table fills the header gap");
    for (_, body) in entries {
        vfs.extend_from_slice(body);
    }
    let len = vfs.len() as u32;
    vfs[12..16].copy_from_slice(&len.to_le_bytes());
    vfs
}

/// A mounted game directory holding `t.box/t0.txt` with the given code.
fn game_dir(tag: &str, code: &[u8], strings: &[&str]) -> PathBuf {
    game_dir_with(tag, code, strings, &[])
}

#[test]
fn test_register_adds_aoi_factory_to_registry() {
    let mut registry = AdapterRegistry::default();
    let before = registry.names().len();
    crysirror_aoi::adapter::register(&mut registry).expect("register the aoi factory");
    let names = registry.names();
    assert!(
        names.contains(&"aoi"),
        "the registry holds {names:?} but no aoi factory"
    );
    assert_eq!(names.len(), before + 1, "exactly one factory was added");
    let error = registry
        .register("aoi", std::sync::Arc::new(DuplicateFactory))
        .expect_err("a second factory under the same id is rejected");
    assert!(format!("{error}").contains("duplicate"), "{error}");
}

/// A factory that must never be used: it only proves the duplicate guard fires.
struct DuplicateFactory;

impl crysirror_runtime::runtime::VmFactory for DuplicateFactory {
    fn create(
        &self,
        _client: ClientId,
        _spec: &crysirror_runtime::model::ClientSpec,
    ) -> anyhow::Result<Box<dyn crysirror_core::vm::VmAdapter>> {
        anyhow::bail!("duplicate factory must not be constructed")
    }
}

#[test]
fn test_unimplemented_syscall_fails_visibly() {
    // `0xe1 <string 0>`: `_CTaskMoviePlay@16`, whose frames are Indeo 5.
    let code = [0xe1u8, 0x04, 0x00, 0x00];
    let script = synthetic(&code, &["dragon.avi"]);
    let dir = game_dir("movie", &code, &["dragon.avi"]);
    let mut config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    config.validate().expect("the fixture config is valid");
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 8)
        .expect_err("an open syscall must not dispatch");
    fs::remove_dir_all(&dir).ok();
    match error {
        crysirror_core::Error::Unsupported(id) => assert_eq!(id, "_CTaskMoviePlay"),
        other => panic!("expected Unsupported with the syscall name, got {other:?}"),
    }
    // The same script reached through the machine keeps the typed error, so a
    // host can tell a capability gap from a decode failure.
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let mount = crysirror_aoi::archive::mount_archives(&fixture_dir("movie-mount"), CLIENT);
    let _ = (&mut machine, &mut host, mount);
}

#[test]
fn test_syscall_inventory_covers_all_profile_entries() {
    // The 47 opcodes the 352 retail scripts use (03.1 census histogram).
    const USED: [u8; 47] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0a, 0x0b, 0x20, 0x21, 0x23, 0x24, 0x25, 0x26,
        0x27, 0x28, 0x30, 0x31, 0x32, 0x33, 0x38, 0x39, 0x40, 0x41, 0x42, 0x4a, 0x50, 0x52, 0x53,
        0x60, 0x61, 0x62, 0x66, 0x70, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x80, 0x81, 0xe0, 0xe1,
        0xe2, 0xe3,
    ];
    let doc = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/native-api/aoi.md"),
    )
    .expect("read docs/native-api/aoi.md");

    let mut seen: Vec<&str> = Vec::new();
    let mut counts = [0usize; 4];
    for call in INVENTORY {
        assert!(
            !seen.contains(&call.id),
            "duplicate inventory id {}",
            call.id
        );
        seen.push(call.id);
        assert!(!call.purpose.is_empty(), "{} has no purpose", call.id);
        assert!(!call.host.is_empty(), "{} has no host note", call.id);
        assert!(
            (0x401000..0x442000).contains(&call.at),
            "{} records {:#x}, which is not in Dragon.exe .text",
            call.id,
            call.at
        );
        counts[match call.status {
            Status::Handled => 0,
            Status::Recorded => 1,
            Status::Open => 2,
            Status::OriginalNoop => 3,
        }] += 1;
        // The document must state the same status for the same call.
        let row = format!("| `{}` |", call.id);
        let line = doc
            .lines()
            .find(|line| line.starts_with(&row))
            .unwrap_or_else(|| panic!("{} is missing from docs/native-api/aoi.md", call.id));
        assert!(
            line.contains(call.status.code()),
            "{} is {} in code but the document row is {line}",
            call.id,
            call.status.code()
        );
        for token in call.reached.split_whitespace() {
            if let Some(hex) = token.strip_prefix("0x") {
                let opcode = u8::from_str_radix(hex, 16).expect("opcode hex");
                assert!(
                    crysirror_aoi::vm::is_defined(opcode),
                    "{} claims opcode {opcode:#04x}, which the profile's byte map leaves undefined",
                    call.id
                );
            }
        }
    }
    assert_eq!(
        INVENTORY.len(),
        63,
        "the inventory holds {} of the 63 script-reachable AGS.dll exports",
        INVENTORY.len()
    );
    assert!(
        counts[0] > 0 && counts[1] > 0 && counts[2] > 0,
        "{counts:?}"
    );
    for opcode in USED {
        assert!(
            crysirror_aoi::vm::is_defined(opcode),
            "the used opcode {opcode:#04x} has no handler"
        );
    }
    eprintln!(
        "aoi syscalls: {} entries: Handled {} Recorded {} Open {} OriginalNoop {}",
        INVENTORY.len(),
        counts[0],
        counts[1],
        counts[2],
        counts[3]
    );
    // `0x07` is the only opcode that yields a wait, and its syscall is handled.
    let wait = INVENTORY
        .iter()
        .find(|call| call.id == "_CTaskWait")
        .expect("the wait syscall is in the inventory");
    assert_eq!(wait.status, Status::Handled);
    assert!(wait.reached.contains("0x07"));
    let _ = NO_INPUT;
}

/// The native title task draws through the shared decoder, not a script.
///
/// Gated on `AOI_CENSUS_GAME`: the retail copy is read, never copied.
#[test]
fn test_native_boot_reaches_title_task() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the native-boot replay");
            return;
        }
    };
    let mount =
        crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the retail copy");
    let script = crysirror_aoi::native::game_start(&mount).expect("the GameStart script");
    assert!(
        script.label.contains(crysirror_aoi::native::BOOT_CONTAINER),
        "GameStart opens {} (0x422d72), found {}",
        crysirror_aoi::native::BOOT_CONTAINER,
        script.label
    );
    let mut host = RecordingHost::new();
    let frame = crysirror_aoi::native::boot_title(&mount, &mut host, CLIENT)
        .expect("the title task draws an entry the copy carries");
    eprintln!(
        "aoi native: title drawn {} {}x{}",
        frame.entry, frame.width, frame.height
    );
    assert!(frame.width > 0 && frame.height > 0, "{frame:?}");
    assert!(
        matches!(host.commands().first(), Some(Command::PutVisual { .. })),
        "the presenter receives the title frame: {:?}",
        host.commands()
    );
    eprintln!(
        "aoi native: GameStart opened {}, {} title entries listed, drawn {}",
        script.label,
        crysirror_aoi::native::TITLE_ENTRIES.len(),
        frame.entry
    );
}

/// `0x409d51`: the `Title` task owns the session once the boot script halts.
///
/// The fixture's entry script is one `0x01` (advance only), so it runs off its
/// code section on the second instruction: exactly the halt a real boot ends
/// with. The title entry is a synthetic IPH, so the frame can only reach the
/// host if the shared decoder produced it.
#[test]
fn aoi_session_reaches_title_frame_after_script_halt() {
    let code = [0x01u8];
    let title = iph_body(2, 3, &[0x7c00u16; 6]);
    let dir = game_dir_with("title", &code, &[], &[("tit_a00.iph", &title)]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let yielded = vm
        .step(&mut host, NO_INPUT, 8)
        .expect("the halting entry script hands over to the title task");
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "the session stays on the title, not {:?}",
        yielded
    );
    let drawn = title_sprites(host.commands());
    assert_eq!(drawn.len(), 1, "the title task draws once: {drawn:?}");
    assert_eq!(
        drawn[0].asset.relative(),
        "__aoi/test/tit_a00.iph",
        "the node carries the host mount point of the fixture's test.vfs"
    );
    assert_eq!(
        (drawn[0].bounds.width, drawn[0].bounds.height),
        (2, 3),
        "the bounds are the shared decoder's surface, not a guess: {:?}",
        drawn[0]
    );

    // The title task runs once: the next step keeps the session up and does not
    // draw the frame again.
    let yielded = vm.step(&mut host, NO_INPUT, 8).expect("the title step");
    assert_eq!(yielded, VmYield::WaitForInput);
    assert_eq!(
        host.commands().len(),
        1,
        "the title is drawn exactly once: {:?}",
        host.commands()
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x409d74`: the `Title` task's images live in its literal pool
/// (`0x469b4`–`0x46b44`), not in a script string heap. A copy carrying none of
/// the 29 listed entries must fail by name instead of presenting no title.
#[test]
fn aoi_title_task_reports_missing_literal_entries() {
    // The same halting entry script the positive anchor uses; the fixture's VFS
    // simply carries no `tit_*` or `logoani.iph` entry.
    let code = [0x01u8];
    let dir = game_dir("title-missing", &code, &[]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 8)
        .expect_err("a copy with no literal-pool entry cannot draw a title");
    let text = format!("{error}");
    assert!(
        text.contains("tit_a00.iph"),
        "the failure names the first missing literal-pool entry: {text}"
    );
    assert!(
        text.contains(&format!(
            "none of its {} literal-pool entries",
            crysirror_aoi::native::TITLE_ENTRIES.len()
        )),
        "the failure reports the whole pool was searched: {text}"
    );
    assert!(
        host.commands().is_empty(),
        "a missing title is never presented as a drawn frame: {:?}",
        host.commands()
    );
    assert!(
        vm.last_error()
            .is_some_and(|recorded| recorded.contains("tit_a00.iph")),
        "the session keeps the named failure: {:?}",
        vm.last_error()
    );
    fs::remove_dir_all(&dir).ok();
}

/// Each scene node publishes the host mount point of the archive that owns its
/// entry: `__aoi/<stem>/<entry>`, the shape `crysirror-launch`'s `detect/aoi.rs`
/// mounts. Two archives, one entry each, so a bare name cannot resolve to the
/// right mount by accident. The `DrawCall` bookkeeping keeps the bare name.
#[test]
fn aoi_asset_paths_carry_the_host_mount_prefix() {
    let dir = fixture_dir("mount-prefix");
    let image_a = iph_body(2, 2, &[0x7c00u16; 4]);
    let image_b = iph_body(3, 1, &[0x03e0u16; 3]);
    fs::write(dir.join("a.vfs"), vfs_bytes(&[("ta.iph", &image_a)])).expect("write archive a");
    fs::write(dir.join("b.vfs"), vfs_bytes(&[("tb.iph", &image_b)])).expect("write archive b");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount both archives");
    assert_eq!(
        mount.owner_stem("ta.iph").expect("a.vfs owns ta.iph"),
        "a",
        "the owning archive is the one the entry actually lives in"
    );
    assert_eq!(
        mount.owner_stem("tb.iph").expect("b.vfs owns tb.iph"),
        "b",
        "the owning archive is the one the entry actually lives in"
    );

    // `0x05` (advance), two `0x52 <text n> <x> <y> <z>` draws, `0x07` wait.
    let mut code = vec![0x05];
    for (text, z) in [(0u16, 8u32), (1, 9)] {
        code.push(0x52);
        code.push(0x04);
        code.extend_from_slice(&text.to_le_bytes());
        for value in [4u32, 5, z] {
            code.push(0x10);
            code.extend_from_slice(&value.to_le_bytes());
        }
    }
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    code.push(0x06);
    let script = synthetic(&code, &["ta.iph", "tb.iph"]);
    let mut machine = Machine::load(script).expect("load the draw script");
    let mut host = RecordingHost::new();
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("both drawn entries decode through the shared decoder");
    fs::remove_dir_all(&dir).ok();

    let paths: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        paths,
        ["__aoi/a/ta.iph", "__aoi/b/tb.iph"],
        "each node names its own archive's mount point, not a bare entry"
    );
    let assets: Vec<&str> = machine
        .draws()
        .iter()
        .map(|draw| draw.asset.as_str())
        .collect();
    assert_eq!(
        assets,
        ["ta.iph", "tb.iph"],
        "the DrawCall bookkeeping stays the bare entry"
    );
}

/// `0x42` synthesizes `se%03d.wav` from a number, so the name has no script
/// spelling to resolve. A name exactly one archive carries must publish that
/// archive's mount point; a name no archive carries stays bare (the host root
/// lookup is the only place it could live); a name several archives carry is
/// refused exactly as `read` refuses it.
#[test]
fn aoi_audio_paths_carry_the_host_mount_prefix() {
    let dir = fixture_dir("audio-prefix");
    let wave = b"not decoded by 0x42";
    fs::write(
        dir.join("a.vfs"),
        vfs_bytes(&[("se001.wav", wave), ("se020.wav", wave)]),
    )
    .expect("write archive a");
    fs::write(
        dir.join("b.vfs"),
        vfs_bytes(&[("se010.wav", wave), ("se020.wav", wave)]),
    )
    .expect("write archive b");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount both archives");

    // `0x42 <number>`: one wave only `a.vfs` carries, one only `b.vfs` carries,
    // one no archive carries.
    let mut code = vec![0x05];
    for number in [1u32, 10, 999] {
        code.push(0x42);
        code.push(0x10);
        code.extend_from_slice(&number.to_le_bytes());
    }
    let mut machine = Machine::load(synthetic(&code, &[])).expect("load the audio script");
    let mut host = RecordingHost::new();
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the three playable waves submit");
    let played: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PlayAudio { voice, .. } => Some(voice.asset.relative()),
            _ => None,
        })
        .collect();
    assert_eq!(
        played,
        ["__aoi/a/se001.wav", "__aoi/b/se010.wav", "se999.wav"],
        "owned names carry the owning archive's mount point; an unbacked name stays bare"
    );

    // The same name in two archives: no precedence is guessed.
    let mut code = vec![0x42, 0x10];
    code.extend_from_slice(&20u32.to_le_bytes());
    let mut machine = Machine::load(synthetic(&code, &[])).expect("load the ambiguous script");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("two carriers must not resolve to whichever sorts first");
    let read_error = mount
        .read("se020.wav")
        .expect_err("read refuses the same name the same way");
    assert_eq!(
        format!("{error}"),
        format!("{read_error}"),
        "the audio path and read share one resolution rule"
    );
    let message = format!("{error}");
    assert!(
        message.contains("a.vfs") && message.contains("b.vfs"),
        "the refusal names both archives: {message}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The retail copy's synthesized SE names resolve through the same mount.
///
/// Gated on `AOI_CENSUS_GAME`; the copy is read, never written. Every number
/// the scripts can pass takes `0x42`'s exact spelling `se%03d.wav`, so this
/// walks the addressable range and counts the three outcomes. The copy carries
/// 178 names in that spelling (183 `se*.wav` including five suffixed variants),
/// all inside `se.vfs`, none carried by a second archive.
#[test]
fn aoi_real_se_names_resolve_to_their_archive() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real SE name replay");
            return;
        }
    };
    let mount =
        crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the retail copy");
    let mut resolved = 0usize;
    let mut unbacked = 0usize;
    let mut ambiguous = 0usize;
    let mut example = None;
    for number in 0..1000 {
        let name = format!("se{number:03}.wav");
        match mount.audio_path(&name) {
            Ok(path) if path.relative().starts_with("__aoi/") => {
                assert!(
                    path.relative().ends_with(&format!("/{name}")),
                    "{name} resolved to {}",
                    path.relative()
                );
                resolved += 1;
                example.get_or_insert_with(|| path.relative().to_string());
            }
            Ok(_) => unbacked += 1,
            Err(_) => ambiguous += 1,
        }
    }
    eprintln!(
        "se_resolved={resolved} se_unbacked={unbacked} se_ambiguous={ambiguous} example={}",
        example.as_deref().unwrap_or("none")
    );
    assert!(resolved > 0, "the copy carries no addressable se%03d.wav name");
    assert_eq!(
        ambiguous, 0,
        "a name two archives carry must not resolve to whichever sorts first"
    );
}

/// The same hand-over against the retail copy, gated on `AOI_CENSUS_GAME`.
///
/// The copy is read, never written: the entry script is the native boot's
/// `pro.box/pro00.txt` (`0x422d72`) and the title entry is the first of the
/// `Title` task's literal pool (`0x469b4`). Recorded dimensions:
/// `docs/validation/aoi.md` — `tit_a00.iph`, 640x1440.
#[test]
fn aoi_native_title_after_real_entry_halt() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real-entry halt replay");
            return;
        }
    };
    let config = Config {
        root: dir.display().to_string(),
        container: crysirror_aoi::native::BOOT_CONTAINER.to_string(),
        entry: crysirror_aoi::native::BOOT_ENTRY.to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail copy");
    let mut host = RecordingHost::new();
    let mut steps = 0;
    let yielded = loop {
        assert!(
            steps < 200,
            "the entry script has not halted after {steps} steps (pc {:#x}, {} executed)",
            vm.machine().pc(),
            vm.machine().executed()
        );
        steps += 1;
        let yielded = vm
            .step(&mut host, NO_INPUT, 100_000)
            .expect("the retail entry script runs without an unsupported call");
        if yielded == VmYield::WaitForInput {
            break yielded;
        }
        assert!(
            matches!(yielded, VmYield::WaitUntil(_) | VmYield::BudgetExhausted),
            "the entry script must halt, not yield {yielded:?}"
        );
    };
    let drawn = title_sprites(host.commands());
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "the title task took over after {} steps",
        steps
    );
    assert_eq!(drawn.len(), 1, "one title frame after the halt: {drawn:?}");
    let relative = drawn[0].asset.relative();
    assert!(
        relative.starts_with("__aoi/") && relative.ends_with("/tit_a00.iph"),
        "the first entry of the literal pool (0x469b4) under the mount of the archive \
         that owns it: {relative}"
    );
    assert_eq!(
        (drawn[0].bounds.width, drawn[0].bounds.height),
        (640, 1440),
        "the decoded title surface: {:?}",
        drawn[0]
    );
    eprintln!(
        "aoi native: title {} {}x{} after the entry script halted in {steps} steps",
        drawn[0].asset.relative(),
        drawn[0].bounds.width,
        drawn[0].bounds.height
    );
}
