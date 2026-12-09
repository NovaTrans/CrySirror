// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Tick and input contracts of the Pasture port, over a counting host.

use anyhow::Result;
use crysirror_core::{
    path::VfsPath,
    service::{buttons, FileSystem, HostServices, InputFrame},
    state::{ClientId, Command},
    vm::VmYield,
    Error,
};
use crysirror_pasture::{
    input::{self, SampledInput},
    vm::{self, Machine, Tick, TickHooks},
};

/// Host double: a clock the test advances to the granted deadline.
#[derive(Debug, Default)]
struct Host {
    now: u64,
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _: ClientId,
        _: &VfsPath,
        _: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("pasture host double writes"))
    }
}

impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("pasture host double scene submission"))
    }
}

/// Stage recorder: proves one admitted step runs each stage once, in order.
#[derive(Debug, Default)]
struct Recorder {
    stages: Vec<&'static str>,
    downs: Vec<u64>,
    edges: Vec<(u64, u64)>,
    inside: Vec<bool>,
    ticks: Vec<(u64, u64)>,
}

impl TickHooks for Recorder {
    fn poll_input(&mut self, input: &SampledInput) -> Result<()> {
        self.stages.push("poll");
        self.downs.push(input.down);
        self.edges.push((input.pressed, input.released));
        self.inside.push(input.inside);
        Ok(())
    }
    fn advance_rules(&mut self, tick: &Tick) -> Result<()> {
        self.stages.push("rules");
        self.ticks.push((tick.index, tick.now_ms));
        Ok(())
    }
    fn advance_story(&mut self, _tick: &Tick) -> Result<()> {
        self.stages.push("story");
        Ok(())
    }
    fn draw(&mut self, _tick: &Tick) -> Result<()> {
        self.stages.push("draw");
        Ok(())
    }
}

fn at(x: i32, y: i32) -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: x,
        pointer_y: y,
    }
}

fn deadline(result: VmYield) -> u64 {
    match result {
        VmYield::WaitUntil(ms) => ms,
        other => panic!("expected WaitUntil, got {other:?}"),
    }
}

#[test]
fn test_machine_advances_one_tick_per_admitted_frame() {
    // Pacing evidence: the native tick period is the 1/60 double at RVA 0x76ad8
    // and the program's own timer elapse is 16 ms (RVA 0x44cee).
    assert_eq!(vm::TICK_SECONDS.to_bits(), 0x3f91_1111_1111_1111);
    assert_eq!(vm::TICK_INTERVAL_MS, 16);
    assert_eq!(vm::qpc_delta_to_secs(0, 10_000_000), Some(0.0));
    let one_frame = vm::qpc_delta_to_secs(16_666_667, 1_000_000_000).unwrap();
    assert!((one_frame - vm::TICK_SECONDS).abs() < 1e-9, "{one_frame}");
    assert_eq!(vm::qpc_delta_to_secs(1, 0), None, "zero frequency is not a rate");

    let mut host = Host::default();
    let mut machine = Machine::new(Recorder::default());
    let input = at(640, 360);
    let mut deadlines = Vec::new();
    for _ in 0..3 {
        deadlines.push(deadline(machine.step(&mut host, input, 64).unwrap()));
        host.now = *deadlines.last().unwrap();
    }

    assert_eq!(deadlines, vec![16, 32, 48]);
    assert_eq!(machine.ticks(), 3, "one admitted frame advances the tick once");
    let recorder = machine.hooks();
    assert_eq!(recorder.stages, ["poll", "rules", "story", "draw"].repeat(3));
    assert_eq!(recorder.ticks, vec![(0, 0), (1, 16), (2, 32)]);
}

#[test]
fn test_unknown_key_mapping_fails_visibly() {
    let error = input::map_key(0x0d).expect_err("VK_RETURN has no native poll site");
    let text = error.to_string();
    assert!(text.contains("0x0d"), "{text}");
    assert!(text.contains("no native poll site"), "{text}");

    for site in input::POLL_SITES {
        input::map_key(site.vk).unwrap_or_else(|e| {
            panic!("poll site {:#x} for VK {:#04x}: {e}", site.rva, site.vk)
        });
    }
    assert_eq!(input::CANVAS, [1280, 720], "client RECT at RVA 0x776f0");

    // A host bit the program never polls stays out of the sampled mask.
    let mut map = input::InputMap::new();
    let sampled = map
        .sample(&InputFrame {
            buttons_down: buttons::ENTER,
            buttons_pressed: buttons::ENTER,
            pointer_x: 10,
            pointer_y: 10,
        })
        .unwrap();
    assert!(sampled.inside);
    assert_eq!(sampled.down, 0);
    assert_eq!(sampled.pressed, 0);
}

#[test]
fn test_pointer_outside_canvas_keeps_latches() {
    let mut map = input::InputMap::new();
    let held = InputFrame { buttons_down: buttons::MOUSE_LEFT, ..at(10, 10) };
    let outside = InputFrame { buttons_down: 0, ..at(1280, 720) };
    let released = InputFrame { buttons_down: 0, ..at(10, 10) };

    let first = map.sample(&held).unwrap();
    assert_eq!(
        (first.down, first.pressed, first.released),
        (buttons::MOUSE_LEFT, buttons::MOUSE_LEFT, 0)
    );

    // The native poll body jumps over every read outside the client rect
    // (`je` at 0x25bb5), so the latches keep their previous value.
    let away = map.sample(&outside).unwrap();
    assert!(!away.inside);
    assert_eq!(away.pointer, [1280, 720], "the pointer is still reported");
    assert_eq!(
        (away.down, away.pressed, away.released),
        (buttons::MOUSE_LEFT, 0, 0),
        "outside the canvas is neither a release nor a fresh press"
    );

    let back = map.sample(&held).unwrap();
    assert_eq!(
        (back.down, back.pressed, back.released),
        (buttons::MOUSE_LEFT, 0, 0),
        "re-entry does not repeat the press edge"
    );

    let up = map.sample(&released).unwrap();
    assert_eq!((up.down, up.pressed, up.released), (0, 0, buttons::MOUSE_LEFT));
}

#[test]
fn test_machine_reboot_reaches_same_boot_state() {
    let script = [
        InputFrame { buttons_down: buttons::MOUSE_LEFT, ..at(100, 100) },
        InputFrame { buttons_down: buttons::MOUSE_LEFT, ..at(1280, 720) },
        InputFrame { buttons_down: buttons::MOUSE_LEFT, ..at(100, 100) },
        InputFrame { buttons_down: 0, ..at(100, 100) },
    ];
    let run = |machine: &mut Machine<Recorder>| {
        let (stages0, downs0, edges0, inside0, ticks0) = {
            let r = machine.hooks();
            (r.stages.len(), r.downs.len(), r.edges.len(), r.inside.len(), r.ticks.len())
        };
        let mut host = Host::default();
        let mut deadlines = Vec::new();
        for frame in script {
            deadlines.push(deadline(machine.step(&mut host, frame, 64).unwrap()));
            host.now = *deadlines.last().unwrap();
        }
        let r = machine.hooks();
        (
            deadlines,
            r.stages[stages0..].to_vec(),
            r.downs[downs0..].to_vec(),
            r.edges[edges0..].to_vec(),
            r.inside[inside0..].to_vec(),
            r.ticks[ticks0..].to_vec(),
        )
    };

    let mut machine = Machine::new(Recorder::default());
    let first = run(&mut machine);
    assert_eq!(first.0, vec![16, 32, 48, 64]);
    assert_eq!(
        first.2,
        vec![buttons::MOUSE_LEFT, buttons::MOUSE_LEFT, buttons::MOUSE_LEFT, 0],
        "the outside frame keeps the button latch"
    );
    assert_eq!(
        first.3,
        vec![(buttons::MOUSE_LEFT, 0), (0, 0), (0, 0), (0, buttons::MOUSE_LEFT)],
        "one press edge, one release edge, no edge for leaving or re-entering"
    );
    assert_eq!(first.4, vec![true, false, true, true]);

    machine.reboot();
    assert_eq!(machine.ticks(), 0, "reboot returns to the boot tick ordinal");
    assert_eq!(run(&mut machine), first, "same inputs dispatch the same ticks");
}

#[test]
fn test_budget_exhaustion_yields_without_progress() {
    let mut host = Host::default();
    let mut machine = Machine::new(Recorder::default());
    assert_eq!(
        machine.step(&mut host, at(0, 0), 0).unwrap(),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.ticks(), 0);
    assert!(machine.hooks().stages.is_empty(), "no stage ran without budget");

    assert_eq!(deadline(machine.step(&mut host, at(0, 0), 1).unwrap()), 16);
    assert_eq!(machine.ticks(), 1, "the refused admission left no residue");
}

#[test]
fn test_single_frame_key_injection_is_latched_for_the_release_edge() {
    // The four-plane run's red step: `adb shell input keyevent 113` is a
    // zero-duration Ctrl pair. The embedded session keeps the press in a sticky
    // mask (`m.pressed |= down & !m.down`) and leaves `down` clear, so the tick
    // sees the press edge with no held bit. The adapter holds it for that frame
    // so the next frame is the falling edge the confirm mask reads
    // (`0x438f47`-`0x438f69`: the Ctrl key-up bytes `0x4a3d8a`/`0x4a3d8b`).
    let mut map = input::InputMap::new();
    let tapped = InputFrame { buttons_pressed: buttons::CTRL, ..at(640, 360) };
    let quiet = at(640, 360);

    let press = map.sample(&tapped).unwrap();
    assert_eq!(
        (press.down, press.pressed, press.released),
        (buttons::CTRL, buttons::CTRL, 0),
        "the injection is held on its own frame"
    );

    let release = map.sample(&quiet).unwrap();
    assert_eq!(
        (release.down, release.pressed, release.released),
        (0, 0, buttons::CTRL),
        "the frame after it is the key-up byte pair"
    );

    // A second quiet frame must not repeat the release: one injection is one
    // press and one release.
    let idle = map.sample(&quiet).unwrap();
    assert_eq!((idle.down, idle.pressed, idle.released), (0, 0, 0));
}

#[test]
fn test_delivery_keys_reach_the_sample_without_a_poll_site() {
    // The native inventory stays the program's key surface: no arrow or ESC
    // VK has a row, and the VK translation still refuses them.
    for vk in [0x1b_u32, 0x25, 0x26, 0x27, 0x28] {
        assert!(
            !input::POLL_SITES.iter().any(|site| site.vk == vk),
            "VK {vk:#04x} must not appear in the measured inventory"
        );
        let error = input::map_key(vk).expect_err("no native poll site");
        assert!(error.to_string().contains("no native poll site"), "{error}");
    }

    // The delivery frame's D-pad and ESC bits still reach the engine: the port
    // declares them itself (`DELIVERY_KEYS`), which is what the missing key
    // source was.
    let mut map = input::InputMap::new();
    for bit in input::DELIVERY_KEYS {
        let tapped = InputFrame { buttons_pressed: bit, ..at(640, 360) };
        let press = map.sample(&tapped).unwrap();
        assert_eq!(
            (press.down, press.pressed, press.released),
            (bit, bit, 0),
            "delivery bit {bit:#x} reaches the sample"
        );
        let release = map.sample(&at(640, 360)).unwrap();
        assert_eq!((release.released, release.pressed), (bit, 0), "{bit:#x}");
    }
}

#[test]
fn test_unmapped_bits_and_held_directions_do_not_move_the_sample() {
    // Negative anchor: a bit the port does not read stays out of the mask even
    // when the host reports it as a press edge. ENTER is the harness's confirm
    // key on other engines and Pasture's confirm is VK 0x01 (LButton).
    let mut map = input::InputMap::new();
    let pressed = map
        .sample(&InputFrame { buttons_pressed: buttons::ENTER, ..at(10, 10) })
        .unwrap();
    assert_eq!((pressed.down, pressed.pressed, pressed.released), (0, 0, 0));

    // A held D-pad key is one press edge, not a per-frame repeat: the native
    // poll body has no auto-repeat, so the port's key source must not create
    // one (a menu that stepped every frame would be a new mechanism).
    let mut map = input::InputMap::new();
    let held = InputFrame { buttons_down: buttons::RIGHT, ..at(10, 10) };
    let first = map.sample(&held).unwrap();
    assert_eq!((first.down, first.pressed), (buttons::RIGHT, buttons::RIGHT));
    for _ in 0..3 {
        let again = map.sample(&held).unwrap();
        assert_eq!(
            (again.down, again.pressed, again.released),
            (buttons::RIGHT, 0, 0),
            "a held key repeats no press"
        );
    }
}

#[test]
fn test_parked_pointer_delivers_the_port_keys_and_keeps_the_native_gate() {
    // The delivery frame's D-pad arrives before the phone's first touch, and an
    // untouched pointer is the host's outside sentinel: the presentation
    // letterboxes 1280x720 into the device surface, so `Viewport::pointer`
    // reports `[-1, -1]`. The device round of the four-plane sequence showed
    // the title frame byte-identical across all four keys because the sample
    // dropped them at the native `PtInRect` jump (`0x25bb5`, the pointer is
    // first inside for a *touch*, which is why the taps worked).
    let parked = at(-1, -1);
    let mut map = input::InputMap::new();
    for bit in input::DELIVERY_KEYS {
        let tapped = InputFrame {
            buttons_pressed: bit,
            ..parked
        };
        let press = map.sample(&tapped).unwrap();
        assert!(!press.inside, "the parked pointer is outside the canvas");
        assert_eq!(
            (press.down, press.pressed),
            (bit, bit),
            "delivery bit {bit:#x} is sampled at a parked pointer"
        );
        let release = map.sample(&parked).unwrap();
        assert_eq!(
            (release.down, release.released),
            (0, bit),
            "{bit:#x} is a one-frame press there too"
        );
    }

    // Negative anchor: the 15 measured poll sites keep the native rule. The
    // jump skips those reads, so a press at a parked pointer moves nothing.
    for bit in [buttons::MOUSE_LEFT, buttons::MOUSE_RIGHT, buttons::CTRL] {
        let mut gated = input::InputMap::new();
        let press = gated
            .sample(&InputFrame {
                buttons_pressed: bit,
                ..parked
            })
            .unwrap();
        assert_eq!(
            (press.down, press.pressed, press.released),
            (0, 0, 0),
            "poll-site bit {bit:#x} stays behind the native gate"
        );
    }

    // And a held poll-site bit keeps its latch across the jump: the native body
    // leaves the value alone rather than reporting a release.
    let mut latched = input::InputMap::new();
    let held = InputFrame {
        buttons_down: buttons::CTRL,
        ..at(640, 360)
    };
    assert_eq!(latched.sample(&held).unwrap().pressed, buttons::CTRL);
    let kept = latched
        .sample(&InputFrame {
            buttons_down: buttons::CTRL,
            ..parked
        })
        .unwrap();
    assert_eq!(
        (kept.down, kept.pressed, kept.released),
        (buttons::CTRL, 0, 0),
        "the jump keeps the measured latch"
    );
    assert_eq!(
        latched.sample(&at(640, 360)).unwrap().released,
        buttons::CTRL,
        "the release appears once the pointer is back inside"
    );
}

#[test]
fn test_cancel_edge_reads_the_right_button_and_the_port_escape_key() {
    let frame = |down: u64, pressed: u64| InputFrame { buttons_down: down, buttons_pressed: pressed, ..at(640, 360) };

    assert!(input::back_pressed(&frame(0, buttons::MOUSE_RIGHT)));
    assert!(input::back_pressed(&frame(0, buttons::ESCAPE)));
    assert!(!input::back_pressed(&frame(0, 0)));
    assert!(
        !input::back_pressed(&frame(0, buttons::MOUSE_LEFT)),
        "a left press is not the cancel edge"
    );

    // The item box takes the ESC bit alone: its right-press path keeps the
    // measured hover guard (`0x4154db`), so it must not receive the right bit.
    assert!(input::escape_pressed(&frame(0, buttons::ESCAPE)));
    assert!(!input::escape_pressed(&frame(0, buttons::MOUSE_RIGHT)));
}
