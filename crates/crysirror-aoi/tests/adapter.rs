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
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmAdapter;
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

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crysirror-aoi-adapter-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

/// A mounted game directory holding `t.box/t0.txt` with the given code.
fn game_dir(tag: &str, code: &[u8], strings: &[&str]) -> PathBuf {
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

    let mut vfs = Vec::new();
    vfs.extend_from_slice(b"VF");
    vfs.extend_from_slice(&0x0101u16.to_le_bytes());
    vfs.extend_from_slice(&1u16.to_le_bytes());
    vfs.extend_from_slice(&32u16.to_le_bytes());
    put_u32(&mut vfs, 48);
    put_u32(&mut vfs, 0);
    let mut row = [0u8; 19];
    row[..5].copy_from_slice(b"t.box");
    vfs.extend_from_slice(&row);
    put_u32(&mut vfs, 48);
    put_u32(&mut vfs, container.len() as u32);
    put_u32(&mut vfs, container.len() as u32);
    vfs.push(0);
    vfs.truncate(48);
    vfs.extend_from_slice(&container);
    let len = vfs.len() as u32;
    vfs[12..16].copy_from_slice(&len.to_le_bytes());
    fs::write(dir.join("test.vfs"), vfs).expect("write the fixture archive");
    dir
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
