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
    mount_with(tag, &draw_script(), &["pic.iph"])
}

/// One VFS holding `code` as `t.box/t0.txt` plus the `pic.iph` image.
fn mount_with(tag: &str, code: &[u8], strings: &[&str]) -> (Mount, PathBuf) {
    let dir = fixture_dir(tag);
    let mut entries: Vec<(&str, Vec<u8>)> =
        vec![("t.box", box_body("t0.txt", code, strings))];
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
        VmYield::WaitForInput,
        "0x07 installs `_CTaskWait@16(v,0x1403,0x2000,2)` instead of a clock deadline"
    );
    assert_eq!(
        machine.wait().map(|wait| wait.frames),
        Some(100),
        "the wait carries the script's 100-frame budget"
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

    // `v` frames are consumed without input, then the script runs on. The
    // installing frame is one step; the predicate completes on the 101st.
    let mut frames = 0;
    loop {
        frames += 1;
        assert!(frames <= 200, "the wait budget never expired");
        let yielded = machine
            .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
            .expect("the wait predicate consumes the frame");
        if yielded == VmYield::Halted {
            break;
        }
        assert_eq!(yielded, VmYield::WaitForInput, "frame {frames}");
    }
    assert_eq!(
        frames, 101,
        "100 budget frames plus the frame that completes it"
    );
    eprintln!(
        "aoi vm: reached the first wait after {} units, {} draws at pc {:#06x}, \
         {} frames to expire",
        machine.unit(),
        machine.draws().len(),
        machine.pc(),
        frames
    );
}

/// `0x40454e` evaluates two numeric operands and passes 0 where `0x52`
/// passes the string-table pointer: `0x53` addresses the sprite slot a
/// preceding `0x52` filled and creates nothing, so the immediate form is the
/// native one and no second scene node appears.
#[test]
fn test_opcode_53_resolves_the_sprite_slot_not_a_string() {
    let mut code = vec![0x05];
    // `0x52 <text 0 "pic.iph"> <imm 4> <imm 5> <imm 12>`.
    code.push(0x52);
    code.extend_from_slice(&[0x04, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x05, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    // `0x53 <imm 4> <imm 12>`: the slot that draw filled.
    code.push(0x53);
    code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    // `0x53 <absent> <absent>`: native defaults slot -1 and effect 0xa.
    code.extend_from_slice(&[0x53, 0x01, 0x01]);
    code.push(0x06);
    let (mount, dir) = mount_with("sprite-slot", &code, &["pic.iph"]);
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let outcome = machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect("the 0x53 forms run to the end");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::Halted, "0x53 advances like any decoded opcode");
    assert_eq!(
        machine.draws().len(),
        1,
        "only 0x52 creates and publishes a sprite"
    );
    let visuals = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::PutVisual { .. }))
        .count();
    assert_eq!(
        visuals,
        1,
        "0x53 must not invent a second node: {:?}",
        host.commands()
    );
    let unmapped = machine.unmapped();
    assert_eq!(
        unmapped.len(),
        2,
        "both 0x53 instructions are captured: {unmapped:?}"
    );
    assert_eq!(unmapped[0].opcode, 0x53);
    assert_eq!(unmapped[0].handler, 0x40454e);
    assert!(
        unmapped[0].detail.contains("slot 4") && unmapped[0].detail.contains("pic.iph"),
        "the immediate slot resolves to the 0x52 asset: {}",
        unmapped[0].detail
    );
    assert!(
        unmapped[0].detail.contains("effect 12"),
        "the second immediate is the transition id: {}",
        unmapped[0].detail
    );
    assert!(
        unmapped[1].detail.contains("table cleared")
            && unmapped[1].detail.contains("effect 10"),
        "absent operands take the native -1 / 0xa defaults: {}",
        unmapped[1].detail
    );
}

/// A string reference is not a legal `0x53` operand: `0x40454e` accepts only
/// tags `0x10`/`0x01`, so the adapter refuses by name instead of reading a
/// garbage slot.
#[test]
fn test_opcode_53_refuses_a_string_operand_by_name() {
    let mut code = vec![0x05, 0x53, 0x04, 0x00, 0x00];
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    let (mount, dir) = mount_with("sprite-slot-bad", &code, &["pic.iph"]);
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("a string reference is not a sprite slot");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("0x53"), "{text}");
    assert!(text.contains("pc 0x0001"), "{text}");
    assert!(text.contains("Text(0)"), "{text}");
    assert!(text.contains("the sprite slot needs a number"), "{text}");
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

    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "0x07 installs the tick budget"
    );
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

/// The touch pointer's press reaches the title's confirmation trigger.
///
/// The host reports the pointer press as `MOUSE_LEFT` (`1 << 16`); the title
/// wait predicate and the button runner test AGS's `MK_LBUTTON` (`1`). The
/// pump moves the bit instead of passing it through, so a device tap wakes the
/// wait the same way a keyboard enter does.
#[test]
fn aoi_touch_press_maps_to_the_mouse_left_trigger() {
    use crysirror_aoi::vm::InputState;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: crysirror_core::service::buttons::MOUSE_LEFT,
        buttons_pressed: crysirror_core::service::buttons::MOUSE_LEFT,
        pointer_x: 1200,
        pointer_y: 540,
    });
    assert_eq!(input.trg() & 1, 1, "the press is the AGS left button");
    assert_eq!(
        input.trg() & crysirror_core::service::buttons::MOUSE_LEFT,
        0,
        "the host bit is not an AGS key"
    );
    assert_eq!(input.cnt() & 1, 1, "the hold is the AGS left button");
    assert_eq!(input.mouse(), (1200, 540));
}

/// The host arrows at bits 2..5 follow the AGS direction bits 4..7.
///
/// The AGS reader's table defines only bits 4..7 as directions (host bits
/// 2/3 have no row), so LEFT/RIGHT are moved onto their table bits instead
/// of being passed through; UP/DOWN already sit on their row bits.
#[test]
fn aoi_left_right_reach_the_ags_direction_bits() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    let frame = |buttons: u64| InputFrame {
        buttons_down: buttons,
        buttons_pressed: buttons,
        pointer_x: 0,
        pointer_y: 0,
    };

    input.pump(frame(buttons::LEFT));
    assert_eq!(input.trg(), 1 << 6, "LEFT is the table's left arrow");
    assert_eq!(input.cnt(), 1 << 6, "the hold carries the same bit");
    input.pump(frame(0));
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the word"
    );

    input.pump(frame(buttons::RIGHT));
    assert_eq!(input.trg(), 1 << 7, "RIGHT is the table's right arrow");
    input.pump(frame(0));
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the bit"
    );

    input.pump(frame(buttons::UP | buttons::DOWN));
    assert_eq!(
        input.trg(),
        (1 << 4) | (1 << 5),
        "UP/DOWN already sit on the table's row"
    );
}

/// The ESC key drives the AGS Esc bit (`0x1403`/`0x1002`), not host bit19.
#[test]
fn aoi_escape_reaches_the_ags_cancel_bit() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: buttons::ESCAPE,
        buttons_pressed: buttons::ESCAPE,
        pointer_x: 0,
        pointer_y: 0,
    });
    assert_eq!(input.trg(), 1 << 12, "Esc is the table's cancel bit");
    assert_eq!(input.cnt(), 1 << 12);
    input.pump(InputFrame::default());
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the bit"
    );
}

/// The template's CTRL carries the cancel alias (Esc) and the skip bit (Ctrl).
///
/// The save/system windows return only on `Trg & 0x1002` (no Ctrl row), and
/// the engine's only Ctrl reader is the held skip `Cnt & 0x2000`; one phone
/// key has to reach both.
#[test]
fn aoi_ctrl_carries_the_cancel_and_skip_bits() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: buttons::CTRL,
        buttons_pressed: buttons::CTRL,
        pointer_x: 0,
        pointer_y: 0,
    });
    let both = (1 << 12) | (1 << 13);
    assert_eq!(input.trg(), both, "CTRL is the Esc edge and the Ctrl hold");
    assert_eq!(input.cnt(), both);
    input.pump(InputFrame::default());
    assert_eq!((input.trg(), input.cnt()), (0, 0));
}

/// Every template key follows its measured row; keys with no AGS row
/// (letters, Tab, the page keys) leave the word empty.
#[test]
fn aoi_template_keys_follow_the_measured_ags_table() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    let frame = |buttons: u64| InputFrame {
        buttons_down: buttons,
        buttons_pressed: buttons,
        pointer_x: 0,
        pointer_y: 0,
    };
    let cases: &[(u64, u64)] = &[
        (buttons::ENTER, 1 << 10),
        (buttons::SPACE, 1 << 11),
        (buttons::SHIFT, 1 << 9),
        (buttons::ALT, 1 << 14),
        (buttons::MOUSE_LEFT, 1 << 0),
        (buttons::MOUSE_RIGHT, 1 << 1),
        (buttons::F1, 1 << 16),
        (buttons::F12, 1 << 27),
    ];
    for &(host_bit, ags_bit) in cases {
        input.pump(frame(host_bit));
        assert_eq!(
            input.trg(),
            ags_bit,
            "host {host_bit:#x} maps onto AGS {ags_bit:#x}"
        );
        assert_eq!(input.cnt(), ags_bit);
        input.pump(frame(0));
        assert_eq!(input.trg(), 0, "host {host_bit:#x} clears");
    }
    for host_bit in [
        buttons::TAB,
        buttons::KEY_E,
        buttons::KEY_W,
        buttons::PAGE_UP,
        buttons::PAGE_DOWN,
    ] {
        input.pump(frame(host_bit));
        assert_eq!(
            (input.trg(), input.cnt()),
            (0, 0),
            "host {host_bit:#x} has no AGS row"
        );
    }
}
