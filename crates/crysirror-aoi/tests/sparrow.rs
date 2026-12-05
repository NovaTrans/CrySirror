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
use crysirror_aoi::vm::{Area, Machine};
use crysirror_core::service::InputFrame;
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield as CoreYield;

const CLIENT: ClientId = ClientId(1);
const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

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

/// The entry script runs to its end and every opcode it uses is accounted for.
///
/// SP.1 stopped at `0x0a` with a named refusal; 03.4 decoded that handler, so
/// the run now reaches the end of `pro00.txt`, opens the script it names and
/// records the calls whose effect stays open.
#[test]
fn sparrow_runs_entry_script_to_end() {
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

    let outcome = machine
        .step(&mut host, NO_INPUT, 4096, &mount, CLIENT)
        .expect("the entry script runs to its end without an undefined opcode");
    eprintln!(
        "aoi sparrow: outcome {outcome:?}, {} executed ({} in the entry frame), {} slots, \
         {} draws, {} recorded, {} counters, {} flags, {} host commands",
        machine.executed(),
        machine.unit(),
        machine.slots().len(),
        machine.draws().len(),
        machine.unmapped().len(),
        machine.counters().len(),
        machine.flags().len(),
        host.commands().len()
    );
    assert_eq!(outcome, CoreYield::Halted);
    assert_eq!(
        machine.executed(),
        55,
        "51 entry units plus 4 in the opened script"
    );
    assert_eq!(machine.unit(), 51, "entry frame units");
    assert_eq!(machine.depth(), 1, "the opened frame returned");

    // The `0x4a` prefix still registers the 17 event scripts it did at SP.1.
    assert_eq!(machine.slots().len(), 16, "{:#?}", machine.slots());
    assert_eq!(
        machine.slots().get(&0).map(String::as_str),
        Some("ev0000.box")
    );
    assert_eq!(
        machine.slots().get(&18).map(String::as_str),
        Some("ev1800.box")
    );

    // `0x38` opened the script the entry names; the earlier frame is back.
    assert_eq!(
        machine.opened(),
        ["box.vfs/open.box/open00.txt"],
        "the entry script opens open.box, as its string heap says"
    );

    // `0x0a` decided a branch: the counter writes below sit past both branches.
    assert_eq!(machine.counters().get(&(Area::Plain, 286)), Some(&8));
    assert_eq!(machine.counters().len(), 12, "{:#?}", machine.counters());

    // Calls whose effect stays open are recorded with their handler address.
    let recorded: Vec<(u8, &str)> = machine
        .unmapped()
        .iter()
        .map(|call| (call.opcode, call.detail.as_str()))
        .collect();
    assert_eq!(recorded.len(), 8, "{recorded:#?}");
    assert_eq!(
        recorded[0],
        (0x50, "territory set: name ev901a0.iph value Immediate(10)")
    );
    assert_eq!(
        recorded[1],
        (0x40, "bgm play: track 2 (asset resolution unknown)")
    );
    assert!(
        machine.unmapped().iter().all(|call| call.handler != 0),
        "every recorded call carries its native handler"
    );

    // Nothing is submitted to the host: the BGM track cannot be resolved to an
    // asset and this script draws nothing, so no invented path is presented.
    assert!(machine.draws().is_empty());
    assert!(host.commands().is_empty(), "{:?}", host.commands());
    eprintln!(
        "aoi sparrow: opened {:?}, recorded {:?}",
        machine.opened(),
        recorded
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
        .step(&mut host, NO_INPUT, 2, &mount, CLIENT)
        .expect("two instructions: advance then draw");
    assert_eq!(outcome, CoreYield::BudgetExhausted);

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
