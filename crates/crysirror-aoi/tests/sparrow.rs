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

/// The entry script runs into its session context and opens the script it
/// names with an absent container.
///
/// 03.12 corrected `0x38`'s absent container to the current script's
/// container (`0x4040dc` -> `0x402334` -> `0x4024b7`: the name is inlined into
/// the interpreter state block). The retail `pro00.txt` therefore really
/// opens `pro.box` entry 3 (`pro03.txt`) on a fresh machine (flags zero) at
/// its first `0x38`. The direct replay has no `Title` session behind it, so
/// `pro03`'s first `0x70` menu command is refused by name — the same command
/// runs in the session, where the title assembly built the menu context
/// first. Both facts are pinned here so neither is silently skipped.
#[test]
fn sparrow_entry_script_opens_current_container() {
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

    // Units 0..=33 run the prologue and stop right after the first `0x38`
    // (`0x0117`: entry 3, absent container), so the opened frame is visible
    // before its first instruction runs.
    let outcome = machine
        .step(&mut host, NO_INPUT, 34, &mount, CLIENT)
        .expect("the prologue and the first 0x38");
    assert_eq!(outcome, CoreYield::BudgetExhausted);
    assert_eq!(machine.depth(), 2, "the 0x38 pushed the named script");
    assert_eq!(
        machine.opened(),
        ["box.vfs/pro.box/pro03.txt"],
        "flags are zero, so the first conditional open names pro.box entry 3"
    );
    assert_eq!(machine.slots().len(), 16, "{:#?}", machine.slots());
    assert_eq!(
        machine.slots().get(&0).map(String::as_str),
        Some("ev0000.box")
    );
    assert_eq!(
        machine.slots().get(&18).map(String::as_str),
        Some("ev1800.box")
    );
    assert_eq!(machine.counters().len(), 12, "{:#?}", machine.counters());
    assert_eq!(machine.counters().get(&(Area::Plain, 286)), Some(&8));

    // The opened script's first menu command has no session behind it: the
    // refusal is named and does not fabricate a menu context.
    let error = machine
        .step(&mut host, NO_INPUT, 4096, &mount, CLIENT)
        .expect_err("pro03's 0x70 needs the title session context");
    let text = format!("{error:#}");
    assert!(text.contains("0x70"), "{text}");
    assert!(text.contains("no title panel is assembled"), "{text}");
    eprintln!(
        "aoi sparrow: pro00 opened {:?} at unit 33; the direct replay stops at {text}",
        machine.opened()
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
