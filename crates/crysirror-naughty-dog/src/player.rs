// SPDX-License-Identifier: MPL-2.0
//! The player's locomotion controller over the `anim-player` state machine
//! and blend trees.
//!
//! The PPU controller is not decompiled; its requests are reproduced from
//! the transition table: from rest, input relative to the facing direction
//! requests `idle-run-f`/`-r`/`-l`/`-b` (front within 45°, sides to 135°,
//! else back); a reversal while running requests `run-180`; releasing the
//! stick requests `run-idle` (or `idle` from states that name it); ten
//! seconds at rest requests an ambient idle. Jumps, falls and landings
//! have no incoming transitions and are entered directly: Space enters
//! `run-jump-long` (moving) or `jump-in-place`, both with a 4.5 m/s lift;
//! leaving the ground by more than 0.5 m enters `fall`; touching down
//! from `fall` enters `fall-land-soft`/`-medium`/`-hard` (drops under
//! 1.5 m, under 4 m, beyond) `-run` or `-idle`, and from `jump-long` the
//! `jump-long-land-run` state or the `idle` request. `auto` transitions
//! chain the rest (`run-jump-long` → `jump-long`, `jump-in-place` →
//! `jump-in-place-land` → `idle`).
//!
//! Each frame the current state is presented by an [`Animator`]. Ground
//! speed is the blended clips' root motion (`align`) along the facing
//! direction. Thresholds and rates in this module are not native values
//! (SATD-nd-retail-runtime).
//!
//! Hanging and climbing ([`Mode::Hang`], [`Mode::Climb`]) follow an edge:
//! the hang and climb clips' `apReference` channel locates the edge (the
//! action-pack reference) relative to their `align`, so with `AP =
//! align(0) · apReference(0)` the root stands at `edge · AP⁻¹ · align(t)`
//! (`ledge-grab-idle-hurt`: the edge 1.53 m above and 0.5 m ahead of the
//! root; the chest and knee climb steps agree on the root 0.6 m below and
//! 0.34 m behind the edge where they meet). From the hang, sideways input
//! requests `ledge-shimmy-left`/`-right`, releasing it `ledge-grab`;
//! forward input over a standable top enters `ledge-climb-up` (→ `-2` by
//! `auto`, then the `idle`/`run` request picks `climb-onto-1-75m^…`);
//! the drop input enters `fall`. Falling or jumping with an edge in reach
//! enters `fall-grab-edge`, then `ledge-grab`. Jumping from the hang to
//! another edge plays `ledge-jump-begin` → `-mid` → `-end`; the native
//! controller picks `ledge-jump-up-short`/`-long`/`-right-…` clips by name
//! (their `apReference` places the target edge 2.43 m or 3.90 m above
//! the root), the frontal templates select the three matching clip leaves.
use crate::anim_state::{Machine, StateTable};
use crate::anim_tree::{Graph, Inputs};
use crate::dc::sid;
use anyhow::Result;
use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_4, PI};

/// States the controller drives; their trees' clips are the player rig's.
pub const STATES: &[&str] = &[
    "off-balance-enter","off-balance",
    "perch",
    "idle",
    "idle-run-f",
    "idle-run-fr",
    "idle-run-fl",
    "idle-run-r",
    "idle-run-l",
    "idle-run-b",
    "idle-run-br",
    "idle-run-bl",
    "run",
    "run-idle",
    "run-180",
    "idle-turn-r",
    "idle-turn-l",
    "idle-turn-br",
    "idle-turn-bl",
    "ambient-casual",
    "ambient-stand-a1",
    "ambient-stand-a2",
    "ambient-stand-a3",
    "idle-climb-ledge-grab", "run-climb-ledge-grab", "climb-ledge-grab-mid-jump",
    "idle-climb-ledge-grab-close", "run-climb-ledge-grab-close", "climb-ledge-grab-mid-jump-close",
    "jump-in-place",
    "jump-in-place-land",
    "run-jump-long",
    "jump-long",
    "jump-long-land-run",
    "jump-long-land-idle",
    "fall",
    "fall-land-soft-idle",
    "fall-land-soft-run",
    "fall-land-medium-idle",
    "fall-land-medium-run",
    "fall-land-hard-idle",
    "fall-land-hard-run",
    "ledge-grab",
    "ledge-grab-climb",
    "ledge-shimmy-left",
    "ledge-shimmy-right",
    "climb-out-90-lt",
    "climb-out-90-lt^idle",
    "climb-out-90-rt",
    "climb-out-90-rt^idle",
    "climb-in-90-lt",
    "climb-in-90-lt^idle",
    "climb-in-90-rt",
    "climb-in-90-rt^idle",
    "climb-up-lh",
    "climb-up-lh^idle",
    "climb-up-rh",
    "climb-up-rh^idle",
    "climb-down-lh",
    "climb-down-lh^idle",
    "climb-down-rh",
    "climb-down-rh^idle",
    "ledge-climb-up",
    "ledge-climb-up-2",
    "climb-onto-1-75m^idle",
    "climb-onto-1-75m^run",
    "fall-grab-edge",
    "ledge-jump-begin",
    "ledge-jump-mid",
    "ledge-jump-end",
    "aim-idle",
    "aim-run-forward",
    "aim-run-backward",
    "throw-grenade",
    "air-punch",
    "hero-generic-hit-reaction",
    "hero-generic-hit-reaction-left",
    "hero-generic-hit-reaction-right",
    "hero-multi-death-front",
    "hero-multi-death-back",
    "death-stand-explosion-front",
    "death-stand-explosion-back",
    "fall-death",
    "free-rope-grab",
    "free-rope-idle",
    "free-rope-swing-mid^front",
    "free-rope-swing-mid^back",
    "free-rope-swing-front^mid",
    "free-rope-swing-back^mid",
    "free-rope^jump-long",
    "ledge-overhead-swing-enter",
    "ledge-overhead-swing",
    "ledge-overhead-swing-jump", "ledge-overhead-swing-jump-mid", "ledge-overhead-swing-jump-long", "ledge-overhead-swing-jump^fall", "swing-bars-land",
    "ledge-overhead-forward",
    "ledge-grab^stiff-vine-lt", "ledge-grab^stiff-vine-lt^idle",
    "ledge-grab^stiff-vine-rt", "ledge-grab^stiff-vine-rt^idle",
    "stiff-vine-idle", "stiff-vine-idle^climb", "stiff-vine-climb", "stiff-vine-slide",
    "wall-jump-ant-90",
    "wall-jump-90-long-jump",
    "wall-rope-enter-bottom-grab",
    "wall-rope-enter-bottom-settle",
    "wall-rope-idle^climb-up",
    "jump^wall-rope-idle",
    "wall-rope-idle",
    "wall-rope-climb-up",
    "wall-rope-climb-down",
    "wall-rope-exit-bottom^idle",
    "wall-rope-climb-onto-1-75m^idle",
    "wall-rope-jump",
    "wall-rope-jump-miss",
    "wall-rope-idle^swing",
    "wall-rope-swing",
    "wall-rope-swing^idle",
    "wall-rope-swing-180",
    "wall-rope-jump-ledge-end",
    "climb-edge^wall-rope-rt",
    "climb-edge^wall-rope-rt^idle",
    "climb-edge^wall-rope-lt",
    "climb-edge^wall-rope-lt^idle",
    "climb-wall-rope^edge-rt",
    "climb-wall-rope^edge-rt^idle",
    "climb-wall-rope^edge-lt",
    "climb-wall-rope^edge-lt^idle",
];
const WALL_ROPE: &[&str] = &["wall-rope-enter-bottom-grab", "wall-rope-enter-bottom-settle", "wall-rope-idle^climb-up", "jump^wall-rope-idle", "wall-rope-idle", "wall-rope-climb-up", "wall-rope-climb-down", "wall-rope-idle^swing", "wall-rope-swing", "wall-rope-swing-180", "wall-rope-swing^idle"];
const ROPE: &[&str] = &["free-rope-grab", "free-rope-idle", "free-rope-swing-mid^front", "free-rope-swing-mid^back", "free-rope-swing-front^mid", "free-rope-swing-back^mid"];
/// Airborne states besides the jumps and the fall: rope and bar
/// releases, wall jumps.
/// Swing rate (rad/s) above which a wall rope plays its swing states.
const WALL_ROPE_SWING: f32 = 0.6;
const FLIGHT: &[&str] = &["free-rope^jump-long", "ledge-overhead-swing-jump", "ledge-overhead-swing-jump-mid", "ledge-overhead-swing-jump-long", "ledge-overhead-swing-jump^fall", "wall-jump-90-long-jump", "wall-rope-jump", "wall-rope-jump-miss"];

/// One-shot ground actions that return to `idle` when their clip ends,
/// and the death states, which hold.
const ACTIONS: &[&str] = &["wall-rope-exit-bottom^idle", "wall-rope-climb-onto-1-75m^idle", "throw-grenade", "air-punch", "hero-generic-hit-reaction", "hero-generic-hit-reaction-left", "hero-generic-hit-reaction-right"];
const DEATHS: &[&str] = &["hero-multi-death-front", "hero-multi-death-back", "death-stand-explosion-front", "death-stand-explosion-back", "fall-death"];
const AIM: &[&str] = &["aim-idle", "aim-run-forward", "aim-run-backward"];

const HANG: &[&str] = &["ledge-grab-climb", "wall-rope-jump-ledge-end", "ledge-grab", "ledge-shimmy-left", "ledge-shimmy-right", "fall-grab-edge", "ledge-overhead-swing-enter", "ledge-overhead-swing", "swing-bars-land"];
const LEAP: &[&str] = &["ledge-jump-begin", "ledge-jump-mid", "ledge-jump-end", "climb-up-lh", "climb-up-rh", "climb-down-lh", "climb-down-rh", "ledge-overhead-forward"];
const CLIMB: &[&str] = &["ledge-climb-up", "ledge-climb-up-2", "climb-onto-1-75m^idle", "climb-onto-1-75m^run"];

/// How the adapter places the player for the current state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Ground,
    /// On an edge: the root follows the grab point.
    Hang,
    /// Climbing onto an edge's top: the root follows the clip from the
    /// edge where the climb began.
    Climb,
    /// Jumping from one edge to another (`ledge-jump-begin` → `-mid` →
    /// `-end`, `auto`): the adapter moves the root between the grips.
    Leap,
    /// Swimming at a water surface (`swim-…`).
    Swim,
    /// In cover at a cover point (`edge-cover-…` low, `corner-cover-…`
    /// high): the root stays at the cover.
    Cover,
    /// On a free rope (`free-rope-…`): the adapter swings the root about
    /// the rope's anchor.
    Rope,
    /// On a wall rope (`wall-rope-…`): the adapter holds the root on the
    /// rope at the climbed height.
    WallRope,
    /// Two native clips bridge the held edge and the wall rope.
    RopeTransfer,
    Pipe,
}

/// Requests in anim-player's ledge-grab and wall-rope-idle transition group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RopeTransfer {
    ToRope { right: bool },
    ToEdge { right: bool },
}

impl RopeTransfer {
    fn request(self) -> u32 {
        match self {
            Self::ToRope { right: true } => 0xce34_0538,
            Self::ToRope { right: false } => 0xb1fb_62df,
            Self::ToEdge { right: true } => 0x08fd_b8ec,
            Self::ToEdge { right: false } => 0x7732_df0b,
        }
    }
}

const AMBIENT: &[&str] = &["ambient-casual", "ambient-stand-a1", "ambient-stand-a2", "ambient-stand-a3"];
/// Base player action queried by SS, distinct from the animation substate.
/// PPU 0x675664 / message 0x27807427 / 0x708ef0 compare the class of
/// the active action, even for a stationary Move (0x51e430). Do not
/// classify every supported pose as ordinary movement: e.g. a directed
/// movie, death, perch or a landing can also have its feet on the ground.
pub(crate) fn ground_action_class(state: &str) -> Option<&'static str> {
    if AIM.contains(&state) { Some("GunMove") }
    else if AMBIENT.contains(&state) { Some("IdleAmbient") }
    else if matches!(state, "idle" | "run" | "run-idle" | "run-180")
        || state.starts_with("idle-run-") || state.starts_with("idle-turn-") { Some("Move") }
    else { None }
}

const AMBIENT_AFTER: f32 = 10.;
const JUMP_LIFT: f32 = 4.5;
const FALL_AFTER: f32 = 0.5;
const TURN_RATE: f32 = 6.;
const LEAN_RATE: f32 = 8.;

#[derive(Clone, Copy)]
pub(crate) enum PhaseNative { Start, Range, MaxFrames, FromSpeed }
pub(crate) fn phase_native(name: u32) -> Option<PhaseNative> {
    const TABLE: [(u32, PhaseNative); 4] = [
        (sid("calc-start-phase"), PhaseNative::Start),
        (sid("calc-start-phase-range"), PhaseNative::Range),
        (sid("calc-start-phase-max-frames"), PhaseNative::MaxFrames),
        (sid("calc-new-phase-from-speed"), PhaseNative::FromSpeed),
    ];
    TABLE.iter().find(|(id, _)| *id == name).map(|(_, op)| *op)
}

impl PhaseNative {
    pub(crate) fn evaluate<'a>(self, args: &[u32], clip: impl Fn(u32) -> Option<&'a ClipInfo>, feet: impl FnOnce() -> Option<[Vec3; 2]>) -> Result<f32> {
        let f = f32::from_bits;
        match (self, args) {
            (Self::FromSpeed, [phase, speed, id, dt, rest @ ..]) if rest.len() <= 1 =>
                Ok(clip(*id).map_or(f(*phase), |c| c.phase_from_speed(f(*phase), f(*speed), f(*dt), rest.first().map_or(0., |m| f(*m))))),
            (op, [id, rest @ ..]) => {
                let (start, end, max) = match (op, rest) {
                    (Self::Start, []) => (0., 1., -1),
                    (Self::Range, [a, b]) => (f(*a), f(*b), -1),
                    (Self::MaxFrames, [n]) => (0., 1., *n as i32),
                    _ => anyhow::bail!("invalid locomotion phase arguments"),
                };
                Ok(clip(*id).and_then(|c| feet().map(|v| c.start_phase(v, start, end, max))).unwrap_or(0.))
            }
            _ => anyhow::bail!("missing locomotion phase arguments"),
        }
    }
}

/// What the controller knows of a decoded clip.
#[derive(Clone, Debug, Default)]
pub struct ClipInfo {
    pub name: String,
    pub duration: f32,
    /// `align` root speed, metres per second.
    pub speed: f32,
    pub additive: bool,
    pub partial: bool,
    pub fps: f32,
    pub phase_per_frame: f32,
    pub ankles: std::sync::Arc<[[Vec3; 2]]>,
    pub phase_frames: usize,
    /// `align` per frame (clip space).
    pub align: Vec<(Vec3, Quat)>,
    /// The action-pack reference in clip space, `align(0) ·
    /// apReference(0)`, when the clip has one.
    pub ap: Option<(Vec3, Quat)>,
}

impl ClipInfo {
    /// sub_4F4DD0 first projects the pair of ankle distances onto each
    /// interval, then ranks the two interpolated 3D positions.
    pub(crate) fn start_phase(&self, live: [Vec3; 2], start: f32, end: f32, max_frames: i32) -> f32 {
        let n = self.ankles.len();
        if n < 2 || !(0.0..=1.0).contains(&start) || !(start..=1.0).contains(&end) { return 0.; }
        let cap = if max_frames < 0 { self.phase_frames } else { (max_frames as f32 * self.fps / 30.) as usize };
        let first = (start * n as f32) as usize;
        let stop = n.min(cap).min((end * n as f32) as usize + 1);
        let mut best = 10000.;
        let mut phase = start;
        for i in first..stop {
            let prev = self.ankles[if i > 0 { i - 1 } else { n - 1 }];
            let now = self.ankles[i];
            let distances = |pair: [Vec3; 2]| glam::Vec2::new(pair[0].distance(live[0]), pair[1].distance(live[1]));
            let a = distances(prev);
            let delta = distances(now) - a;
            let alpha = if delta.length_squared() > 0. { (-a.dot(delta) / delta.length_squared()).clamp(0., 1.) } else { 0. };
            let cost = prev[0].lerp(now[0], alpha).distance_squared(live[0]) + prev[1].lerp(now[1], alpha).distance_squared(live[1]);
            if cost < best {
                best = cost;
                let before = if i > 0 { i - 1 } else { n - 2 };
                phase = (before as f32 + alpha) / (n - 1) as f32;
            }
        }
        phase.clamp(start, end) % 1.
    }

    /// sub_2ECAB0 advances along the 3D align polyline, with a clip-time
    /// ceiling and an optional minimum number of keyframes per second.
    /// The returned phase can cross 1 so callers can observe the loop.
    pub(crate) fn phase_from_speed(&self, start: f32, speed: f32, dt: f32, minimum: f32) -> f32 {
        let mut remaining = speed * dt;
        let frames = self.align.len().saturating_sub(1);
        if frames == 0 || !(0.0..=1.0).contains(&start) || !remaining.is_finite() || remaining <= 1e-4 {
            return start;
        }
        let floor = start + minimum * dt * self.phase_per_frame;
        let ceiling = start + self.fps * dt * self.phase_per_frame;
        let mut phase = start;
        let mut loops = 0.;
        loop {
            let before = remaining;
            let sample = phase * frames as f32;
            let index = (sample as usize).min(frames);
            let mut candidate = 1.;
            for i in index..frames {
                let begin = if i == index { sample.fract() } else { 0. };
                let length = self.align[i].0.distance(self.align[i + 1].0);
                let available = (1. - begin) * length;
                if length > 0. && remaining <= available {
                    candidate = (i as f32 + begin + remaining / length) / frames as f32;
                    remaining = 0.;
                    break;
                }
                remaining -= available;
            }
            phase = candidate.min(ceiling).max(floor - loops);
            if phase >= 1. {
                loops += 1.;
                phase -= 1.;
            }
            if remaining <= 1e-4 || before - remaining < 1e-5 {
                return loops + phase;
            }
        }
    }

    /// `align` at `time` seconds (clamped, interpolated).
    pub fn align_at(&self, time: f32) -> (Vec3, Quat) {
        let Some(&first) = self.align.first() else { return (Vec3::ZERO, Quat::IDENTITY) };
        let x = (time * self.fps.max(1.)).clamp(0., (self.align.len() - 1) as f32);
        let (i, f) = (x.floor() as usize, x.fract());
        let (a, b) = (self.align.get(i).copied().unwrap_or(first), self.align.get(i + 1).copied().unwrap_or(self.align[self.align.len() - 1]));
        (a.0.lerp(b.0, f), a.1.slerp(b.1, f))
    }
}

/// Root relative to the authored bar. Both contributions are needed: in
/// the source motions align(i) * apReference(i) gives a static grip frame.
pub(crate) fn bar_relative_root(c: &ClipInfo, time: f32) -> Option<Vec3> {
    let (origin,turn)=c.ap?;
    Some(turn.inverse()*(c.align_at(time).0-origin))
}

/// Find the forward sweep of the periodic swing that meets the launch pose.
/// Starting the release anywhere in the loop can move the root metres in
/// a single tick. The two motions have different clip-space origins.
pub(crate) fn bar_release_phase(c: &ClipInfo, jump: &ClipInfo) -> Option<f32> {
    if c.fps<=0. || jump.fps<=0. {return None;}
    let start=bar_relative_root(jump,0.)?;
    let forward=bar_relative_root(jump,1./jump.fps)?-start;
    (0..c.align.len().checked_sub(1)?).filter_map(|i| {
        let a=bar_relative_root(c,i as f32/c.fps)?;
        let v=bar_relative_root(c,(i+1) as f32/c.fps)?-a;
        if v.dot(forward)<=0. {return None;}
        let t=((start-a).dot(v)/v.length_squared().max(1e-8)).clamp(0.,1.);
        Some(((a+t*v-start).length_squared(),(i as f32+t)/c.fps))
    }).min_by(|a,b| a.0.total_cmp(&b.0)).map(|(_,time)|time)
}

/// The root of the heaviest clip now: its name, `align` and reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Root {
    pub clip: String,
    pub align: (Vec3, Quat),
    /// `align` one frame earlier.
    pub before: (Vec3, Quat),
    pub ap: Option<(Vec3, Quat)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub clip: String,
    pub time: f32,
    pub weight: f32,
    pub additive: bool,
    pub partial: bool,
}

/// Frontal jump samples from sub_52B1FC. Coordinates are metres in the
/// departure edge frame. Positive local X uses the mirrored lateral clip.
const LEDGE_JUMPS: &[(&str, f32, f32)] = &[
    ("ledge-jump-up-long", 0., 2.5),
    ("ledge-jump-up-short", 0., 1.),
    ("ledge-jump-up-right-short", 0.707, 0.707),
    ("ledge-jump-up-right-long", 1.785, 1.667),
    ("ledge-jump-right-long", 2.5, 0.),
    ("ledge-jump-right-short", 1., 0.),
    ("ledge-jump-down-right-grab", 1.783, -1.665),
    ("ledge-jump-down-right-grab-short", 0.707, -0.707),
    ("ledge-jump-down-grab", 0., -2.5),
    ("ledge-jump-down-grab-short--tmp", 0., -1.),
];
const JUMP_PARTS: [&str; 3] = ["", "--mid", "--end"];
const JUMP_LEAVES: [u32; 3] = [sid("ledge-jump-up-long"), sid("ledge-jump-up-long--mid"), sid("ledge-jump-up-long--end")];

pub(crate) fn ledge_jump_clips(wanted: &mut std::collections::HashSet<u32>, mirrored: &mut std::collections::HashSet<u32>) {
    for &(name, x, _) in LEDGE_JUMPS {
        for part in JUMP_PARTS {
            let id = sid(&format!("{name}{part}"));
            wanted.insert(id);
            if x > 0. { mirrored.insert(id); }
        }
    }
}

fn ledge_jump_parts(offset: Vec3, clips: &HashMap<u32, ClipInfo>) -> Option<[u32; 3]> {
    LEDGE_JUMPS.iter().filter_map(|&(name, x, y)| {
        let mirror = if x > 0. && offset.x > 0. { crate::anim::MIRROR_SUFFIX } else { "" };
        let ids = JUMP_PARTS.map(|part| sid(&format!("{name}{part}{mirror}")));
        let score = (offset.x.abs() - x).powi(2) + (offset.y - y).powi(2);
        ids.iter().all(|id| clips.contains_key(id)).then_some((score, ids))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, ids)| ids)
}

/// One frame of input.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub off_balance:Option<Vec3>,
    /// Authored stationary perch (0x663e38), distinct from crouched cover.
    pub perch_heading:Option<f32>,
    /// A native ground-targeted ledge launch. It is not the air catch.
    pub ground_ledge:Option<(&'static str,f32)>,
    pub ground_ledge_finished:bool,
    pub ground_ledge_valid:bool,
    /// Desired world heading (radians, as `yaw`) while the stick is held.
    pub heading: Option<f32>,
    pub jump: bool,
    pub grounded: bool,
    /// Metres dropped since leaving the ground.
    pub dropped: f32,
    /// Airborne with an edge in reach of the hands.
    pub grab: bool,
    /// While hanging: sideways input (+1 right), forward input over a
    /// standable top, the drop input, and a jump to another edge.
    pub lateral: f32,
    pub climb: bool,
    pub drop: bool,
    pub leap: bool,
    pub ledge_jump_offset: Option<Vec3>,
    pub pipe_request: Option<u32>,
    /// Ground rise per metre ahead.
    pub slope: f32,
    pub movement: u32,
    pub ground_speed: f32,
    pub weapon: u32,
    pub seconds: f32,
    /// Take cover of this kind (0 high-left, 1 high-right, 2 low-left, 3
    /// low-right), or leave cover.
    pub cover: Option<u8>,
    pub uncover: bool,
    /// While hanging: step to the hand hold above (+1) or below (−1)
    /// (wall and ladder climbing, `climb-up-lh/rh`, `climb-down-lh/rh`).
    pub step: i8,
    /// Native inner/outer corner transition request when both rail endpoints meet.
    pub corner: Option<u32>,
    /// Deep water at the player's position, and the sprint input.
    pub swim: bool,
    pub movement_fast: bool,
    /// Aiming (the camera's yaw to face), throwing a grenade, a melee
    /// strike, a hit taken (side: −1 left, 0 front, 1 right) and death
    /// (the death state to play).
    pub aim: Option<f32>,
    pub throw: bool,
    pub melee: bool,
    pub hurt: Option<i8>,
    pub death: Option<&'static str>,
    /// A free rope within reach of the hands while airborne; on a rope,
    /// the swing's angular velocity (rad/s, + forward) and the release.
    pub rope_grab: bool,
    pub rope_swing: f32,
    /// The held edge is a free-standing bar (no wall under it).
    pub bar: bool,
    /// A wall right ahead during a long jump.
    pub wall_ahead: bool,
    /// A wall rope in reach: grab it from the air (`jump^wall-rope-idle`)
    /// or from the ground at its foot (`wall-rope-enter-bottom-grab`); on
    /// it, the climb input (+1 up, −1 down) and whether the top or the
    /// bottom is reached.
    pub wall_rope_grab: Option<bool>,
    pub wall_rope_climb: i8,
    pub wall_rope_top: bool,
    pub wall_rope_bottom: bool,
    /// The sideways swing rate on a wall rope (rad/s, + toward the
    /// player's right).
    pub wall_rope_swing: f32,
    pub wall_rope_turn: bool,
    pub wall_rope_target: bool,
    pub wall_rope_linear_speed: f32,
    pub wall_rope_left: bool,
    pub rope_transfer: Option<RopeTransfer>,
    /// Land hard whatever the drop (`player-force-hard-land`).
    pub hard_land: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Step {
    pub layers: Vec<Layer>,
    /// Ground speed along `yaw`.
    pub speed: f32,
    /// Upward velocity to apply (a jump take-off).
    pub lift: Option<f32>,
    pub state: Option<String>,
    pub mode: Mode,
    pub root: Option<Root>,
}

/// Presents an `anim-actor` state machine: the current state's tree
/// evaluated each frame, its clips phase-locked to the heaviest one (whose
/// length times the state for `auto`), and the previous state's clips
/// faded out over the transition's fade time. Shared by the player and
/// the NPCs; `map` turns tree leaves into clips (an NPC's anim set).
pub struct Animator {
    pub machine: Machine,
    current: Vec<Layer>,
    previous: Vec<Layer>,
    fade_time: f32,
    duration: f32,
    /// The heaviest non-additive clip and its time.
    main: Option<(u32, f32)>,
}

impl Animator {
    pub fn new(machine: Machine) -> Self {
        Self { machine, current: Vec::new(), previous: Vec::new(), fade_time: 0., duration: 0., main: None }
    }

    /// The root of the heaviest clip at its current time, and one
    /// `seconds` step earlier (not before the clip's start).
    pub fn root(&self, clips: &HashMap<u32, ClipInfo>, seconds: f32) -> Option<Root> {
        let (clip, time) = self.main?;
        let info = clips.get(&clip)?;
        Some(Root { clip: info.name.clone(), align: info.align_at(time), before: info.align_at((time - seconds).max(0.)), ap: info.ap })
    }

    /// Advance by `seconds` (taking `auto` transitions) and present.
    /// `before` is the state at the start of the frame, before any request.
    /// Returns the layers and the blended root speed.
    #[allow(clippy::too_many_arguments)]
    pub fn present(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, map: &dyn Fn(u32) -> u32, mut inputs: Inputs, before: u32, seconds: f32) -> Result<(Vec<Layer>, f32)> {
        let duration = self.duration;
        let mut advance = seconds;
        if duration > 0. && self.machine.state == before && let Some(state) = table.get(before).filter(|s| s.update_phase != 0) {
            graph.set_inputs(&inputs)?;
            let phase = (self.machine.time / duration).clamp(0., 1.);
            let next = graph.state_phase(state, false, clips, phase, duration.recip(), seconds)?;
            advance = (next - phase).max(0.) * duration;
        }
        self.machine.advance(table, advance, duration);
        if self.machine.state != before {
            self.previous = std::mem::take(&mut self.current).into_iter().filter(|l| l.weight > 1e-3).collect();
            self.fade_time = 0.;
        }
        inputs.phase = if duration > 0. { (self.machine.time / duration).min(1.) } else { 0. };
        let tree = table.get(self.machine.state).map_or(0, |s| s.tree);
        let leaves = graph.evaluate_layered(tree, &inputs, &|c| clips.get(&map(c)).is_some_and(|i| i.additive), &|c| clips.get(&map(c)).is_some_and(|i| i.partial))?;
        // Mirrored states play the mirrored clips where they were built.
        let mirrored = table.get(self.machine.state).is_some_and(|s| graph.mirrored(s.mirror));
        let mirror = |c: u32| clips.get(&c).map(|i| sid(&format!("{}{}", i.name, crate::anim::MIRROR_SUFFIX))).filter(|m| clips.contains_key(m)).unwrap_or(c);
        let map = |c: u32| if mirrored { mirror(map(c)) } else { map(c) };
        let present: Vec<_> = leaves.into_iter().filter_map(|l| clips.get(&map(l.clip)).map(|i| (l, i))).collect();
        let base: f32 = present.iter().filter(|(l, _)| !l.additive && !l.partial).map(|(l, _)| l.weight).sum();
        // A static pose still contributes to the skin, but has no clock.
        // In the injured jump tree it has the same weight as the moving
        // jump and is listed last. Choosing it freezes the auto transition.
        let base_leaves = present.iter().filter(|(l, _)| !l.additive && !l.partial);
        let base_motion = base_leaves.clone().filter(|(_, i)| i.duration > 0.)
            .max_by(|a, b| a.0.weight.total_cmp(&b.0.weight));
        // Raw AP/align is independent of delta-vs-absolute skeletal channels.
        // On a pipe, idle-base-noarms breathes for 3.2 s underneath the 0.5 s
        // pipe transition; its empty AP and motionless align do not govern the
        // transition. A true moving base (walking with a spine delta) still does.
        let action = present.iter().filter(|(l, i)| l.additive && i.duration > 0. && i.ap.is_some())
            .max_by(|a, b| a.0.weight.total_cmp(&b.0.weight));
        let heaviest = base_motion.filter(|(_, i)| i.ap.is_some() || i.speed > 1e-4)
            .or(action).or(base_motion)
            .or_else(|| base_leaves.max_by(|a, b| a.0.weight.total_cmp(&b.0.weight)));
        let main = heaviest.map(|(_, i)| i.duration).unwrap_or(0.);
        if main > 0. && self.machine.state != before && let Some(state) = table.get(self.machine.state).filter(|s| s.entry_phase != 0) {
            self.machine.time = main * graph.state_phase(state, true, clips, 0., main.recip(), seconds)?;
        }
        self.duration = main;
        let phase = if main > 0. { self.machine.time / main } else { 0. };
        self.main = heaviest.map(|(l, i)| (map(l.clip), l.phase.unwrap_or(phase) * i.duration));
        self.current = present
            .iter()
            .map(|(l, i)| Layer { clip: i.name.clone(), time: l.phase.unwrap_or(phase) * i.duration, weight: if l.additive || l.partial || base <= 1e-4 { l.weight } else { l.weight / base }, additive: l.additive, partial:l.partial })
            .collect();
        self.fade_time += seconds;
        let fade = self.machine.fade.max(0.05);
        let t = (self.fade_time / fade).min(1.);
        for l in &mut self.previous {
            l.time += seconds;
        }
        if t >= 1. {
            self.previous.clear();
        }
        let mut layers: Vec<Layer> = self.previous.iter().map(|l| Layer { weight: l.weight * (1. - t), ..l.clone() }).collect();
        layers.extend(self.current.iter().map(|l| Layer { weight: if self.previous.is_empty() { l.weight } else { l.weight * t }, ..l.clone() }));
        layers.retain(|l| l.weight > 1e-4);
        let by_name = |n: &str| clips.values().find(|i| i.name == n);
        let speed = layers.iter().filter(|l| !l.additive && !l.partial).map(|l| l.weight * by_name(&l.clip).map_or(0., |i| i.speed)).sum::<f32>();
        Ok((layers, speed))
    }
}

pub struct Controller {
    pub anim: Animator,
    pub yaw: f32,
    rest_time: f32,
    yaw_rate: f32,
    ambient: usize,
    /// The hand that led the last climbing step.
    hand: bool,
    jump_parts: Option<[u32; 3]>,
    balance_motion:[f32;2],
    pending_bar_release: bool,
}

pub(crate) fn ground_ledge_state(s:&str)->bool {
    matches!(s,"idle-climb-ledge-grab"|"run-climb-ledge-grab"|"climb-ledge-grab-mid-jump"|
               "idle-climb-ledge-grab-close"|"run-climb-ledge-grab-close"|"climb-ledge-grab-mid-jump-close")
}

fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(2. * PI) - PI
}

impl Controller {
    pub fn new(table: &StateTable, yaw: f32) -> Self {
        Self { anim: Animator::new(Machine::new(table)), yaw, rest_time: 0., yaw_rate: 0., ambient: 0, hand: false, jump_parts: None,pending_bar_release:false,balance_motion:[0.;2] }
    }

    /// The pipe plane is anchored to the active idle animation's action-pack
    /// reference. The injured and ordinary poses place the wrists at different heights.
    pub fn pipe_reference(graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, frame: &Frame) -> Result<Option<Vec3>> {
        let Some(state) = table.get(sid("stiff-vine-idle")) else { return Ok(None) };
        let input = Inputs { instance: vec![(48, frame.movement), (52, frame.weapon)], ..Default::default() };
        let leaves = graph.evaluate_layered(state.tree, &input, &|id| clips.get(&id).is_some_and(|c| c.additive), &|id|clips.get(&id).is_some_and(|c|c.partial))?;
        // Additive only describes joint pose math. The separate raw AP channel
        // on (hurt-)wall-pipe-idle is the hand locator; the absolute sibling
        // idle-base-noarms has no AP at all.
        Ok(leaves.into_iter().filter(|l| l.weight > 0.)
            .filter_map(|l| Some((l.weight, clips.get(&l.clip)?.ap?.0)))
            .max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, at)| at))
    }

    /// 0x6cfc70 ends the targeted ascent on ledge-grab-climb, not the
    /// final looping hang. Its original first AP offset varies with the
    /// injured movement set, so use the same graph selection as rendering.
    pub fn ground_ledge_catch_root(graph:&mut Graph,table:&StateTable,clips:&HashMap<u32,ClipInfo>,frame:&Frame)->Result<Option<Vec3>> {
        let Some(state)=table.get(sid("ledge-grab-climb")) else{return Ok(None);};
        let inputs=Inputs{instance:vec![(48,frame.movement),(52,frame.weapon)],..Default::default()};
        let leaf=graph.evaluate_layered(state.tree,&inputs,&|id|clips.get(&id).is_some_and(|c|c.additive), &|id|clips.get(&id).is_some_and(|c|c.partial))?.into_iter()
            .filter(|l|!l.additive && !l.partial && l.weight>0.).max_by(|a,b|a.weight.total_cmp(&b.weight));
        Ok(leaf.and_then(|l|bar_relative_root(clips.get(&l.clip)?,0.)))
    }
    pub fn name(&self, table: &StateTable) -> String {
        table.get(self.anim.machine.state).map(|s| s.name.clone()).unwrap_or_default()
    }

    /// Take transition `request`, else enter `fallback` directly.
    fn go(&mut self, table: &StateTable, request: &str, fallback: Option<&str>, fade: f32) {
        if !self.anim.machine.request(table, sid(request)) {
            if let Some(target) = fallback.filter(|t| table.get(sid(t)).is_some()) {
                self.anim.machine.force(sid(target), fade);
            }
        }
    }

    /// The placement mode of the current state.
    pub fn mode(&self, table: &StateTable) -> Mode {
        let state = self.name(table);
        if HANG.contains(&state.as_str()) {
            Mode::Hang
        } else if CLIMB.contains(&state.as_str()) {
            Mode::Climb
        } else if LEAP.contains(&state.as_str()) || state.starts_with("climb-in-90-") || state.starts_with("climb-out-90-") || (state.starts_with("climb-up-") || state.starts_with("climb-down-")) && state.ends_with("^idle") {
            Mode::Leap
        } else if state.starts_with("ledge-grab^stiff-vine-") || state.starts_with("stiff-vine-") {
            Mode::Pipe
        } else if ROPE.contains(&state.as_str()) {
            Mode::Rope
        } else if state.starts_with("climb-edge^wall-rope-") || state.starts_with("climb-wall-rope^edge-") {
            Mode::RopeTransfer
        } else if WALL_ROPE.contains(&state.as_str()) {
            Mode::WallRope
        } else if state.starts_with("swim-") {
            Mode::Swim
        } else if state.starts_with("edge-cover-") || state.starts_with("corner-cover-") {
            Mode::Cover
        } else {
            Mode::Ground
        }
    }

    /// Enter the hang on an edge (a hanging start, a grab).
    pub fn hang(&mut self, fade: f32) {
        self.anim.machine.force(sid("ledge-grab"), fade);
    }

    pub fn step(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, f: &Frame) -> Result<Step> {
        let before = self.anim.machine.state;
        let overhead=before==sid("ledge-overhead-swing") || before==sid("ledge-overhead-swing-enter");
        if !overhead {self.pending_bar_release=false;}
        else if f.jump {self.pending_bar_release=true;}
        let state = self.name(table);
        let finished = self.anim.duration > 0. && self.anim.machine.time >= self.anim.duration;
        let mode = self.mode(table);
        if ground_ledge_state(&state) && f.death.is_none() {
            if !f.ground_ledge_valid {self.anim.machine.force(sid("fall"),0.1);}
            else if f.ground_ledge_finished {self.anim.machine.force(sid("ledge-grab-climb"),0.1);}
            return self.finish(graph,table,clips,f,before,None,0.);
        }
        let balancing=matches!(state.as_str(),"off-balance-enter"|"off-balance");
        if let Some(dir)=f.off_balance.filter(|_|f.death.is_none()&&(balancing || mode==Mode::Ground)) {
            if !balancing {
                // sub_65c6dc requests state 0xfeaa73d1, fade 0.3; its own
                // DC auto edge enters the looping state 0xdb1142dc.
                self.anim.machine.force(sid("off-balance-enter"),0.3);
                self.balance_motion=[0.;2];
            }
            if dir.x*dir.x+dir.z*dir.z>1e-8 {self.yaw=dir.x.atan2(dir.z);}
            return self.finish(graph,table,clips,f,before,None,0.);
        } else if balancing {
            self.anim.machine.force(sid(if f.grounded{"idle"}else{"fall"}),0.3);
        }
        if matches!(mode, Mode::Hang | Mode::WallRope) && !f.jump && !f.drop {
            if let Some(transfer) = f.rope_transfer {
                if self.anim.machine.request(table, transfer.request()) {
                    return self.finish(graph, table, clips, f, before, None, 0.);
                }
            }
        }
        if matches!(mode, Mode::Pipe | Mode::Hang) && let Some(request) = f.pipe_request && self.anim.machine.request(table, request) {
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        match mode {
            Mode::Pipe => {
                if f.drop { self.anim.machine.force(sid("fall"), 0.1); }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::RopeTransfer => return self.finish(graph, table, clips, f, before, None, 0.),
            Mode::WallRope => {
                let busy = matches!(state.as_str(), "wall-rope-enter-bottom-grab" | "wall-rope-enter-bottom-settle" | "wall-rope-idle^climb-up" | "jump^wall-rope-idle" | "wall-rope-climb-up" | "wall-rope-climb-down" | "wall-rope-idle^swing" | "wall-rope-swing^idle") && !finished;
                let swinging = f.wall_rope_swing.abs() > WALL_ROPE_SWING;
                if f.jump && (state != "wall-rope-swing-180" || f.wall_rope_target) {
                    // Away from the wall, or sideways with a swing.
                    self.yaw = if swinging { wrap(self.yaw - f.wall_rope_swing.signum() * PI / 2.) } else { wrap(self.yaw + PI) };
                    if f.wall_rope_target {
                        self.anim.machine.force(sid("wall-rope-jump"), 0.5);
                    } else {
                        self.anim.machine.force(sid("wall-rope-jump-miss"), 0.2);
                    }
                    return self.finish(graph, table, clips, f, before, Some(JUMP_LIFT), 0.);
                }
                if !f.drop && (state == "wall-rope-swing-180" || (f.wall_rope_turn && self.anim.machine.request(table, 0x668c_107f))) {
                    return self.finish(graph, table, clips, f, before, None, 0.);
                }
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if !busy {
                    let on_swing = state.starts_with("wall-rope-swing") || state == "wall-rope-idle^swing";
                    let target = match f.wall_rope_climb {
                        _ if swinging && on_swing => "wall-rope-swing",
                        _ if swinging => "wall-rope-idle^swing",
                        _ if on_swing && state != "wall-rope-swing^idle" => "wall-rope-swing^idle",
                        c if c > 0 && f.wall_rope_top => "wall-rope-climb-onto-1-75m^idle",
                        c if c > 0 => "wall-rope-climb-up",
                        c if c < 0 && f.wall_rope_bottom => "wall-rope-exit-bottom^idle",
                        c if c < 0 => "wall-rope-climb-down",
                        _ => "wall-rope-idle",
                    };
                    if state != target || finished {
                        let request = match target {
                            "wall-rope-idle^swing" => Some(0x73bc_e895),
                            "wall-rope-swing^idle" | "wall-rope-idle" => Some(sid("idle")),
                            "wall-rope-climb-up" => Some(sid("climb-up")),
                            "wall-rope-climb-down" => Some(sid("climb-down")),
                            _ => None,
                        };
                        if !request.is_some_and(|r| self.anim.machine.request(table, r)) {
                            self.anim.machine.force(sid(target), 0.15);
                        }
                    }
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Rope => {
                if f.jump || f.drop {
                    self.anim.machine.force(sid("free-rope^jump-long"), 0.1);
                    let lift = (f.jump).then_some(JUMP_LIFT);
                    return self.finish(graph, table, clips, f, before, lift, 0.);
                }
                let target = if state == "free-rope-grab" && !finished {
                    "free-rope-grab"
                } else if f.rope_swing > 0.8 {
                    "free-rope-swing-mid^front"
                } else if f.rope_swing < -0.8 {
                    "free-rope-swing-mid^back"
                } else {
                    "free-rope-idle"
                };
                if state != target && (state == "free-rope-grab" || !state.starts_with("free-rope-swing") || finished || target == "free-rope-idle") {
                    self.go(table, target, Some(target), 0.25);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang if f.bar && state == "ledge-grab" => {
                self.anim.machine.force(sid("ledge-overhead-swing-enter"), 0.15);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang if state.starts_with("ledge-overhead-swing") => {
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if self.pending_bar_release && state == "ledge-overhead-swing" {
                    let release=clips.get(&sid("swing-bars-swing")).zip(clips.get(&sid("swing-bars-jump")))
                        .and_then(|(hold,jump)|bar_release_phase(hold,jump));
                    if let Some(t)=release {
                        let now=self.anim.machine.time;
                        if !(now<=t && now+f.seconds>=t || (now-t).abs()<=f.seconds*0.5) {
                            return self.finish(graph,table,clips,f,before,None,0.);
                        }
                    }
                    self.pending_bar_release=false;
                    // Retail anim-player request, followed by the authored jump^fall
                    // motion. A free release is not the short next-bar handover.
                    self.anim.machine.request(table, 0x7a92466e);
                } else if !f.bar && f.lateral.abs()>0.5 {
                    self.anim.machine.request(table, if state=="ledge-overhead-swing-enter" {
                        if f.lateral>0. {0x87098f83} else {0x64e03790}
                    } else {0x41c84248});
                } else if f.leap && state == "ledge-overhead-swing" {
                    // Hand over hand to the next bar ahead.
                    self.anim.machine.force(sid("ledge-overhead-forward"), 0.1);
                } else if state == "ledge-overhead-swing-enter" && finished {
                    self.anim.machine.force(sid("ledge-overhead-swing"), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Hang => {
                if f.drop {
                    self.anim.machine.force(sid("fall"), 0.2);
                } else if state == "swing-bars-land" {
                    if f.lateral.abs()>0.5 { self.anim.machine.request(table, if f.lateral>0. {0x87098f83} else {0x64e03790}); }
                } else if state == "wall-rope-jump-ledge-end" || state == "ledge-grab-climb" {
                    // The catch clip returns to ledge-grab with an authored 0.8 s fade.
                } else if state == "fall-grab-edge" {
                    if finished {
                        self.anim.machine.force(sid("ledge-grab"), 0.15);
                    }
                } else if let Some(request) = f.corner {
                    self.anim.machine.request(table, request);
                } else if f.step != 0 {
                    self.hand = !self.hand;
                    let target = format!("climb-{}-{}", if f.step > 0 { "up" } else { "down" }, if self.hand { "lh" } else { "rh" });
                    self.anim.machine.force(sid(&target), 0.1);
                } else if f.leap {
                    self.jump_parts = f.ledge_jump_offset.and_then(|d| ledge_jump_parts(d, clips));
                    self.anim.machine.force(sid("ledge-jump-begin"), 0.1);
                } else if f.climb {
                    self.anim.machine.force(sid("ledge-climb-up"), 0.15);
                } else if f.lateral > 0.5 {
                    self.go(table, "ledge-shimmy-right", None, 0.15);
                } else if f.lateral < -0.5 {
                    self.go(table, "ledge-shimmy-left", None, 0.15);
                } else if state != "ledge-grab" {
                    self.go(table, "ledge-grab", Some("ledge-grab"), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Leap => {
                if state == "ledge-jump-end" && finished {
                    self.anim.machine.force(sid("ledge-grab"), 0.15);
                } else if state == "ledge-overhead-forward" && finished {
                    self.anim.machine.force(sid("ledge-overhead-swing"), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Climb => {
                // The last climb step takes the `idle`/`run` request.
                if state == "ledge-climb-up-2" && finished {
                    let target = if f.heading.is_some() { "run" } else { "idle" };
                    self.go(table, target, Some(&format!("climb-onto-1-75m^{target}")), 0.1);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Swim => {
                if !f.swim {
                    self.go(table, "idle", Some("idle"), 0.3);
                } else {
                    let target = match f.heading {
                        None => "swim-idle",
                        Some(_) if f.movement_fast => "swim-surface-crawl",
                        Some(_) => "swim-surface-breast",
                    };
                    if state != target {
                        self.anim.machine.force(sid(target), 0.3);
                    }
                }
                if let Some(h) = f.heading {
                    let d = wrap(h - self.yaw);
                    self.yaw = wrap(self.yaw + d.clamp(-TURN_RATE * 0.5 * f.seconds, TURN_RATE * 0.5 * f.seconds));
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Cover => {
                let side = if state.contains("left") { "l" } else { "r" };
                if state.ends_with("-exit-l") || state.ends_with("-exit-r") {
                    if finished {
                        self.go(table, "idle", Some("idle"), 0.2);
                    }
                } else if f.uncover {
                    let exit = if f.heading.is_some() { format!("edge-cover-run-exit-{side}") } else { format!("edge-cover-idle-exit-{side}") };
                    if state.starts_with("edge-cover-") {
                        self.anim.machine.force(sid(&exit), 0.15);
                    } else {
                        self.go(table, "idle", Some("idle"), 0.2);
                    }
                } else if state.contains("-enter-") && finished {
                    let base = state.split("-enter-").next().unwrap_or(&state).to_owned();
                    self.anim.machine.force(sid(&base), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            Mode::Ground => {}
        }
        if f.swim {
            self.anim.machine.force(sid("swim-idle"), 0.3);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if let Some(kind) = f.cover {
            let (family, side) = (if kind >= 2 { "edge-cover" } else { "corner-cover" }, if kind % 2 == 0 { "left" } else { "right" });
            let enter = format!("{family}-{side}-enter-close");
            let target = if table.get(sid(&enter)).is_some() { enter } else { format!("{family}-{side}") };
            self.anim.machine.force(sid(&target), 0.15);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // Death holds its state; one-shot actions play out; aiming walks
        // facing the camera.
        if DEATHS.contains(&state.as_str()) {
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if let Some(d) = f.death {
            self.anim.machine.force(sid(d), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // 0x662ad0 → 0x6626d8 requests the original looping perch
        // state. Only replace *rest*: never swallow a jump, hit, fall,
        // scripted clip or a move while the actor is crossing the volume.
        let perching=state=="perch";
        if f.grounded && f.heading.is_none() && !f.jump && f.aim.is_none() && f.hurt.is_none() &&
            !f.throw && !f.melee && f.cover.is_none() && !f.swim && (perching || state=="idle") &&
            let Some(yaw)=f.perch_heading {
            self.yaw=yaw;
            if !perching {self.go(table,"perch",Some("perch"),0.1);}
            return self.finish(graph,table,clips,f,before,None,0.);
        } else if perching {
            self.anim.machine.force(sid("idle"),0.);
            // Let the regular grounded action below consume this same input.
        }
        if ACTIONS.contains(&state.as_str()) {
            if finished {
                self.go(table, "idle", Some("idle"), 0.2);
            }
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        let grounded_state = !matches!(state.as_str(), "run-jump-long" | "jump-long" | "fall" | "jump-in-place") && !FLIGHT.contains(&state.as_str());
        if grounded_state && f.grounded {
            if f.throw {
                self.anim.machine.force(sid("throw-grenade"), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if f.melee {
                self.anim.machine.force(sid("air-punch"), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if let Some(side) = f.hurt {
                let target = match side {
                    s if s < 0 => "hero-generic-hit-reaction-left",
                    s if s > 0 => "hero-generic-hit-reaction-right",
                    _ => "hero-generic-hit-reaction",
                };
                self.anim.machine.force(sid(target), 0.1);
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if let Some(yaw) = f.aim {
                self.yaw = yaw;
                let target = match f.heading.map(|h| wrap(h - yaw)) {
                    Some(a) if a.abs() > FRAC_PI_4 * 3. => "aim-run-backward",
                    Some(_) => "aim-run-forward",
                    None => "aim-idle",
                };
                if state != target {
                    self.go(table, target, Some(target), 0.15);
                }
                return self.finish(graph, table, clips, f, before, None, 0.);
            }
            if AIM.contains(&state.as_str()) {
                self.go(table, "idle", Some("idle"), 0.2);
            }
        }
        let airborne = matches!(state.as_str(), "run-jump-long" | "jump-long" | "fall" | "jump-in-place") || FLIGHT.contains(&state.as_str());
        if let Some(from_air) = f.wall_rope_grab.filter(|air| *air == airborne) {
            self.anim.machine.force(sid(if from_air { "jump^wall-rope-idle" } else { "wall-rope-enter-bottom-grab" }), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        if airborne && f.rope_grab {
            self.anim.machine.force(sid("free-rope-grab"), 0.1);
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        // A wall jump: jump again against a wall during a long jump; the
        // player turns away from the wall.
        if matches!(state.as_str(), "run-jump-long" | "jump-long") && f.wall_ahead && f.jump {
            self.yaw = wrap(self.yaw + PI);
            self.anim.machine.force(sid("wall-jump-90-long-jump"), 0.05);
            return self.finish(graph, table, clips, f, before, Some(JUMP_LIFT), 0.);
        }
        if airborne && f.grab {
            let catch = if state == "wall-rope-jump" { "wall-rope-jump-ledge-end" } else { "fall-grab-edge" };
            self.anim.machine.force(sid(catch), if state == "wall-rope-jump" { 0.2 } else { 0.1 });
            return self.finish(graph, table, clips, f, before, None, 0.);
        }
        let at_rest = state == "idle" || perching || state == "run-idle" || state.starts_with("ambient-") || state.starts_with("idle-turn-") || state.ends_with("-land-idle") || state == "jump-in-place-land" || state.starts_with("fall-land-") && state.ends_with("-idle");
        let moving_state = state == "run" || state.starts_with("idle-run-") || state == "run-180" || state.ends_with("-land-run");
        let mut lift = None;
        let relative = f.heading.map(|h| wrap(h - self.yaw));
        if airborne {
            if f.grounded && state != "jump-in-place" && state != "run-jump-long" {
                if state == "fall" || FLIGHT.contains(&state.as_str()) {
                    let grade = if f.hard_land {
                        "hard"
                    } else if f.dropped < 1.5 {
                        "soft"
                    } else if f.dropped < 4. {
                        "medium"
                    } else {
                        "hard"
                    };
                    let target = format!("fall-land-{grade}-{}", if f.heading.is_some() { "run" } else { "idle" });
                    self.anim.machine.force(sid(&target), 0.1);
                } else if f.heading.is_some() {
                    self.anim.machine.force(sid("jump-long-land-run"), 0.1);
                } else {
                    self.go(table, "idle", Some("jump-long-land-idle"), 0.1);
                }
            }
        } else if !f.grounded && f.dropped > FALL_AFTER {
            self.anim.machine.force(sid("fall"), 0.2);
        } else if f.jump {
            if f.grounded && let Some((name,yaw))=f.ground_ledge {
                self.yaw=yaw;
                self.anim.machine.force(sid(name),0.1);
            } else if f.heading.is_some() {
                self.anim.machine.force(sid("run-jump-long"), 0.1);
                lift = Some(JUMP_LIFT);
            } else {
                // Standing jumps rise too, so they reach edges overhead
                // (the clip's own vertical root motion is not applied).
                self.anim.machine.force(sid("jump-in-place"), 0.1);
                lift = Some(JUMP_LIFT);
            }
        } else if let Some(a) = relative {
            if at_rest {
                let dir = if a.abs() < FRAC_PI_4 {
                    "idle-run-f"
                } else if a.abs() < 3. * FRAC_PI_4 {
                    if a > 0. { "idle-run-r" } else { "idle-run-l" }
                } else {
                    "idle-run-b"
                };
                self.go(table, dir, Some(dir), 0.2);
            } else if state == "run" && a.abs() > 3. * FRAC_PI_4 {
                self.go(table, "run-180", Some("run-180"), 0.2);
            }
        } else if moving_state {
            if state == "run" || state.starts_with("idle-run-") {
                self.go(table, "run-idle", Some("run-idle"), 0.2);
            } else {
                self.go(table, "idle", Some("idle"), 0.2);
            }
        } else if state == "idle" {
            self.rest_time += f.seconds;
            if self.rest_time > AMBIENT_AFTER {
                self.rest_time = 0.;
                let target = AMBIENT[self.ambient % AMBIENT.len()];
                self.ambient += 1;
                self.go(table, target, Some(target), 0.5);
            }
        }
        if state != "idle" || f.heading.is_some() {
            self.rest_time = 0.;
        }
        // Facing: turn toward the stick, quickly while running and over the
        // start and reversal clips.
        let old_yaw = self.yaw;
        if let Some(h) = f.heading {
            let name = self.name(table);
            if !matches!(name.as_str(), "jump-long" | "run-jump-long" | "fall") {
                let rate = if name == "run" { TURN_RATE } else { TURN_RATE * 0.75 };
                let d = wrap(h - self.yaw);
                self.yaw = wrap(self.yaw + d.clamp(-rate * f.seconds, rate * f.seconds));
            }
        }
        let rate = if f.seconds > 0. { wrap(self.yaw - old_yaw) / f.seconds } else { 0. };
        self.yaw_rate += (rate - self.yaw_rate) * (f.seconds * 8.).min(1.);
        let lean = (self.yaw_rate / LEAN_RATE).clamp(-1., 1.);
        self.finish(graph, table, clips, f, before, lift, lean)
    }

    /// Present the state and report the step.
    #[allow(clippy::too_many_arguments)]
    fn finish(&mut self, graph: &mut Graph, table: &StateTable, clips: &HashMap<u32, ClipInfo>, f: &Frame, before: u32, lift: Option<f32>, lean: f32) -> Result<Step> {
        // sub_6A4618 blends the run and walk clips by tangential speed.
        let rope_speed = f.wall_rope_linear_speed.abs();
        let rope_walk = 1. - ((rope_speed - 1.6) / (5. - 1.6)).clamp(0., 1.);
        let mut inputs = Inputs {
            info: vec![(60, f.ground_speed), (0xd8, rope_speed / (5. - 3.4 * rope_walk)), (0xdc, rope_walk), (28, lean.max(0.)), (32, (-lean).max(0.)), (40, (f.slope * 2.).clamp(0., 1.)), (44, (-f.slope * 2.).clamp(0., 1.))],
            instance: vec![(28, u32::from(f.wall_rope_left)), (48, f.movement), (52, f.weapon)],
            phase: 0.,
        };
        if f.off_balance.is_some() {
            // 0x65c390: horizontal steering expressed in player space,
            // signed smoothed component split into opposite blend channels.
            let angle=f.heading.map(|h|h-self.yaw);
            let target=angle.map_or(0.,f32::sin);
            let dt=f.seconds;let [velocity,current]=self.balance_motion;
            let exp=1./(1.+dt+0.48*dt*dt+0.235*dt*dt*dt);
            let dx=current-target;let d=dt*(dx+velocity);
            self.balance_motion=[(velocity-d)*exp,target+(dx+d)*exp];
            let side=self.balance_motion[1].clamp(-1.,1.);
            inputs.info.extend([(632,(-side).max(0.)),(636,side.max(0.)),(640,0.8+0.4*(0.5+0.5*angle.map_or(0.,f32::cos)))]);
        }
        if !["ledge-jump-begin", "ledge-jump-mid", "ledge-jump-end"].iter().any(|n| sid(n) == self.anim.machine.state) {
            self.jump_parts = None;
        }
        let parts = self.jump_parts;
        let map = |id| parts.and_then(|p| JUMP_LEAVES.iter().position(|&leaf| leaf == id).map(|i| p[i])).unwrap_or(id);
        let (layers, speed) = self.anim.present(graph, table, clips, &map, inputs, before, f.seconds)?;
        let changed = self.anim.machine.state != before;
        let root = self.anim.root(clips, f.seconds);
        Ok(Step { layers, speed, lift, state: changed.then(|| self.name(table)), mode: self.mode(table), root })
    }
}
