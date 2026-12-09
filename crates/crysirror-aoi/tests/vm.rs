//! The `AOIEV8` machine over synthetic scripts.
//!
//! Every byte is built here: the fixture is one VFS holding one BOX8 container
//! with the script plus one IPH image, so a draw syscall reaches the shared
//! `aoi/iph` decoder without any game data entering the repository.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::RecordingHost;
use crysirror_aoi::archive::{Mount, Script, mount_archives};
use crysirror_aoi::census::SCRIPT_MAGIC;
use crysirror_aoi::vm::Machine;
use crysirror_core::service::InputFrame;
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;

const CLIENT: ClientId = ClientId(1);
const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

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

/// Minimal uncompressed IPH: `RIFF` + `IPH\0`, the `bmp ` marker at `0x38`,
/// width/height at `0x40`, 16-bit Bgr555 rows from `0x58`.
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

/// One BOX8 container holding one `AOIEV8` entry.
fn box_body(entry: &str, code: &[u8], strings: &[&str]) -> Vec<u8> {
    // BOX8 stores entry bodies XOR-`0x5F`; `archive::BoxArchive::open` undoes it.
    let script: Vec<u8> = script_body(code, strings)
        .iter()
        .map(|byte| byte ^ crysirror_aoi::census::BOX8_XOR_KEY)
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut out, 1);
    out.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..entry.len()].copy_from_slice(entry.as_bytes());
    out.extend_from_slice(&name);
    put_u32(&mut out, 40);
    put_u32(&mut out, script.len() as u32);
    out.extend_from_slice(&script);
    out
}

/// One VFS (`VF`, version `0x0101`, stride 32) holding the given entries.
fn vfs_body(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"VF");
    put_u16(&mut out, 0x0101);
    put_u16(&mut out, entries.len() as u16);
    put_u16(&mut out, 32);
    put_u32(&mut out, 16 + 32 * entries.len() as u32);
    put_u32(&mut out, 0);
    let mut offset = 16 + 32 * entries.len() as u32;
    for (name, body) in entries {
        let mut row = [0u8; 19];
        row[..name.len()].copy_from_slice(name.as_bytes());
        out.extend_from_slice(&row);
        put_u32(&mut out, offset);
        put_u32(&mut out, body.len() as u32);
        put_u32(&mut out, body.len() as u32);
        out.push(0);
        offset += body.len() as u32;
    }
    out.truncate(16 + 32 * entries.len());
    for (_, body) in entries {
        out.extend_from_slice(body);
    }
    let len = out.len() as u32;
    out[12..16].copy_from_slice(&len.to_le_bytes());
    out
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crysirror-aoi-vm-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

fn draw_script() -> Vec<u8> {
    // `0x52 <text 0> <imm 4> <imm 5> <imm 8>`, twice, then `0x07 <imm 100>`,
    // then `0x06`. Written out so the operand layout stays readable.
    let mut code = vec![0x05];
    for z in [8u32, 9] {
        code.push(0x52);
        code.extend_from_slice(&[0x04, 0x00, 0x00]); // text 0
        code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]); // x
        code.extend_from_slice(&[0x10, 0x05, 0x00, 0x00, 0x00]); // y
        code.push(0x10);
        code.extend_from_slice(&z.to_le_bytes());
    }
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    code.push(0x06);
    code
}

fn mount(tag: &str) -> (Mount, PathBuf) {
    let dir = fixture_dir(tag);
    let mut entries: Vec<(&str, Vec<u8>)> =
        vec![("t.box", box_body("t0.txt", &draw_script(), &["pic.iph"]))];
    let image = iph_body(2, 2, &[0x7c00, 0x03e0, 0x001f, 0x7fff]);
    entries.push(("pic.iph", image));
    fs::write(dir.join("test.vfs"), vfs_body(&entries)).expect("write fixture archive");
    let mount = mount_archives(&dir, CLIENT).expect("mount the fixture");
    (mount, dir)
}

fn synthetic(code: &[u8], strings: &[&str]) -> Script {
    Script::parse("synthetic", &script_body(code, strings)).expect("parse the synthetic script")
}

#[test]
fn test_machine_reaches_first_wait_from_synthetic_script() {
    let (mount, dir) = mount("wait");
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();

    let outcome = machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect("the synthetic script runs to its wait");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(
        outcome,
        VmYield::WaitUntil(100),
        "0x07 asks for 100 ms on a host clock that reads 0"
    );
    assert_eq!(machine.draws().len(), 2, "two 0x52 draws ran");
    let visuals = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::PutVisual { .. }))
        .count();
    assert_eq!(
        visuals,
        2,
        "each draw reaches the host: {:?}",
        host.commands()
    );
    let first = &machine.draws()[0];
    assert_eq!(first.asset, "pic.iph");
    assert_eq!((first.width, first.height), (2, 2));
    assert!(first.colours >= 2, "decoded surface is blank: {first:?}");
    eprintln!(
        "aoi vm: reached the first wait after {} units, {} draws at pc {:#06x}",
        machine.unit(),
        machine.draws().len(),
        machine.pc()
    );
}

#[test]
fn test_unknown_opcode_fails_with_pc() {
    // `0x09` is one of the map entries 0x405476 leaves undefined.
    let script = synthetic(&[0x09], &[]);
    let (mount, dir) = mount("unknown");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("an undefined opcode must not be skipped");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("0x09"), "{text}");
    assert!(text.contains("pc 0x0000"), "{text}");
    assert!(text.contains("undefined"), "{text}");
}

#[test]
fn test_machine_restore_resumes_at_same_pc() {
    let (mount, dir) = mount("restore");
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script.clone()).expect("load");
    let mut host = RecordingHost::new();
    // One instruction: the leading `0x05`, so the snapshot is mid-script.
    let budget = machine
        .step(&mut host, NO_INPUT, 1, &mount, CLIENT)
        .expect("one instruction");
    assert_eq!(budget, VmYield::BudgetExhausted);
    let saved_pc = machine.pc();
    let saved_unit = machine.unit();
    let bytes = machine.snapshot();

    let mut restored = Machine::load(script).expect("load a second machine");
    restored.restore(&bytes).expect("restore the snapshot");
    assert_eq!(restored.pc(), saved_pc);
    assert_eq!(restored.unit(), saved_unit);

    let mut first_host = RecordingHost::new();
    let first = machine
        .step(&mut first_host, NO_INPUT, 64, &mount, CLIENT)
        .expect("resume the original");
    let mut second_host = RecordingHost::new();
    let second = restored
        .step(&mut second_host, NO_INPUT, 64, &mount, CLIENT)
        .expect("resume the restored machine");
    fs::remove_dir_all(&dir).ok();
    assert_eq!(first, second);
    assert_eq!(machine.pc(), restored.pc());
    assert_eq!(machine.draws().len(), restored.draws().len());
    eprintln!(
        "aoi vm: resumed at pc {saved_pc:#06x} (unit {saved_unit}) and reached {first:?} on both"
    );
}

#[test]
fn test_captured_instructions_publish_open_and_warn_once() {
    // The frozen contract vocabulary is Handled / Open / OriginalNoop; a
    // captured instruction is the captured form of Open, not a fourth status.
    use crysirror_aoi::syscalls::Status;
    assert_eq!(Status::Recorded.code(), "Open");
    assert_eq!(Status::Open.code(), "Open");
    assert_eq!(Status::Handled.code(), "Handled");
    assert_eq!(Status::OriginalNoop.code(), "OriginalNoop");

    // `0x40` with an absent operand records "bgm play: track 0" and advances;
    // two occurrences must warn once and still be recorded twice.
    // Each `0x40` takes one operand; tag `0x01` is the absent default (track 0).
    let mut code = vec![0x40, 0x01, 0x40, 0x01];
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    let script = synthetic(&code, &[]);
    let (mount, dir) = mount("open-once");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let outcome = machine
        .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
        .expect("captured instructions advance to the wait");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::WaitUntil(100));
    let captured: Vec<u8> = machine
        .unmapped()
        .iter()
        .filter(|entry| entry.opcode == 0x40)
        .map(|entry| entry.opcode)
        .collect();
    assert_eq!(captured, vec![0x40, 0x40], "both occurrences stay recorded");
    assert_eq!(
        machine
            .reported_unhandled()
            .iter()
            .copied()
            .collect::<Vec<u8>>(),
        vec![0x40],
        "the open opcode is named once, not once per execution"
    );
    eprintln!(
        "aoi vm: opcode 0x40 captured {} times, reported {} distinct opcode(s)",
        captured.len(),
        machine.reported_unhandled().len()
    );
}
