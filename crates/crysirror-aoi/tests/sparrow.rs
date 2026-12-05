//! The "sparrow" replay over a real, read-only game directory.
//!
//! The leaf this file belongs to asked whether the chain
//! *archive → script → draw the title frame* is reachable. Static analysis of
//! the retail build answers the last step with **no**: the title is a native
//! task, not a script draw. Evidence and the exact argument live in
//! `docs/native-api/aoi.md`; this file pins the two facts that can be
//! reproduced:
//!
//! * the real entry script (`pro.box/pro00.txt`, started by `Dragon.exe`
//!   task `GameStart`) executes up to a documented stop point and then fails
//!   with a named error;
//! * the draw syscall itself works on real data: a real script's `0x52` names
//!   a real `.iph`, the shared decoder returns a non-blank surface, and the
//!   recording host receives the scene command.
//!
//! Both tests are gated on `AOI_CENSUS_GAME`; unset means skip, and no game
//! byte is copied into the repository.

use std::path::PathBuf;

use crysirror_aoi::RecordingHost;
use crysirror_aoi::archive::{Mount, mount_archives};
use crysirror_aoi::census::require_game_dir;
use crysirror_aoi::vm::{Machine, VmYield};
use crysirror_core::state::{ClientId, Command};

const CLIENT: ClientId = ClientId(1);

fn game_dir() -> Option<PathBuf> {
    let value = std::env::var_os("AOI_CENSUS_GAME");
    match require_game_dir(value) {
        Ok(dir) => Some(dir),
        Err(_) => {
            eprintln!("AOI_CENSUS_GAME is not set: skipping the real-data replay");
            None
        }
    }
}

fn mount(dir: &PathBuf) -> Mount {
    mount_archives(dir, CLIENT).expect("mount the real game directory")
}

/// The entry script stops where the native operand form stops being readable.
#[test]
fn sparrow_stops_at_documented_point() {
    let Some(dir) = game_dir() else {
        return;
    };
    let mount = mount(&dir);
    eprintln!(
        "aoi sparrow: mounted {} archives, {} rows ({} distinct names), {} boxes, {} scripts",
        mount.archives(),
        mount.rows(),
        mount.entries(),
        mount.boxes().len(),
        mount.scripts()
    );
    // `0x422ce0` allocates the `GameStart` task; `0x422d72` starts `pro.box`.
    let script = mount
        .script("box.vfs/pro.box", "pro00.txt")
        .expect("the entry script pro.box/pro00.txt");
    let mut machine = Machine::load(script).expect("load the entry script");
    let mut host = RecordingHost::new();

    let error = machine
        .run(&mut host, CLIENT, &mount, 64)
        .expect_err("the entry script stops at its documented point");
    let text = format!("{error:#}");
    eprintln!("aoi sparrow: stop {text}");

    assert!(
        text.contains("opcode 0x0a") && text.contains("pc 0x010d"),
        "unexpected stop: {text}"
    );
    // Everything before the stop is real work, not a skipped prefix.
    assert_eq!(
        machine.unit(),
        32,
        "32 instructions executed before the stop"
    );
    assert_eq!(
        machine.pc(),
        0x010e,
        "pc sits one byte past the 0x0a opcode"
    );
    assert_eq!(
        machine.slots().len(),
        16,
        "0x4a registered 16 scripts: {:#?}",
        machine.slots()
    );
    // `4a imm(slot) str(index)`: slot 0 is the image heap entry, so the first
    // registered script is string 1 (`ev0000.box`) in slot 0.
    assert_eq!(
        machine.slots().get(&0).map(String::as_str),
        Some("ev0000.box")
    );
    assert_eq!(
        machine.slots().get(&18).map(String::as_str),
        Some("ev1800.box")
    );
    let unmapped: Vec<(u8, &str)> = machine
        .unmapped()
        .iter()
        .map(|call| (call.opcode, call.detail.as_str()))
        .collect();
    assert_eq!(
        unmapped,
        vec![
            (0x50, "territory set: name ev901a0.iph value Immediate(10)"),
            (0x40, "bgm play: track 2 (asset resolution unknown)"),
        ],
        "the prefix issues one territory call and one BGM track"
    );
    assert!(machine.draws().is_empty());
    // Nothing is submitted to the host: the BGM track cannot be resolved to an
    // asset, so no invented path is handed to the presenter.
    assert!(host.commands().is_empty(), "{:?}", host.commands());
    eprintln!(
        "aoi sparrow: executed {} instructions, {} script slots, {} unmapped syscalls",
        machine.unit(),
        machine.slots().len(),
        machine.unmapped().len()
    );
}

/// The draw syscall path works on real data even though the title is native.
#[test]
fn sparrow_draw_syscall_decodes_shared_image() {
    let Some(dir) = game_dir() else {
        return;
    };
    let mount = mount(&dir);
    // `setu000.box/setu001.txt` starts `05 52 <string 0> 4 5 12`; string 0 is
    // `ta06a00.iph`, so two instructions reach a real draw.
    let script = mount
        .script("box.vfs/setu000.box", "setu001.txt")
        .expect("the setup script setu000.box/setu001.txt");
    let mut machine = Machine::load(script).expect("load the setup script");
    let mut host = RecordingHost::new();
    let outcome = machine
        .run(&mut host, CLIENT, &mount, 2)
        .expect("two instructions: advance then draw");
    assert_eq!(outcome, VmYield::Budget);

    let draw = machine.draws().first().expect("one recorded draw");
    eprintln!(
        "aoi sparrow: drawn {} {}x{} colours={} args={:?}",
        draw.asset, draw.width, draw.height, draw.colours, draw.args
    );
    assert_eq!(draw.asset, "ta06a00.iph");
    assert!(draw.width > 0 && draw.height > 0, "{draw:?}");
    assert!(
        draw.colours >= 2,
        "decoded surface is blank: {draw:?} (a blank surface would be 1 colour)"
    );
    assert!(matches!(
        host.commands().first(),
        Some(Command::PutVisual { node, .. }) if node.z == 12
    ));
}
