// SPDX-License-Identifier: MPL-2.0
//! Player session for the installed BCAS20097 disc.
//!
//! Task mode (the default) boots the native DC scripts from `dc1.psarc`
//! (`startup` and the modules it requests), selects a task subnode of the
//! game task graph, loads that subnode's level with its `cache` levels and
//! the node's world level from `pak22.psarc`, places the player at the
//! subnode's continue spawner and runs the state-script processes of the
//! level's spawners every frame. Spawners with flag 0x40000000 (continue
//! points, companions, cameras: inferred as no-auto-birth) start hidden
//! and appear on `spawn-entity`. The player moves on the walkable level
//! surfaces (WASD, Shift runs, arrows turn the camera); Page Down/Page Up
//! step to the next/previous task subnode in task order.
//!
//! `{"level": NAME}` without a task opens the free-camera level viewer
//! (WASD/QE move, arrows turn, Page Down/Up switch `pak22.txt` levels).
//! Native animation, collision, AI and saves are not executed
//! (SATD-nd-retail-runtime).
use crate::{
    dc::sid,
    game::Game,
    ground::Ground,
    levels,
    package::Directory,
    scene::{self, SpawnerRecord},
    ss::{LightLocator, Property, World},
    task::Manager,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AssetReader, HostServices, InputFrame, buttons as b},
    state::ClientId,
    vfs::VfsProvider,
    vm::{VmAdapter, VmYield},
};
use crysirror_resource::{ArchiveMount, DecodeContext, FormatRegistry, read_all};
use crysirror_scene::{components::{Falloff, LightShape, LightSpec}, world::Transform};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const ENGINE_ID: &str = "naughty-dog";
pub(crate) const MAIN: &str = "PS3_GAME/USRDIR/build/main";
/// Largest decoded package and base-colour image edge for the viewer.
const PACKAGE_LIMIT: u64 = 256 << 20;
const MAX_TEXTURE: u32 = 512;
const FRAME_MS: u64 = 16;
const SCREEN: [u32; 2] = [1280, 720];
const FADE_LAYER: u32 = 0x4e44_0001;
const NO_AUTO_BIRTH: u32 = 0x4000_0000;
const MOVIE_LAYER: u32 = 0x4e44_0002;
/// Black behind boot screens and level loads (under the movie and UI).
const BACKDROP_LAYER: u32 = 0x4e44_0003;
/// Message dialog and main-menu text layers.
const MENU_EDGE_LAYER: u32 = 0x4e44_000f;
const UI_LAYER: u32 = 0x4e44_0010;
const MENU_LEVEL: &str = "menu-temple";
/// Front-end layers: logo, title and up to ten buttons.
const UI_LAYERS: u32 = 12;
/// HUD layers: damage tint, ammo, then an image and a text per element.
const HUD_LAYER: u32 = 0x4e44_0200;
const HUD_ELEMENTS: u32 = 8;
/// The world assigns the first video the first video surface slot.
const MOVIE_SURFACE: &str = "__surface/1000";
/// World videos are read whole (`crysirror_runtime::vfs::MAX_FILE`).
const MAX_WORLD_VIDEO: u64 = crysirror_core::limits::LARGE_ASSET_BYTES;
const MAX_LOG: usize = 64;
/// The English dialogue lines (the only speech archive on the disc).
const SPEECH: &str = "sound1/speech/english.psarc";
const BANKS: &str = "sound1/banks.psarc";
/// Audio channels of sound effects: a ring of `SOUND_CHANNELS`.
const SOUND_CHANNEL: u32 = 0x200;
const SOUND_CHANNELS: u32 = 48;
/// First audio channel of speakers.
const SPEECH_CHANNEL: u32 = 0x100;
/// A dialogue line is read whole.
const MAX_LINE: u64 = 64 << 20;
/// The BCAS20097 light pool has 32 records (sub_7A88C).
const DYNAMIC_LIGHT_IDS: std::ops::Range<u32> = 0x4e4c_0000..0x4e4c_0020;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// `level-name` of `pak22.txt` for the level viewer.
    #[serde(default)]
    pub level: Option<String>,
    /// Task subnode, optionally chapter-qualified as `chapter/subnode` when the disc repeats the subnode name.
    #[serde(default)]
    pub task: Option<String>,
    /// `text1.psarc` catalog number (`N.common`); 2 is English.
    #[serde(default)]
    pub language: Option<u32>,
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 128 && n.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.level.as_deref().is_none_or(valid_name), "Naughty Dog level name");
        ensure!(self.task.as_deref().is_none_or(|task| match task.split_once('/') {
            Some((chapter, sub)) => valid_name(chapter) && valid_name(sub),
            None => valid_name(task),
        }), "Naughty Dog task name");
        Ok(())
    }
    fn viewer(&self) -> bool {
        self.level.is_some() && self.task.is_none()
    }
}

/// Free camera in metres; yaw/pitch in radians.
#[derive(Clone, Copy, Debug)]
struct Camera {
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
    speed: f32,
}

impl Camera {
    fn forward(&self) -> [f32; 3] {
        [self.yaw.sin() * self.pitch.cos(), self.pitch.sin(), -self.yaw.cos() * self.pitch.cos()]
    }
    fn op(&self) -> serde_json::Value {
        let f = self.forward();
        let target: [f32; 3] = std::array::from_fn(|k| self.eye[k] + f[k]);
        json!({"op": "set_camera", "camera": {"eye": self.eye, "target": target, "up": [0.0, 1.0, 0.0], "fov_y_degrees": 60.0, "near": 0.1, "far": 20000.0}})
    }
    fn step(&mut self, input: &InputFrame, seconds: f32) -> bool {
        let down = |m| input.buttons_down & m != 0;
        let turn = 1.5 * seconds;
        let mut moved = false;
        let mut adjust = |cond: bool, f: &mut dyn FnMut()| {
            if cond {
                f();
                moved = true;
            }
        };
        adjust(down(b::LEFT), &mut || self.yaw -= turn);
        adjust(down(b::RIGHT), &mut || self.yaw += turn);
        adjust(down(b::UP), &mut || self.pitch = (self.pitch + turn).min(1.5));
        adjust(down(b::DOWN), &mut || self.pitch = (self.pitch - turn).max(-1.5));
        let speed = self.speed * seconds * if down(b::SHIFT) { 4. } else { 1. };
        let (f, r) = (self.forward(), [self.yaw.cos(), 0., self.yaw.sin()]);
        let mut delta = [0f32; 3];
        for (key, dir, sign) in [(b::KEY_W, f, 1.), (b::KEY_S, f, -1.), (b::KEY_D, r, 1.), (b::KEY_A, r, -1.), (b::KEY_E, [0., 1., 0.], 1.), (b::KEY_Q, [0., 1., 0.], -1.)] {
            if down(key) {
                moved = true;
                for k in 0..3 {
                    delta[k] += dir[k] * sign * speed;
                }
            }
        }
        for k in 0..3 {
            self.eye[k] += delta[k];
        }
        moved
    }
}

/// The archive path of a declared package: the exact name, else its only
/// numbered sibling (`con-1-start-ingame` → `con-1-start-ingame10.pak`).
/// The native variant rule is unknown (SATD-nd-retail-runtime).
fn package_path(mount: &ArchiveMount, name: &str) -> Option<String> {
    let exact = format!("{name}.pak");
    if mount.exists(&exact) {
        return Some(exact);
    }
    let mut numbered = (0..100).map(|n| format!("{name}{n}.pak")).filter(|p| mount.exists(p));
    let first = numbered.next()?;
    numbered.next().is_none().then_some(first)
}

/// One queued load step.
enum Load {
    /// A level package of `pak22.psarc`.
    Package(String),
    /// An art group of `actor27.psarc`, placed at each spawner.
    Actor(String, Vec<SpawnerRecord>),
    /// Part of a package's meshes whose model exceeded the host's
    /// per-model limit: `(package, archive path, meshes)`.
    Part(String, String, Vec<crate::mesh::Mesh>),
    /// `PartSpawner`s of a package, presented once the particle modules
    /// its regions name are loaded.
    Particles(Vec<SpawnerRecord>),
}

/// Largest generated model: the host's large-asset limit less a margin.
const MODEL_LIMIT: usize = (crysirror_core::limits::LARGE_ASSET_BYTES as usize) / 16 * 15;

fn timed_out_freefall(elapsed:&mut f32,falling:bool,dt:f32)->bool{
    if !falling {*elapsed=0.;return false;}
    *elapsed+=dt.max(0.);
    *elapsed>5.
}

/// The player character placed at the continue spawner.
struct Player {
    entity: Option<u32>,
    position: [f32; 3],
    yaw: f32,
    fall: f32,
    /// Camera orbit yaw and pitch around the player.
    view_yaw: f32,
    view_pitch: f32,
    controls: bool,
    blocked_buttons: u32,
    /// Native animation state machine and blend-tree controller.
    anim: Option<crate::player::Controller>,
    /// Highest height since leaving the ground.
    air_top: Option<f32>,
    /// Uninterrupted time in the falling locomotion state. Unlike the clip
    /// clock, it does not wrap at the end of a loop.
    fall_state_seconds:f32,
    /// Current follow-camera distance (eases back out after obstruction).
    view_distance: f32,
    /// Aiming, with a long gun, and the follow → aim camera blend (0..1).
    aiming: Option<bool>,
    aim_blend: f32,
    /// The body the player stands on and its transform then: the player
    /// rides its motion (the hanging car).
    platform: Option<(crate::ground::Support, glam::Mat4)>,
    /// The edge held while hanging or climbing.
    grip: Option<Grip>,
    /// Original animated exit mode 2 explicitly requests ledge-grab. Its
    /// ordinary shimmy controls must not be replaced by a guessed swing-bar
    /// while its continuous grip on the same collision owner is held.
    directed_grip_owner: Option<Option<u32>>,
    /// Detached frame of the original overhead bar; the launch and its fall
    /// continuation each store root travel relative to this action reference.
    swing_flight: Option<(glam::Mat4,Grip)>,
    ground_ledge: Option<GroundLedgeAction>,
    /// A jump between edges in progress: the root it started from, the
    /// target grip and the seconds elapsed.
    leap: Option<EdgeLeap>,
    pipe: Option<PipeHold>,
    /// Seconds before an airborne player may grab again (after a drop).
    regrab: f32,
    /// The free rope held.
    rope: Option<RopeHold>,
    /// The wall rope held.
    wall_rope: Option<WallRopeHold>,
    /// Start root of the two-clip transfer, retained across the auto transition.
    transfer_from: Option<glam::Vec3>,
    /// Wall-rope jump or drop, retained until the destination grip or ground takes over.
    wall_flight: Option<WallFlight>,
}

impl Player {
    fn clear_traversal(&mut self) {
        self.grip = None;
        self.directed_grip_owner = None;
        self.swing_flight = None;
        self.ground_ledge = None;
        self.pipe = None;
        self.rope = None;
        self.wall_rope = None;
        self.leap = None;
        self.wall_flight = None;
        self.transfer_from = None;
        self.platform = None;
    }

    /// A located full-body scene can move a hanging actor onto its feet.
    /// The normal ground controller determines actual floor support; it must
    /// not reposition the actor to the old edge on the following tick.
    fn finish_scripted_traversal(&mut self, mode: u32) -> Option<&'static str> {
        let state = match mode { 0 => "idle", 1 => "run", _ => return None };
        if self.grip.is_none() && self.pipe.is_none() && self.rope.is_none() &&
            self.wall_rope.is_none() && self.wall_flight.is_none() && self.swing_flight.is_none() && self.ground_ledge.is_none() && self.leap.is_none() {
            return None;
        }
        self.clear_traversal();
        if let Some(anim) = &mut self.anim { anim.anim.machine.force(sid(state), 0.); }
        Some(state)
    }
}

#[derive(Clone, Copy, Debug)]
struct WallFlight {
    velocity: glam::Vec3,
    wall_yaw: f32,
    left: bool,
    arc: Option<WallJumpArc>,
}

/// Native wall-rope jump to a selected parallel edge (sub_705634).
#[derive(Clone, Copy, Debug)]
struct WallJumpArc {
    grip: Grip,
    start: glam::Vec3,
    aim: glam::Vec3,
    seconds: f32,
    elapsed: f32,
}

impl WallJumpArc {
    fn new(grip: Grip, start: glam::Vec3, aim: glam::Vec3) -> Self {
        let delta = aim - start;
        let distance = glam::Vec2::new(delta.x, delta.z).length();
        let speed = 4.5 + ((distance - 1.) / 5.).clamp(0., 1.);
        let lift = 2.5 + 4.25 * (delta.y / 3.).clamp(0., 1.);
        let disc = lift * lift - 20. * delta.y;
        let vertical = if disc >= 0. { (lift + disc.sqrt()) / 10. } else { 0. };
        Self { grip, start, aim, seconds: (distance / speed).max(0.5).max(vertical), elapsed: 0. }
    }

    fn position(self) -> glam::Vec3 {
        let t = self.elapsed.min(self.seconds);
        self.start.lerp(self.aim, t / self.seconds) + glam::Vec3::Y * (5. * t * (self.seconds - t))
    }
}

/// A wall rope held: its top, length, the hands' distance below the top
/// and the facing (toward the rope).
#[derive(Clone, Copy, Debug)]
struct WallRopeHold {
    top: glam::Vec3,
    length: f32,
    below: f32,
    yaw: f32,
    /// Sideways swing about the top: angle (rad, + toward the player's
    /// right) and rate.
    swing: f32,
    rate: f32,
    turned: bool,
    left: bool,
}

impl WallRopeHold {
    fn facing(self) -> glam::Vec3 {
        glam::Vec3::new(self.yaw.sin(), 0., self.yaw.cos())
    }

    fn root(self) -> glam::Vec3 {
        let side = self.facing().cross(glam::Vec3::Y);
        self.top + side * (self.below * self.swing.sin())
            - glam::Vec3::Y * (self.below * self.swing.cos() + ROPE_HANDS)
            - self.facing() * WALL_ROPE_OFFSET
    }

    fn velocity(self) -> glam::Vec3 {
        let tangent = self.facing().cross(glam::Vec3::Y) * self.swing.cos() + glam::Vec3::Y * self.swing.sin();
        tangent * (self.below * self.rate)
    }

    fn swing_speed(self) -> f32 {
        // Equivalent angular speed at the bottom. The character remains in
        // the swing state through either apex, where the instantaneous rate is zero.
        (self.rate * self.rate + 2. * 9.8 / self.below.max(0.5) * (1. - self.swing.cos())).sqrt()
    }

    fn advance(&mut self, stick: f32, dt: f32) {
        let input = stick.signum() * ((stick.abs() - 0.45) / 0.55).clamp(0., 1.);
        let accel = -9.8 / self.below.max(0.5) * self.swing.sin() + input * WALL_ROPE_PUMP - self.rate * 0.6;
        let previous = self.rate;
        self.rate += accel * dt;
        let angle = self.swing + self.rate * dt;
        self.swing = angle.clamp(-0.9, 0.9);
        if angle != self.swing {
            self.rate = 0.;
        }
        self.turned = previous * self.swing > 0. && previous * self.rate <= 0.;
        if self.turned {
            self.left = previous > 0.;
        } else if self.rate.abs() > 0.01 {
            self.left = self.rate < 0.;
        }
    }
}

/// A `Hint` spawner's progress: since when its condition holds, how
/// often it was shown and when it shows next.
#[derive(Clone, Copy, Debug, Default)]
struct HintState {
    since: Option<f64>,
    shown: u32,
    next: f64,
}

/// `Hint` spawners (process type 0x9711BC65) show a HUD message while the
/// player is in their region. Tags: `message-type` (the HUD element),
/// `message` (its text key), `on-timer` (seconds before the first show),
/// `display-time-initial`, `display-time-repeat`, `repeat-time`,
/// `repeat-count` (−1 without end), `off-leave-region`, `vox` and
/// `vox-speaker`; the region is the string tag naming a trigger region.
const TYPE_HINT: u32 = 0x9711_bc65;

/// `WallRope` spawners hang from their position along a wall; the
/// `Length` tag (0xFDC4BC55) gives the length. Climb speed (m/s) and the
/// body's distance from the rope; not native.
const TYPE_WALL_ROPE: u32 = 0xf9cb_4287;
const TAG_ROPE_LENGTH: u32 = 0xfdc4_bc55;
const WALL_ROPE_CLIMB: f32 = 0.9;
const WALL_ROPE_OFFSET: f32 = 0.3;
/// Sideways push of a full stick on a wall rope (rad/s²; not native).
const WALL_ROPE_PUMP: f32 = 2.5;

/// A free rope held: its anchor, the hands' distance below it, the swing
/// angle and its rate (radians, + forward along `yaw`).
#[derive(Clone, Copy, Debug)]
struct RopeHold {
    anchor: glam::Vec3,
    reach: f32,
    angle: f32,
    rate: f32,
    yaw: f32,
}

/// `ProcessFreeRope` spawners hang from their position; the art group
/// names the length (`rope5m`, `rope8m`).
const TYPE_FREE_ROPE: u32 = 0xaaf8_5ead;
/// Hands above the feet (m), the grab reach around the rope, the swing
/// push (rad/s²) and damping per second, and the release push; not native.
const ROPE_HANDS: f32 = 2.;
const ROPE_REACH: f32 = 0.7;
const ROPE_PUSH: f32 = 2.5;
const ROPE_DAMPING: f32 = 0.3;

/// Engine side of the script natives: spawner entities, prints and fades.
#[derive(Default)]
struct Stage {
    ground: Ground,
    // Keyed by the rendered entity, not the string-id of a whole outfit.
    accessories:HashMap<u32,(u32,String,crate::gadget::Instance)>,
    accessory_rigs:HashMap<String,crate::gadget::Library>,
    leg_targets:HashMap<u32,crate::external_legs::Target>,
    leg_surfaces:HashMap<String,Arc<crate::external_legs::Surface>>,
    leg_readers:HashMap<u32,(u32,String,Vec<crate::gadget::Track>)>,
    leg_libraries:HashMap<String,crate::gadget::PoseLibrary>,
    leg_overrides:HashSet<(u32,String)>,leg_contacts:u64,leg_rays:u64,
    now: f64,
    real_seconds: f64,
    /// Spawner records of the loaded packages by name `StringId`.
    spawners: HashMap<u32, SpawnerRecord>,
    /// Entities of each spawner.
    entities: HashMap<u32, Vec<u32>>,
    visible: HashSet<u32>,
    levels: HashSet<u32>,
    ops: Vec<serde_json::Value>,
    log: Vec<String>,
    fade: f32,
    fade_color: [u8; 3],
    fade_target: f32,
    fade_rate: f32,
    controls: Option<bool>,
    blocked_buttons: u32,
    camera: Option<u32>,
    camera_rail: Option<crate::camera_rail::Rail>,
    camera_semi: Option<crate::camera_rail::SemiFixed>,
    camera_transition: Option<crate::camera_rail::Transition>,
    /// Owner of an animated absolute shot, distinct from additive camera shake.
    directed_camera: Option<u32>,
    e3_loading_screen: bool,
    /// Pad 0 from the keyboard (`crate::pad`) and each button's last two
    /// press times.
    pad: crate::pad::Pad,
    pad_presses: HashMap<u32, (f64, f64)>,
    /// Published each frame for the player natives: ground speed, the
    /// grabbable edge nearest the player, seconds since last hurt.
    player_speed: Option<f32>,
    player_edge: Option<([f32; 3], [f32; 4])>,
    player_hit_age: f32,
    player_requests: Vec<crate::ss::player_natives::PlayerRequest>,
    player_clips: HashMap<u32, crate::player::ClipInfo>,
    foot_pose: Option<scene::AnklePose>,
    walk_serial: u64,
    walk_destination: Option<glam::Vec3>,
    detached_platforms: HashSet<u32>,
    binding_generations: HashMap<u32, u64>,
    frozen_nonphysical_bindings: HashSet<u32>,
    predicted_bindings:HashSet<u32>,
    rope_collision_until: HashMap<u32, f64>,
    player_focus_ignored: bool,
    player_grappled: bool,
    /// Script animations by object (spawner name or `player`).
    animations: HashMap<u32, ScriptAnimation>,
    animation_serial:u64,
    primary_spawner:Option<u32>,
    primary_destroyed:bool,
    /// Where the player stands, for `player` locators.
    player_locator: Option<([f32; 3], [f32; 4])>,
    /// Entity frame at the end of a prop clip, relative to its live parent.
    held_frames: HashMap<u32, glam::Mat4>,
    /// Camera animations by name: clip, start, blend-in seconds and the
    /// time a disable began blending it out.
    camera_animations: Vec<CameraAnimation>,
    /// Current world transforms of spawned objects moved away from their
    /// spawner (script root motion, or a moved parent spawner).
    poses: HashMap<u32, glam::Mat4>,
    /// The body (entity) the player stands on or hangs from.
    player_support: Option<u32>,
    /// The eye of the camera last presented (world).
    camera_eye: Option<[f32; 3]>,
    /// Trigger regions of the loaded level packages, with their enter
    /// and exit lambdas' script addresses.
    regions: Vec<(crate::trigger::Region, [Option<u32>; 3])>,
    /// The regions the player is in (indices into `regions`).
    player_regions: HashSet<usize>,
    camera_script_regions: HashSet<usize>,
    region_origins: HashMap<usize,glam::Vec3>,
    // Spatially registered camera effect owners: 0x76bc28 calls 0x115a94
    // (0.1m expansion), returning region entry values, NOT all PartSpawners.
    particle_volumes: Vec<(usize,glam::Vec3,Vec<u32>)>,
    /// PartSpawner processes explicitly created by a scene script. Spatial
    /// manager links are a second producer, not a prerequisite for a spawn.
    script_part_spawners: HashSet<u32>,
    /// Spawners whose objects are NPC processes (`Soldier` process
    /// type, or a character driven by the NPC state machine).
    npc_spawners: HashSet<u32>,
    /// The current task's companion continue slots belong to the player's faction.
    party_spawners: HashSet<u32>,
    /// NPCs that died; their spawners keep the killed flag.
    npc_dead: HashSet<u32>,
    /// The live NPCs' agent state (the NPC manager's objects).
    agents: crate::npc::Agents,
    /// Sound records (`audio.bin`).
    sounds: Option<Arc<crate::sound::SoundTable>>,
    /// Sounds to start: handle, Scream name, position, volume, pitch.
    sound_requests: Vec<(u32, String, crate::ss::sound_natives::SoundAt, f32, f32)>,
    sound_stops: Vec<u32>,
    next_sound: u32,
    /// The mixer snapshot scripts chose (`set-mixer-override`).
    mixer: Option<u32>,
    audio_rain: crate::sound::RainRegister,
    rain_curve: Option<crate::water::RainCurve>,
    /// Dialogue table (`vox.bin`).
    vox: Option<Arc<crate::vox::VoxTable>>,
    mp_vox: Option<Arc<crate::vox::VoxTable>>,
    /// Lines to start: speaker and line name.
    speech_requests: Vec<(u32, String)>,
    speech_prerolls: Vec<String>,
    /// Speakers and when their line ends (infinite while it is prepared).
    speaking: HashMap<u32, f64>,
    speech_stops: Vec<u32>,
    speech_pick: u32,
    /// Objects whose cover points scripts removed.
    cover_removed: HashSet<u32>,
    /// Action packs scripts disabled.
    disabled_aps: HashSet<u32>,
    /// Objects made inert (no collision, no script animation).
    inert: HashSet<u32>,
    /// Look-at targets by character: target, attach point, blend.
    look_at: HashMap<u32, (u32, u32, u32)>,
    /// Sub-meshes scripts hid, by object.
    hidden_meshes: HashMap<u32, HashSet<u32>>,
    /// Collision layers scripts set, by object.
    collision_layers: HashMap<u32, u32>,
    /// Animation rates by object (`set-animation-speed`).
    animation_speeds: HashMap<u32, f32>,
    /// Animated local transform of a rigid, single-joint spline parent.
    /// Its scene node carries the clip's align frame; the joint carries the prop.
    spline_parent_joint: HashMap<u32, glam::Mat4>,
    /// Splines scripts deactivated.
    inactive_splines: HashSet<u32>,
    /// A camera shake: amplitude (metres) and its start.
    shake: Option<(f32, f64)>,
    /// The render-settings record scripts chose (`set-render-settings`).
    render_override: Option<(u32, Option<(u32, f32)>)>,
    /// Seconds of the frame being run.
    frame_seconds: f32,
    /// Weapons, archetypes and damage (`crate::combat`).
    combat: Option<Arc<crate::combat::CombatData>>,
    /// HUD elements scripts show, until when (`display-button-hud`).
    hud_active: HashMap<u32, f64>,
    /// Text ids replacing an element's own text (hint messages,
    /// `spawn-message` on an element), and the element of each such
    /// message id.
    hud_text: HashMap<u32, u32>,
    shown_messages: HashMap<u32, u32>,
    /// `Hint` spawners' timers, and the hints scripts activated.
    hints: HashMap<u32, HintState>,
    /// Per-element source; native D45C4 records the emitting object's handle
    /// and D2718 cancels by that handle, not by the shared HUD element alone.
    hint_owner: HashMap<u32, u32>,
    hint_on: HashSet<u32>,
    /// Objects whose edges are not offered (`disable-object-features`).
    featureless: HashSet<u32>,
    /// Water bodies of the loaded packages.
    water: Vec<crate::water::Water>,
    /// Tanks and helicopters scripts command.
    vehicles: crate::vehicle::Vehicles,
    /// Objects moving along splines: trackers, train cars, rail vehicles.
    followers: crate::follow::Followers,
    /// Shell and missile impacts awaiting damage (`step_combat`), blasts
    /// that hurt NPCs only, scripted shots and grenades in flight.
    blasts: Vec<[f32; 3]>,
    npc_blasts: Vec<[f32; 3]>,
    /// Hits to post as `Attack` events: target, source, damage.
    attacks: Vec<(u32, u32, f32)>,
    /// Native NPC-death broadcasts (one for each live -> dead transition).
    npc_death_events: Vec<u32>,
    /// Killed NPCs playing their death clip, since when.
    corpses: Vec<(u32, f64)>,
    /// One-shot effects the host spawned (shots, explosions) and when
    /// they are removed.
    transient_effects: Vec<(u32, f64)>,
    script_shots: Vec<(u32, crate::vehicle::Target)>,
    grenades: Vec<crate::vehicle::Projectile>,
    /// The player's native state class (`player-in-state?`).
    player_state: Option<u32>,
    /// `kill-player-no-anim` requested: ragdoll, death camera, delay.
    player_killed: Option<(bool, bool, f32)>,
    /// Splines of the loaded levels by name `StringId`.
    splines: HashMap<u32, crate::nav::Spline>,
    /// Nav meshes of the loaded levels.
    navigation: crate::nav::Navigation,
    /// Cover points derived from the levels' corners.
    cover: Vec<crate::nav::Cover>,
    /// Bind-pose joint frames (object space) by object and joint name.
    joints: HashMap<u32, std::sync::Arc<HashMap<u32, glam::Mat4>>>,
    /// Named runtime light records and their last published scene state.
    lights: HashMap<u32, DynamicLight>,
    light_order: u64,
    /// The presented camera: eye, unit forward, up, vertical field of
    /// view (degrees) and aspect.
    camera_view: Option<([f32; 3], [f32; 3], [f32; 3], f32)>,
    follow_profile: Option<(i64, f32, f32)>,
    /// A camera-enable :follow spawner is a profile, not the render eye.
    /// (distance, HFOV) are copied from its original authored fields.
    named_follow: Option<(Option<f32>, Option<f32>)>,
    cover_camera_off_until: Option<i64>,
    // PPU override 0xef851c8d points at the spawner-id field 0xf50510.
    off_balance:Option<(u32,i64)>,
    player_cover_point: Option<crate::nav::Cover>,
    saved_camera_locator: Option<([f32; 3], [f32; 3], [f32; 3])>,
    restore_camera_pending: bool,
    camera_aim_point: Option<[f32; 3]>,
    /// Per-object `g_optionalInstanceParameters` set by scripts. The
    /// materials that read them (box cars, the pistol) do not yet apply
    /// them.
    instance_params: HashMap<u32, [[f32; 4]; 4]>,
    /// Particle spawns and kills the scripts requested this frame.
    particle_requests: Vec<crate::ss::ParticleRequest>,
    next_particle_handle: u32,
}

/// A script dynamic light (`add-dynamic-light`, `sub_7B998`).
#[derive(Clone, Debug)]
struct DynamicLight {
    id: u32,
    order: u64,
    locator: LightLocator,
    radius: f32,
    color: [f32; 3],
    gain: f32,
    /// Shape is chosen when adding the light. Update writes the cone
    /// angles without changing the native shape flag.
    spot: bool,
    cone: f32,
    enabled: bool,
    published: Option<(Transform, LightSpec)>,
}

fn light_input_is_finite(locator: LightLocator, radius: f32, cone: f32) -> bool {
    radius.is_finite()
        && cone.is_finite()
        && match locator {
            LightLocator::Frame(position, rotation) => position.into_iter().chain(rotation).all(f32::is_finite),
            LightLocator::Joint { .. } => true,
        }
}

/// Object-space bind frames of a skeleton's joints by name `StringId`.
fn joint_frames(s: &crate::skeleton::Skeleton) -> std::sync::Arc<HashMap<u32, glam::Mat4>> {
    std::sync::Arc::new(s.names.iter().zip(&s.inverse_bind).map(|(n, m)| (sid(n), glam::Mat4::from_cols_array(m).inverse())).collect())
}

struct CameraAnimation {
    name: u32,
    clip: u32,
    start: f64,
    blend: f32,
    stop: Option<f64>,
}

/// A camera clip's camera channel: frames per second and per frame the
/// authored lens value, rotation and translation.
#[derive(Debug)]
struct CameraClip {
    fps: f32,
    samples: Vec<(Option<f32>, glam::Quat, glam::Vec3)>,
}

/// The camera channel of camera clips (`camera-train-wreck.pak`): per
/// frame `[lens, ?, ?, quat, translation]` (components 7) or
/// `[quat, translation]` (components 6). No string with this `StringId`
/// is stored in the EBOOT or the packages.
const CAMERA_CHANNEL: u32 = 0x306c_3455;

/// A clip a script plays on an object (`animate`). The clip is found and
/// decoded by the adapter after the script tick; until then it reports
/// phase 0.
struct ScriptAnimation {
    additive: bool,
    serial:u64,
    clip: u32,
    options: crate::ss::Animate,
    start: f64,
    /// Seconds, once the clip is loaded.
    duration: Option<f32>,
    looping: bool,
    /// Library asset and clip name, once loaded.
    source: Option<(String, String)>,
    collision_clip: Option<Arc<crysirror_asset::pbr::PbrModel>>,
    /// Original final posed wrists, actor-local (right then left).
    end_wrists: Option<[glam::Vec3; 2]>,
    clip_reference: glam::Mat4,
    directed_clip: Option<Arc<CameraClip>>,
    /// Clip-space root motion (`align` per frame at `fps`) and the world
    /// transform of clip space, when the clip has an `align` channel.
    root: Option<(Vec<(glam::Vec3, glam::Quat)>, f32, glam::Mat4)>,
    /// The clip could not be found or decoded: the animation ends at once.
    failed: bool,
    /// Playback rate (`set-animation-speed`) since `start`, and the clip
    /// seconds played before it.
    speed: f32,
    base: f32,
}

impl CameraClip {
    fn read(loaded: &crate::mesh::Loaded, at: usize, fps: f32) -> Option<Self> {
        // Scale.x is the film lens. A constant 35mm lens lives in the
        // header even if only rotation/translation vary (components=6).
        let samples: Vec<_> = crate::anim::raw_transforms(loaded,at,CAMERA_CHANNEL)?.into_iter()
            .map(|(t,r,s)|(Some(s.x).filter(|x|x.is_finite() && *x>0.),r,t)).collect();
        (!samples.is_empty()).then_some(Self { fps, samples })
    }

    fn shot_at(&self, t: f32, actor: glam::Mat4) -> Option<serde_json::Value> {
        let x = (t.max(0.) * self.fps).min(self.samples.len().checked_sub(1)? as f32);
        let i = x.floor() as usize;
        let (la, qa, pa) = self.samples[i];
        let (lb, qb, pb) = self.samples[(i+1).min(self.samples.len()-1)];
        let local = glam::Mat4::from_rotation_translation(qa.slerp(qb, x.fract()), pa.lerp(pb, x.fract()));
        let (_, q, eye) = (actor * local).to_scale_rotation_translation();
        // The authored film camera looks down local -Z. The lens varies
        // from 35 to 183.9 (not degrees); 36 mm horizontal gate assumed.
        let lens = la.zip(lb).map(|(a,b)| a+(b-a)*x.fract()).filter(|l| l.is_finite() && *l>0.)?;
        let fov_y = 2. * ((18. * SCREEN[1] as f32 / SCREEN[0] as f32) / lens).atan().to_degrees();
        Some(json!({"op":"set_camera","camera":{"eye":eye.to_array(),"target":(eye-q*glam::Vec3::Z).to_array(),"up":(q*glam::Vec3::Y).to_array(),"fov_y_degrees":fov_y,"near":0.1,"far":20000.0}}))
    }
}

/// PPU 0x7bfb78 maps the player's descriptor (0x5b4040): primary [0,1),
/// accessory group [1,5), individual selectors 2..5, all [0,5).
/// Current singly-retained auto accessory uses the first accessory slot;
/// tracking multiple concurrent accessory clips remains separate.
fn stop_selects_animation(selector:u32, request:u32)->bool {
    let slot=match request {0=>0,1=>1,2..=5=>request-1,_=>return false};
    match selector {0=>slot==0,1=>slot>=1,2..=5=>slot==selector-1,6=>true,_=>false}
}

impl ScriptAnimation {
    /// A track-one additive reaction layers local rig deltas over ongoing
    /// locomotion. It must not move the actor or select the exit state of
    /// track zero. Other, unverified track modes retain their old behavior.
    fn additive_reaction(&self) -> bool {
        self.options.track == 1 && self.additive
    }
    /// The authored root in world space. The render, camera, trigger cache and
    /// final wrist catch must not sample different roots for the same actor.
    fn world_root(&self, seconds: f32) -> Option<glam::Mat4> {
        let (align, fps, base) = self.root.as_ref()?;
        let last=align.len().checked_sub(1)?;
        let x=(seconds * fps).clamp(0.,last as f32);
        let i=x.floor() as usize;
        let (ta,qa)=align[i]; let (tb,qb)=align[(i+1).min(last)];
        Some(*base * glam::Mat4::from_rotation_translation(qa.slerp(qb,x.fract()),ta.lerp(tb,x.fract())))
    }
    fn directed_player_root(&self, now: f64) -> Option<glam::Mat4> {
        if self.failed || self.options.locator.is_none() { return None; }
        let duration=self.duration?;
        self.world_root(self.sample_time(self.elapsed(now),duration).unwrap_or(duration))
    }
    fn directed_shot(&self, now: f64) -> Option<serde_json::Value> {
        let clip = self.directed_clip.as_ref()?;
        let t = self.sample_time(self.elapsed(now), self.duration?)?;
        clip.shot_at(t,self.world_root(t)?)
    }

    /// A loop includes its closing key only once at the seam.
    fn sample_time(&self, elapsed: f32, duration: f32) -> Option<f32> {
        if self.looping && duration > 0. {
            Some(elapsed.rem_euclid(duration))
        } else {
            (duration > 0. && elapsed < duration).then_some(elapsed.max(0.))
        }
    }

    /// Clip seconds played at `now`.
    fn elapsed(&self, now: f64) -> f32 {
        self.base + (now - self.start) as f32 * self.speed
    }
}

/// Default blend time of script animations without a blend option.
const SCRIPT_BLEND: f32 = 0.2;

impl Stage {
    /// Whether trigger region `r` holds `object`: the player only in
    /// `player` regions; a parented region in its parent's live frame and
    /// never while the parent is not spawned.
    fn holds(&self, r: &crate::trigger::Region, object: u32) -> bool {
        let Some((at, _)) = World::locator(self, object) else { return false };
        let player = sid("player");
        if object == player && !r.categories.is_empty() && !r.categories.contains(&player) {
            return false;
        }
        self.holds_point(r, at)
    }

    fn active_particle_spawners(&self, eye:glam::Vec3)->HashSet<u32> {
        let mut active=HashSet::new();
        for (idx,level,owners) in &self.particle_volumes {
            let Some((r,_))=self.regions.get(*idx) else { continue };
            if r.flags&1!=0 {continue;}
            let Some((origin,rot))=self.region_frame(r) else{continue};
            // The region broadphase takes the level origin out; an attached
            // volume's transform is already in world coordinates.
            let p=rot.inverse()*(eye-origin-if r.parent.is_none(){*level}else{glam::Vec3::ZERO});
            if r.shapes.iter().any(|s|s.contains_with_margin(p,0.1)){active.extend(owners.iter().copied());}
        }
        active
    }

    /// Whether region `r` holds world point `at` (its category unchecked).
    fn holds_point(&self, r: &crate::trigger::Region, at: [f32; 3]) -> bool {
        let at = glam::Vec3::from_array(at);
        self.region_frame(r).is_some_and(|(origin, rotation)| r.contains_local(rotation.inverse() * (at - origin)))
    }

    fn region_frame(&self, region: &crate::trigger::Region) -> Option<(glam::Vec3, glam::Quat)> {
        let Some(parent) = region.parent else { return Some((glam::Vec3::ZERO, glam::Quat::IDENTITY)) };
        if self.entities.contains_key(&parent) && !self.visible.contains(&parent) { return None; }
        // sub_114738 -> sub_FAED8: a SimpleActor with a foreground physics
        // binding (virtual +0xc8, sub_F64B4) can carry a region on the body,
        // not on its animation AP. 0x3e76f4 installs the native FG joint
        // descriptor/mode 0x4000; sub_FAED8 uses its +0x20 joint and the
        // hierarchy inverse bind. bound_world is that same composed transform.
        // Unlike splines, these shape planes are already parent-local.
        if self.spawners.get(&parent).is_some_and(|s|s.process_type==sid("SimpleActor"))
            && let Some(frame)=self.entities.get(&parent).into_iter().flatten()
                .find_map(|id|self.ground.default_region_binding(*id))
        {
            let (_,q,t)=frame.to_scale_rotation_translation();
            return Some((t,q.normalize()));
        }
        let (origin, rotation) = World::locator(self, parent)?;
        Some((glam::Vec3::from_array(origin), glam::Quat::from_array(rotation).normalize()))
    }

    /// The transform carrying a spline's stored (level-frame) points with
    /// its parent: `parent now · parent spawner⁻¹`.
    fn spline_frame(&self, spline: &crate::nav::Spline) -> glam::Mat4 {
        let Some(parent) = spline.parent else { return glam::Mat4::IDENTITY };
        let (Some((t, q)), Some(s)) = (World::locator(self, parent), self.spawners.get(&parent)) else { return glam::Mat4::IDENTITY };
        let now = glam::Mat4::from_rotation_translation(glam::Quat::from_array(q).normalize(), glam::Vec3::from_array(t));
        let placed = glam::Mat4::from_rotation_translation(glam::Quat::from_array(s.rotation).normalize(), glam::Vec3::from_array(s.position));
        now * self.spline_parent_joint.get(&parent).copied().unwrap_or(glam::Mat4::IDENTITY) * placed.inverse()
    }

    /// The region property keyed "perch" supplies the *spline name*.
    /// Native 0x663e38 resolves that curve and 0x6624a4 evaluates its
    /// tangent on the moving parent. With angle "parallel", the default
    /// resting actor faces opposite that tangent. No broad seat/AABB test.
    fn parallel_perch_heading(&self, position: [f32;3]) -> Option<f32> {
        use crate::ss::Property;
        self.player_regions.iter().filter_map(|&i| {
            let (r,_)=self.regions.get(i)?;
            let property=|key|r.properties.iter().find_map(|(k,v)|match v{
                Property::Sid(id) if *k==key => Some(*id),
                _ => None,
            });
            let id=property(sid("perch"))?;
            if property(0x0ba2fd5e)!=Some(sid("parallel")) || self.inactive_splines.contains(&id){return None;}
            let s=self.splines.get(&id)?;
            let world=self.spline_frame(s);
            let p=glam::Vec3::from_array(position);
            let d=s.closest_distance(world.inverse().transform_point3(p));
            let (at,t)=s.at(d);let t=-world.transform_vector3(t);
            (t.x*t.x+t.z*t.z>1e-8).then_some((p.distance_squared(world.transform_point3(at)),id,t.x.atan2(t.z)))
        }).min_by(|a,b|a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_,_,heading)|heading)
    }

    fn nearest_pipe(&self, hands: glam::Vec3, radius: f32) -> Option<(u32, f32, glam::Vec3)> {
        self.splines.values().filter(|s| s.fixed_pipe() && !self.inactive_splines.contains(&s.id))
            .filter_map(|s| {
                let frame = self.spline_frame(s);
                let distance = s.closest_distance(frame.inverse().transform_point3(hands));
                let at = frame.transform_point3(s.at(distance).0);
                let gap = at.distance_squared(hands);
                (gap <= radius * radius).then_some((gap, s.id, distance, at))
            }).min_by(|a,b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_,id,d,at)| (id,d,at))
    }

    fn step_accessories(&mut self, dt:f32, world:&mut Vec<serde_json::Value>)->Result<()> {
        if self.accessories.is_empty(){return Ok(())}
        for t in self.leg_targets.values_mut(){t.clear_frame();}
        let mut poses=vec![];
        for (&id,(who,_,_)) in &self.accessories {
            if !self.visible.contains(who){continue}
            if let Some((t,r))=World::locator(self,*who){
                poses.push((id,glam::Mat4::from_rotation_translation(glam::Quat::from_array(r).normalize(),glam::Vec3::from_array(t))));
            }
        }
        for (id,pose) in poses {
            let (_,key,g)=self.accessories.get_mut(&id).unwrap();
            let lib=&self.accessory_rigs[key];
            let command=world.iter().rev().find(|w| w["id"]==id && w["op"]=="set_animation");
            // Controller and Ss layers have explicit, absolute times. If
            // no new layer was sent keep playing the last presentation.
            let joints=lib.evaluate(&mut g.tracks,command,dt)?;
            if let Some(t)=self.leg_targets.get_mut(&id) && t.enabled() {
                t.pose(pose,&joints,&lib.def.bind.iter().map(|m|m.inverse()).collect::<Vec<_>>());
            }
            for(name,edit) in g.step(dt,pose,&joints)?{
                let edit=edit.map(|m| {let (_,r,t)=m.to_scale_rotation_translation();
                    json!({"translation":t.to_array(),"rotation":r.normalize().to_array()})});
                world.push(json!({"op":"set_node_pose","id":id,"name":name,"pose":edit}));
            }
        }
        self.step_external_legs(dt,world)?;
        Ok(())
    }

    fn step_external_legs(&mut self,dt:f32,world:&mut Vec<serde_json::Value>)->Result<()> {
        let mut next=HashSet::new();
        if self.leg_targets.values().any(|v|v.enabled()) {
            let mut receivers=vec![];
            for (&id,(who,key,_)) in &self.leg_readers {
                let frame=if self.primary_spawner==Some(*who) {self.player_locator} else {World::locator(self,*who)};
                if self.visible.contains(who) && let Some((p,q))=frame {
                    receivers.push((id,key.clone(),glam::Mat4::from_rotation_translation(glam::Quat::from_array(q).normalize(),glam::Vec3::from_array(p))));
                }
            }
            for (id,key,m) in receivers {
                let lib=&self.leg_libraries[&key];
                let cmd=world.iter().rev().find(|w|w["op"]=="set_animation" && w["id"]==id);
                let joints=lib.evaluate(&mut self.leg_readers.get_mut(&id).unwrap().2,cmd,dt)?;
                let mut hits=vec![];
                for leg in crate::external_legs::legs(&lib.base,&joints,m).into_iter().flatten(){
                    let pos=leg.global[2].w_axis.truncate();let a=pos+glam::Vec3::Y*0.35;let b=a-glam::Vec3::Y;
                    self.leg_rays+=1;
                    let hit=self.leg_targets.iter().filter(|(target,_)|**target!=id).filter_map(|(_,t)|t.cast(a,b)).min_by(|a,b|a.0.total_cmp(&b.0));
                    let Some((t,n))=hit else{continue};
                    if self.ground.character_ray(a.to_array(),b.to_array()).is_some_and(|h|h.t<=t){continue}
                    let contact=a.lerp(b,t);
                    if let Some(edits)=leg.solve(contact+n*leg.rest_sole,n){hits.extend(edits);self.leg_contacts+=1;}
                }
                for (name,r) in hits {
                    next.insert((id,name.clone()));
                    world.push(json!({"op":"set_node_pose","id":id,"name":name,"pose":{"rotation":r.to_array()}}));
                }
            }
        }
        for (id,name) in self.leg_overrides.difference(&next){
            world.push(json!({"op":"set_node_pose","id":id,"name":name,"pose":null}));
        }
        self.leg_overrides=next;Ok(())
    }
    fn party_actor(&self, name: u32) -> u32 {
        self.agents.object_name(name)
    }
    fn set_visible(&mut self, name: u32, visible: bool) -> bool {
        let name = self.party_actor(name);
        let Some(ids) = self.entities.get(&name) else { return false };
        for id in ids {
            self.ops.push(json!({"op": "set_visible", "id": id, "visible": visible}));
        }
        if visible { self.visible.insert(name) } else { self.visible.remove(&name) }
    }
    fn light_frame(&self, locator: LightLocator) -> Option<([f32; 3], [f32; 4])> {
        match locator {
            LightLocator::Frame(position, rotation) => Some((position, rotation)),
            LightLocator::Joint { object, joint } => self.joint_locator(object, joint),
        }
    }

    /// sub_7AFB8 scans the active list newest first: recycle the first
    /// light behind the camera, otherwise the one farthest from the eye.
    fn evict_dynamic_light(&mut self) -> Option<u32> {
        let (eye, forward, _, _) = self.camera_view?;
        let eye = glam::Vec3::from_array(eye);
        let forward = glam::Vec3::from_array(forward);
        let (name, _, _, _) = self.lights.iter().map(|(&name, light)| {
            let (behind, distance) = match self.light_frame(light.locator) {
                Some((position, _)) => {
                    let delta = glam::Vec3::from_array(position) - eye;
                    (delta.dot(forward) < 0., delta.length_squared())
                }
                None => (true, 0.),
            };
            (name, behind, distance, light.order)
        }).max_by(|(_, behind_a, distance_a, order_a), (_, behind_b, distance_b, order_b)| {
            behind_a.cmp(behind_b).then_with(|| {
                if *behind_a { order_a.cmp(order_b) } else { distance_a.total_cmp(distance_b).then(order_a.cmp(order_b)) }
            })
        })?;
        let id = self.lights[&name].id;
        self.remove_dynamic_light(name);
        Some(id)
    }

    fn publish_lights(&mut self) {
        let mut lights = std::mem::take(&mut self.lights);
        for (&name, light) in &mut lights {
            let Some((position, rotation)) = self.light_frame(light.locator)
                .filter(|(position, rotation)| position.iter().chain(rotation).all(|value| value.is_finite()))
            else {
                // The native renderer retires a light when the attached
                // object's handle has gone away.
                if light.published.take().is_some() {
                    self.ops.push(json!({"op": "despawn", "id": light.id}));
                }
                continue;
            };
            // Locators look along local +Z; the shared spot emits along -Z.
            let rotation = glam::Quat::from_array(rotation);
            let length = rotation.length_squared();
            let orientation = if length.is_finite() && length > f32::MIN_POSITIVE {
                rotation.normalize()
            } else {
                glam::Quat::IDENTITY
            }
                * glam::Quat::from_rotation_y(std::f32::consts::PI);
            let (x, y, z) = orientation.to_euler(glam::EulerRot::XYZ);
            let transform = Transform {
                translation: position,
                rotation_degrees: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
                ..Default::default()
            };
            let outer = (light.cone * 0.5).clamp(0.1, 89.);
            let shape = if light.spot {
                LightShape::Spot { inner_degrees: outer * 0.9, outer_degrees: outer }
            } else {
                LightShape::Point
            };
            let spec = LightSpec {
                shape,
                color: light.color.map(|value| value.clamp(0., 1000.)),
                intensity: light.gain.clamp(0., 1e9),
                range: light.radius.clamp(0.01, 100_000.),
                falloff: Falloff::Exponent { exponent: 2.0 },
                enabled: light.enabled && light.radius > 0. && (!light.spot || (0. < light.cone && light.cone < 180.)),
                ..Default::default()
            };
            let id = light.id;
            if let Some((last_transform, last_spec)) = &light.published {
                if last_transform != &transform {
                    self.ops.push(json!({"op": "set_transform", "id": id, "transform": transform}));
                }
                if last_spec != &spec {
                    self.ops.push(json!({"op": "set_light", "id": id, "light": spec}));
                }
            } else {
                self.ops.push(json!({"op": "spawn", "entity": {"id": id, "name": format!("dynamic-light:{name:08x}"), "transform": transform, "light": spec}}));
            }
            light.published = Some((transform, spec));
        }
        lights.retain(|_, light| light.published.is_some());
        self.lights = lights;
    }

    /// Keep one agent per live NPC: created at its current locator when
    /// the NPC spawns, dropped when it dies or despawns.
    fn sync_agents(&mut self) {
        let live: Vec<u32> = self.npc_spawners.iter().copied().filter(|n| self.npc(*n) == Some(false)).collect();
        self.agents.agents.retain(|name, _| live.contains(name));
        for name in live {
            if !self.agents.agents.contains_key(&name) {
                if let Some((p, q)) = World::locator(self, name) {
                    let mut agent = crate::npc::Agent::new(p, q);
                    let archetype = match World::property(self, name, sid("archetype")) {
                        Some(Property::Str(a)) => sid(&a),
                        Some(Property::Sid(a)) => a,
                        _ => 0,
                    };
                    agent.archetype = archetype;
                    if self.party_spawners.contains(&name) {
                        agent.faction = Some(0);
                    }
                    if let Some((a, _, w)) = self.combat.as_ref().and_then(|c| c.npc_weapon(archetype)) {
                        agent.config.skills = a.granted_skills;
                        agent.max_hit_points = a.health.max(1) as f32;
                        agent.hit_points = agent.max_hit_points;
                        agent.gun.ammo = w.map_or(30, |w| w.clip.max(1));
                    }
                    self.agents.agents.insert(name, agent);
                    // Native spawn config +0x30 (NPC +0x17e4): 0x1e303c
                    // reads the authored intro; 0x1b5ef0 selects it over
                    // the default active/ambient entry animation.
                    if let Some(Property::Str(clip)) = World::property(self, name, 0x388f178a) {
                        World::animate(self, name, sid(&clip), &Default::default());
                    }
                }
            }
        }
    }

    fn update_rope_collision(&mut self) {
        self.rope_collision_until.retain(|name, until| {
            let disabled = self.now < *until && self.visible.contains(name);
            for id in self.entities.get(name).into_iter().flatten() {
                self.ground.enable_character_collision(*id, !disabled);
            }
            disabled
        });
    }

    fn limit_walk_step(&self, position: [f32; 3], step: glam::Vec3) -> glam::Vec3 {
        let Some(to) = self.walk_destination else { return step };
        let delta = to - glam::Vec3::from_array(position);
        step.clamp_length_max(glam::Vec2::new(delta.x, delta.z).length())
    }
    fn finish_walk_step(&mut self, position: [f32; 3]) {
        let Some(to) = self.walk_destination else { return };
        let delta = to - glam::Vec3::from_array(position);
        if glam::Vec2::new(delta.x, delta.z).length() <= 0.04 && delta.y.abs() <= 0.35 {
            self.walk_destination = None;
        }
    }
    fn advance_time(&mut self, real: f64, rate: f32) {
        self.now += (real - self.real_seconds).max(0.) * f64::from(rate);
        self.real_seconds = real;
    }

    /// Retail 0x559290 remaps only cover mode 5 to follow mode 1. Other
    /// camera sources never enter this path. 0x33b970 chooses cover profile,
    /// 0x33c0f8 builds its signed horizontal shoulder from the contact basis.
    fn off_balance_frame(&self,player:glam::Vec3)->Option<glam::Vec3>{
        let (id,until)=self.off_balance?;
        if (self.now*300.).round() as i64>until{return None;}
        let s=self.spawners.get(&id)?;
        let placed=|s:&scene::SpawnerRecord|glam::Mat4::from_rotation_translation(glam::Quat::from_array(s.rotation).normalize(),glam::Vec3::from_array(s.position));
        // Some spawners are pure locators, not drawable entities: their
        // parent's current frame still carries the original stored placement.
        let mut m=placed(s);let mut parent=s.parent.as_deref();let mut which=id;
        for _ in 0..16{
            if let Some(&p)=self.poses.get(&which){m=p*placed(self.spawners.get(&which)?).inverse()*m;break}
            let Some(s)=parent.and_then(|n|self.spawners.get(&sid(n))) else{break};
            which=sid(&s.name);parent=s.parent.as_deref();
        }
        // PPU 0x65bbb8: target = spawner position + 3m along its rotated +Z.
        (m.transform_point3(glam::Vec3::Z*3.)-player).try_normalize()
    }
    fn cover_camera_offset(&self, active: bool, settings: &crate::camera_settings::CameraSettings) -> glam::Vec3 {
        if !active || self.cover_camera_off_until.is_some_and(|end| (self.now*300.).round() as i64 <= end) {
            return glam::Vec3::ZERO;
        }
        let Some(c)=&self.player_cover_point else {return glam::Vec3::ZERO};
        let normal=glam::Vec3::new(c.direction.x,0.,c.direction.z).normalize_or_zero();
        let tangent=glam::Vec3::Y.cross(normal);
        let sign=match c.kind { 0|3=>1., 1|2=>-1., _=>return glam::Vec3::ZERO };
        tangent*(sign*settings.cover_side[usize::from(c.kind>=2)])
    }
    fn follow_settings(&self, mut base: crate::camera_settings::CameraSettings) -> crate::camera_settings::CameraSettings {
        if let Some((distance,fov))=self.named_follow {
            if let Some(d)=distance { base.distance=d; }
            if let Some(h)=fov { base.fov_h=h; }
        }
        if let Some((until, distance, fov)) = self.follow_profile
            && (self.now * 300.).round() as i64 <= until {
            base.distance = distance;
            base.fov_h = fov;
        }
        base
    }

    fn begin_camera_transition(&mut self,name:u32,seconds:f32){
        if self.camera==Some(name) { return; }
        // Keep a live outgoing locator on a moving prop. An overlapping
        // transition begins from its already-composited current view.
        let source=self.camera.filter(|id|self.camera_transition.is_none() && self.camera_semi.is_none() && self.named_follow.is_none() && self.spawners.contains_key(id) && self.directed_camera.is_none());
        self.camera_transition=self.camera_view.and_then(|(eye,f,u,v)|
            crate::camera_rail::Lens::from_axes(eye,f,u,v,SCREEN[0] as f32/SCREEN[1] as f32))
            .and_then(|base|crate::camera_rail::Transition::new(base,source,self.now,seconds));
    }
    fn apply_camera_transition(&mut self,view:&mut serde_json::Value){
        let Some(t)=self.camera_transition else{return};
        let weight=t.weight(self.now);
        if weight>=1.{self.camera_transition=None;return}
        let read=|k:&str|serde_json::from_value::<[f32;3]>(view[k].clone()).ok();
        let (Some(e),Some(target),Some(up),Some(v))=(read("eye"),read("target"),read("up"),view["fov_y_degrees"].as_f64())else{return};
        let aspect=SCREEN[0] as f32/SCREEN[1] as f32;
        let Some(to)=crate::camera_rail::Lens::from_axes(e,(glam::Vec3::from_array(target)-glam::Vec3::from_array(e)).to_array(),up,v as f32,aspect)else{return};
        let mut from=t.from;
        if let Some((p,r))=t.source.and_then(|s|World::locator(self,s)) {from.pos=p.into();from.rot=glam::Quat::from_array(r).normalize();}
        let out=from.between(to,weight);
        view["eye"]=json!(out.pos.to_array());view["target"]=json!((out.pos+out.rot*glam::Vec3::Z).to_array());
        view["up"]=json!((out.rot*glam::Vec3::Y).to_array());
        view["fov_y_degrees"]=json!(2.*((out.hfov.to_radians()*0.5).tan()/aspect).atan().to_degrees());
    }

    fn apply_script_camera(&mut self, view: &mut serde_json::Value) {
        // sub_353DD8 stores the locator. sub_352940 requests its application
        // by the camera update; the lens and clipping planes stay with the camera.
        if std::mem::take(&mut self.restore_camera_pending)
            && let Some((eye, forward, up)) = self.saved_camera_locator
        {
            view["eye"] = json!(eye);
            view["target"] = json!((glam::Vec3::from_array(eye) + glam::Vec3::from_array(forward)).to_array());
            view["up"] = json!(up);
        }
        if let Some(point) = self.camera_aim_point
            && let Ok(eye) = serde_json::from_value::<[f32; 3]>(view["eye"].clone())
            && glam::Vec3::from_array(eye).distance_squared(glam::Vec3::from_array(point)) > f32::EPSILON
        {
            view["target"] = json!(point);
        }
    }
    fn read_pad(&mut self, input: &InputFrame, sources: Option<&crysirror_core::service::InputSourcesFrame>) {
        self.pad = crate::pad::Pad::read_sources(&self.pad, input,sources);
        for (_, bit) in crate::pad::KEYS.iter().filter(|(_, v)| self.pad.pressed & v != 0) {
            let entry = self.pad_presses.entry(*bit).or_insert((f64::NEG_INFINITY, f64::NEG_INFINITY));
            *entry = (entry.1, self.now);
        }
    }

    /// Step the spline followers and place the objects that moved, facing
    /// along the spline.
    fn step_followers(&mut self, seconds: f32) {
        struct Splines<'a>(&'a Stage);
        impl crate::follow::Track for Splines<'_> {
            fn length(&self, spline: u32) -> Option<f32> {
                self.0.splines.get(&spline).map(|s| s.length())
            }
            fn project(&self, spline: u32, object: u32) -> Option<f32> {
                let (p, _) = World::locator(self.0, object)?;
                World::spline_distance(self.0, spline, p)
            }
        }
        if self.followers.objects.is_empty() && self.followers.movers.is_empty() {
            return;
        }
        let mut followers = std::mem::take(&mut self.followers);
        let moved = followers.step(seconds, &Splines(self));
        for name in moved {
            let Some((Some(spline), distance)) = followers.objects.get(&name).map(|f| (f.spline, f.distance)) else { continue };
            let Some((p, t)) = World::spline_at(self, spline, distance) else { continue };
            let q = glam::Quat::from_rotation_arc(glam::Vec3::Z, glam::Vec3::from_array(t).normalize_or(glam::Vec3::Z));
            World::place(self, name, p, q.to_array());
        }
        self.followers = followers;
    }

    /// An event for a native process; hints keep activations (any event
    /// but `deactivate`/`off`/`kill` turns them on).
    fn native_event(&mut self, target: u32, event: u32) {
        let (on, off) = (event == sid("turn-on"), event == sid("turn-off"));
        if self.spawners.get(&target).is_some_and(|s| s.process_type == TYPE_HINT) {
            if on {
                self.hint_on.insert(target);
            } else if off {
                self.hint_on.remove(&target);
                if let Some(e) = self.spawners.get(&target).and_then(|s| s.properties.iter().find(|(k, _)| *k == sid("message-type"))).and_then(|(_, v)| match v {
                    crate::ss::Property::Str(s) => Some(sid(s)),
                    _ => None,
                }) {
                    self.release_owned_hint(e,target);
                }
            } else if event == sid("reset") {
                self.hints.remove(&target);
            }
        }
        // Script dynamic lights switch with turn-on / turn-off.
        if let Some(light) = self.lights.get_mut(&target) {
            if on || off {
                light.enabled = on;
            }
        }
        if event == sid("disable-object-features") {
            self.featureless.insert(target);
        } else if event == sid("enable-object-features") {
            self.featureless.remove(&target);
        }
    }

    fn release_owned_hint(&mut self, element:u32, source:u32) {
        if self.hint_owner.get(&element)==Some(&source) {
            self.hint_owner.remove(&element);
            self.hud_active.remove(&element);
            self.hud_text.remove(&element);
        }
    }
    fn publish_owned_hint(&mut self,element:u32,source:u32,message:u32,until:f64){
        self.hint_owner.insert(element,source);
        self.hud_active.insert(element,until);
        self.hud_text.insert(element,message);
    }
    /// Run the `Hint` spawners: while the condition holds (the player in
    /// the hint's region, or always without one), show the message after
    /// `on-timer`, then again every `repeat-time` up to `repeat-count`.
    fn step_hints(&mut self) {
        if self.player_locator.is_none() {
            return;
        }
        // Hints are processes without art: every loaded one runs.
        let hints: Vec<(u32, SpawnerRecord)> = self.spawners.iter().filter(|(_, s)| s.process_type == TYPE_HINT).map(|(n, s)| (*n, s.clone())).collect();
        for (name, s) in hints {
            let prop = |k: &str| s.properties.iter().find(|(t, _)| *t == sid(k)).map(|(_, v)| v.clone());
            let num = |k: &str, d: f32| match prop(k) {
                Some(crate::ss::Property::Float(f)) => f,
                Some(crate::ss::Property::Int(i)) => i as f32,
                _ => d,
            };
            let text = |k: &str| match prop(k) {
                Some(crate::ss::Property::Str(s)) if !s.is_empty() => Some(s),
                _ => None,
            };
            let (Some(element), Some(message)) = (text("message-type"), text("message")) else {
                if self.hints.insert(name, HintState { shown: u32::MAX, ..Default::default() }).is_none() {
                    self.log(format!("hint {}: no message-type/message", s.name));
                }
                continue;
            };
            let region = s.properties.iter().find_map(|(_, v)| match v {
                crate::ss::Property::Str(n) => self.regions.iter().find(|(r, _)| &r.name == n).map(|(r, _)| r.id),
                _ => None,
            });
            // A hint with a region holds while the player is inside; one
            // without waits for a script event.
            let holds = match region {
                Some(r) => World::in_region(self, sid("player"), r),
                None => self.hint_on.contains(&name),
            };
            if !self.hints.contains_key(&name) {
                let strs: Vec<String> = s.properties.iter().filter_map(|(k, v)| match v {
                    crate::ss::Property::Str(t) => Some(format!("{k:08x}={t}")),
                    _ => None,
                }).collect();
                self.log(format!("hint {} element {element} message {message} region {region:?} on-timer {} strings {strs:?}", s.name, num("on-timer", 0.)));
            }
            let now = self.now;
            let state = self.hints.entry(name).or_default();
            if !holds {
                if num("off-leave-region", 0.) != 0. || state.shown == 0 {
                    *state = HintState::default();
                    if num("off-leave-region", 0.) != 0. {
                        self.release_owned_hint(sid(&element),name);
                    }
                }
                continue;
            }
            let since = *state.since.get_or_insert(now);
            let count = num("repeat-count", -1.);
            // dpad-activate is the optional separate button prompt (A556C,
            // +0xa5); it does not gate the tutorial text or its inline glyphs.
            let due = if state.shown == 0 {
                now - since >= f64::from(num("on-timer", 0.))
            } else {
                now >= state.next && (count < 0. || (state.shown as f32) <= count)
            };
            if !due {
                continue;
            }
            let first = state.shown == 0;
            state.shown += 1;
            state.next = now + f64::from(num("repeat-time", 30.));
            let seconds = num(if first { "display-time-initial" } else { "display-time-repeat" }, 5.);
            let element = sid(&element);
            self.publish_owned_hint(element,name,sid(&message),now + f64::from(seconds.max(0.5)));
            self.log(format!("hint {}: {message} on {element:#010x} for {seconds:.1} s at {now:.1}", s.name));
            if first {
                if let Some(vox) = text("vox") {
                    let speaker = text("vox-speaker").map_or(sid("player"), |s| sid(&s));
                    World::say(self, speaker, sid(&vox));
                }
            }
        }
    }

    /// Grenades land after their flight and explode.
    fn step_grenades(&mut self, seconds: f32) {
        for g in &mut self.grenades {
            g.eta -= seconds.clamp(0., 0.25);
        }
        let (landed, flying): (Vec<_>, Vec<_>) = std::mem::take(&mut self.grenades).into_iter().partition(|g| g.eta <= 0.);
        self.grenades = flying;
        for g in landed {
            World::spawn_explosion(self, sid("gren-explosion-01"), g.to, [0., 0., 0., 1.]);
            self.blasts.push(g.to);
        }
    }

    fn step_vehicles(&mut self, seconds: f32) {
        let mut vehicles = std::mem::take(&mut self.vehicles);
        for (&name, v) in &mut vehicles.vehicles {
            let before = (v.position, v.yaw);
            let locate = |o: u32| World::locator(self, o).map(|(p, _)| p);
            let spline = |s: u32, d: f32| World::spline_at(self, s, d).map(|(p, _)| (p, self.splines.get(&s).map_or(0., |s| s.length())));
            v.step(seconds, &locate, &spline);
            // Muzzle flashes and impacts (effect choices are not native:
            // the shells' explosion records are not decoded).
            for m in std::mem::take(&mut v.muzzles) {
                World::spawn_particles(self, sid("tank-cannon-muzzleflash-03"), m, [0., 0., 0., 1.]);
            }
            for (p, _) in std::mem::take(&mut v.impacts) {
                World::spawn_explosion(self, sid("gren-explosion-01"), p, [0., 0., 0., 1.]);
                self.blasts.push(p);
            }
            if (v.position, v.yaw) != before {
                let q = glam::Quat::from_rotation_y(v.yaw);
                self.poses.insert(name, glam::Mat4::from_rotation_translation(q, glam::Vec3::from_array(v.position)));
                for e in self.entities.get(&name).into_iter().flatten() {
                    self.ops.push(json!({"op": "set_transform", "id": e, "transform": {"translation": v.position, "rotation_degrees": [0.0, v.yaw.to_degrees(), 0.0], "scale": [1.0, 1.0, 1.0]}}));
                }
            }
        }
        self.vehicles = vehicles;
    }

    /// Step the agents' orders and move their objects.
    fn step_agents(&mut self, seconds: f32) {
        self.sync_agents();
        let before: Vec<(u32, [f32; 3], f32)> = self.agents.agents.iter().map(|(n, a)| (*n, a.position, a.yaw)).collect();
        self.agents.step(seconds);
        // Patrols: unaware agents without an order walk their route's
        // spline back and forth at walking speed.
        let walk = crate::npc::Motion::Walk.speed() * seconds.clamp(0., 0.25);
        let patrols: Vec<(u32, u32, f32, f32)> = self.agents.agents.iter()
            .filter(|(_, a)| a.order.is_none() && a.bound.is_none() && !a.in_combat())
            .filter_map(|(n, a)| a.patrol.map(|(r, d, dir)| (*n, r, d, dir)))
            .collect();
        for (name, route, distance, dir) in patrols {
            let Some(length) = self.splines.get(&route).map(|s| s.length()) else { continue };
            let (mut d, mut dir) = (distance + walk * dir, dir);
            if d >= length || d <= 0. {
                dir = -dir;
                d = d.clamp(0., length);
            }
            let Some((p, t)) = World::spline_at(self, route, d) else { continue };
            if let Some(a) = self.agents.get_mut(name) {
                a.position = p;
                let f = glam::Vec3::from_array(t) * dir;
                if f.x * f.x + f.z * f.z > 1e-6 {
                    a.yaw = f.x.atan2(f.z);
                }
                a.speed = crate::npc::Motion::Walk.speed();
                a.patrol = Some((route, d, dir));
            }
        }
        for (name, position, yaw) in before {
            let Some(agent) = self.agents.get(name) else { continue };
            if agent.position == position && agent.yaw == yaw {
                continue;
            }
            let (t, q) = (glam::Vec3::from_array(agent.position), glam::Quat::from_rotation_y(agent.yaw));
            self.poses.insert(name, glam::Mat4::from_rotation_translation(q, t));
            for e in self.entities.get(&name).into_iter().flatten() {
                self.ops.push(json!({"op": "set_transform", "id": e, "transform": {"translation": t.to_array(), "rotation_degrees": [0.0, agent.yaw.to_degrees(), 0.0], "scale": [1.0, 1.0, 1.0]}}));
            }
        }
    }

    fn vox_speaker_keys(&self, speaker: u32) -> Vec<u32> {
        // The speaker's character keys the track: the player is Drake;
        // other speakers by their art group (`soldier-a`, `elena`, …).
        let mut keys = Vec::new();
        if speaker == sid("player") {
            keys.push(sid("drake"));
        }
        if let Some(art) = self.spawners.get(&self.party_actor(speaker)).and_then(|s| s.art_group.as_deref()) {
            keys.push(sid(art));
            keys.extend(art.rsplit_once('-').map(|(head, _)| sid(head)));
        }
        keys
    }

    fn log(&mut self, line: String) {
        // Optional continuity evidence across checkpoint resets, whose scene
        // logs are individually bounded. No extra game updates or file writes.
        static TRACE:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
        if *TRACE.get_or_init(||std::env::var_os("ND_TRACE_TRAIN_ROUTE").is_some())
            && ["task ","task change","player state ","player cinematic handoff","region enter ","animate ","pull-up event","camera ","camera release","death","fall to death"].iter().any(|p|line.starts_with(p)){
            eprintln!("train-route {:.3} {line}",self.now);
        }
        static TRACE_FX:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
        if *TRACE_FX.get_or_init(||std::env::var_os("ND_TRACE_PARTICLE_LOAD").is_some()) && line.contains("particle"){eprintln!("particle-log {line}");}
        if self.log.len() >= MAX_LOG {
            self.log.remove(0);
        }
        self.log.push(line);
    }
}

impl World for Stage {
    fn real_seconds(&self) -> f64 { self.real_seconds }
    fn now(&self) -> f64 {
        self.now
    }
    fn print(&mut self, text: &str) {
        self.log(format!("print: {text}"));
    }
    fn level_spawned(&self, level: u32) -> bool {
        self.levels.contains(&level)
    }
    fn object_spawned(&self, name: u32) -> bool {
        if name == sid("player") && self.player_locator.is_some() { return true }
        let name = self.party_actor(name);
        if self.spawners.get(&name).is_some_and(|s|s.process_type==sid("PartSpawner") && s.flags&NO_AUTO_BIRTH!=0) {
            // Emitter templates exist for the camera manager, even if no
            // process has yet been spawned by the director.
            return self.script_part_spawners.contains(&name);
        }
        self.party_spawners.contains(&name) || self.visible.contains(&name)
    }
    fn spawn(&mut self, name: u32) -> bool {
        let name = self.party_actor(name);
        if self.spawners.get(&name).is_some_and(|s|s.process_type==sid("PartSpawner")) {
            // spawn-entity → 0x150674 → 0x150008 → 0x80e00 creates the
            // named spawner directly, independently of 0x76bc28 camera links.
            self.script_part_spawners.insert(name);
            self.visible.insert(name);
            return true;
        }
        if self.spawners.contains_key(&name) && self.agents.party_roles.values().any(|&s| s == name) { self.party_spawners.insert(name); }
        if !self.visible.contains(&name) && self.detached_platforms.remove(&name) {
            self.poses.remove(&name);
        }
        self.set_visible(name, true);
        self.spawners.contains_key(&name)
    }
    fn kill(&mut self, name: u32) -> bool {
        let name = self.party_actor(name);
        if self.spawners.get(&name).is_some_and(|s|s.process_type==sid("PartSpawner")) {
            self.script_part_spawners.remove(&name);
            return self.visible.remove(&name);
        }
        let party = self.party_spawners.remove(&name);
        let killed = self.set_visible(name, false) || party;
        if killed {
            *self.binding_generations.entry(name).or_default() += 1;
            self.predicted_bindings.remove(&name);
            for &id in self.entities.get(&name).into_iter().flatten(){self.ground.predict_bound_motion(id,false);}
            self.frozen_nonphysical_bindings.remove(&name);
            for &id in self.entities.get(&name).into_iter().flatten() {self.ground.freeze_nonphysical_binding(id,false);}
        }
        killed
    }
    fn npc(&self, name: u32) -> Option<bool> {
        let name = self.party_actor(name);
        (self.npc_spawners.contains(&name) && self.visible.contains(&name)).then(|| self.npc_dead.contains(&name))
    }
    fn npc_killed(&self, name: u32) -> bool {
        let name = self.party_actor(name);
        self.npc_dead.contains(&name)
    }
    fn npc_die(&mut self, name: u32) -> bool {
        let name = self.party_actor(name);
        if self.npc(name).is_some() && self.npc_dead.insert(name) {
            self.npc_death_events.push(name);
            true
        } else { false }
    }
    fn npc_alive_count(&self) -> u32 {
        self.npc_spawners.iter().filter(|n| self.npc(**n) == Some(false)).count() as u32
    }
    fn external_leg_contact(&mut self,who:u32,on:bool) {
        let who=self.party_actor(who);
        if let Some(ids)=self.entities.get(&who) {
            for id in ids {if let Some(t)=self.leg_targets.get_mut(id){t.allow(on);}}
        }
    }
    fn secondary_gadgetry(&mut self, who:u32, enabled:bool) {
        let who=self.party_actor(who);
        for (_,(_,_,g)) in self.accessories.iter_mut().filter(|(_,v)|v.0==who) {g.set_enabled(enabled);}
    }
    fn reset_primary_actor(&mut self) {
        // Both 0x576428 and get-player (0x575744) check the exact same
        // live process handle + incarnation, not its static spawn record.
        if self.player_locator.take().is_none(){return;}
        self.primary_destroyed=true;
        if let Some(spawner)=self.primary_spawner.take(){
            self.set_visible(spawner,false);
            self.animations.remove(&spawner);
        }
        self.animations.remove(&sid("player"));
        self.player_regions.clear();
        self.player_requests.clear();
        self.player_support=None;
        self.player_speed=None;
        self.walk_destination=None;
    }
    fn joint_locator(&self, object: u32, joint: u32) -> Option<([f32; 3], [f32; 4])> {
        let object = self.party_actor(object);
        let local = *self.joints.get(&object)?.get(&joint)?;
        let (t, q) = World::locator(self, object)?;
        let m = glam::Mat4::from_rotation_translation(glam::Quat::from_array(q).normalize(), glam::Vec3::from_array(t)) * local;
        let (_, r, p) = m.to_scale_rotation_translation();
        Some((p.to_array(), r.normalize().to_array()))
    }
    fn add_dynamic_light(&mut self, name: u32, locator: LightLocator, radius: f32, cone: f32, enabled: bool) {
        if !light_input_is_finite(locator, radius, cone) {
            return;
        }
        if let Some(light) = self.lights.get_mut(&name) {
            // Direct add leaves the attachment flag of a reused record
            // intact. update-dynamic-light explicitly clears it.
            if !matches!(light.locator, LightLocator::Joint { .. }) || matches!(locator, LightLocator::Joint { .. }) {
                light.locator = locator;
            }
            light.radius = radius;
            light.color = [1.; 3];
            light.spot = cone != 0.;
            light.cone = cone;
            light.enabled = enabled;
            return;
        }
        let id = DYNAMIC_LIGHT_IDS.into_iter().find(|id| self.lights.values().all(|light| light.id != *id))
            .or_else(|| self.evict_dynamic_light());
        if let Some(id) = id {
            self.light_order += 1;
            self.lights.insert(name, DynamicLight {
                id, order: self.light_order, locator, radius, color: [1.; 3], gain: 1., spot: cone != 0., cone, enabled, published: None,
            });
        } else {
            self.log(format!("dynamic-light {name:08x}: light pool full"));
        }
    }
    fn update_dynamic_light(&mut self, name: u32, locator: LightLocator, radius: f32, cone: f32) {
        if !light_input_is_finite(locator, radius, cone) {
            return;
        }
        if let Some(light) = self.lights.get_mut(&name) {
            light.locator = locator;
            light.radius = radius;
            light.color = [1.; 3];
            light.cone = cone;
        }
    }
    fn dynamic_light_color(&mut self, name: u32, color: [f32; 3], gain: f32) -> bool {
        if !gain.is_finite() || !color.iter().all(|value| value.is_finite()) {
            return false;
        }
        let Some(light) = self.lights.get_mut(&name) else { return false };
        light.color = color;
        light.gain = gain;
        true
    }
    fn set_instance_param(&mut self, object: u32, vector: usize, component: usize, value: f32) -> bool {
        if !self.entities.contains_key(&object) || vector > 3 || component > 3 {
            return false;
        }
        self.instance_params.entry(object).or_default()[vector][component] = value;
        true
    }
    fn set_instance_vector(&mut self, object: u32, vector: usize, value: [f32; 4]) -> bool {
        if !self.entities.contains_key(&object) || vector > 3 {
            return false;
        }
        self.instance_params.entry(object).or_default()[vector] = value;
        true
    }
    fn on_screen(&self, point: [f32; 3]) -> bool {
        let Some((eye, forward, up, fov)) = self.camera_view else { return false };
        let (f, u) = (glam::Vec3::from_array(forward).normalize_or(glam::Vec3::Z), glam::Vec3::from_array(up));
        let r = f.cross(u).normalize_or(glam::Vec3::X);
        let u = r.cross(f);
        let d = glam::Vec3::from_array(point) - glam::Vec3::from_array(eye);
        let z = d.dot(f);
        if z <= 0.01 {
            return false;
        }
        let t = (fov.to_radians() * 0.5).tan();
        let aspect = SCREEN[0] as f32 / SCREEN[1] as f32;
        (d.dot(r) / z).abs() <= t * aspect && (d.dot(u) / z).abs() <= t
    }
    fn set_water_offset(&mut self, name: u32, offset: [f32; 3]) -> bool {
        let Some(s) = self.spawners.get(&name) else { return false };
        let q = glam::Quat::from_array(s.rotation).normalize();
        let t = glam::Vec3::from_array(s.position) + glam::Vec3::from_array(offset);
        self.poses.insert(name, glam::Mat4::from_rotation_translation(q, t));
        let (x, y, z) = q.to_euler(glam::EulerRot::XYZ);
        for e in self.entities.get(&name).into_iter().flatten() {
            self.ops.push(json!({"op": "set_transform", "id": e, "transform": {"translation": t.to_array(), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]}}));
        }
        true
    }
    fn spawn_particles(&mut self, group: u32, position: [f32; 3], rotation: [f32; 4]) -> u32 {
        self.next_particle_handle += 1;
        // Handles live in their own range, apart from name `StringId`s
        // only by convention.
        let handle = 0x5000_0000 | self.next_particle_handle;
        self.particle_requests.push(crate::ss::ParticleRequest::Spawn { handle, group, position, rotation });
        handle
    }
    fn kill_particles(&mut self, handle: u32) {
        self.particle_requests.push(crate::ss::ParticleRequest::Kill { handle });
    }
    fn remove_dynamic_light(&mut self, name: u32) {
        if let Some(light) = self.lights.remove(&name).filter(|light| light.published.is_some()) {
            self.ops.push(json!({"op": "despawn", "id": light.id}));
        }
    }
    fn object_type(&self, name: u32) -> Option<u32> {
        let name = self.party_actor(name);
        self.spawners.get(&name).map(|s| s.process_type)
    }
    fn player_state(&self) -> Option<u32> {
        self.player_state
    }
    fn properties(&self, spawner: u32, prop: u32) -> Vec<Property> {
        let spawner = self.party_actor(spawner);
        self.spawners.get(&spawner).map(|s| s.properties.iter().filter(|(k, _)| *k == prop).map(|(_, v)| v.clone()).collect()).unwrap_or_default()
    }
    fn place(&mut self, name: u32, position: [f32; 3], rotation: [f32; 4]) {
        let name = self.party_actor(name);
        let q = glam::Quat::from_array(rotation).normalize();
        let t = glam::Vec3::from_array(position);
        self.poses.insert(name, glam::Mat4::from_rotation_translation(q, t));
        if let Some(agent) = self.agents.get_mut(name) {
            agent.position = position;
            let f = q * glam::Vec3::Z;
            agent.yaw = f.x.atan2(f.z);
        }
        let (x, y, z) = q.to_euler(glam::EulerRot::XYZ);
        for e in self.entities.get(&name).into_iter().flatten() {
            self.ops.push(json!({"op": "set_transform", "id": e, "transform": {"translation": position, "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]}}));
        }
    }
    fn sync_mp_voices(&mut self, voices: crate::vox::VoxTable) {
        self.mp_vox=Some(Arc::new(voices));
    }
    fn preroll_speech(&mut self, speaker: u32, id: u32) {
        if let Some(lines) = self.mp_vox.as_ref().filter(|t| t.vox.contains_key(&id)).or(self.vox.as_ref()).and_then(|t| t.track_lines(id, &self.vox_speaker_keys(speaker))) {
            for line in lines.iter().take(16) {
                if self.speech_prerolls.len() < 64 && !self.speech_prerolls.contains(line) { self.speech_prerolls.push(line.clone()); }
            }
        }
    }
    fn say(&mut self, speaker: u32, id: u32) -> bool {
        let Some(table) = self.mp_vox.as_ref().filter(|t|t.vox.contains_key(&id)).or(self.vox.as_ref()).cloned() else { return false };
        let keys = self.vox_speaker_keys(speaker);
        self.speech_pick = self.speech_pick.wrapping_add(1);
        let Some(line) = table.line(id, &keys, self.speech_pick) else { return false };
        self.speech_requests.push((speaker, line.to_owned()));
        self.speaking.insert(speaker, f64::INFINITY);
        true
    }
    fn play_sound(&mut self, id: u32, at: crate::ss::sound_natives::SoundAt, volume: f32, pitch: f32) -> u32 {
        let Some(name) = self.sounds.as_ref().and_then(|t| t.names.get(&id)).cloned() else {
            self.log(format!("sound {id:#010x}: no audio.bin record"));
            return 0;
        };
        self.next_sound = self.next_sound.wrapping_add(1).max(1);
        let handle = 0x5300_0000 | (self.next_sound & 0x00ff_ffff);
        self.sound_requests.push((handle, name, at, volume, pitch));
        handle
    }
    fn stop_sound(&mut self, handle: u32) {
        self.sound_requests.retain(|r| r.0 != handle);
        self.sound_stops.push(handle);
    }
    fn request_audio_rain(&mut self, level: i32) { self.audio_rain.request(level); }
    fn set_mixer(&mut self, mixer: u32) {
        self.mixer = Some(mixer);
    }
    fn speaking(&self, speaker: u32) -> bool {
        self.speaking.get(&speaker).is_some_and(|end| self.real_seconds < *end)
    }
    fn stop_speaking(&mut self, speaker: u32) {
        self.speaking.remove(&speaker);
        self.speech_requests.retain(|(s, _)| *s != speaker);
        self.speech_stops.push(speaker);
    }
    /// The explosion's particle group (named like the explosion type) at
    /// the frame and a camera shake scaled by distance; damage and
    /// physics impulses are not applied.
    fn spawn_explosion(&mut self, kind: u32, position: [f32; 3], rotation: [f32; 4]) {
        self.log(format!("explosion {kind:#010x} at {position:?}"));
        let handle = World::spawn_particles(self, kind, position, rotation);
        self.transient_effects.push((handle, self.now + EXPLOSION_EFFECT_SECONDS));
        let near = self.camera_eye.map_or(f32::INFINITY, |e| glam::Vec3::from_array(e).distance(glam::Vec3::from_array(position)));
        if near < 40. {
            World::camera_shake(self, crate::ss::object_natives::Shake::Procedural { amount: (1. - near / 40.) * 2. });
        }
    }
    fn set_render_settings(&mut self, choice: Option<(u32, Option<(u32, f32)>)>) {
        self.render_override = choice;
    }
    fn frame_seconds(&self) -> f32 {
        self.frame_seconds
    }
    fn display_hud(&mut self, name: Option<u32>) {
        match name {
            // Repeated by scripts each frame: held a few frames.
            Some(n) => {
                self.hud_active.insert(n, self.now + 0.3);
            }
            None => {
                let key=sid("*hud-hint*");
                self.hint_owner.remove(&key);
                self.hud_active.remove(&key);
            }
        }
    }
    fn show_message(&mut self, id: u32, text: u32, element: u32) {
        self.hint_owner.remove(&element);
        self.hud_active.insert(element, f64::INFINITY);
        self.hud_text.insert(element, text);
        self.shown_messages.insert(id, element);
    }
    fn hide_message(&mut self, id: u32) {
        if let Some(element) = self.shown_messages.remove(&id) {
            self.hud_active.remove(&element);
            self.hud_text.remove(&element);
        }
    }
    fn message(&mut self, id: u32) {
        self.log(format!("message {id:#010x}"));
    }
    /// Hides every spawned breakable (process type `Breakable`).
    fn kill_all_breakables(&mut self) {
        let breakables: Vec<u32> = self.spawners.iter().filter(|(_, s)| s.process_type == 0x8b7d_6f1a).map(|(n, _)| *n).collect();
        for name in breakables {
            if self.visible.contains(&name) {
                World::kill(self, name);
            }
        }
    }
    fn nav_block(&mut self, name: u32, block: bool) -> bool {
        let Some((p, _)) = World::locator(self, name) else { return false };
        self.navigation.set_blocked(glam::Vec3::from_array(p), block);
        true
    }
    /// Cover points within 2 m of the object's locator stand for the
    /// ones its collision generated (the level corners carry no owner).
    fn object_cover(&mut self, name: u32, enabled: bool) -> bool {
        if World::locator(self, name).is_none() {
            return false;
        }
        if enabled { self.cover_removed.remove(&name) } else { self.cover_removed.insert(name) };
        true
    }
    fn enable_action_pack(&mut self, ap: u32, enabled: bool) {
        if enabled { self.disabled_aps.remove(&ap) } else { self.disabled_aps.insert(ap) };
    }
    fn make_inert(&mut self, name: u32) -> bool {
        if !self.entities.contains_key(&name) && !self.spawners.contains_key(&name) {
            return false;
        }
        self.inert.insert(name);
        self.animations.remove(&name);
        true
    }
    fn look_at(&mut self, character: u32, target: Option<(u32, u32, u32)>) {
        match target {
            Some(t) => self.look_at.insert(character, t),
            None => self.look_at.remove(&character),
        };
    }
    /// Recorded per object; the shared scene has no per-node visibility
    /// for the entity's model, so the mesh stays drawn.
    fn set_mesh_visible(&mut self, object: u32, mesh: u32, visible: bool) -> bool {
        if !self.entities.contains_key(&object) {
            return false;
        }
        let hidden = self.hidden_meshes.entry(object).or_default();
        if visible { hidden.remove(&mesh) } else { hidden.insert(mesh) };
        true
    }
    fn camera_shake(&mut self, shake: crate::ss::object_natives::Shake) {
        use crate::ss::object_natives::{GRENADE_SHAKE_CLIP, Shake};
        match shake {
            Shake::Stop => self.shake = None,
            // Amplitude of the procedural shake (not native: the shake
            // record's parameters are runtime-built by `sub_364890`).
            Shake::Procedural { amount } => self.shake = Some((0.05 * amount.clamp(0., 10.), self.now)),
            Shake::Grenade { amount } => {
                if amount > 0. {
                    World::camera_animation(self, GRENADE_SHAKE_CLIP, GRENADE_SHAKE_CLIP, 0.);
                }
            }
        }
    }
    fn set_collision_layer(&mut self, object: u32, layer: u32) -> bool {
        if !self.entities.contains_key(&object) {
            return false;
        }
        self.collision_layers.insert(object, layer);
        true
    }
    fn stop_animation(&mut self, object:u32, selector:u32) {
        let object=self.party_actor(object);
        if self.animations.get(&object).is_some_and(|a|stop_selects_animation(selector,a.options.track)) {
            self.animations.remove(&object);
        }
    }
    fn set_animation_speed(&mut self, object: u32, speed: f32) -> bool {
        let object = self.party_actor(object);
        if !self.entities.contains_key(&object) && object != sid("player") {
            return false;
        }
        let speed = if speed.is_finite() { speed.max(0.) } else { 1. };
        self.animation_speeds.insert(object, speed);
        let now = self.now;
        if let Some(a) = self.animations.get_mut(&object) {
            // Keep the played time continuous across the change.
            a.base = a.elapsed(now);
            a.start = now;
            a.speed = speed;
        }
        true
    }
    fn activate_spline(&mut self, spline: u32, active: bool) -> bool {
        if !self.splines.contains_key(&spline) {
            return false;
        }
        if active { self.inactive_splines.remove(&spline) } else { self.inactive_splines.insert(spline) };
        true
    }
    fn kill_player(&mut self, ragdoll: bool, death_camera: bool, delay: f32) {
        self.log(format!("kill-player-no-anim ragdoll={ragdoll} death-cam={death_camera} delay={delay}"));
        self.player_killed = Some((ragdoll, death_camera, delay));
        self.controls = Some(false);
    }
    /// Objects present their bind pose outside script clips, whose
    /// evaluated joints the stage does not keep: a known joint is at its
    /// bind rotation.
    fn joint_bind_angle(&self, object: u32, joint: u32) -> Option<f32> {
        self.joints.get(&object)?.get(&joint).map(|_| 0.)
    }
    fn agents(&mut self) -> Option<&mut crate::npc::Agents> {
        self.sync_agents();
        Some(&mut self.agents)
    }
    fn agents_ref(&self) -> Option<&crate::npc::Agents> {
        Some(&self.agents)
    }
    fn vehicles(&mut self) -> Option<&mut crate::vehicle::Vehicles> {
        Some(&mut self.vehicles)
    }
    fn followers(&mut self) -> Option<&mut crate::follow::Followers> {
        Some(&mut self.followers)
    }
    fn followers_ref(&self) -> Option<&crate::follow::Followers> {
        Some(&self.followers)
    }
    fn spline_length(&self, spline: u32) -> Option<f32> {
        self.splines.get(&spline).map(|s| s.length())
    }
    fn closest_spline(&self, point: [f32; 3]) -> Option<(u32, f32)> {
        let mut best: Option<(f32, u32, f32)> = None;
        for (&name, s) in &self.splines {
            let d = World::spline_distance(self, name, point).unwrap_or(0.);
            let Some((p, _)) = World::spline_at(self, name, d) else { continue };
            let off = glam::Vec3::from_array(p).distance(glam::Vec3::from_array(point));
            if off <= 2. && best.is_none_or(|b| off < b.0) && s.length() > 0. {
                best = Some((off, name, d));
            }
        }
        best.map(|(_, s, d)| (s, d))
    }
    fn player_ground_snow_contacts(&self) -> Result<u32> {
        if !self.ground.has_snow_receiver { return Ok(0); }
        let excluded = ["WaterfallDeath", "DeadInWater", "WaterDeath", "Death", "Edge",
                        "EdgeAim", "EdgeAimNew", "PeekOver", "Jump"];
        if self.player_state.is_some_and(|s| excluded.iter().any(|k|sid(k)==s)) { return Ok(0); }
        let (Some(pose),Some((pos,rot)))=(&self.foot_pose,self.player_locator) else {return Ok(0)};
        let to_world=glam::Mat4::from_rotation_translation(glam::Quat::from_array(rot),glam::Vec3::from_array(pos));
        let joints=pose.snow_joints();
        let mut mask=0;
        for (i,p) in crate::snow_contact::PROBES.iter().enumerate() {
            let [Some(a),Some(b)]=p.joints.map(|j|joints[j]) else {continue};
            let c=to_world.transform_point3(a.lerp(b,p.lerp));
            if self.ground.sphere_cast(c,-glam::Vec3::Y*0.05,p.radius)?
                    .is_some_and(|h| h.pat & crate::collision::PAT_SNOW != 0) {mask|=1<<i;}
        }
        Ok(mask)
    }
    fn player_ankles(&self) -> Option<[glam::Vec3; 2]> {
        self.foot_pose.as_ref()?.sample()
    }
    fn player_clip(&self, clip: u32) -> Option<&crate::player::ClipInfo> {
        self.player_clips.get(&clip)
    }
    fn stumble_clearance(&self, position: glam::Vec3, direction: glam::Vec3, distance: f32) -> Result<bool> {
        let start = position + glam::Vec3::Y * 1.5;
        let ahead = direction * distance;
        if self.ground.sphere_cast(start, ahead, 0.5)?.is_some() { return Ok(false); }
        let floor = self.ground.sphere_cast(start + ahead, -glam::Vec3::Y * 2., 0.5)?;
        Ok(floor.is_some_and(|hit| hit.normal[1] >= 0.707 && hit.pat & (1 << 6) == 0))
    }
    fn player_speed(&self) -> Option<f32> {
        self.player_speed
    }
    fn player_support(&self) -> Option<u32> {
        let body = self.player_support?;
        self.entities.iter().find(|(_, ids)| ids.contains(&body)).map(|(n, _)| *n)
    }
    fn player_hit_age(&self) -> f32 {
        self.player_hit_age
    }
    fn closest_edge(&self, point: [f32; 3], reach: f32) -> Option<([f32; 3], [f32; 4])> {
        let (p, q) = self.player_edge?;
        (glam::Vec3::from_array(p).distance(glam::Vec3::from_array(point)) <= reach).then_some((p, q))
    }
    fn button_press_interval(&self, pad: u32, button: u32) -> f32 {
        if pad > 1 {
            return f32::MAX;
        }
        match self.pad_presses.get(&button) {
            Some((a, b)) if a.is_finite() => (b - a) as f32,
            _ => f32::MAX,
        }
    }
    fn pad_buttons(&self, pad: u32) -> [u32; 3] {
        // Retail pad-get-info(1) reads the primary local controller at +2196.
        // Slot zero remains available to script paths using the default pad.
        if pad <= 1 { self.pad.script_button_words() } else { [0; 3] }
    }
    fn camera_frame(&self) -> Option<([f32; 3], [f32; 4])> {
        let (eye, forward, _, _) = self.camera_view?;
        let q = glam::Quat::from_rotation_arc(glam::Vec3::Z, glam::Vec3::from_array(forward).normalize_or(glam::Vec3::Z));
        Some((eye, q.to_array()))
    }
    fn camera_forward(&self) -> Option<[f32; 3]> {
        self.camera_view.map(|(_, f, _, _)| f)
    }
    fn explosion_impulse(&mut self,object:u32,position:[f32;3],strength:f32)->Result<()> {
        let object=self.party_actor(object);
        for &id in self.entities.get(&object).into_iter().flatten(){self.ground.explosion_impulse(id,glam::Vec3::from_array(position),strength)?;}
        Ok(())
    }
    fn predict_on_physics_driven(&mut self,object:u32,on:bool)->bool {
        let object=self.party_actor(object);
        if !self.object_spawned(object){return false;}
        if on {self.predicted_bindings.insert(object);} else {self.predicted_bindings.remove(&object);}
        for &id in self.entities.get(&object).into_iter().flatten(){self.ground.predict_bound_motion(id,on);}
        true
    }
    fn freeze_nonphysical_binding(&mut self,object:u32,freeze:bool)->bool {
        let object=self.party_actor(object);
        if !self.object_spawned(object) {return false;}
        if freeze {self.frozen_nonphysical_bindings.insert(object);} else {self.frozen_nonphysical_bindings.remove(&object);}
        for &id in self.entities.get(&object).into_iter().flatten() {self.ground.freeze_nonphysical_binding(id,freeze);}
        true
    }
    fn set_focusable(&mut self, object: u32, grapple: bool, enabled: bool) -> bool {
        if object == sid("player") && self.player_locator.is_some() {
            if grapple { self.player_grappled = enabled; } else { self.player_focus_ignored = enabled; }
            return true;
        }
        let Some(agent) = self.agents.get_mut(object) else { return false };
        if grapple { agent.grappled = enabled; } else { agent.ignored = enabled; }
        true
    }
    fn set_rope_collision_timeout(&mut self, object: u32, seconds: Option<f32>) -> bool {
        if !matches!(self.object_type(object), Some(TYPE_WALL_ROPE | TYPE_FREE_ROPE | 0xe35d_a4e7))
            || !self.visible.contains(&object) { return false; }
        if let Some(seconds) = seconds {
            let duration = if seconds > 0. { seconds } else { 10. };
            self.rope_collision_until.entry(object).or_insert(self.now + f64::from(duration));
        } else if let Some(until) = self.rope_collision_until.get_mut(&object) {
            *until = self.now;
        }
        true
    }
    fn detach_platform(&mut self, object: u32) -> bool {
        if object == sid("player") && self.player_locator.is_some() {
            self.player_request(crate::ss::player_natives::PlayerRequest::Unparent);
            return true;
        }
        if !self.visible.contains(&object) { return false; }
        // Keep the last evaluated world transform when its parent moves again.
        self.held_frames.remove(&object);
        self.detached_platforms.insert(object);
        true
    }
    fn walk_player_to(&mut self, point: [f32; 3]) -> Option<u64> {
        let target = glam::Vec3::from_array(point);
        if !target.is_finite() || self.locator(sid("player")).is_none() { return None; }
        self.walk_serial = self.walk_serial.wrapping_add(1);
        self.walk_destination = Some(target);
        Some(self.walk_serial)
    }
    fn player_walk_pending(&self, order: u64) -> bool {
        self.walk_serial == order && self.walk_destination.is_some()
    }
    fn player_request(&mut self, request: crate::ss::player_natives::PlayerRequest) {
        self.player_requests.push(request);
    }
    fn scripted_shot(&mut self, shooter: u32, target: crate::vehicle::Target) {
        self.script_shots.push((shooter, target));
    }
    fn throw_grenade(&mut self, from: [f32; 3], to: [f32; 3]) {
        let d = glam::Vec3::from_array(from).distance(glam::Vec3::from_array(to));
        self.grenades.push(crate::vehicle::Projectile { from, to, eta: (d / GRENADE_SPEED).max(GRENADE_FUSE), missile: false });
    }
    fn npc_blast(&mut self, at: [f32; 3]) {
        World::spawn_explosion(self, sid("gren-explosion-01"), at, [0., 0., 0., 1.]);
        self.npc_blasts.push(at);
    }
    fn spawned_of_type(&self, kind: u32) -> Vec<u32> {
        self.spawners.iter().filter(|(n, s)| s.process_type == kind && self.visible.contains(n)).map(|(n, _)| *n).collect()
    }
    fn vehicles_ref(&self) -> Option<&crate::vehicle::Vehicles> {
        Some(&self.vehicles)
    }
    fn nav_path(&self, from: [f32; 3], to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
        let path = self.navigation.path(glam::Vec3::from_array(from), glam::Vec3::from_array(to))?;
        Some(path.into_iter().map(|p| p.to_array()).collect())
    }
    fn closest_cover(&self, point: [f32; 3], threat: Option<[f32; 3]>) -> Option<[f32; 3]> {
        let point = glam::Vec3::from_array(point);
        self.cover.iter()
            // Cover faces into its wall: a threat must lie beyond it.
            .filter(|c| threat.is_none_or(|t| (glam::Vec3::from_array(t) - c.position).dot(c.direction) > 0.))
            .filter(|c| !self.cover_removed.iter().any(|o| World::locator(self, *o).is_some_and(|(p, _)| glam::Vec3::from_array(p).distance(c.position) < 2.)))
            .min_by(|a, b| a.position.distance_squared(point).total_cmp(&b.position.distance_squared(point)))
            .map(|c| c.position.to_array())
    }
    fn spline_at(&self, spline: u32, distance: f32) -> Option<([f32; 3], [f32; 3])> {
        let s = self.splines.get(&spline)?;
        let (p, t) = s.at(distance);
        let m = self.spline_frame(s);
        Some((m.transform_point3(p).to_array(), m.transform_vector3(t).to_array()))
    }
    fn spline_distance(&self, spline: u32, point: [f32; 3]) -> Option<f32> {
        let s = self.splines.get(&spline)?;
        Some(s.closest_distance(self.spline_frame(s).inverse().transform_point3(glam::Vec3::from_array(point))))
    }
    fn spawner_locator(&self,name:u32)->Option<(([f32;3],[f32;4]),Option<u32>)>{
        let name=self.party_actor(name);
        // 0x14BF58 / 0x14C138 → 0x7FA3C: a child of a live bound actor
        // composes its own local transform with the native parent foreground
        // body (0xFAED8), not the AP at which that actor animation began.
        // 0x14BF58 also keeps the parent's +0xC8 handle on the returned frame.
        if let Some(child)=self.spawners.get(&name)
            && let Some(owner)=child.parent.as_deref().map(sid)
            && let Some(parent)=self.spawners.get(&owner)
            && parent.process_type==sid("SimpleActor") && self.visible.contains(&owner)
            && let Some(body)=self.entities.get(&owner).into_iter().flatten().find_map(|id|self.ground.default_region_binding(*id)) {
            let authored=|s:&SpawnerRecord|glam::Mat4::from_rotation_translation(glam::Quat::from_array(s.rotation).normalize(),s.position.into());
            let actual=body*authored(parent).inverse()*authored(child);
            let (_,q,t)=actual.to_scale_rotation_translation();return Some(((t.to_array(),q.normalize().to_array()),Some(owner)));
        }
        self.locator(name).map(|f|(f,None))
    }
    fn binding_parent(&self, object: u32) -> Option<u32> {
        let object = self.party_actor(object);
        if object == sid("player") { return self.player_support(); }
        if self.detached_platforms.contains(&object) { return None; }
        self.spawners.get(&object)?.parent.as_deref().map(sid)
    }
    fn binding_generation(&self, object: u32) -> u64 {
        let object = self.party_actor(object);
        self.binding_generations.get(&object).copied().unwrap_or_default()
    }
    fn locator(&self, name: u32) -> Option<([f32; 3], [f32; 4])> {
        let name = self.party_actor(name);
        if name == sid("player") {
            return self.player_locator;
        }
        if let Some(m) = self.poses.get(&name) {
            let (_, r, t) = m.to_scale_rotation_translation();
            return Some((t.to_array(), r.to_array()));
        }
        self.spawners.get(&name).map(|s| (s.position, s.rotation))
    }
    fn property(&self, spawner: u32, prop: u32) -> Option<Property> {
        let spawner = self.party_actor(spawner);
        let properties = if let Some(s) = self.spawners.get(&spawner) {
            &s.properties
        } else {
            &self.regions.iter().find(|(region, _)| region.id == spawner)?.0.properties
        };
        properties.iter().find(|(k, _)| *k == prop).map(|(_, v)| v.clone())
    }
    fn fade(&mut self, color: [f32; 3], alpha: f32, seconds: f32) {
        self.fade_color = color.map(|c| (c.clamp(0., 1.) * 255.) as u8);
        self.fade_target = alpha.clamp(0., 1.);
        if seconds <= 0. {
            self.fade = self.fade_target;
            self.fade_rate = 0.;
        } else {
            self.fade_rate = 1. / seconds;
        }
    }
    fn camera(&mut self, name: u32, seconds: f32) {
        self.begin_camera_transition(name,seconds);
        self.camera_rail=None;
        self.camera_semi=None;
        self.camera = Some(name);
        self.named_follow=None;
        self.directed_camera = None;
        self.log(format!("camera {name:08x}{}", if self.spawners.contains_key(&name) { "" } else { " (no spawner)" }));
    }
    fn named_follow_camera(&mut self,name:u32,blend:f32) {
        let Some(cam)=self.spawners.get(&name) else {self.log(format!("follow camera missing profile {name:08x}"));return};
        // 0x353c48 copies default settings then 0x33e164 applies the owner
        // overrides. The follow block in those camera.bin defaults starts
        // at +0x54. +0x6c and +0x74 are follow +0x18/+0x20.
        let f=|k:u32|cam.properties.iter().find_map(|(id,v)|if *id==k && let Property::Float(x)=v && x.is_finite(){Some(*x)}else{None});
        let profile=(f(0x82f45382).filter(|d|*d>0.), f(0x361bc929).filter(|h|(1.0..179.0).contains(h)));
        self.camera(name,blend);
        self.named_follow=Some(profile);
        self.log(format!("follow camera {name:08x} distance={:?} hfov={:?}",profile.0,profile.1));
    }
    fn semi_fixed_camera(&mut self,name:u32,blend:f32){
        let Some(cam)=self.spawners.get(&name)else{self.log(format!("semi-fixed camera missing spawner {name:08x}"));return};
        let Some((p,q))=self.locator(name)else{return};
        let semi=crate::camera_rail::SemiFixed::new(cam,p,q);
        self.camera(name,blend);
        self.camera_semi=Some(semi);
    }
    fn camera_rail(&mut self,name:u32,mode:u32,blend:f32,rate:f32,duration:f32) {
        if self.camera_rail.as_ref().is_some_and(|r|r.path==name && r.mode==mode){return;}
        let mut keys:Vec<_>=self.spawners.values().filter_map(|s|crate::camera_rail::key(s,name)).collect();
        keys.sort_by_key(|k|(k.ordinal,k.id));
        if keys.is_empty() || !self.splines.contains_key(&name) {self.log(format!("camera rail {name:08x} missing spline/control keys"));return;}
        self.log(format!("camera rail {name:08x} mode={mode:08x} keys={} rate={rate}",keys.len()));
        self.begin_camera_transition(name,blend);
        self.camera=Some(name);self.directed_camera=None;self.camera_semi=None;self.named_follow=None;
        self.camera_rail=Some(crate::camera_rail::Rail::new(name,keys,mode,rate,duration));
    }
    fn set_e3_loading_screen(&mut self, enabled: bool) {
        self.e3_loading_screen = enabled;
    }
    fn select_balance_spawner(&mut self,name:u32){self.off_balance=Some((name,(self.now*300.).round() as i64+9));}
    fn suppress_cover_camera(&mut self) { self.cover_camera_off_until=Some((self.now*300.).round() as i64+9); }
    fn set_follow_profile(&mut self, distance: f32, horizontal_fov: f32) {
        // 0x13B5C8 -> 0x15FA7C. The owner submits the profile for 30 + 9
        // ticks of the native 300 Hz clock and can renew it on each call.
        self.follow_profile = Some(((self.now * 300.).round() as i64 + 39, distance, horizontal_fov));
    }
    fn animated_camera(&mut self, owner: u32) {
        self.camera_transition=None;
        self.camera_rail=None;self.camera_semi=None;
        self.named_follow=None;
        self.camera = Some(owner);
        self.directed_camera = Some(owner);
        self.log(format!("animated camera owner {owner:08x}"));
    }
    fn store_camera_locator(&mut self) {
        self.saved_camera_locator = self.camera_view.map(|(eye, forward, up, _)| (eye, forward, up));
    }
    fn restore_camera_locator(&mut self) {
        self.restore_camera_pending = true;
    }
    fn set_camera_aim_point(&mut self, point: Option<[f32; 3]>) {
        self.camera_aim_point = point;
    }
    fn camera_fade_owner(&mut self,name:u32,seconds:f32){
        if self.camera==Some(name) && self.named_follow.is_some() && seconds>0. {
            self.begin_camera_transition(0,seconds); let transition=self.camera_transition;
            self.camera_disable(Some(name)); self.camera_transition=transition;
        }else{self.camera_disable(Some(name));}
    }
    fn camera_disable(&mut self, name: Option<u32>) {
        self.log(format!("camera release {:?}", name.map(|n| format!("{n:08x}"))));
        if name.is_none() || name == self.camera {
            self.camera = None;
            self.named_follow=None;
            self.camera_transition=None;
            self.camera_rail=None;self.camera_semi=None;
            self.directed_camera = None;
        }
    }
    fn set_visible(&mut self, object: u32, visible: bool) -> bool {
        Stage::set_visible(self, object, visible)
    }
    fn in_region(&self, object: u32, region: u32) -> bool {
        self.regions.iter().any(|(r, _)| r.id == region && self.holds(r, object))
    }
    fn object_on_object(&self, object: u32, support: u32) -> bool {
        object == sid("player") && self.player_support.is_some_and(|body| self.entities.get(&support).is_some_and(|ids| ids.contains(&body)))
    }
    fn camera_animation(&mut self, name: u32, clip: u32, seconds: f32) {
        if let Some(c) = self.camera_animations.iter_mut().find(|c| c.name == name) {
            c.stop = None;
        } else if self.camera_animations.len() < 10 {
            self.log(format!("camera animation {name:08x}"));
            self.camera_animations.push(CameraAnimation { name, clip, start: self.now, blend: seconds.max(0.), stop: None });
        }
    }
    fn camera_animation_disable(&mut self, name: Option<u32>) {
        let now = self.now;
        for c in self.camera_animations.iter_mut().filter(|c| name.is_none_or(|n| n == c.name)) {
            c.stop.get_or_insert(now);
        }
    }
    fn player_controls(&mut self, enabled: bool) {
        self.controls = Some(enabled);
        self.blocked_buttons = 0;
    }

    fn player_control_mask(&mut self, mask: u32) {
        // The native filter (0x5b67a8, 0x5b67c4) tests these bits separately.
        // The train's rs-disable-circle and rs-disable-x state scripts select
        // the corresponding actions while traversal and camera input continue.
        const BLOCK_CIRCLE: u32 = 2;
        const BLOCK_CROSS: u32 = 4;
        // 0x5B67FC: bit 0x10 clears one aim action in the native
        // player input word; it does not clear either analog stick or
        // traversal. rs-disable-aim-1 refreshes *only* that bit while
        // Drake jumps from the stack to the passenger-car skylight.
        const BLOCK_AIM: u32 = 0x10;
        self.player_controls(mask & !(BLOCK_CIRCLE | BLOCK_CROSS | BLOCK_AIM) == 0);
        if mask & BLOCK_AIM != 0 {
            self.blocked_buttons |= crate::pad::L1;
        }
        if mask & BLOCK_CIRCLE != 0 {
            self.blocked_buttons |= crate::pad::CIRCLE;
        }
        if mask & BLOCK_CROSS != 0 {
            self.blocked_buttons |= crate::pad::CROSS;
        }
    }
    fn sticks(&self, pad: u32) -> [f32; 4] {
        if pad <= 1 { [self.pad.left[0], self.pad.left[1], self.pad.right[0], self.pad.right[1]] } else { [0.; 4] }
    }
    fn animate(&mut self, object: u32, clip: u32, options: &crate::ss::Animate) -> bool {
        let object = self.party_actor(object);
        if object != sid("player") && !self.entities.contains_key(&object) {
            return false;
        }
        self.held_frames.remove(&object);
        // Retail simple animator replacement 0x162ba8 releases the old
        // request (0x7bf5d8 -> 0x7bf338) before binding the new one.
        // Distinguish repeated requests even for the same clip and tick.
        self.animation_serial=self.animation_serial.wrapping_add(1);
        self.animations.insert(object, ScriptAnimation { additive:false, serial:self.animation_serial, clip, options: options.clone(), start: self.now, duration: None, looping: false, source: None, collision_clip: None, end_wrists: None, root: None, clip_reference: glam::Mat4::IDENTITY, directed_clip: None, failed: false, speed: self.animation_speeds.get(&object).copied().unwrap_or(1.), base: 0. });
        true
    }
    fn animation_token(&self, object:u32)->u64{
        self.animations.get(&self.party_actor(object)).map_or(0,|a|a.serial)
    }
    fn animation_wait_complete(&self, object: u32) -> bool {
        let object = self.party_actor(object);
        // SimpleAnimator::Update signals waiters on the first crossing even
        // when the clip continues looping (sub_162640 -> sub_7BF338).
        self.animations.get(&object).is_none_or(|a| {
            a.failed || a.duration.is_some_and(|d| a.elapsed(self.now) >= d)
        })
    }
    fn update_ap_ref(&mut self, object: u32, frame: ([f32; 3], [f32; 4]), binding: Option<crate::ss::FrameBinding>) {
        let object = self.party_actor(object);
        if let Some(anim) = self.animations.get_mut(&object) {
            anim.options.locator = Some(frame);
            anim.options.binding = binding;
            if let Some((_, _, base)) = &mut anim.root {
                let locator = glam::Mat4::from_rotation_translation(glam::Quat::from_array(frame.1).normalize(), frame.0.into());
                *base = locator * anim.clip_reference.inverse();
            }
        }
    }
    fn animation_phase(&self, object: u32) -> Option<f32> {
        let object = self.party_actor(object);
        let a = self.animations.get(&object)?;
        if a.failed {
            return None;
        }
        match a.duration {
            None => Some(0.),
            Some(d) => {
                let t = a.elapsed(self.now);
                a.sample_time(t, d).map(|phase| phase / d)
            }
        }
    }
}

/// A selected task subnode with its levels.
struct TaskPlan {
    name: String,
    level: String,
    continue_player: Option<String>,
    /// Allies' continue spawners (`continue-flynn-steam-vault-1`) and the
    /// camera's.
    continue_allies: Vec<String>,
    continue_roles: Vec<(u32, String)>,
    continue_camera: Option<String>,
    /// Level names whose packages load (subnode level, caches, world,
    /// then the displayed levels of the world's load regions).
    levels: Vec<String>,
    /// Load regions evaluated: `(region, scheme, displayed, not displayed)`.
    regions: Vec<(String, u32, Vec<String>, Vec<String>)>,
    /// `TaskManagerMainMenu`: no player; the menu camera looks at
    /// `menu-temple`.
    menu: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadingBackdrop { Clear, Black, DiscImage(&'static str) }

impl LoadingBackdrop {
    fn select(black: bool, loading: bool, requested: bool, language: Option<u32>) -> Self {
        // sub_14AC78 selects German for language 3 and English for every
        // other language, irrespective of the additional DDS files on disc.
        if loading && requested {
            return Self::DiscImage(if language == Some(3) { "boot1/cont.ger.dds" } else { "boot1/cont.eng.dds" });
        }
        if black { Self::Black } else { Self::Clear }
    }

    fn layer(self) -> serde_json::Value {
        let paint = match self {
            Self::DiscImage(file) => json!({"kind": "image", "asset": format!("{MAIN}/{file}")}),
            Self::Clear | Self::Black => json!({"kind": "solid", "color": [0, 0, 0, if self == Self::Black { 255 } else { 0 }]}),
        };
        json!({"op": "put", "layer": {"id": BACKDROP_LAYER, "order": [-100, 0], "rect": [0, 0, SCREEN[0], SCREEN[1]], "paint": paint}})
    }
}

/// The mounted disc data and the presented level.
struct OpenJournal {id:u32,hero_source:VfsPath,draws:usize,scale:Option<f32>,start:f64,opening:f32,closing:f32,close_at:Option<f64>,idle:bool}

#[derive(Default)]
struct RainDraw {
    job:Vec<u8>, table:Vec<u32>, package:Option<String>,
    materials:HashMap<u32,crate::precipitation::draw::Material>, entities:Vec<u32>,
    previous:Option<(glam::Vec3,glam::Mat4,f32)>, last:Option<(u32,usize)>, problem:Option<String>,
}
#[derive(serde::Serialize)]
struct StreamCueReadback {
    file:String, scene_seconds:f64, channel:u32, gain:f32,
    #[serde(skip)] ticket:u64,
    #[serde(skip)] active:bool,
    ready:bool, peak:f32, error:Option<String>,
}

struct Session {
    train_replay: Option<crate::train_replay::Guard>,
    river_draw:crate::water_program::State,
    rain_draw:RainDraw,
    textured_fog:Option<VfsPath>,
    journal: Option<OpenJournal>,
    last_body_mask:Vec<u8>,
    last_reflection_plane:Option<[f32;4]>,
    mount: ArchiveMount,
    /// Level names of `pak22.txt` in native order, with their packages.
    levels: Vec<(String, Vec<String>)>,
    all_levels: std::collections::BTreeMap<String, crate::Level>,
    current: usize,
    camera: Camera,
    last_ms: u64,
    start_ms: u64,
    triangles: usize,
    packages: Vec<String>,
    /// Load-region records indexed into the live stage geometry. Schemes
    /// run at the native query point, not on every region in a world.
    load_volumes: Vec<(usize, crate::region::LoadRegion, Option<u32>, glam::Vec3)>,
    task_origin: glam::Vec3,
    active_load_volumes: Vec<usize>,
    /// Display is an independently mutable bit on an already resident level.
    static_package_draws:HashMap<String,Vec<u32>>,
    hidden_static_packages:HashSet<String>,
    /// A no-display alternate without a Havok object has no character collision;
    /// its decorative render triangles must not become an obstruction.
    display_alternates:HashSet<String>,
    /// First new records/regions when streaming into an already running task.
    stream_from: Option<(usize, usize)>,
    /// Spawned entities and their uploaded models.
    entities: Vec<(u32, VfsPath)>,
    next_model: u32,
    /// Packages of the current level still to load, one per tick (the host
    /// bounds generated model bytes per tick).
    pending: std::collections::VecDeque<Load>,
    /// `actor27.psarc`, for spawned art groups.
    actors: ArchiveMount,
    bounds: Option<([f32; 3], [f32; 3])>,
    start: Option<scene::StartCamera>,
    /// Whether a level light table has set the environment.
    lit: bool,
    // Task mode.
    modules: Option<ArchiveMount>,
    game: Option<Game>,
    /// Task subnode names in task order.
    tasks: Vec<(usize, usize)>,
    plan: Option<TaskPlan>,
    stage: Stage,
    records: Vec<SpawnerRecord>,
    player: Option<Player>,
    started: bool,
    /// Baked light probes of the loaded levels.
    probes: crate::probes::ProbeField,
    /// The level light table's directional light.
    light: Option<scene::LevelLight>,
    script_error: Option<String>,
    /// End time (stage seconds) of the playing task movie, and whether a
    /// world video and its layer present it.
    movie: Option<f64>,
    soundtrack: crate::soundtrack::Soundtrack,
    movie_video: bool,
    /// A movie started at its task change, over the level load.
    movie_early: Option<String>,
    movie_waiting_for_sound: Option<String>,
    backdrop: LoadingBackdrop,
    ui: Option<Ui>,
    /// The `text1.psarc` common catalog of the configured language.
    catalog: Option<Vec<u8>>,
    /// Developer free camera in task mode (F1), detached from the player.
    free: bool,
    /// Camera clips by name (`None`: not found in the level's packages).
    camera_clips: HashMap<u32, Option<CameraClip>>,
    /// The level's sky (`sky-…` package) as an uploaded environment image.
    sky: Option<VfsPath>,
    /// Probe radiance used for lighting when the level has no visible sky.
    probe_environment: Option<VfsPath>,
    /// Only actors whose material actually samples a directional ambient cube.
    /// Last sample anchor and field size, reused across animation-only frames.
    drawable_probes: HashMap<u32,([f32;3],usize)>,
    /// Front-end pages of `menu.bin` and the title logo (`menu.pak`
    /// `logo2` with its `logo2-alpha` mask) as an uploaded image.
    menu_pages: Vec<crate::menu::Page>,
    menu_font: crate::menu_font::MenuFont,
    logo: Option<(VfsPath, u32, u32)>,
    menu_edge: Option<VfsPath>,
    /// The player rig (`actor27.psarc/proto.pak` skeleton and the clips the
    /// player uses), loaded with the first skinned model that has no
    /// skeleton of its own; `Some(None)` when unavailable.
    player_rig: Option<Option<(crate::skeleton::Skeleton, Vec<crate::anim::Clip>)>>,
    /// `anim-player.bin` states and blend trees.
    anim_table: Option<crate::anim_state::StateTable>,
    anim_graph: Option<crate::anim_tree::Graph>,
    /// The player rig's clips by name `StringId`.
    /// `spawn-character.bin` package lists, and the NPC rigs loaded from
    /// them by skeleton package.
    characters: Vec<crate::characters::Character>,
    /// `sound1/speech/<language>.psarc`, the dialogue lines.
    speech: Option<ArchiveMount>,
    /// The player's health, gun, the time since death and the combat
    /// random state.
    player_health: crate::combat::Health,
    player_gun: crate::combat::Gun,
    /// The weapon `player_gun` is loaded for.
    gun_weapon: Option<u32>,
    magazine_by_weapon: HashMap<u32,u32>,
    /// The player landed after a fatal drop; a script killed the player.
    fell: bool,
    scripted_death: bool,
    /// Script requests: one shot (`player-fire-weapon-at-reticle`), melee
    /// damage taken, the player hidden this frame.
    forced_fire: bool,
    melee_damage: f32,
    player_hidden: bool,
    /// The death state to play (set with `death`), the time of the last
    /// hit reaction, damage taken last combat step, and a melee strike's
    /// target (and whether it finishes a combo).
    death_state: Option<&'static str>,
    last_reaction: f64,
    hurt_now: bool,
    melee_target: Option<(u32, bool)>,
    death: Option<f32>,
    combat_rng: u32,
    /// HUD element definitions (`hud-settings.bin`), the HUD package's
    /// materials and textures, uploaded images by path and the last HUD
    /// presented.
    hud_defs: HashMap<u32, crate::hud::HudButton>,
    reticles: HashMap<u32,crate::hud::Reticle>,
    ammo_panels: HashMap<u32,crate::hud::AmmoPanel>,
    ammo_quad_count: usize,
    ammo_request: crate::hud::AmmoRequest,
    /// Follow and aim camera settings (`camera.bin`).
    camera_settings: crate::camera_settings::CameraSettings,
    /// The player's melee combo (`player-combos.bin`) and the one running.
    combo: Option<crate::combo::Combo>,
    combo_state: Option<crate::combo::ComboState>,
    hud_pak: Option<(Arc<crysirror_core::service::MemoryAssetReader>, Directory, HashMap<String, (u32, Option<u32>)>)>,
    hud_images: HashMap<(String, bool), Option<(String, u32, u32)>>,
    hud_shown: String,
    /// A progress save exists (shows Continue).
    has_save: bool,
    /// The Scream banks of `sound1/banks.psarc`.
    banks: crate::sound::Banks,
    motion_tracks: crate::motion_sound::Tracks,
    prop_track_packages:HashMap<String,Arc<crate::motion_sound::Tracks>>,
    prop_track_assets:HashMap<String,Arc<crate::motion_sound::Tracks>>,
    prop_cue_clocks:HashMap<u32,crate::motion_sound::Clock>,
    prop_streams:Vec<StreamCueReadback>,
    motion_profiles: HashMap<u32, crate::motion_sound::MeshAudio>,
    motion_mesh: Option<u32>,
    motion_clock: crate::motion_sound::Clock,
    motion_cue_count: u64,
    last_motion_cue: Option<(String, f32, u32)>,
    /// Sound preparations in flight (host tickets).
    sound_pending: Vec<u64>,
    /// Speech preparations in flight: speaker, channel, host ticket.
    speech_pending: Vec<(u32, u32, u64)>,
    /// Bounded line cache; preparing a WAVE never opens a voice channel.
    prepared_speech: std::collections::VecDeque<(String, Vec<u8>, f64)>,
    preroll_hits: u64,
    /// Audio channels by speaker.
    speech_channels: HashMap<u32, u32>,
    npc_rigs: HashMap<String, Option<(crate::skeleton::Skeleton, Vec<crate::anim::Clip>)>>,
    /// `anim-npc.bin` states and trees, `anim-sets.bin`, the NPCs they
    /// drive and each NPC rig's clips by name `StringId`.
    npc_anim: Option<(crate::anim_tree::Graph, crate::anim_state::StateTable)>,
    anim_sets: crate::anim_sets::AnimSets,
    npcs: Vec<Npc>,
    npc_clips: HashMap<String, HashMap<u32, crate::player::ClipInfo>>,
    /// Each NPC rig's packages (skeleton base, animation packages).
    npc_packages: HashMap<String, Vec<String>>,
    /// Effect groups and descriptors of the loaded particle modules.
    particles: crate::particle::Library,
    part_modules: HashSet<u32>,
    // An object's spawner and the region declaring its DC module can arrive
    // in different streaming batches. Do not lose a valid not-yet-ready row.
    waiting_particle_groups: std::collections::BTreeMap<u32,SpawnerRecord>,
    /// Particle materials already reported as not drawable.
    untextured: HashSet<u32>,
    /// Each particle material's texture roles (diagnostics): name, colour
    /// and opacity texture files.
    particle_roles: HashMap<u32, String>,
    /// `particle.pak` materials, read on first use.
    particle_materials: Option<HashMap<u32, crate::particle::ParticleMaterial>>,
    snow_trench: Option<crate::snow_surface::Trench>,
    snow_submitted: u64,
    /// Uploaded particle textures by texture ID: path and atlas columns.
    particle_textures: HashMap<u32, Option<(String, u32)>>,
    particle_coverage: HashMap<u32, crysirror_vfx::TriplanarCoverage>,
    particle_detail_masks: HashMap<u32, [String; 2]>,
    particle_volume_inputs:HashMap<u32,[String;6]>,
    particle_field_inputs:HashMap<u32,[String;2]>,
    particle_wispy_inputs:HashMap<u32,[String;3]>,
    /// Particle effects of the presented level; the nearest to the camera
    /// are live entities.
    effects: Vec<Effect>,
    /// The rig each spawned entity is skinned to.
    entity_rigs: HashMap<u32, RigRef>,
    /// Skeletons of skinned art groups that carry their own.
    own_rigs: HashMap<String, crate::skeleton::Skeleton>,
    /// Animation packages read for script animations.
    anim_packages: HashMap<String, Arc<crate::mesh::Loaded>>,
    /// Skeletons by `JOINT_HIERARCHY` hash, for clips authored on another
    /// rig than the entity's (`None`: package without one).
    skeletons: HashMap<String, Option<crate::skeleton::Skeleton>>,
    /// Each rig's controller clips as one animation library, uploaded once
    /// per session (models carry only joints and skins), by `RigRef` key.
    rig_libraries: HashMap<String, String>,
    /// Uploaded single-clip libraries by (rig, clip).
    libraries: HashMap<(String, u32), Option<LibraryClip>>,
}

/// A clip uploaded as a single-clip animation library.
#[derive(Clone, Debug)]
struct LibraryClip {
    additive: bool,
    directed_clip: Option<Arc<CameraClip>>,
    collision_clip: Option<Arc<crysirror_asset::pbr::PbrModel>>,
    /// Original final posed wrists, actor-local (right then left).
    end_wrists: Option<[glam::Vec3; 2]>,
    asset: String,
    name: String,
    seconds: f32,
    fps: f32,
    looping: bool,
    align: Vec<(glam::Vec3, glam::Quat)>,
    ap_reference: Vec<(glam::Vec3, glam::Quat)>,
}

/// The skeleton an entity is skinned to.
#[derive(Clone, Debug, PartialEq)]
enum RigRef {
    Player,
    /// An NPC rig key (`flynn-base:[…]`).
    Npc(String),
    /// An art group's own `JOINT_HIERARCHY`.
    Own(String),
}

/// A particle emitter placed by a spawner: its entity (spawned while
/// near the camera) and world position.
struct ParticleLight {
    emitter:u32, seed:u16, frame:glam::Mat4, tint:[f32;3], scale:f32,
    child_lifespan:f32, since:f64, last:Option<([f32;3], LightSpec)>,
}
struct Effect {
    light:Option<ParticleLight>,
    id: u32,
    spawner: u32,
    spatial: bool,
    at: glam::Vec3,
    entity: serde_json::Value,
    live: bool,
}

/// Live particle systems at once (the shared VFX budget is 128) and the
/// distance beyond which effects sleep. The native particle pass culls
/// spawners per frame (`sub_76BC28`); its criteria are not decoded.
const MAX_EFFECTS: usize = 96;
/// Task nodes of the boot sequence (no checkpoints).
const BOOT_NODES: &[&str] = &["pre-game", "main-menu"];
/// Shell and missile blast radius (m) and the player damage at its centre
/// (hit points of 100); NPCs take 1.5× their maximum there. Not native.
const BLAST_RADIUS: f32 = 6.;
const BLAST_DAMAGE: f32 = 80.;
/// Lifetime of host-spawned shot and explosion effects (s; not native).
const SHOT_EFFECT_SECONDS: f64 = 1.;
const EXPLOSION_EFFECT_SECONDS: f64 = 4.;
/// `player-take-melee-damage` hit points (of 100); not native.
const MELEE_DAMAGE: f32 = 25.;
/// Carried grenade weapons and the player's throw distance (m; not
/// native).
const GRENADES: &[&str] = &["hand-grenade-b", "hand-grenade-a", "hand-grenade"];
const GRENADE_RANGE: f32 = 15.;
/// Grenade flight speed (m/s) and the shortest fuse (s); not native.
const GRENADE_SPEED: f32 = 12.;
const GRENADE_FUSE: f32 = 1.5;
const EFFECT_RANGE: f32 = 80.;
/// Particle modules resident in game (the effect groups of 
/// `train-wreck`'s fire spawners live in `particle-u2-gameparts`; the
/// native loader of these modules is not located).
const GLOBAL_PART_MODULES: &[&str] = &["particle-u2-base", "particle-u2-gameparts"];

/// An NPC entity presented by the `anim-npc` state machine.
struct Npc {
    entity: u32,
    /// The spawner (agent) name.
    name: u32,
    animator: crate::player::Animator,
    sets: Vec<u32>,
    rig: String,
}

/// The NPC's initial state: the ambient idle.
const NPC_STATES: &[&str] = &["s_ambient-idle"];

/// The `anim-npc` locomotion state of an agent:
/// `s_{ambient|aware}[-gunout]-{idle|walk|run|sprint}` by knowledge,
/// demeanour and ground speed.
fn npc_state(agent: &crate::npc::Agent) -> String {
    let mood = if agent.in_combat() || agent.demeanor == 2 { "aware" } else { "ambient" };
    let gun = if agent.in_combat() || agent.demeanor >= 1 { "-gunout" } else { "" };
    let motion = match agent.speed {
        s if s <= 0.05 => "idle",
        s if s < 2.5 => "walk",
        s if s < 4.5 => "run",
        _ => "sprint",
    };
    format!("s_{mood}{gun}-{motion}")
}

/// Follow-camera distance behind the player's head, metres.
const FOLLOW_DISTANCE: f32 = 4.;

/// Base movement, injured movement, wall ropes and hit reactions on the player rig.
const PLAYER_CLIP_PACKAGES: &[&str] = &["proto.pak", "anim-proto-hurt.pak", "anim-proto-ropes.pak", "anim-sla-base.pak", "anim-warzone-rooftops-office.pak"];

/// The world environment: the level's directional light and ambient term
/// when known. Native intensities (0.9–19 on the installed levels) are
/// clamped to the renderer's sun range; the mapping is not calibrated
/// against the original renderer (SATD-nd-retail-runtime).
fn environment(light: Option<&scene::LevelLight>, sky: Option<&VfsPath>) -> serde_json::Value {
    let mut env = match light {
        None => json!({"op": "set_environment", "environment": {"show_sky": true, "intensity": 1.0, "ambient": [0.55, 0.55, 0.55], "sun": {"direction": [0.3, -0.8, -0.4], "color": [1.0, 0.97, 0.9], "intensity": 0.6, "shadow_strength": 0.0}}}),
        Some(l) => {
            let ambient = l.ambient.map_or([0.45; 3], |a| a.map(|v| (v * 1.6).clamp(0.05, 1.5)));
            json!({"op": "set_environment", "environment": {"show_sky": true, "intensity": 1.0, "ambient": ambient, "sun": {"direction": l.direction, "color": l.color.map(|c| c.clamp(0., 4.)), "intensity": l.intensity.clamp(0.2, 4.0), "shadow_strength": 0.6}}})
        }
    };
    if let Some(sky) = sky {
        env["environment"]["hdr"] = json!(sky.relative());
    }
    env
}

fn yaw_of(q: [f32; 4]) -> f32 {
    let f = glam::Quat::from_array(q).normalize() * glam::Vec3::Z;
    f.x.atan2(f.z)
}

/// The duration of an MPEG-2 video elementary stream: picture start codes
/// over the sequence header's frame rate.
fn movie_seconds(reader: &dyn AssetReader) -> Result<f64> {
    let len = reader.len()?;
    let mut head = [0u8; 8];
    crysirror_resource::read_exact_at(reader, 0, &mut head)?;
    ensure!(head[..4] == [0, 0, 1, 0xb3], "not an MPEG video sequence");
    let fps = match head[7] & 15 {
        1 => 24000. / 1001.,
        2 => 24.,
        3 => 25.,
        4 => 30000. / 1001.,
        5 => 30.,
        6 => 50.,
        7 => 60000. / 1001.,
        8 => 60.,
        c => anyhow::bail!("MPEG frame rate code {c}"),
    };
    let (mut pictures, mut at, mut buf) = (0u64, 0u64, vec![0u8; 4 << 20]);
    while at < len {
        let n = ((len - at) as usize).min(buf.len());
        crysirror_resource::read_exact_at(reader, at, &mut buf[..n])?;
        pictures += buf[..n].windows(4).filter(|w| *w == [0, 0, 1, 0]).count() as u64;
        // Overlap three bytes so codes across chunks are seen once.
        at += if at + (n as u64) < len { n as u64 - 3 } else { n as u64 };
    }
    Ok(pictures as f64 / fps)
}

/// Where a bullet lands.
#[derive(Clone, Copy, Debug)]
enum Impact {
    Character(glam::Vec3),
    Water(glam::Vec3),
    Surface { at: glam::Vec3, pat: u32, normal: glam::Vec3 },
    Miss(glam::Vec3),
}

/// Boot-sequence screens drawn by the player.
#[derive(Debug)]
enum Ui {
    /// `TaskManagerMessageDialog`: dismissed with Enter.
    Message(String),
    /// `TaskManagerMainMenu`: the `menu.bin` page stack (indices into
    /// `Session::menu_pages`) and the selected visible button.
    Menu { stack: Vec<usize>, selected: usize },
}

/// What a front-end button does in the player. Pages are entered by the
/// button names the EBOOT dispatches on; buttons without a player action
/// (multiplayer, saves) are drawn dimmed.
enum MenuAction {
    Page(&'static str),
    /// Start the story at a difficulty (0 easy, 1 normal, 2 hard, 3
    /// crushing, 4 very easy; the profile index for very easy is
    /// inferred).
    NewGame(u32),
    /// Continue from the saved checkpoint.
    Continue,
    None,
}

fn menu_action(button: &str) -> MenuAction {
    match button {
        "BUTTON_TITLE_START" => MenuAction::Page("PAGE_NEWPROFILE"),
        "BUTTON_NEWGAME" => MenuAction::Page("PAGE_NEWGAME"),
        "BUTTON_OPTIONS" => MenuAction::Page("PAGE_OPTIONS"),
        "BUTTON_CONTINUE" | "BUTTON_LOADGAME" => MenuAction::Continue,
        "BUTTON_NEWGAME_EASY" => MenuAction::NewGame(0),
        "BUTTON_NEWGAME_HARD" => MenuAction::NewGame(2),
        "BUTTON_NEWGAME_ULTRAHARD" => MenuAction::NewGame(3),
        "BUTTON_NEWGAME_ULTRAEASY" => MenuAction::NewGame(4),
        b if b.starts_with("BUTTON_NEWGAME_") => MenuAction::NewGame(1),
        _ => MenuAction::None,
    }
}

/// The task after `at` in the session's task graph.
fn game_next(session: &Session, at: (usize, usize)) -> Option<(usize, usize)> {
    session.game.as_ref()?.rt.inner.tasks.next(at)
}

impl Session {
    /// A text catalog entry by key (its `StringId`), or the key itself.
    /// Catalog text marks line breaks with `\`.
    fn text(&self, key: &str) -> String {
        self.catalog.as_deref().and_then(|b| crate::Strings::parse(b).ok()).and_then(|s| s.get(sid(key)).map(|t| t.replace('\\', "\n"))).unwrap_or_else(|| key.to_owned())
    }
    /// The catalog text of a string id (empty when missing).
    fn text_id(&self, id: u32) -> String {
        self.catalog.as_deref().and_then(|b| crate::Strings::parse(b).ok()).and_then(|s| s.get(id).map(|t| t.replace('\\', "\n"))).unwrap_or_default()
    }
}

pub struct NaughtyDogVm {
    client: ClientId,
    config: Config,
    state: Option<Session>,
}

impl NaughtyDogVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self { client, config, state: None })
    }

    fn boot(&mut self, host: &mut dyn HostServices) -> Result<Session> {
        let storage = host.storage(self.client)?;
        let open = |p: &str| -> Result<Arc<dyn AssetReader>> { Ok(storage.open_asset(&VfsPath::new(Mount::Asset, &format!("{MAIN}/{p}"))?)?) };
        let manifest = read_all(open("pak22.txt")?.as_ref(), 4 << 20)?;
        let text = std::str::from_utf8(&manifest)?;
        let all = levels(text)?;
        // Native order: the order of `level-name` directives.
        // A level presents its own packages followed by those of the levels
        // it names with `cache` (for example the menu's train-wreck views).
        let level_list: Vec<(String, Vec<String>)> = text
            .lines()
            .filter_map(|l| l.strip_prefix("level-name "))
            .filter_map(|n| {
                let level = all.get(n)?;
                let mut packages = level.packages.clone();
                for cache in &level.caches {
                    for p in all.get(cache).map(|l| l.packages.as_slice()).unwrap_or_default() {
                        if !packages.contains(p) {
                            packages.push(p.clone());
                        }
                    }
                }
                Some((n.to_owned(), packages))
            })
            .collect();
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let mut context = DecodeContext::new(self.client);
        context.limits.max_entry_size = PACKAGE_LIMIT;
        let (_, archive) = registry.open(open("pak22.psarc")?, Some("sony/psarc"), &context)?;
        let mount = ArchiveMount::new(archive, context.clone())?;
        let (_, actor_archive) = registry.open(open("actor27.psarc")?, Some("sony/psarc"), &context)?;
        let actors = ArchiveMount::new(actor_archive, context.clone())?;
        let camera = Camera { eye: [0.; 3], yaw: 0., pitch: 0., speed: 5. };
        let now = host.now_ms();
        let mut session = Session {
            train_replay: std::env::var("ND_VERIFY_TRAIN_ROUTE").ok().map(|s|crate::train_replay::Guard::new(&s)).transpose()?,
            mount,
            levels: level_list,
            all_levels: all,
            current: 0,
            camera,
            last_ms: now,
            start_ms: now,
            triangles: 0,
            packages: Vec::new(),
            load_volumes: Vec::new(),
            task_origin: glam::Vec3::ZERO,
            active_load_volumes: Vec::new(),
            static_package_draws:HashMap::new(),hidden_static_packages:HashSet::new(),display_alternates:HashSet::new(),
            stream_from: None,
            entities: Vec::new(),
            next_model: 0,
            pending: Default::default(),
            actors,
            bounds: None,
            start: None,
            lit: false,
            modules: None,
            game: None,
            tasks: Vec::new(),
            plan: None,
            journal: None,last_body_mask:vec![],last_reflection_plane:None,
            stage: Stage { rain_curve: storage.open_asset(&VfsPath::new(Mount::Asset,"PS3_GAME/USRDIR/EBOOT.elf")?)
                .ok().and_then(|r|crate::water::RainCurve::from_elf(r.as_ref()).ok()), ..Stage::default() },
            records: Vec::new(),
            player: None,
            started: false,
            probes: Default::default(),
            light: None,
            script_error: None,
            movie: None,
            soundtrack: Default::default(),
            movie_video: false,
            movie_early: None,
            movie_waiting_for_sound: None,
            backdrop: LoadingBackdrop::Clear,
            ui: None,
            catalog: None,
            free: false,
            camera_clips: HashMap::new(),
            sky: None,
            probe_environment: None,
            drawable_probes: HashMap::new(),
            menu_pages: Vec::new(),
            menu_font: Default::default(),
            logo: None,
            menu_edge: None,
            player_rig: None,
            anim_table: None,
            anim_graph: None,
            characters: Vec::new(),
            speech: None,
            has_save: false,
            hud_defs: HashMap::new(),
            reticles:HashMap::new(),
            ammo_panels: HashMap::new(), ammo_quad_count: 0, ammo_request: Default::default(),
            camera_settings: Default::default(),
            combo: None,
            combo_state: None,
            hud_pak: None,
            hud_images: HashMap::new(),
            hud_shown: String::new(),
            player_health: Default::default(),
            player_gun: Default::default(),
            gun_weapon: None, magazine_by_weapon: HashMap::new(),
            fell: false,
            scripted_death: false,
            forced_fire: false,
            melee_damage: 0.,
            player_hidden: false,
            death_state: None,
            last_reaction: f64::NEG_INFINITY,
            hurt_now: false,
            melee_target: None,
            death: None,
            combat_rng: 0x1234_5678,
            banks: Default::default(),
            motion_tracks: Default::default(),
            prop_track_packages:Default::default(),prop_track_assets:Default::default(),
            prop_cue_clocks:Default::default(),prop_streams:Default::default(),
            motion_profiles: Default::default(),
            motion_mesh: None,
            motion_clock: Default::default(),
            motion_cue_count: 0,
            last_motion_cue: None,
            sound_pending: Vec::new(),
            speech_pending: Vec::new(),
            prepared_speech: Default::default(),
            preroll_hits: 0,
            speech_channels: HashMap::new(),
            npc_rigs: HashMap::new(),
            npc_anim: None,
            anim_sets: Default::default(),
            npcs: Vec::new(),
            npc_clips: HashMap::new(),
            npc_packages: HashMap::new(),
            particles: Default::default(),
            part_modules: HashSet::new(),
            waiting_particle_groups: Default::default(),
            untextured: HashSet::new(),
            particle_roles: HashMap::new(),
            particle_materials: None,
            snow_trench: None,river_draw:Default::default(),rain_draw:Default::default(),textured_fog:None,
            snow_submitted: 0,
            particle_textures: HashMap::new(),
            particle_coverage: HashMap::new(),
            particle_detail_masks: HashMap::new(),particle_volume_inputs:HashMap::new(),particle_field_inputs:HashMap::new(),particle_wispy_inputs:HashMap::new(),
            effects: Vec::new(),
            entity_rigs: HashMap::new(),
            own_rigs: HashMap::new(),
            anim_packages: HashMap::new(),
            skeletons: HashMap::new(),
            rig_libraries: HashMap::new(),
            libraries: HashMap::new(),
        };
        // post-56 / f16-resolve-fog, technique 2 (FP 136): the static
        // T0 descriptor references the authored textured-fog-alpha image.
        // Decode once: camera/record changes only update its projection.
        if let Some(path)=package_path(&session.mount,"post-56") {
            let fog = (|| -> Result<Option<VfsPath>> {
                let p=crysirror_core::service::MemoryAssetReader(read_all(session.mount.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into());
                let directory=Directory::read(&p)?;
                for it in directory.items.iter().filter(|it|it.kind=="VRAM_DESC") {
                    if let Ok(d)=crate::texture::VramDesc::read(&p,it.payload_offset)
                        && d.name.to_ascii_lowercase().contains("/textured-fog-alpha.tga/") {
                        let img=d.decode(&p,directory.texture_base)?;
                        return Ok(Some(host.upload_rgba(self.client,0x4e46_0001,img.width,img.height,&img.rgba)?));
                    }
                }
                Ok(None)
            })();
            match fog {Ok(texture)=>session.textured_fog=texture,Err(e)=>session.stage.log(format!("post fog texture: {e:#}"))}
        }
        if self.config.viewer() {
            let level = self.config.level.as_deref().unwrap_or("menu-temple");
            session.current = session.levels.iter().position(|(n, _)| n == level).with_context(|| format!("unknown Naughty Dog level {level}"))?;
        } else {
            let (_, text) = registry.open(open("text1.psarc")?, Some("sony/psarc"), &context)?;
            let text = ArchiveMount::new(text, context.clone())?;
            let catalog = format!("{}.common", self.config.language.unwrap_or(2));
            session.catalog = text.open(&catalog).ok().map(|r| read_all(r.as_ref(), 16 << 20)).transpose()?;
            let (_, dc) = registry.open(open("dc1.psarc")?, Some("sony/psarc"), &context)?;
            let modules = ArchiveMount::new(dc, context.clone())?;
            let mut game = Game::boot(&modules, &mut session.stage)?;
            if self.config.task.is_some() {
                game.rt.reset_starting_weapons()?; // original chapter-select path
            }
            match crate::game::ModuleSource::read(&modules, "vox").and_then(|b| crate::vox::VoxTable::parse(&b)) {
                Ok(t) => session.stage.vox = Some(Arc::new(t)),
                Err(e) => session.stage.log(format!("vox.bin: {e:#}")),
            }
            let combat = (|| -> Result<crate::combat::CombatData> {
                let names = ["weapons", "ai", "damage-settings", "dda-settings"];
                let bytes = names.iter().map(|n| crate::game::ModuleSource::read(&modules, n)).collect::<Result<Vec<_>>>()?;
                let mut modules_vec: Vec<(&str, &[u8])> = names.iter().copied().zip(bytes.iter().map(Vec::as_slice)).collect();
                let pickup = crate::game::ModuleSource::read(&modules, "player-weapon-settings").ok();
                if let Some(settings) = &pickup { modules_vec.push(("player-weapon-settings", settings)); }
                let modules = modules_vec;
                crate::combat::CombatData::parse(&modules)
            })();
            match combat {
                Ok(c) => session.stage.combat = Some(Arc::new(c)),
                Err(e) => session.stage.log(format!("combat tables: {e:#}")),
            }
            match crate::game::ModuleSource::read(&modules, "camera").and_then(|b| crate::camera_settings::CameraSettings::parse(&b)) {
                Ok(c) => session.camera_settings = c,
                Err(e) => session.stage.log(format!("camera.bin: {e:#}")),
            }
            match crate::game::ModuleSource::read(&modules, "player-combos").and_then(|b| crate::combo::Combo::parse(&b)) {
                Ok(c) => session.combo = Some(c),
                Err(e) => session.stage.log(format!("player-combos.bin: {e:#}")),
            }
            session.hud_defs = crate::game::ModuleSource::read(&modules, "hud-settings").and_then(|b| {
                session.ammo_panels=crate::hud::ammo_panels(&b)?;
                session.reticles=crate::hud::reticles(&b)?;
                crate::hud::parse(&b)
            }).unwrap_or_else(|e| {
                session.stage.log(format!("hud-settings.bin: {e:#}"));
                HashMap::new()
            });
            session.has_save = VfsPath::new(Mount::Save, crate::save::PATH).ok().and_then(|p| host.read(self.client, &p).ok()).is_some_and(|b| crate::save::Progress::from_bytes(&b).is_ok());
            match crate::game::ModuleSource::read(&modules, "audio").and_then(|b| crate::sound::SoundTable::parse(&b)) {
                Ok(t) => session.stage.sounds = Some(Arc::new(t)),
                Err(e) => session.stage.log(format!("audio.bin: {e:#}")),
            }
            let mesh_audio = crate::game::ModuleSource::read(&modules, "mesh-audio-config")?;
            session.motion_profiles = crate::motion_sound::mesh_profiles(&mesh_audio)?;
            if session.actors.exists("proto-eff.pak") {
                let source = session.actors.open("proto-eff.pak")?;
                let package = crate::mesh::Loaded::read(source.as_ref(), PACKAGE_LIMIT)?;
                session.motion_tracks = crate::motion_sound::Tracks::read(&package)?;
            }
            match open(BANKS).and_then(|r| Ok(registry.open(r, Some("sony/psarc"), &context)?)).and_then(|(_, a)| ArchiveMount::new(a, context.clone())) {
                Ok(mount) => {
                    for name in mount.list().unwrap_or_default().into_iter().filter(|n| n.ends_with(".bnk")) {
                        match mount.open(&name).map_err(anyhow::Error::from).and_then(|r| crate::sound::Bank::read(&name, r)) {
                            Ok(bank) => session.banks.add(bank),
                            Err(e) => session.stage.log(format!("{name}: {e:#}")),
                        }
                    }
                }
                Err(e) => session.stage.log(format!("banks: {e:#}")),
            }
            match open(SPEECH).and_then(|r| Ok(registry.open(r, Some("sony/psarc"), &context)?)) {
                Ok((_, a)) => session.speech = ArchiveMount::new(a, context.clone()).ok(),
                Err(e) => session.stage.log(format!("speech: {e:#}")),
            }
            session.characters = crate::game::ModuleSource::read(&modules, "spawn-character").and_then(|b| crate::characters::parse(&b)).unwrap_or_default();
            match crate::game::ModuleSource::read(&modules, "anim-npc").and_then(|b| {
                let graph = crate::anim_tree::Graph::load("anim-npc", &b)?;
                Ok((crate::anim_state::parse_module(&graph.dc, graph.module)?, graph))
            }) {
                Ok((table, graph)) => session.npc_anim = Some((graph, table)),
                Err(e) => session.stage.log(format!("anim-npc.bin: {e:#}")),
            }
            session.anim_sets = crate::game::ModuleSource::read(&modules, "anim-sets").and_then(|b| crate::anim_sets::AnimSets::parse(&b)).unwrap_or_else(|e| {
                session.stage.log(format!("anim-sets.bin: {e:#}"));
                Default::default()
            });
            match crate::game::ModuleSource::read(&modules, "anim-player").and_then(|b| {
                let graph = crate::anim_tree::Graph::new(&b)?;
                Ok((crate::anim_state::parse_loaded(&graph.dc)?, graph))
            }) {
                Ok((table, graph)) => {
                    session.anim_table = Some(table);
                    session.anim_graph = Some(graph);
                }
                Err(e) => session.stage.log(format!("anim-player.bin: {e:#}")),
            }
            session.menu_pages = crate::game::ModuleSource::read(&modules, "menu").and_then(|b| crate::menu::pages(&b)).unwrap_or_else(|e| {
                session.stage.log(format!("menu.bin: {e:#}"));
                Vec::new()
            });
            session.menu_font = crate::menu_font::MenuFont::load(host, self.client, storage.as_ref(), self.config.language.unwrap_or(2))
                .unwrap_or_else(|e| {
                    session.stage.log(format!("menu font: {e:#}"));
                    Default::default()
                });
            if let Err(e) = Self::load_menu_art(host, self.client, &mut session) {
                session.stage.log(format!("menu.pak artwork: {e:#}"));
            }
            let g = &game.rt.inner.tasks;
            session.tasks = g.ordered_subnodes();
            let task = self.config.task.clone().or_else(|| game.default_task()).context("the task graph has no story task")?;
            let (chapter, name) = task.split_once('/').map_or((None, task.as_str()), |(c, n)| (Some(c), n));
            session.current = session.tasks.iter().position(|&(i, j)| g.nodes[i].subnodes[j].name == name
                && chapter.is_none_or(|c| c == g.nodes[i].name)).with_context(|| format!("unknown Naughty Dog task {task}"))?;
            session.modules = Some(modules);
            session.game = Some(game);
        }
        self.begin(host, &mut session)?;
        Ok(session)
    }

    /// Select the task subnode `session.current` and its levels.
    fn plan(session: &mut Session) -> Result<TaskPlan> {
        let game = session.game.as_mut().context("task mode")?;
        let (node, sub) = session.tasks[session.current];
        game.rt.select_task((node, sub))?;
        let name = game.rt.inner.tasks.nodes[node].subnodes[sub].name.clone();
        let n = &game.rt.inner.tasks.nodes[node];
        let s = &n.subnodes[sub];
        if let Some(g)=session.train_replay.as_mut() {g.plan(&n.name, &s.name, &s.level, &n.world)?;}
        // A subnode without a level (most movies) loads nothing.
        if s.level.is_empty() {
            return Ok(TaskPlan { name, level: String::new(), continue_player: None, continue_allies: Vec::new(), continue_roles: Vec::new(), continue_camera: None, levels: Vec::new(), regions: Vec::new(), menu: false });
        }
        // The EBOOT's main-menu manager (`sub_98478`) loads `menu-temple`
        // and views it through a fixed camera (`sub_98634`,
        // `CameraControlFixed`); the subnode's own level `menu` only holds
        // the localized logo board drawn as 2D art. `menu-temple`'s `cache`
        // list preloads the first story level and is not displayed.
        if matches!(s.manager, crate::task::Manager::MainMenu) {
            return Ok(TaskPlan { name, level: MENU_LEVEL.into(), continue_player: None, continue_allies: Vec::new(), continue_roles: Vec::new(), continue_camera: None, levels: vec![MENU_LEVEL.into()], regions: Vec::new(), menu: true });
        }
        let mut levels = vec![s.level.clone()];
        for c in session.all_levels.get(&s.level).map(|l| l.caches.as_slice()).unwrap_or_default() {
            if !levels.contains(c) {
                levels.push(c.clone());
            }
        }
        if !n.world.is_empty() && !levels.contains(&n.world) {
            levels.push(n.world.clone());
        }
        Ok(TaskPlan { name, level: s.level.clone(), continue_player: s.continue_player.clone(), continue_allies: s.continue_allies.clone(), continue_roles: s.continue_roles.clone(), continue_camera: s.continue_camera.clone(), levels, regions: Vec::new(), menu: false })
    }

    /// Unload the presented level and queue the packages of the current
    /// level (viewer) or task subnode.
    fn begin(&self, host: &mut dyn HostServices, session: &mut Session) -> Result<()> {
        session.last_body_mask.clear();
        session.last_reflection_plane=None;
        if let Some(b)=session.journal.take(){host.release_model(self.client,&b.hero_source)?;}
        let mut world = vec![environment(None, None)];
        for (id, asset) in session.entities.drain(..) {
            world.push(json!({"op": "despawn", "id": id}));
            host.release_model(self.client, &asset)?;
        }
        for e in session.effects.drain(..) {
            if e.live {
                world.push(json!({"op": "despawn", "id": e.id}));
            }
        }
        session.triangles = 0;
        session.packages.clear();
        session.load_volumes.clear();
        session.static_package_draws.clear();session.hidden_static_packages.clear();session.display_alternates.clear();
        session.task_origin=glam::Vec3::ZERO;
        session.active_load_volumes.clear();
        session.stream_from = None;
        session.stage.camera_eye = None;
        session.bounds = None;
        session.start = None;
        session.lit = false;
        session.records.clear();
        session.stage.ground = Ground::default();
        session.player = None;
        session.started = false;
        session.probes = Default::default();
        session.drawable_probes.clear();
        session.light = None;
        for image in [session.sky.take(), session.probe_environment.take()].into_iter().flatten() {
            host.release_model(self.client, &image)?;
        }
        session.script_error = None;
        self.leave_soundtrack(host, session)?;
        session.movie_early = None;
        session.movie = None;
        // A task left during its movie stops the video and its layer.
        let mut layers = vec![json!({"op": "put", "layer": {"id": FADE_LAYER, "rect": [0, 0, SCREEN[0], SCREEN[1]], "paint": {"kind": "solid", "color": [0, 0, 0, 0]}}})];
        if std::mem::take(&mut session.movie_video) {
            world.push(json!({"op": "set_video", "name": "movie", "video": null}));
            layers.push(json!({"op": "remove", "id": MOVIE_LAYER}));
        }
        session.ui = None;
        session.stage.walk_destination = None;
        if let Some(pose) = &mut session.stage.foot_pose { pose.layers = Default::default(); }
        session.stage.detached_platforms.clear();
        session.stage.binding_generations.clear();
        session.stage.frozen_nonphysical_bindings.clear();
        session.stage.predicted_bindings.clear();
        session.stage.rope_collision_until.clear();
        session.stage.player_grappled = false;
        session.stage.player_focus_ignored = false;
        session.stage.spawners.clear();
        session.stage.npc_spawners.clear();
        session.stage.party_spawners.clear();
        session.stage.agents.party_roles.clear();
        session.stage.player_locator = None;
        session.stage.follow_profile = None;
        session.stage.cover_camera_off_until=None;
        session.stage.player_cover_point=None;
        session.stage.npc_dead.clear();
        session.stage.agents = Default::default();
        session.stage.vehicles = Default::default();
        session.stage.splines.clear();
        for (_, light) in session.stage.lights.drain() {
            if light.published.is_some() {
                world.push(json!({"op": "despawn", "id": light.id}));
            }
        }
        session.stage.joints.retain(|k, _| *k == sid("player"));
        session.stage.navigation.clear();
        session.stage.water.clear();
        session.stage.cover.clear();
        for id in session.rain_draw.entities.drain(..){world.push(json!({"op":"despawn","id":id}));}
        session.rain_draw.previous=None;session.rain_draw.last=None;
        session.river_draw.clear(&mut world);
        session.stage.entities.clear();
        session.stage.accessories.clear();session.stage.accessory_rigs.clear();
        session.stage.leg_targets.clear();session.stage.leg_surfaces.clear();session.stage.leg_readers.clear();
        session.stage.leg_libraries.clear();session.stage.leg_overrides.clear();
        session.stage.leg_rays=0;session.stage.leg_contacts=0;
        session.stage.instance_params.clear();
        session.npcs.clear();
        session.stage.animations.clear();session.prop_cue_clocks.clear();
        session.stage.held_frames.clear();
        session.stage.camera = None;
        session.stage.named_follow=None;
        session.stage.camera_transition=None;
        session.stage.camera_rail=None;session.stage.camera_semi=None;
        session.stage.directed_camera = None;
        session.stage.camera_animations.clear();
        session.stage.poses.clear();
        session.stage.off_balance=None;
        session.stage.regions.clear();
        session.stage.player_regions.clear();
        session.stage.camera_script_regions.clear();
        session.stage.region_origins.clear();
        session.stage.particle_volumes.clear();
        session.stage.script_part_spawners.clear();
        session.waiting_particle_groups.clear();
        session.entity_rigs.clear();
        session.stage.visible.clear();
        session.stage.ops.clear();
        session.stage.fade = 0.;
        session.stage.fade_target = 0.;
        if session.game.is_some() {
            // A task restarts the script runtime from the booted modules.
            if let (Some(modules), Some(game)) = (&session.modules, &mut session.game) {
                if !game.rt.inner.procs.is_empty() {
                    // The PPU keeps the player's saved state across level
                    // loads; rebuilding script processes must not drop it.
                    let progress = crate::save::Progress::capture(&game.rt);
                    *game = Game::boot(modules, &mut session.stage)?;
                    progress.restore(&mut game.rt)?;
                }
            }
            let plan = Self::plan(session)?;
            let mut packages = Vec::new();
            for l in &plan.levels {
                for p in session.all_levels.get(l).map(|l| l.packages.as_slice()).unwrap_or_default() {
                    if !packages.contains(p) {
                        packages.push(p.clone());
                    }
                }
            }
            session.stage.levels = plan.levels.iter().map(|l| sid(l)).collect();
            session.pending = packages.into_iter().map(Load::Package).collect();
            session.plan = Some(plan);
        } else {
            session.pending = session.levels[session.current].1.iter().cloned().map(Load::Package).collect();
        }
        host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": layers, "world": world}))?)?;
        Ok(())
    }

    /// Load and present the next queued package; frame the camera once the
    /// level's start camera is known or the last package is in.
    fn load_next(&self, host: &mut dyn HostServices, session: &mut Session) -> Result<()> {
        let Some(step) = session.pending.pop_front() else { return Ok(()) };
        let started = std::time::Instant::now();
        let what = match &step {
            Load::Package(n) => format!("package {n}"),
            Load::Actor(a, _) => format!("actor {a}"),
            Load::Particles(s) => format!("particles ×{}", s.len()),
            Load::Part(n, _, _) => format!("part {n}"),
        };
        let mut world = Vec::new();
        let package_name = match step {
            Load::Package(name) => name,
            Load::Actor(art, spawners) => {
                self.load_actor(host, session, &art, &spawners, &mut world)?;
                String::new()
            }
            Load::Particles(spawners) => {
                self.load_particles(host, session, &spawners, &mut world)?;
                String::new()
            }
            Load::Part(name, path, meshes) => {
                let package = session.mount.open(&path)?;
                let directory = Directory::read(package.as_ref())?;
                self.upload_meshes(host, session, &name, &path, meshes, package.as_ref(), &directory, &mut world)?;
                String::new()
            }
        };
        if let Some(path) = (!package_name.is_empty()).then(|| package_path(&session.mount, &package_name)).flatten() {
            // Read and relocate the package once; every item below parses
            // the same copy.
            let package: Arc<dyn AssetReader> = Arc::new(crysirror_core::service::MemoryAssetReader(read_all(session.mount.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into()));
            let read_ms = started.elapsed().as_millis();
            let directory = Directory::read(package.as_ref())?;
            let loaded = crate::mesh::Loaded::read(package.as_ref(), PACKAGE_LIMIT)?;
            let package_origin=crate::region::package_origin(&loaded)?;
            if loaded.directory.items.iter().any(|i|i.kind=="LEVEL_OFFSET_1") &&
                session.plan.as_ref().and_then(|p|session.all_levels.get(&p.level)).is_some_and(|l|l.packages.contains(&package_name)){
                session.task_origin=package_origin;
            }
            let mut meshes = scene::meshes_of(&loaded, &directory)?;
            session.stage.log(format!("load timing {package_name}: read {read_ms} ms, decoded {} ms", started.elapsed().as_millis()));
            if session.game.is_some() {
                if let Some(item) = directory.items.iter().find(|i| i.kind == "LIGHT_TABLE_1") {
                    session.probes.add_table(&loaded, item.payload_offset as usize, package_origin.to_array())?;
                }
            }
            if !session.lit {
                if let Some(item) = directory.items.iter().find(|i| i.kind == "LIGHT_TABLE_1") {
                    if let Some(light) = scene::level_light(&loaded, item.payload_offset as usize)? {
                        world.push(environment(Some(&light), session.sky.as_ref()));
                        session.light = Some(light);
                        session.lit = true;
                    }
                }
            }
            // Spawned art groups follow the level packages.
            let mut groups: std::collections::BTreeMap<String, Vec<SpawnerRecord>> = Default::default();
            let mut emitters = Vec::new();
            for item in directory.items.iter().filter(|i| i.kind == "SPAWNER_GROUP") {
                for s in scene::spawner_records(&loaded, item.payload_offset as usize)? {
                    session.stage.spawners.insert(sid(&s.name), s.clone());
                    if s.process_type == sid("Soldier") || s.process_type == sid("SlaBeast") {
                        session.stage.npc_spawners.insert(sid(&s.name));
                    }
                    if let Some(art) = s.art_group.clone() {
                        groups.entry(art).or_default().push(s.clone());
                    }
                    if s.process_type == sid("PartSpawner") {
                        emitters.push(s.clone());
                    }
                    session.records.push(s);
                }
            }
            for (art, list) in groups {
                session.pending.push_back(Load::Actor(art, list));
            }
            if !emitters.is_empty() {
                session.pending.push_back(Load::Particles(emitters));
            }
            if session.start.is_none() {
                if let Some(item) = directory.items.iter().find(|i| i.kind == "CAMERA_TABLE_1") {
                    if let Some(c) = scene::start_camera(&loaded, item.payload_offset as usize)? {
                        // The level's start camera (`CAMERA_TABLE_1`, metres).
                        session.camera = Camera { eye: c.position, yaw: c.forward[0].atan2(-c.forward[2]), pitch: c.forward[1].clamp(-1., 1.).asin(), speed: 5. };
                        if session.game.is_none() {
                            world.push(session.camera.op());
                        }
                        session.start = Some(c);
                    }
                }
            }
            if session.game.is_some() {
                // Native collision and climb edges where the package has
                // them; otherwise its render triangles.
                let native = crate::collision::level_object(&loaded).unwrap_or_else(|e| {
                    session.stage.log(format!("{package_name}: collision: {e:#}"));
                    crate::collision::Object::default()
                });
                if native.triangles.is_empty() {
                    if Self::graphics_collision_fallback(&directory,session.display_alternates.contains(&package_name)) {
                        session.stage.ground.add(&meshes);
                    }
                } else {
                    session.stage.ground.add_collision(&native.triangles);
                }
                session.stage.ground.add_feature_db(&native.features);
                session.stage.cover.extend(native.features.corners.iter().filter_map(crate::nav::cover));
                match crate::nav::nav_meshes(&loaded, &directory) {
                    Ok(meshes) => meshes.into_iter().for_each(|m| session.stage.navigation.add(m)),
                    Err(e) => session.stage.log(format!("{package_name}: nav meshes: {e:#}")),
                }
                match crate::water::bodies(&loaded, &directory) {
                    Ok(w) => session.stage.water.extend(w),
                    Err(e) => session.stage.log(format!("{package_name}: water: {e:#}")),
                }
                match crate::nav::splines(&loaded, &directory) {
                    Ok(splines) => session.stage.splines.extend(splines.into_iter().map(|s| (s.id, s))),
                    Err(e) => session.stage.log(format!("{package_name}: splines: {e:#}")),
                }
                for item in directory.items.iter().filter(|i| i.kind == "REGION_TREE") {
                    match crate::trigger::regions(&loaded, item.payload_offset as usize) {
                        Ok(regions) => {
                            // Their enter/exit lambdas run in the script VM
                            // with the package mapped.
                            let base = match session.game.as_mut() {
                                Some(game) if regions.iter().any(|r| r.enter.is_some() || r.exit.is_some() || r.inside.is_some()) => Some(game.rt.dc.map_package(sid(&package_name), &loaded.data, loaded.pointers())?),
                                _ => None,
                            };
                            let at = |o: Option<usize>| base.zip(o).and_then(|(b, o)| u32::try_from(o).ok().map(|o| b + o));
                            let first=session.stage.regions.len();
                            for (i,r) in regions.iter().enumerate(){
                                if r.categories.contains(&0x7f9f90df){session.stage.region_origins.insert(first+i,package_origin);}
                                let owners=Self::particle_region_owners(r);
                                if !owners.is_empty(){session.stage.particle_volumes.push((first+i,package_origin,owners));}
                            }
                            let new_particle_module=regions.iter().any(|r|r.part_module.is_some_and(|m|!session.part_modules.contains(&m)));
                            if new_particle_module && !session.waiting_particle_groups.is_empty(){
                                session.pending.push_back(Load::Particles(Vec::new()));
                            }
                            session.stage.regions.extend(regions.into_iter().map(|r| {
                                let callbacks = [at(r.enter), at(r.inside), at(r.exit)];
                                (r, callbacks)
                            }));
                        }
                        Err(e) => session.stage.log(format!("{package_name}: trigger regions: {e:#}")),
                    }
                }
                if let Some(item) = directory.items.iter().find(|i| i.kind == "REGION_TREE") {
                    let regions = crate::region::load_regions(&loaded, item.payload_offset as usize)?;
                    if !regions.is_empty() {
                        let game = session.game.as_mut().context("load-region runtime")?;
                        let base = game.rt.dc.map_package(sid(&package_name), &loaded.data, loaded.pointers())?;
                        for region in regions {
                            for (_,name) in region.entries.iter().filter(|(k,_)|crate::region::no_display_key(*k)) {
                                if let Some(level)=session.all_levels.get(name) {
                                    session.display_alternates.extend(level.packages.iter().cloned());
                                }
                            }
                            let id = sid(&region.name);
                            if let Some(i) = session.stage.regions.iter().rposition(|(r, _)| r.id == id && r.categories.contains(&sid("camera"))) {
                                let scheme = region.scheme.map(|off| u32::try_from(off).map(|offset| base + offset)).transpose()?;
                                session.load_volumes.push((i, region, scheme,package_origin));
                            }
                        }
                    }
                }
            }
            // Water has its own 40-byte vertex stream, NOT PM_COLLECTION.
            // Append only after deriving ground/cover from solid geometry.
            let next=&mut session.next_model;
            let modules=session.modules.as_ref();
            match session.river_draw.load(&loaded,package.as_ref(),||crate::game::ModuleSource::read(modules.context("river profiles")?,"water-parameters"),|bin|{
                *next+=1;Ok(host.upload_model(self.client,0x4e44_0000+*next,bin)?.relative().into())
            }){
                Ok(ids) if !ids.is_empty()=>session.stage.log(format!("original refractive water {package_name}: {ids:?}")),
                Err(e)=>{eprintln!("original refractive water {package_name}: {e:#}");session.stage.log(format!("original refractive water {package_name}: {e:#}"));},
                _=>(),
            }
            match session.river_draw.load_cascade(&loaded,package.as_ref(),&mut meshes,|bin|{
                *next+=1;Ok(host.upload_model(self.client,0x4e44_0000+*next,bin)?.relative().into())
            }){
                Ok(ids) if !ids.is_empty()=>session.stage.log(format!("original cascading water {package_name}: {ids:?}")),
                Err(e)=>{eprintln!("original cascading water {package_name}: {e:#}");session.stage.log(format!("original cascading water {package_name}: {e:#}"));},
                _=>(),
            }
            match crate::water::reflection_receivers(&loaded,&directory) {
                Ok(receivers)=>meshes.extend(receivers),
                Err(e)=>session.stage.log(format!("{package_name}: water receivers: {e:#}")),
            }
            let sky = if package_name.starts_with("sky-") { scene::sky_texture(&meshes, package.as_ref(), &directory)? } else { None };
            if let Some(image) = sky {
                // The sky is drawn behind everything at infinity, as the
                // environment image, not as a 50 m mesh around the origin.
                let rendered = crysirror_asset::sky::ImageSky { width: image.width, height: image.height, rgba: &image.rgba, u_offset: 0., zenith_span: std::f32::consts::FRAC_PI_2, scale: 1. }.render(2048, 1024)?;
                session.next_model += 1;
                let path = host.upload_hdr(self.client, 0x4e44_0000 + session.next_model, rendered.width, rendered.height, &rendered.rgb)?;
                if let Some(old) = session.sky.replace(path) {
                    host.release_model(self.client, &old)?;
                }
                if session.lit && session.game.is_none() {
                    world.push(environment(session.light.as_ref(), session.sky.as_ref()));
                }
            } else if let Some((l, h)) = scene::placed_bounds(&meshes) {
                session.bounds = Some(match session.bounds {
                    None => (l, h),
                    Some((a, b)) => (std::array::from_fn(|k| a[k].min(l[k])), std::array::from_fn(|k| b[k].max(h[k]))),
                });
                session.triangles += meshes.iter().flat_map(|m| &m.fragments).map(|f| f.triangles.len()).sum::<usize>();
                session.packages.push(package_name.clone());
                self.upload_meshes(host, session, &package_name, &path, meshes, package.as_ref(), &directory, &mut world)?;
            }
        }
        session.stage.log(format!("load timing {what}: {} ms", started.elapsed().as_millis()));
        // Wait for the checkpoint's spawners before selecting a start
        // point. World packages are not guaranteed to arrive last.
        if session.pending.is_empty() && !session.started && !session.load_volumes.is_empty() {
            let start = session.plan.as_ref().and_then(|plan| {
                plan.continue_camera.iter().chain(plan.continue_player.iter())
                    .find_map(|name| session.stage.spawners.get(&sid(name)).map(|s| s.position))
            }).or_else(|| session.start.as_ref().map(|cam| cam.position));
            if let Some(point) = start { self.update_load_regions(session, point)?; }
        }
        if session.pending.is_empty() && session.started {
            // Entering a new volume must not respawn the player, reset the
            // current VM or replay this checkpoint's on-start callback.
            if let Some((records, regions)) = session.stream_from.take() {
                session.stage.ground.prepare();
                if let (Some(game), Some(modules)) = (session.game.as_mut(), session.modules.as_ref()) {
                    game.start(modules, &mut session.stage, &session.records[records..])?;
                    Self::start_region_scripts_from(game, &session.stage, regions)?;
                }
                world.append(&mut session.stage.ops);
            }
        } else if session.pending.is_empty() {
            let (lo, hi) = session.bounds.unwrap_or(([-5.; 3], [5.; 3]));
            let (center, size): ([f32; 3], f32) = (std::array::from_fn(|k| (lo[k] + hi[k]) * 0.5), (0..3).map(|k| hi[k] - lo[k]).fold(0., f32::max));
            session.camera.speed = (size * 0.05).clamp(2., 50.);
            if session.game.is_some() {
                if session.sky.is_none() && session.probe_environment.is_none() {
                    let fixed_eye = session.plan.as_ref().filter(|p| p.menu).and(session.start.as_ref()).map(|c| c.position);
                    if let Some(image) = session.probes.reflection_environment(fixed_eye) {
                        session.next_model += 1;
                        session.probe_environment = Some(host.upload_hdr(self.client, 0x4e44_0000 + session.next_model, image.width, image.height, &image.rgb)?);
                    }
                }
                self.start_task(session, &mut world)?;
                host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": [], "world": std::mem::take(&mut world)}))?)?;
                self.enter_task(host, session)?;
            } else if session.start.is_none() {
                // South of the placed bounds, slightly above, facing them.
                session.camera = Camera { eye: [center[0], center[1] + size * 0.15, center[2] + size * 0.6], yaw: 0., pitch: -0.15, speed: session.camera.speed };
                world.push(session.camera.op());
            }
        }
        if !world.is_empty() {
            host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": [], "world": world}))?)?;
        }
        Ok(())
    }

    // A resident scenery alternate with no native BG object is art, not a
    // second collider. Preserve the existing fallback for assets with a
    // declared but currently undecodable physical object.
    fn graphics_collision_fallback(directory:&Directory,display_alternate:bool)->bool{
        !display_alternate || directory.items.iter().any(|i|i.kind=="COLLISION_DATA_HAVOK_BG")
    }

    /// Upload a package's meshes as one model and spawn it; a model over
    /// the host limit is split into two halves queued as separate steps.
    #[allow(clippy::too_many_arguments)]
    fn upload_meshes(&self, host: &mut dyn HostServices, session: &mut Session, name: &str, path: &str, mut meshes: Vec<crate::mesh::Mesh>, package: &dyn AssetReader, directory: &Directory, world: &mut Vec<serde_json::Value>) -> Result<()> {
        // `to_glb` refuses a model over the import limit; split on either.
        let probes = (!session.probes.is_empty()).then_some(&session.probes);
        let encoded=scene::document_lit(name, &meshes, package, directory, MAX_TEXTURE, probes, None)?.to_glb();
        let glb=match encoded {
            Ok(glb) if glb.len()<=MODEL_LIMIT=>Some(glb),
            Err(e) if meshes.len()<=1=>return Err(e).with_context(|| format!("{name}: single mesh export")),
            _=>None,
        };
        let Some(glb) = glb else {
            ensure!(meshes.len() > 1, "{name}: one mesh exceeds the model limit");
            let second = meshes.split_off(meshes.len() / 2);
            session.pending.push_front(Load::Part(name.to_owned(), path.to_owned(), second));
            session.pending.push_front(Load::Part(name.to_owned(), path.to_owned(), meshes));
            return Ok(());
        };
        session.next_model += 1;
        let asset = host.upload_model(self.client, 0x4e44_0000 + session.next_model, &glb)?;
        let id = 0x100 + session.next_model;
        world.push(json!({"op": "spawn", "entity": {"id": id, "name": name, "geometry": {"kind": "scene", "asset": asset.relative()}}}));
        if session.game.is_some() {
            session.static_package_draws.entry(name.to_owned()).or_default().push(id);
            if session.hidden_static_packages.contains(name) {world.push(json!({"op":"set_visible","id":id,"visible":false}));}
        }
        session.entities.push((id, asset));
        Ok(())
    }

    /// The environment of a loaded level: the light table's sun, ambient
    /// from the baked probes' mean irradiance and the level's sky image
    /// (`sky-…` package) as background and image-based light. Without a
    /// sky image the environment is black and its light scaled to the
    /// probes' brightness (the procedural daylight sky would otherwise
    /// light night and cave levels).
    /// The render settings in force: those of the render-settings region
    /// holding the camera, or without a player the first a level region
    /// names (`menu-temple-ingame10`: `*menu-temple-render-settings-01*`).
    /// Regions choosing their record by script lambda (`train-wreck`) are
    /// not evaluated.
    fn render_settings_name(session: &Session) -> Option<u32> {
        if let Some((a, b)) = session.stage.render_override {
            return Some(a ^ b.map_or(0, |(b, t)| b.rotate_left(7) ^ t.to_bits()));
        }
        Self::camera_region_settings(&session.stage)
    }

    fn camera_region_settings(stage: &Stage) -> Option<u32> {
        let eye = stage.camera_eye?;
        stage.regions.iter().find(|(r, _)| r.render_settings.is_some() && stage.holds_point(r, eye)).and_then(|(r, _)| r.render_settings)
    }

    fn render_settings(session: &Session) -> Option<crate::render_settings::RenderSettings> {
        let dc = &session.game.as_ref()?.rt.dc;
        // A script's record (priority 140) wins over the regions'.
        if let Some((a, b)) = session.stage.render_override {
            let first = crate::render_settings::read(dc, a).ok().flatten()?;
            return Some(match b.and_then(|(b, t)| crate::render_settings::read(dc, b).ok().flatten().map(|s| (s, t))) {
                Some((second, t)) => first.blend(&second, t.clamp(0., 1.)),
                None => first,
            });
        }
        let regions = &session.stage.regions;
        // Render-settings regions are `camera` regions: tested at the
        // camera (the eye of the last presented camera).
        let held = regions.iter().filter(|(r, _)| r.render_settings.is_some()).find(|(r, _)| session.player.is_some() && session.stage.camera_eye.is_some_and(|eye| session.stage.holds_point(r, eye)));
        // Without a player (the menu) the level's first record applies;
        // with one, only a region holding it selects a record.
        let region = held.or_else(|| if session.player.is_none() { regions.iter().find(|(r, _)| r.render_settings.is_some()) } else { None })?;
        let name = region.0.render_settings?;
        let settings = crate::render_settings::read(dc, name).ok().flatten();
        settings
    }

    fn refresh_drawable_probes(session: &mut Session, world: &mut Vec<serde_json::Value>) {
        if session.drawable_probes.is_empty() { return; }
        let count = session.probes.len();
        let initial = world.len();
        let mut moved = HashMap::new();
        for op in &world[..initial] {
            if op["op"] != "set_transform" { continue; }
            let Some(id) = op["id"].as_u64().and_then(|v|u32::try_from(v).ok()) else { continue };
            if session.drawable_probes.contains_key(&id)
                && let Ok(p) = serde_json::from_value::<[f32;3]>(op["transform"]["translation"].clone()) {
                moved.insert(id,p);
            }
        }
        for (&id,(old,prev_count)) in &mut session.drawable_probes {
            let p = moved.get(&id).copied().unwrap_or(*old);
            if count == *prev_count && glam::Vec3::from_array(p).distance_squared(glam::Vec3::from_array(*old)) < 0.01 { continue; }
            if let Some(probe) = session.probes.drawable_irradiance(p) {
                world.push(json!({"op":"set_diffuse_probe","id":id,"probe":probe}));
            }
            (*old,*prev_count)=(p,count);
        }
    }

    fn level_environment(session: &Session) -> Option<serde_json::Value> {
        if session.probes.is_empty() {
            return None;
        }
        let settings = Self::render_settings(session);
        let e = session.probes.mean_irradiance();
        let lum = 0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2];
        let area_sun = settings.and_then(|s| glam::Vec3::from_array(s.sun_direction).try_normalize().map(|dir| (dir.to_array(), s.sun_colour, s.sun_intensity)));
        let package_sun = session.light.as_ref().map(|l| (l.direction, l.color, l.intensity));
        let sun = area_sun.or(package_sun).map_or(json!(null), |(direction, colour, intensity)| {
            let color = colour.map(|c| c.clamp(0., 16.));
            json!({"direction": direction, "color": color, "intensity": intensity, "shadows": settings.is_none_or(|s| s.sun_shadow_distance > 0.), "shadow_strength": 1.0})
        });
        let ambient_scale = settings.map_or(1., |s| s.ambient_scale) * UNBAKED_AMBIENT;
        let mut env = json!({"op": "set_environment", "environment": {"screen_surface_lighting":std::env::var_os("ND_DIAG_INLINE_SURFACE_LIGHT").is_none(),"show_sky": session.sky.is_some(), "intensity": if session.sky.is_some() || session.probe_environment.is_some() { 1. } else { (lum * 4.).clamp(0.02, 1.) }, "ambient": e.map(|v| (v * ambient_scale).clamp(0., 16.)), "sun": sun, "tonemap": "filmic"}});
        // 0xc29d8 updates the primary level light from the area; 0xc32f8
        // converts its colour for the material LightDatabase, whereas
        // 0xc38c0 returns the unconverted colour for a separate consumer.
        if package_sun.is_some() {
            if let Some((_, colour, intensity)) = area_sun.or(package_sun) {
                env["environment"]["material_directional_radiance"] = json!(material_key_radiance(colour,intensity));
            }
        }
        match settings {
            // Each area supplies the Hable curve and its own exposure method.
            Some(s) => {
                let t = s.tonemap;
                if let Some((gain, offset)) = s.post_tint.affine()
                    && (gain != [1.;3] || offset != [0.;3])
                    && std::env::var_os("ND_DIAG_OMIT_POST_TINT").is_none()
                {
                    env["environment"]["grading"] = json!({"color_filter":gain,"color_offset":offset});
                }
                // C0 of the retail SPU post job mixes exposed HDR toward luma
                // before the RGB level operators. This is not post-tint saturation.
                if s.post_desaturation.is_finite() && (0.0..=1.0).contains(&s.post_desaturation)
                    && s.post_desaturation > 0.0 {
                    env["environment"]["grading"]["pre_filter_desaturation"]=json!(s.post_desaturation);
                }
                if s.dof.active() && std::env::var_os("ND_DIAG_NO_CAMERA_DOF").is_none() {
                    env["environment"]["depth_of_field"] = json!(s.dof);
                }
                if std::env::var_os("ND_DIAG_NO_SCENE_BLOOM").is_some() { env["environment"]["bloom"] = json!(0.); }
                if s.sun_shadow_distance > 0. {
                    env["environment"]["shadow_distance"] = json!(s.sun_shadow_end.max(0.1));
                }
                env["environment"]["baked_vertex_scale"] = json!(s.baked_vertex_scale.max(0.));
                env["environment"]["particle_tint"] = json!(s.particle_tint);
                env["environment"]["particle_layer_distances"] = json!(s.particle_layer_distances);
                if std::env::var_os("ND_DIAG_NATIVE_PARTICLE_COMPOSITE").is_some() && s.particle_edge_fixing_amount.is_finite() && s.particle_edge_fixing_amount>=0. {
                    env["environment"]["reduced_particle_edge"]=json!(s.particle_edge_fixing_amount);
                    env["environment"]["post_fog_layers"]=json!(s.post_fog());
                }
                env["environment"]["particle_field_lighting"]=json!(s.particle_field_lighting());
                env["environment"]["particle_ambient_tint"] = json!(std::array::from_fn::<_,3,_>(|i|s.particle_tint[i]*s.particle_ambient[i]));
                // Native environment group -> global material relocations (not screen grade).
                let rgb=|[i,r,g,b]:[f32;4]| [r*i,g*i,b*i];
                env["environment"]["snow_sheen"] = json!({"rim":rgb(s.snow_rim_irgb),"scatter":rgb(s.snow_scatter_irgb),"cosines":s.snow_angles});
                env["environment"]["filmic_curve"] = json!({"shoulder": t.shoulder, "linear": t.linear, "angle": t.angle, "toe": t.toe, "toe_numerator": t.toe_numerator, "toe_denominator": t.toe_denominator, "white": t.white, "exposure_bias": t.exposure_bias});
                // Native mode zero (PPU 0x7BB020) computes 2^manualEV and
                // never samples luminance for its gain. The shared exposure
                // setting is already expressed in stops. Other native modes
                // still use the adapter's approximate metering.
                if t.exposure_method == Some(0) {
                    env["environment"]["exposure"] = json!(t.manual_exposure);
                } else {
                    env["environment"]["auto_exposure"] = json!({"min_log2": -8.0, "max_log2": 8.0, "speed_up": 3.0, "speed_down": 1.0, "compensation": EXPOSURE_CALIBRATION});
                }
                // Native sub_123C1C labels settings+0x440 as :particles
                // / :tint, not :post / :tint-rgb-* (+0x520 onward). Do
                // not multiply every surface by the particles' color.
                // The record's fog as the fog writer (`sub_7587F8`) sets it
                // up: opacity `density·(1 − e^(−(a·b)²))` with
                // `a = ((d − distance-start)/distance-range)⁺` and the height
                // ramp `b = (1 − (y − height-start)/height-range)⁺`; a
                // negative range (the menu temple) thickens it upward.
                // Inactive below multiplier 1. Native post-56 material
                // f16-resolve-fog, shader 141 +0xb0/+0x160, recovers
                // view Z from sampled opaque depth. It is not |eye−P|.
                // Floor fog is separate from the post fog texture below.
                let f = s.fog;
                if f.density > 0. && f.distance_range > 0. && f.multiplier >= 1. {
                    let colour = f.colour.map(|c| c.clamp(0., 16.));
                    let falloff = if f.height_range != 0. { (1. / f.height_range).clamp(-100., 100.) } else { 0. };
                    env["environment"]["fog"] = json!({"color": colour, "density": 1. / f.distance_range, "height_falloff": falloff, "base_height": f.height_start, "start_distance": f.distance_start.max(0.), "max_opacity": f.density.clamp(0., 1.), "sun_scattering": 0.0, "model": "gaussian_view_depth"});
                    if f.noise_strength > 0.0001 && f.noise_near_fade>0.
                        && f.noise_near_range.iter().chain(&f.noise_far_range).all(|v| *v>=1e-5)
                        && let Some(texture)=&session.textured_fog {
                        // sub_77CC60 increments world offsets by frame dt ×
                        // 30 × authored speed. FP 142 modulates RGB, not alpha.
                        env["environment"]["fog"]["texture_modulation"]=json!({
                            "texture":texture.relative(),"strength":f.noise_strength,
                            "far_range":f.noise_far_range,"near_range":f.noise_near_range,
                            "far_velocity":f.noise_far_speed.map(|x|x*30.),
                            "near_velocity":f.noise_near_speed.map(|x|x*30.),"near_fade":f.noise_near_fade});
                    }
                }
            }
            None => {
                env["environment"]["auto_exposure"] = json!({"min_log2": -6.0, "max_log2": 2.0, "speed_up": 3.0, "speed_down": 1.0, "compensation": 0.5});
            }
        }
        if let Some(image) = session.sky.as_ref().or(session.probe_environment.as_ref()) {
            env["environment"]["hdr"] = json!(image.relative());
        }
        Some(env)
    }

    /// Once available, use the live menu camera as one unit. The package-table
    /// camera is for boot and sits ~14 cm away with a different orientation.
    fn menu_camera(session: &Session) -> serde_json::Value {
        Self::menu_camera_from(session.start.as_ref(), session.stage.spawners.get(&sid("menu-camera-1")))
    }

    fn menu_camera_from(start: Option<&scene::StartCamera>, live: Option<&SpawnerRecord>) -> serde_json::Value {
        if let Some(live) = live {
            return Self::spawner_camera(live);
        }
        let (eye, forward, up) = start.map_or(([0.; 3], [0., 0., 1.], [0., 1., 0.]), |c| (c.position, c.forward, c.up));
        let target: [f32; 3] = std::array::from_fn(|k| eye[k] + forward[k]);
        let vertical = start.map_or(46.8, |c| {
            let h = c.fov[0];
            if h.is_finite() && h > 0. && h < std::f32::consts::PI {
                (2. * ((h * 0.5).tan() * SCREEN[1] as f32 / SCREEN[0] as f32).atan()).to_degrees()
            } else { 46.8 }
        });
        json!({"op": "set_camera", "camera": {"eye": eye, "target": target, "up": up, "fov_y_degrees": vertical, "near": 0.1, "far": 20000.0}})
    }

    /// A scripted camera spawner: the eye at the spawner looking along its
    /// local +z (`cam-railing-center-intro-1` faces the climb start), up
    /// along its local +y, with its horizontal `fov` (75° without one).
    /// Camera-source transitions run after the destination pose is evaluated.
    fn spawner_camera(cam: &SpawnerRecord) -> serde_json::Value {
        let q = glam::Quat::from_array(cam.rotation).normalize();
        let (forward, up) = (q * glam::Vec3::Z, q * glam::Vec3::Y);
        let fov = cam.properties.iter().find(|(k, _)| *k == sid("fov")).and_then(|(_, v)| match v {
            crate::ss::Property::Float(f) => Some(*f),
            crate::ss::Property::Int(i) => Some(*i as f32),
            _ => None,
        });
        let h = fov.filter(|f| *f > 1. && *f < 170.).unwrap_or(75.);
        let vertical = (2. * ((h.to_radians() * 0.5).tan() * SCREEN[1] as f32 / SCREEN[0] as f32).atan()).to_degrees();
        let eye = glam::Vec3::from_array(cam.position);
        json!({"op": "set_camera", "camera": {"eye": eye.to_array(), "target": (eye + forward).to_array(), "up": up.to_array(), "fov_y_degrees": vertical, "near": 0.1, "far": 20000.0}})
    }

    /// The camera clip `clip` from the level's `actor` packages
    /// (`camera-train-wreck.pak` for `train-wreck`).
    fn camera_clip(session: &mut Session, clip: u32) -> Option<&CameraClip> {
        if !session.camera_clips.contains_key(&clip) {
            let mut found = None;
            let actors: Vec<String> = session.plan.iter().flat_map(|p| &p.levels).filter_map(|l| session.all_levels.get(l)).flat_map(|l| l.actors.iter().filter(|a| a.starts_with("camera-")).cloned()).collect();
            for actor in actors {
                let package = format!("{actor}.pak");
                if !session.actors.exists(&package) {
                    continue;
                }
                if !session.anim_packages.contains_key(&package) {
                    let Ok(bytes) = session.actors.open(&package).map_err(anyhow::Error::from).and_then(|r| Ok(read_all(r.as_ref(), PACKAGE_LIMIT)?)) else { continue };
                    let Ok(loaded) = crate::mesh::Loaded::read(&crysirror_core::service::MemoryAssetReader(bytes.into()), PACKAGE_LIMIT) else { continue };
                    session.anim_packages.insert(package.clone(), Arc::new(loaded));
                }
                let loaded = session.anim_packages[&package].clone();
                let Some((name, at)) = crate::anim::items(&loaded).find(|(n, _)| sid(n) == clip) else { continue };
                let fps = crate::anim::decode(&loaded, at, name, 1).map_or(30., |c| c.fps);
                found = CameraClip::read(&loaded,at,fps);
                session.stage.log(format!("camera clip {name}: {} frames",found.as_ref().map_or(0,|c|c.samples.len())));
                break;
            }
            session.camera_clips.insert(clip, found);
        }
        session.camera_clips.get(&clip).and_then(Option::as_ref)
    }

    /// Offset a `set_camera` op by the running camera animations: each
    /// loops its camera channel relative to its first frame, in camera
    /// space (+z forward, +y up), weighted by its blend (inferred
    /// application, SATD-nd-retail-runtime).
    fn animate_camera(session: &mut Session, op: &mut serde_json::Value) {
        let now = session.stage.now;
        session.stage.camera_animations.retain(|c| c.stop.is_none_or(|s| ((now - s) as f32) < c.blend.max(1e-3)));
        let running: Vec<(u32, f32, f32)> = session
            .stage
            .camera_animations
            .iter()
            .map(|c| {
                let t = (now - c.start) as f32;
                let w_in = if c.blend > 0. { t / c.blend } else { 1. };
                let w_out = c.stop.map_or(1., |s| if c.blend > 0. { 1. - (now - s) as f32 / c.blend } else { 0. });
                (c.clip, t, w_in.min(w_out).clamp(0., 1.))
            })
            .collect();
        let v3 = |v: &serde_json::Value| v.as_array().map(|a| glam::Vec3::new(a[0].as_f64().unwrap_or(0.) as f32, a[1].as_f64().unwrap_or(0.) as f32, a[2].as_f64().unwrap_or(0.) as f32));
        let cam = &op["camera"];
        let (Some(mut eye), Some(target), Some(mut up)) = (v3(&cam["eye"]), v3(&cam["target"]), v3(&cam["up"])) else { return };
        let mut forward = (target - eye).normalize_or_zero();
        let mut fov = cam["fov_y_degrees"].as_f64().unwrap_or(60.) as f32;
        let mut changed = false;
        for (clip, t, w) in running {
            let Some(c) = Self::camera_clip(session, clip) else { continue };
            let x = (t * c.fps).rem_euclid(c.samples.len() as f32);
            let (i, f) = (x.floor() as usize % c.samples.len(), x.fract());
            let (fa, ra, ta) = c.samples[i];
            let (fb, rb, tb) = c.samples[(i + 1) % c.samples.len()];
            let (f0, r0, t0) = c.samples[0];
            let rot = r0.inverse() * ra.slerp(rb, f);
            let offset = r0.inverse() * (ta.lerp(tb, f) - t0);
            let basis = glam::Mat3::from_cols(up.cross(forward).normalize_or_zero(), up, forward);
            let rot = glam::Quat::IDENTITY.slerp(rot, w);
            eye += basis * (offset * w);
            forward = basis * (rot * glam::Vec3::Z);
            up = basis * (rot * glam::Vec3::Y);
            if let (Some(a), Some(b), Some(base)) = (fa, fb, f0) {
                let half = |d: f32| (d.to_radians() * 0.5).tan();
                let zoom = (half(a + (b - a) * f) / half(base)).powf(w);
                fov = (2. * (half(fov) * zoom).atan()).to_degrees();
            }
            changed = true;
        }
        if changed {
            op["camera"]["eye"] = json!(eye.to_array());
            op["camera"]["target"] = json!((eye + forward).to_array());
            op["camera"]["up"] = json!(up.to_array());
            op["camera"]["fov_y_degrees"] = json!(fov);
        }
    }

    fn start_region_scripts(game: &mut crate::game::Game, stage: &Stage) -> Result<()> {
        Self::start_region_scripts_from(game, stage, 0)
    }

    fn start_region_scripts_from(game: &mut crate::game::Game, stage: &Stage, first: usize) -> Result<()> {
        for (region, _) in &stage.regions[first..] {
            if let Some(script) = region.state_script && game.rt.process_by_name(region.id).is_none() {
                // Region processes are independent, like spawner processes in Game::start.
                // Retain the diagnostic without freezing all unrelated script tracks.
                if !game.rt.dc.symbols.contains_key(&script) {
                    game.rt.inner.error(format!("region {} state script {script:#010x} is not loaded", region.name));
                    continue;
                }
                game.rt.spawn(region.id, script, Some(region.id)).with_context(|| format!("region {} state script {script:#010x}", region.name))?;
            }
        }
        Ok(())
    }

    /// Place the player and start the level's state-script processes.
    fn start_task(&self, session: &mut Session, world: &mut Vec<serde_json::Value>) -> Result<()> {
        session.stage.ground.prepare();
        // The environment follows the player's render-settings region, so
        // it is set once the player stands (the menu has none).
        session.player = None;
        if session.plan.as_ref().is_some_and(|p| p.menu) {
            if let Some(env) = Self::level_environment(session) {
                world.push(env);
            }
        }
        let plan = session.plan.as_ref().context("task plan")?;
        if plan.menu {
            let camera = Self::menu_camera(session);
            session.stage.camera_eye = session.start.as_ref().map(|c| c.position);
            world.push(camera);
            // Effects placed before the camera was known wake now.
            let line = format!("task {} level {}: menu camera", plan.name, plan.level);
            Self::update_effects(session, world);
            session.stage.log(line);
            let (Some(game), Some(modules)) = (session.game.as_mut(), session.modules.as_ref()) else { return Ok(()) };
            if let Err(e) = game.start(modules, &mut session.stage, &session.records).and_then(|n| { Self::start_region_scripts(game, &session.stage)?; Ok(n) }) {
                session.script_error = Some(format!("{e:#}"));
            }
            world.append(&mut session.stage.ops);
            session.started = true;
            return Ok(());
        }
        let spawner = plan.continue_player.as_deref().and_then(|n| session.stage.spawners.get(&sid(n))).cloned();
        let (position, yaw) = match &spawner {
            Some(s) => (s.position, yaw_of(s.rotation)),
            None => (session.start.as_ref().map_or([0.; 3], |c| c.position), session.camera.yaw),
        };
        let entity = spawner.as_ref().and_then(|s| session.stage.entities.get(&sid(&s.name))).and_then(|v| v.first().copied());
        if let Some(s) = &spawner {
            session.stage.set_visible(sid(&s.name), true);
        }
        // The task's allies (Flynn in the museum) appear at their continue
        // spawners.
        for (role, spawner) in &plan.continue_roles {
            let source = sid(spawner);
            if session.stage.spawners.contains_key(&source) {
                session.stage.agents.party_roles.insert(*role, source);
            }
        }
        for ally in &plan.continue_allies {
            if session.stage.spawners.contains_key(&sid(ally)) {
                let name = sid(ally);
                session.stage.party_spawners.insert(name);
                if let Some(agent) = session.stage.agents.get_mut(name) {
                    agent.faction = Some(0);
                }
                session.stage.set_visible(name, true);
                session.stage.log(format!("ally {ally}"));
            }
        }
        let camera = plan.continue_camera.as_deref().and_then(|n| session.stage.spawners.get(&sid(n))).map(|c| c.position);
        session.motion_clock = Default::default();
        session.motion_mesh = spawner.as_ref().and_then(|s| s.art_group.as_deref()).map(sid);
        let anim = session.anim_table.as_ref().filter(|_| entity.is_some()).map(|t| crate::player::Controller::new(t, yaw));
        // The camera starts behind the player (eye offset `(-sin, cos)` of
        // the view yaw opposite the facing `(sin, cos)` of the yaw).
        let mut player = Player { entity, position, yaw, fall: 0., view_yaw: std::f32::consts::PI - yaw, view_pitch: -0.25, controls: true, blocked_buttons: 0, anim, air_top: None, fall_state_seconds:0., view_distance: FOLLOW_DISTANCE, aiming: None, aim_blend: 0., platform: None, grip: None, directed_grip_owner: None, swing_flight: None, ground_ledge: None, leap: None, pipe: None, regrab: 0., rope: None, wall_rope: None, transfer_from: None, wall_flight: None };
        // The continue camera spawner sets the starting view direction
        // (eye offset `(-sin y · cos p, -sin p, cos y · cos p)` from the head).
        if let Some(c) = camera {
            let d = [c[0] - position[0], c[1] - position[1] - 1.5, c[2] - position[2]];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if len > 0.5 {
                player.view_yaw = (-d[0]).atan2(d[2]);
                player.view_pitch = (-d[1] / len).asin().clamp(-1.2, 0.6);
            }
        }
        // A spawner on a climb edge (within 0.3 m; `continue-player-climb-1`
        // on the hanging car's rail) starts hanging from it: the spawner
        // marks the grab point.
        let at = glam::Vec3::from_array(position);
        let edge = session.stage.ground.edges_near(at, 0.3).into_iter().min_by(|a, b| crate::ground::segment_distance(at, a.1.p0, a.1.p1).total_cmp(&crate::ground::segment_distance(at, b.1.p0, b.1.p1)));
        match (edge, player.anim.as_mut()) {
            (Some((index, e, body)), Some(c)) => {
                player.grip = Some(Grip { body, edge: index, s: (at - e.p0).dot((e.p1 - e.p0).normalize_or_zero()).clamp(0., (e.p1 - e.p0).length()) });
                c.hang(0.);
                session.stage.log(format!("player hangs from edge {index} of {body:?}"));
            }
            _ => {
                let below = session.stage.ground.height(position[0], position[2], position[1] + 1.);
                // A spawn more than 8 m above the next surface keeps its
                // height.
                if let Some(h) = below.filter(|h| position[1] - h <= 8.) {
                    player.position[1] = h;
                }
            }
        }
        session.stage.player_locator = Some((player.position, glam::Quat::from_rotation_y(player.yaw).to_array()));
        session.stage.camera_eye = Some([player.position[0], player.position[1] + 1.5, player.position[2]]);
        session.player = Some(player);
        // Player constructor 0x5106c4 selects the resident SP profile.
        let r=&mut session.combat_rng;
        *r^=*r<<13;*r^=*r>>17;*r^=*r<<5;
        let roll=(*r>>8) as f32 / 16777216.;
        session.stage.primary_destroyed=false;
        session.stage.primary_spawner=spawner.as_ref().map(|s|sid(&s.name));
        if let Some(g)=session.game.as_mut() {
            use crate::grenade_director::{SINGLE_PLAYER,Director,Profile};
            let mut d=Director::default();
            d.select(SINGLE_PLAYER,Profile::read(&g.rt.dc,SINGLE_PLAYER,5.)?);
            d.enable(roll);
            g.rt.inner.game.grenade_director=d;
        }
        if let Some(env) = Self::level_environment(session) {
            world.push(env);
        }
        session.stage.log(format!("task {} level {}: player at {:?}", plan.name, plan.level, position));
        let (Some(game), Some(modules)) = (session.game.as_mut(), session.modules.as_ref()) else { return Ok(()) };
        match game.start(modules, &mut session.stage, &session.records).and_then(|n| { Self::start_region_scripts(game, &session.stage)?; Ok(n) }) {
            Ok(n) => session.stage.log(format!("{n} state-script processes")),
            Err(e) => session.script_error = Some(format!("{e:#}")),
        }
        world.append(&mut session.stage.ops);
        world.push(Self::follow(session.player.as_mut().expect("player"), &session.stage.ground, &session.stage.follow_settings(session.camera_settings), 0.));
        session.started = true;
        Ok(())
    }

    /// A `TaskManagerPlayMovie` subnode plays `movie1/NAME.m2v` full
    /// screen; it completes when the stream ends or Enter/Escape skips it.
    fn start_movie(&self, host: &mut dyn HostServices, session: &mut Session, name: &str) -> Result<Option<(serde_json::Value, serde_json::Value)>> {
        let path = format!("{MAIN}/movie1/{name}.m2v");
        let storage = host.storage(self.client)?;
        let Ok(reader) = storage.open_asset(&VfsPath::new(Mount::Asset, &path)?) else {
            session.soundtrack.stop_movie(host, self.client)?;
            return Ok(None);
        };
        // World videos are read whole, within the runtime's per-file limit;
        // a longer movie is skipped and its task completes.
        if reader.len()? > MAX_WORLD_VIDEO {
            session.soundtrack.stop_movie(host, self.client)?;
            session.movie = Some(session.stage.real_seconds);
            session.stage.log(format!("movie {name}.m2v exceeds the {} MiB world-video read limit; skipped", MAX_WORLD_VIDEO >> 20));
            return Ok(None);
        }
        let seconds = movie_seconds(reader.as_ref())?;
        session.soundtrack.start_movie(host, self.client, name)?;
        let picture_ms = session.soundtrack.picture_time(host, self.client)?;
        session.movie = Some(session.stage.real_seconds + seconds - picture_ms as f64 / 1000.);
        session.movie_waiting_for_sound = (picture_ms < 0).then(|| path.clone());
        session.movie_video = true;
        if name=="intro-cliffhanger" && let Some(g)=session.train_replay.as_mut() {g.intro_played=true;}
        session.stage.log(format!("movie {name}.m2v {seconds:.1} s"));
        let video = json!({"op": "set_video", "name": "movie", "video": {"asset": path, "playing": picture_ms >= 0, "time_ms": picture_ms.max(0)}});
        let layer = json!({"op": "put", "layer": {"id": MOVIE_LAYER, "rect": [0, 0, SCREEN[0], SCREEN[1]], "paint": {"kind": "image", "asset": MOVIE_SURFACE}}});
        Ok(Some((video, layer)))
    }

    /// Begin the current subnode's own behaviour: its start lambda (for
    /// example the retail skip of the kiosk trailer, which plays another
    /// task), then what its task-manager record presents. A subnode that
    /// presents nothing and has no level completes at once.
    fn enter_task(&self, host: &mut dyn HostServices, session: &mut Session) -> Result<()> {
        let Some(game) = session.game.as_mut() else { return Ok(()) };
        let Some(at) = game.rt.inner.task else { return Ok(()) };
        let sub = game.rt.inner.tasks.nodes[at.0].subnodes[at.1].clone();
        if let Some(index) = game.rt.start_task_process(at)? {
            session.stage.log(format!("task script {} {:#010x} process {index}", sub.name, sub.state_script.unwrap_or_default()));
        }
        for side in game.rt.inner.tasks.parallel_scripts(at) {
            let owner=&game.rt.inner.tasks.nodes[side.0].subnodes[side.1];
            if !owner.level.is_empty() && !session.stage.levels.contains(&sid(&owner.level)) {continue;}
            if let Some(i) = game.rt.start_task_process(side)? {
                session.stage.log(format!("parallel task {} process {i}", game.rt.inner.tasks.nodes[side.0].subnodes[side.1].name));
            }
        }
        if let Some(l) = sub.on_start {
            if let Err(e) = game.rt.run_lambda(&mut session.stage, l, &[sub.address]) {
                session.stage.log(format!("start lambda of {}: {e:#}", sub.name));
            }
            if game.rt.inner.task_change.is_some() {
                return Ok(());
            }
        }
        let mut layers = Vec::new();
        let mut world = Vec::new();
        match &sub.manager {
            Manager::PlayMovie(name) if session.movie.is_some() && session.movie_early.as_deref() == Some(name.as_str()) => session.movie_early = None,
            Manager::PlayMovie(name) => match self.start_movie(host, session, name)? {
                Some((video, layer)) => {
                    world.push(video);
                    layers.push(layer);
                }
                None if session.movie.is_none() => session.movie = Some(session.stage.real_seconds),
                None => {}
            },
            Manager::MessageDialog(key) => {
                let text = session.text(key);
                session.ui = Some(Ui::Message(text));
            }
            Manager::MainMenu => {
                session.soundtrack.start_menu(&game.rt.dc, sub.address)?;
                let root = session.menu_pages.iter().position(|p| p.name == "PAGE_ROOT_MAIN");
                session.ui = Some(Ui::Menu { stack: root.into_iter().collect(), selected: 0 });
            }
            Manager::None | Manager::Other(_) => {
                if sub.level.is_empty() && sub.state_script.is_none() {
                    let next = game_next(session, at);
                    if let Some(game) = session.game.as_mut() {
                        game.rt.finish_task(&mut session.stage, at, true)?;
                        game.rt.inner.task_change = game.rt.inner.task_change.or(next);
                    }
                }
            }
        }
        layers.extend(Self::ui_layers(session));
        host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": layers, "world": world}))?)?;
        Ok(())
    }

    /// Whether no level is presented: a boot screen without a world (the
    /// message dialog, movies and empty subnodes before the menu) or a
    /// level still loading or not yet started. The menu shows its temple.
    fn needs_backdrop(session: &Session) -> bool {
        let menu = session.plan.as_ref().is_some_and(|p| p.menu);
        session.game.is_some() && !menu && (matches!(session.ui, Some(Ui::Message(_))) || !session.pending.is_empty() || session.player.is_none())
    }

    /// Message dialog or main-menu layers (text from the disc catalog).
    fn ui_layers(session: &Session) -> Vec<serde_json::Value> {
        let text = |id: u32, rect: [i32; 4], line: &str, color: [u8; 4], size: u16| {
            json!({"op": "put", "layer": {"id": id, "rect": rect, "paint": {"kind": "text", "text": line, "font": "default", "size": size, "color": color, "layout": crysirror_core::service::SIMPLE_TEXT_LAYOUT}}})
        };
        // A fixed set of layers always exists; unused ones are transparent.
        let mut out: Vec<serde_json::Value> = (0..UI_LAYERS).map(|i| json!({"op": "put", "layer": {"id": UI_LAYER + i, "rect": [0, 0, 1, 1], "paint": {"kind": "solid", "color": [0, 0, 0, 0]}}})).collect();
        // sub_431E18 draws slot 1 underneath the page widgets when flag 2 is clear.
        let edge = match &session.ui {
            Some(Ui::Menu { stack, .. }) if stack.last().and_then(|i| session.menu_pages.get(*i)).is_some_and(|page| page.flags & 2 == 0) => session.menu_edge.as_ref(),
            _ => None,
        };
        out.push(match edge {
            Some(path) => json!({"op": "put", "layer": {"id": MENU_EDGE_LAYER, "rect": [0, 0, SCREEN[0], SCREEN[1]], "paint": {"kind": "image", "asset": path.relative()}}}),
            None => json!({"op": "put", "layer": {"id": MENU_EDGE_LAYER, "rect": [0, 0, 1, 1], "paint": {"kind": "solid", "color": [0, 0, 0, 0]}}}),
        });
        match session.ui.as_ref() {
            None => {}
            Some(Ui::Message(t)) => out[0] = text(UI_LAYER, [160, 260, SCREEN[0] as i32 - 320, 200], t, [255, 255, 255, 255], 28),
            Some(Ui::Menu { stack, selected }) => {
                let Some(page) = stack.last().and_then(|i| session.menu_pages.get(*i)) else { return out };
                use crate::menu_font::LabelStyle;
                let root = page.name == "PAGE_ROOT_MAIN";
                if let Some((asset, w, h)) = &session.logo {
                    let (w, h) = (*w as i32, *h as i32);
                    let rect = if root {
                        [(SCREEN[0] as i32 - w) / 2, 80, w, h]
                    } else {
                        [96, 64, w / 2, h / 2]
                    };
                    out[0] = json!({"op": "put", "layer": {"id": UI_LAYER, "rect": rect, "paint": {"kind": "image", "asset": asset.relative()}}});
                }
                let make_label = |id, rect, label: &str, color, style: LabelStyle, centered| {
                    session.menu_font.layer(id, rect, label, color, style, centered)
                        .unwrap_or_else(|| text(id, rect, label, color, style.height()))
                };
                if let Some(t) = page.title.as_deref().filter(|_| !root) {
                    out[1] = make_label(UI_LAYER + 1, [128, 340, 900, 60], &session.text(t), [235, 225, 200, 255], LabelStyle::Menu(30), false);
                }
                if root {
                    if let Some(t) = page.title.as_deref() {
                        out[1] = make_label(UI_LAYER + 1, [0, 598, SCREEN[0] as i32, 48], &session.text(t), [168, 168, 160, 232], LabelStyle::Legal, true);
                    }
                }
                let visible: Vec<&crate::menu::Button> = page.buttons.iter().filter(|b| b.condition == 0 || (session.has_save && matches!(b.name.as_str(), "BUTTON_CONTINUE" | "BUTTON_LOADGAME"))).collect();
                for (i, button) in visible.iter().enumerate().take(UI_LAYERS as usize - 2) {
                    let on = i == *selected;
                    let enabled = !matches!(menu_action(&button.name), MenuAction::None);
                    let color = match (on, enabled) {
                        (true, true) => [255, 230, 160, 255],
                        (true, false) => [190, 170, 130, 255],
                        (false, true) => [225, 225, 225, 255],
                        (false, false) => [130, 130, 130, 255],
                    };
                    let y = if root { 470 } else { 400 + 46 * i as i32 };
                    let rect = if root { [0, y, SCREEN[0] as i32, 50] } else { [128, y, 700, 50] };
                    let (style, color) = if root { (LabelStyle::PressStart, [200, 200, 195, 255]) } else { (LabelStyle::Menu(32), color) };
                    out[2 + i] = make_label(UI_LAYER + 2 + i as u32, rect, &format!("{}{}", if on && !root { "> " } else { "" }, session.text(&button.text)), color, style, root);
                }
            }
        }
        out
    }

    /// An NPC skeleton from its `*-base` package and the clips named
    /// `wanted` (and `idle`) in it and the character's animation packages
    /// that fit the skeleton; clips the decoder cannot read are skipped.
    /// Present `PartSpawner`s: load the particle modules the level's
    /// regions name (`part-module`), then spawn one shared VFX entity per
    /// emitter of each spawner's `particle-group` (see `crate::particle`).
    fn load_particles(&self, host: &mut dyn HostServices, session: &mut Session, spawners: &[SpawnerRecord], world: &mut Vec<serde_json::Value>) -> Result<()> {
        let globals = GLOBAL_PART_MODULES.iter().map(|n| sid(n)).filter(|_| session.game.is_some());
        let wanted: Vec<u32> = session.stage.regions.iter().filter_map(|(r, _)| r.part_module).chain(globals).filter(|m| !session.part_modules.contains(m)).collect();
        if let Some(modules) = &session.modules {
            for module in wanted {
                session.part_modules.insert(module);
                let Some(name) = crate::game::ModuleSource::names(modules).into_iter().find(|n| sid(n) == module) else {
                    session.stage.log(format!("particle module {module:#010x}: not installed"));
                    continue;
                };
                match crate::game::ModuleSource::read(modules, &name).and_then(|b| crate::particle::Library::parse(&name, &b)) {
                    Ok(library) => {
                        session.stage.log(format!("particle module {name}: {} groups, {} effects", library.groups.len(), library.effects.len()));
                        session.particles.extend(library);
                    }
                    Err(e) => session.stage.log(format!("particle module {name}: {e:#}")),
                }
            }
        }
        if session.particle_materials.is_none() {
            let materials = package_path(&session.mount, "particle").map(|path| -> Result<_> {
                let reader = crysirror_core::service::MemoryAssetReader(read_all(session.mount.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into());
                let directory = Directory::read(&reader)?;
                let loaded = crate::mesh::Loaded::read(&reader, PACKAGE_LIMIT)?;
                let item = directory.items.iter().find(|i| i.kind == "MATERIAL_TABLE_1").context("particle.pak: no material table")?;
                Ok((crate::particle::materials(&loaded, item.payload_offset as usize)?, reader, directory))
            });
            match materials {
                Some(Ok((materials, reader, directory))) => {
                    // Each material's sprite: colour from its `*-color`
                    // sampler (white without one) and opacity from its
                    // `*-trans`/`*-mask` sampler's green channel, as the
                    // particle fragment programs take them from separate
                    // grey textures (`godrays-fog`: s1 colour, s2 `fog-trans`
                    // .g). Without an opacity sampler the first non-
                    // placeholder texture is used as is. Atlases (width a
                    // multiple of the height) are frame strips. The roles
                    // come from texture names, not from each shader.
                    let mut textures = HashMap::new();
                    for item in directory.items.iter().filter(|i| i.kind == "VRAM_DESC") {
                        if let Ok(desc) = crate::texture::VramDesc::read(&reader, item.payload_offset) {
                            textures.insert(desc.id, desc);
                        }
                    }
                    let mut resolved = HashMap::new();
                    let mut mask_uploads=HashMap::<u32,String>::new();
                    let mut volume_uploads=HashMap::<u32,String>::new();
                    for (key, mut m) in materials {
                        if let Some(source)=&m.billow_source {
                            // Retain the untouched native images as well as the ordinary sprite
                            // fallback. Only the placement knows whether this is a field draw.
                            let mut paths=Vec::with_capacity(2);
                            for slot in [source.color_slot,source.mask_slot] {
                                let Some(id)=m.samplers.get(slot) else {break};
                                if let Some(path)=volume_uploads.get(id){paths.push(path.clone());continue}
                                let Some(d)=textures.get(id) else {break};
                                let img=d.decode(&reader,directory.texture_base)?;
                                session.next_model+=1;
                                let path=host.upload_rgba(self.client,0x4e50_0000+session.next_model,img.width,img.height,&img.rgba)?.relative().to_string();
                                volume_uploads.insert(*id,path.clone());paths.push(path);
                            }
                            if let Ok(pair)=paths.try_into(){session.particle_field_inputs.insert(key,pair);}
                        }
                        if let Some(v)=&m.wispy {
                            let mut paths=Vec::new();
                            for &slot in &v.slots {
                                let id=m.samplers[slot];
                                if let Some(path)=volume_uploads.get(&id){paths.push(path.clone());continue}
                                let Some(d)=textures.get(&id)else{break};let img=d.decode(&reader,directory.texture_base)?;
                                session.next_model+=1;let path=host.upload_rgba(self.client,0x4e50_0000+session.next_model,img.width,img.height,&img.rgba)?.relative().to_string();
                                volume_uploads.insert(id,path.clone());paths.push(path);
                            }
                            if paths.len()==4 {
                                let mut paths=paths.into_iter();session.particle_textures.insert(key,Some((paths.next().unwrap(),1)));
                                session.particle_wispy_inputs.insert(key,paths.collect::<Vec<_>>().try_into().unwrap());
                                session.particle_roles.insert(key,format!("{} two phase-offset reads + edge and opacity",m.name));
                                m.samplers=vec![key];resolved.insert(key,m);continue
                            }
                        }
                        if let Some(v)=&m.volume && !(v.linear_heat && std::env::var_os("ND_DIAG_LEGACY_LIT2_SMOKE").is_some()) {
                            let mut paths=Vec::new();
                            for &slot in &v.slots {
                                let id=m.samplers[slot];
                                if let Some(path)=volume_uploads.get(&id){paths.push(path.clone());continue}
                                let Some(d)=textures.get(&id)else{break};
                                let image=d.decode(&reader,directory.texture_base)?;
                                session.next_model+=1;
                                let path=host.upload_rgba(self.client,0x4e50_0000+session.next_model,image.width,image.height,&image.rgba)?.relative().to_string();
                                volume_uploads.insert(id,path.clone());paths.push(path);
                            }
                            if paths.len()==7 {
                                let mut paths=paths.into_iter();
                                let main=paths.next().unwrap();
                                session.particle_textures.insert(key,Some((main,1)));
                                session.particle_volume_inputs.insert(key,paths.collect::<Vec<_>>().try_into().unwrap());
                                session.particle_roles.insert(key,format!("{} volume RGB + six linear field inputs",m.name));
                                m.samplers=vec![key];resolved.insert(key,m);continue
                            }
                        }
                        if let Some((units,_,_))=m.distorted {
                            let ids=units.map(|s|m.samplers[s]);
                            let mut paths=Vec::new();
                            for id in ids {
                                if let Some(path)=mask_uploads.get(&id){paths.push(path.clone());continue;}
                                let Some(desc)=textures.get(&id) else{break;};
                                let mut image=desc.decode(&reader,directory.texture_base)?;
                                // All three native taps consume linear .g. Shared sprite
                                // assets use an sRGB view; alpha is the linear channel.
                                for p in image.rgba.chunks_exact_mut(4){let g=p[1];p.copy_from_slice(&[255,255,255,g]);}
                                session.next_model+=1;
                                let path=host.upload_rgba(self.client,0x4e50_0000+session.next_model,image.width,image.height,&image.rgba)?.relative().to_string();
                                mask_uploads.insert(id,path.clone());paths.push(path);
                            }
                            if let [first,second,edge]=paths.as_slice(){
                                session.particle_textures.insert(key,Some((edge.clone(),1)));
                                session.particle_detail_masks.insert(key,[first.clone(),second.clone()]);
                                session.particle_roles.insert(key,format!("{} dynamic density/UV T0={:08x} T1={:08x} T2={:08x}",m.name,ids[0],ids[1],ids[2]));
                                m.samplers=vec![key];resolved.insert(key,m);continue;
                            }
                        }
                        let found: Vec<&crate::texture::VramDesc> = m.samplers.iter().filter_map(|id| textures.get(id)).filter(|d| !d.name.contains("missingtexture")).collect();
                        let file = |d: &crate::texture::VramDesc| d.name.rsplit('/').nth(1).unwrap_or(&d.name).to_ascii_lowercase();
                        let opacity = found.iter().copied().find(|d| {
                            let f = file(d);
                            (f.contains("-trans") || f.contains("-mask")) && !f.contains("normal") && !f.contains("height")
                        });
                        let colour = found.iter().copied().find(|d| file(d).contains("-color")).or_else(|| if opacity.is_none() { found.first().copied() } else { None });
                        let world_mask = m.fog_scroll.filter(|_| m.masked_additive_rgb);
                        if let (Some(d), Some([x,y,z,scale])) = (opacity, world_mask) {
                            let mut image = d.decode(&reader, directory.texture_base)?;
                            for p in image.rgba.chunks_exact_mut(4) {
                                p[3] = p[1];
                            }
                            session.next_model += 1;
                            let path = host.upload_rgba(self.client, 0x4e50_0000 + session.next_model, image.width, image.height, &image.rgba)?;
                            session.particle_coverage.insert(key, crysirror_vfx::TriplanarCoverage { texture: path.relative().into(), scroll: [x,y,z], scale });
                        }
                        session.particle_roles.insert(key, format!("{} blend {:?} soft {:?} colour {} opacity {}", m.name, m.blend, m.depth_blend, colour.map_or("-".into(), file), opacity.map_or("-".into(), file)));
                        if colour.is_none() && opacity.is_none() {
                            m.samplers.clear();
                            resolved.insert(key, m);
                            continue;
                        }
                        let id = colour.map_or(0, |d| d.id).rotate_left(7) ^ opacity.map_or(0, |d| d.id);
                        if !session.particle_textures.contains_key(&id) {
                            let image = (|| -> Result<crysirror_image::ImageSurface> {
                                let mask = opacity.map(|d| d.decode(&reader, directory.texture_base)).transpose()?;
                                let mut image = match colour {
                                    Some(d) => d.decode(&reader, directory.texture_base)?,
                                    None => {
                                        let m = mask.as_ref().context("particle opacity")?;
                                        crysirror_image::ImageSurface::filled(m.width, m.height, [255; 4])?
                                    }
                                };
                                if let Some(mask) = mask {
                                    let plane = crysirror_image::associated::CoveragePlane { width: mask.width, height: mask.height, bytes: mask.rgba.chunks_exact(4).map(|p| p[1]).collect() };
                                    let plane = plane.resize_nearest([image.width, image.height])?;
                                    let identity: [u8; 256] = std::array::from_fn(|v| v as u8);
                                    crysirror_image::associated::map_coverage_alpha(&mut image.rgba, &plane.bytes, &identity)?;
                                }
                                Ok(image)
                            })();
                            let uploaded = image.and_then(|image| {
                                session.next_model += 1;
                                let path = host.upload_rgba(self.client, 0x4e50_0000 + session.next_model, image.width, image.height, &image.rgba)?;
                                let columns = if image.width > image.height && image.width % image.height == 0 { image.width / image.height } else { 1 };
                                Ok((path.relative().to_string(), columns))
                            });
                            match uploaded {
                                Ok(t) => session.particle_textures.insert(id, Some(t)),
                                Err(e) => {
                                    session.stage.log(format!("particle material {}: {e:#}", m.name));
                                    session.particle_textures.insert(id, None)
                                }
                            };
                        }
                        m.samplers = if session.particle_textures.get(&id).is_some_and(Option::is_some) { vec![id] } else { Vec::new() };
                        resolved.insert(key, m);
                    }
                    session.particle_materials = Some(resolved);
                }
                Some(Err(e)) => {
                    session.stage.log(format!("particle.pak: {e:#}"));
                    session.particle_materials = Some(HashMap::new());
                }
                None => session.particle_materials = Some(HashMap::new()),
            }
        }
        let mut presented = 0;
        let mut waiting=std::mem::take(&mut session.waiting_particle_groups);
        for s in spawners{waiting.remove(&sid(&s.name));}
        for s in spawners.iter().cloned().chain(waiting.into_values()) {
            let property = |name: &str| s.properties.iter().find(|(k, _)| *k == sid(name)).map(|(_, v)| v.clone());
            let Some(crate::ss::Property::Str(group)) = property("particle-group") else { continue };
            let Some(emitters) = session.particles.groups.get(&sid(&group)).cloned() else {
                session.stage.log(format!("{}: particle group {group} not yet loaded", s.name));
                session.waiting_particle_groups.insert(sid(&s.name),s);
                continue;
            };
            let float = |name: &str, default: f32| match property(name) {
                Some(crate::ss::Property::Float(f)) => f,
                Some(crate::ss::Property::Int(i)) => i as f32,
                _ => default,
            };
            let vector = |name: &str| match property(name) {
                Some(crate::ss::Property::Vec4(v)) => Some([v[0], v[1], v[2]]),
                _ => None,
            };
            let placement = crate::particle::Placement {
                position: glam::Vec3::from_array(s.position),
                rotation: glam::Quat::from_array(s.rotation).normalize(),
                color: vector("color").unwrap_or([1.; 3]),
                alpha: float("alpha", 1.),
                sprite_scale: float("sprite-scale", 1.),
                effect_scale: vector("effect-scale").map_or(glam::Vec3::ONE, glam::Vec3::from_array),
            };
            // 0x816c0 scans the level SPAWNER_GROUP and calls 0x811c0 with
            // explicit_birth=0 before starting an eligible process via 0x80e00.
            // This is separate from the camera manager's 0x1cf04f9e links.
            let spatial=!Self::automatic_particle_root(&s);
            let count=Self::place_effect(session, &emitters, &placement, sid(&s.name), &s.name, spatial);
            if std::env::var_os("ND_TRACE_PARTICLE_LOAD").is_some(){eprintln!("particle-template {} group={group} placed={count}/{}",s.name,emitters.len());}
            presented+=count;
            session.stage.visible.insert(sid(&s.name));
        }
        session.packages.push(format!("particles×{presented}"));
        Self::update_effects(session, world);
        Ok(())
    }

    /// Offset the camera by the procedural shake: a decaying sum of
    /// sinusoids over 0.6 s (the native shake curves are runtime-built).
    fn shake_camera(session: &mut Session, camera: &mut serde_json::Value) {
        const SHAKE_SECONDS: f32 = 0.6;
        let Some((amplitude, start)) = session.stage.shake else { return };
        let t = (session.stage.now - start) as f32;
        if t >= SHAKE_SECONDS {
            session.stage.shake = None;
            return;
        }
        let k = amplitude * (1. - t / SHAKE_SECONDS).powi(2);
        let offset = glam::Vec3::new((t * 71.).sin() + 0.5 * (t * 113.).sin(), (t * 89.).sin(), (t * 97.).cos() * 0.5) * k;
        for key in ["eye", "target"] {
            if let Some(a) = camera["camera"][key].as_array() {
                let v = glam::Vec3::from_array([0, 1, 2].map(|i| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.) as f32)) + offset;
                camera["camera"][key] = json!(v.to_array());
            }
        }
    }

    /// Queue the shared emitters of an effect group's descriptors at
    /// `placement` under `owner` (a spawner or script handle); returns how
    /// many were placed.
    fn place_effect(session: &mut Session, emitters: &[u32], placement: &crate::particle::Placement, owner: u32, label: &str, spatial: bool) -> usize {
        let mut placed = 0;
        for (k, emitter) in emitters.iter().enumerate() {
            let Some(effect) = session.particles.effects.get(emitter) else { continue };
            let material = session.particle_materials.as_ref().and_then(|m| m.get(&effect.material));
            let texture = material.and_then(|m| m.samplers.first()).and_then(|id| session.particle_textures.get(id).cloned().flatten());
            // Descriptors without a `particle.pak` material (sound emitters,
            // mesh debris) draw nothing here.
            if material.is_none() {
                if session.untextured.insert(effect.material) {
                    let line = format!("particle {}: material {:#010x} not in particle.pak, not drawn", effect.name, effect.material);
                    session.stage.log(line);
                }
                continue;
            }
            let blend = material.map_or(crysirror_vfx::BlendMode::Additive, |m| {
                if m.premultiplied_coverage && m.blend==(1,0x303) {
                    // This emitter writes live opacity; the native destination
                    // is attenuated by 1-opacity, not just brightened.
                    crysirror_vfx::BlendMode::Premultiplied
                } else if m.masked_additive_rgb && m.blend == (1, 1) {
                    // Native FP 0x1e writes (radiance * mask * softDepth, 0).
                    // The shared additive shader computes this before ONE/ONE,
                    // preserving the destination alpha. The post composite
                    // must not attenuate the world under this additive shaft.
                    crysirror_vfx::BlendMode::Additive
                } else {
                    crate::particle::blend(m.blend)
                }
            });
            let soft = material.and_then(|m| m.depth_blend).unwrap_or(0.);
            let (mut spec, frame) = crate::particle::emitter(effect, &effect.name, placement, texture, blend, soft, owner ^ k as u32);
            // Retail 767DD0/ParticleSort: within the shared world-particle
            // bins, use the placement (NOT child centre) and its priority.
            // Heat, foreground/background and independent renderers retain
            // their own pass boundaries. A switch exists for the pinned A/B.
            if effect.pass_bucket<=3 && std::env::var_os("ND_DIAG_LEGACY_SORT_PRIORITY").is_none(){
                use crysirror_vfx::ParticleDrawStage as S;
                spec.root_priority=Some(crysirror_vfx::ParticleRootPriority{root:owner,position:placement.position.to_array(),priority:effect.sort_priority,
                    bucket:match effect.pass_bucket{0=>S::Near,1=>S::Middle,2=>S::Far,_=>S::Distance}});
            }
            if let crysirror_vfx::RenderSpec::Sprite { triplanar_coverage, .. } = &mut spec.render {
                *triplanar_coverage = session.particle_coverage.get(&effect.material).cloned().map(crysirror_vfx::SpriteCoverage::Triplanar);
                if let (Some(v),Some(detail))=(material.and_then(|m|m.wispy.as_ref()),session.particle_wispy_inputs.get(&effect.material))
                    && let Some(life_keys)=crate::particle::shader_profile_mask(effect,1){
                    *triplanar_coverage=Some(crysirror_vfx::SpriteCoverage::Wispy(Box::new(crysirror_vfx::WispyCoverage{detail:detail.clone(),uv:v.uv,warp:v.warp,life_keys})));
                }
                if let (Some(v),Some(detail))=(material.and_then(|m|m.volume.as_ref()),session.particle_volume_inputs.get(&effect.material)){
                    // The native VP never reads V5.y on this variant.
                    if let Some(life_keys)=crate::particle::shader_profile_mask(effect,0b1101){
                        *triplanar_coverage=Some(crysirror_vfx::SpriteCoverage::LitVolume(Box::new(crysirror_vfx::LitVolume{linear_heat:v.linear_heat,material_children:if v.linear_heat{crate::particle::volume_material_children(effect,&spec.spawn,spec.seed)}else{None},detail:detail.clone(),uv:v.uv,params:v.params,life_keys})));
                    }
                }
                if let (Some((_,uv_scale_offset,warp_intensity)),Some(detail))=(material.and_then(|m|m.distorted),session.particle_detail_masks.get(&effect.material)){
                    if let Some(weights_zoom)=crate::particle::shader_profile(effect){
                        *triplanar_coverage=Some(crysirror_vfx::SpriteCoverage::Distorted(Box::new(crysirror_vfx::DistortedCoverage{detail:detail.clone(),uv_scale_offset,warp_intensity,weights_zoom,scene_tint:material.is_some_and(|m|m.tint_vertex_color),forward_density_fog:material.is_some_and(|m|m.forward_density_fog),children:crate::particle::density_children(effect,placement,&spec.spawn,spec.seed)})));
                    }
                }
                if effect.pass_bucket==6 && let (Some(v),Some(pair))=(material.and_then(|m|m.billow_source.as_ref()),session.particle_field_inputs.get(&effect.material)){
                    *triplanar_coverage=Some(crysirror_vfx::SpriteCoverage::HeatField(Box::new(crysirror_vfx::HeatFieldSource{
                        color_and_mask:pair.clone(),depth_blend:v.depth_blend,
                    })));
                }
            }
            let system = crysirror_vfx::SystemSpec { emitters: vec![spec], ..Default::default() };
            let (scale, rotation, translation) = frame.to_scale_rotation_translation();
            let (x, y, z) = rotation.to_euler(glam::EulerRot::XYZ);
            session.next_model += 1;
            let id = 0x100 + session.next_model;
            let entity = json!({"id": id, "name": format!("{label}:{}", effect.name), "visible": true, "transform": {"translation": translation.to_array(), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": scale.to_array()}, "vfx": system});
            let light=effect.stationary_light().then(||{let seed=(owner^k as u32)as u16;
                ParticleLight{emitter:*emitter,seed,frame,tint:placement.color,scale:placement.sprite_scale,
                    child_lifespan:effect.stationary_child_lifespan(seed),since:0.,last:None}});
            let mut entity=entity;
            if light.is_some(){entity.as_object_mut().unwrap().remove("vfx");}
            session.effects.push(Effect { light, id, spawner: owner, spatial, at: translation, entity, live: false });
            placed += 1;
        }
        placed
    }

    /// Serve the scripts' particle requests (`spawn-particles-at-…`,
    /// `kill-particles`): effects are placed under their handle at the
    /// requested frame; attached effects do not follow the joint.
    fn update_precipitation(&self,host:&mut dyn HostServices,session:&mut Session,camera:&serde_json::Value,world:&mut Vec<serde_json::Value>)->Result<()> {
        use crate::precipitation::{self as rain, draw};
        let g=session.game.as_ref().context("precipitation needs a game")?;
        let gate=g.rt.inner.game.precipitation.enabled[0];
        let area=session.stage.render_override.map(|(a,b)|b.filter(|(_,w)| *w>=0.5).map_or(a,|(bb,_)|bb)).or_else(||Self::camera_region_settings(&session.stage));
        let profile=area.map(|id|rain::Profile::read(&g.rt.dc,id)).transpose()?.flatten();
        let state=&mut session.rain_draw;
        let Some(p)=profile.filter(|p|p.enabled&&gate) else {
            for id in state.entities.drain(..){world.push(json!({"op":"despawn","id":id}));}
            if state.last.take().is_some(){session.stage.log(format!("precipitation off gate={gate} area={area:x?}"));}
            if std::env::var_os("ND_TRACE_PRECIP").is_some()&&g.rt.inner.frame%60==0{eprintln!("precipitation gate={gate} area={area:x?} area_enabled={:?}",profile.map(|p|p.enabled));}
            state.previous=None;return Ok(())
        };
        if state.job.is_empty(){
            let r=host.storage(self.client)?.open_asset(&VfsPath::new(Mount::Asset,"PS3_GAME/USRDIR/EBOOT.elf")?)?;
            let mut bytes=vec![0;0x6bf0];let mut n=0;
            while n<bytes.len(){let k=r.read_at(0xc5e600+n as u64,&mut bytes[n..])?;ensure!(k!=0,"truncated precipitation job");n+=k;}
            crate::precip_spu::Spu::from_job(&bytes)?;
            let src=session.modules.as_ref().context("precipitation DC modules")?;
            state.table=rain::materials(&crate::game::ModuleSource::read(src,"rain-snow")?)?;state.job=bytes;
        }
        let mid=*state.table.get(p.material_index as usize).context("precipitation material index")?;
        if !state.materials.contains_key(&mid){
            let path=package_path(&session.mount,"particle").context("original particle.pak")?;let reader=session.mount.open(&path)?;
            let (image,sparkle,mut m)=draw::original_material(reader.as_ref(),PACKAGE_LIMIT,mid)?;
            let tex=crysirror_scene::program::encode_texture(&crysirror_image::encode_png(&image)?)?;
            session.next_model+=1; m.path=host.upload_model(self.client,0x4e44_0000+session.next_model,&tex)?.relative().into();
            if let Some(sparkle)=sparkle{let tex=crysirror_scene::program::encode_texture(&crysirror_image::encode_png(&sparkle)?)?;session.next_model+=1;m.sparkle=Some(host.upload_model(self.client,0x4e44_0000+session.next_model,&tex)?.relative().into());}
            if std::env::var_os("ND_TRACE_PRECIP").is_some(){eprintln!("precipitation atlas={mid:x} {}x{} alpha={} exponent={} colour={:?} shadow={:?}",image.width,image.height,m.alpha,m.exponent,m.color,m.shadow);}
            state.materials.insert(mid,m);
        }
        if state.package.is_none(){session.next_model+=1;state.package=Some(host.upload_model(self.client,0x4e44_0000+session.next_model,&draw::package()?)?.relative().into());}
        let cam:crysirror_scene::model::Camera=serde_json::from_value(camera.clone())?;
        let e=glam::Vec3::from_array(cam.eye);let f=(glam::Vec3::from_array(cam.target)-e).normalize_or_zero();let up=glam::Vec3::from_array(cam.up);
        let right=f.cross(up).normalize_or_zero();
        let view=glam::Mat4::look_to_rh(e,f,up);let projection=cam.projection(SCREEN[0]as f32/SCREEN[1]as f32);
        let vp=projection*view;let rel=projection*glam::Mat4::look_to_rh(glam::Vec3::ZERO,f,up);
        let t=session.stage.now as f32;let (pe,pm,pt)=state.previous.unwrap_or((e,view,t));
        let mut packet=p.packet(e,pe,f,right,t,pt);
        rain::Profile::camera_matrices(&mut packet,view,pm);
        let points=session.stage.rain_curve.as_ref().context("installed precipitation curve")?.job_points();
        let quads=crate::precip_spu::geometry(&state.job,&points,&packet,vp)?;
        state.previous=Some((e,view,t));let a=area.unwrap();
        if state.last.is_none_or(|(old,_)|old!=a) || std::env::var_os("ND_TRACE_PRECIP").is_some()&&g.rt.inner.frame%30==0 {
            session.stage.log(format!("original precipitation area={a:#x} material={mid:#x} kind={} quads={} time={t:.3}",p.kind,quads.len()));
            if std::env::var_os("ND_TRACE_PRECIP").is_some(){eprintln!("original precipitation area={a:#x} material={mid:#x} kind={} quads={} time={t:.3}",p.kind,quads.len());}
        }
        state.last=Some((a,quads.len()));let omit=std::env::var_os("ND_DIAG_OMIT_PRECIPITATION_DRAW").is_some();
        let batches=if omit {0}else{quads.len().div_ceil(draw::BATCH)};
        while state.entities.len()>batches{world.push(json!({"op":"despawn","id":state.entities.pop().unwrap()}));}
        for(idx,b)in quads.chunks(draw::BATCH).take(batches).enumerate(){
            let spec=draw::spec(state.package.as_ref().unwrap(),&state.materials[&mid],rel,e,b);
            if let Some(&id)=state.entities.get(idx){world.push(json!({"op":"set_program","id":id,"program":spec}));}
            else{session.next_model+=1;let id=0x100+session.next_model;world.push(json!({"op":"spawn","entity":{"id":id,"name":"original primary precipitation","geometry":crysirror_scene::model::Geometry::Program(spec)}}));state.entities.push(id);}
        }
        Ok(())
    }

    fn update_snow_surface(session: &mut Session, world: &mut Vec<serde_json::Value>, force: bool) -> Result<()> {
        let Some(game)=session.game.as_ref() else {return Ok(())};
        let prints=&game.rt.inner.game.ground_prints;
        if prints.submitted==0 {
            if session.snow_submitted!=0 {
                world.push(json!({"op":"set_projected_normals","field":null}));
                session.snow_submitted=0;
            }
            return Ok(());
        }
        if !force && prints.submitted==session.snow_submitted { return Ok(()); }
        if session.snow_trench.is_none() {
            let modules=session.modules.as_ref().context("snow print DC modules")?;
            let rain=crate::game::ModuleSource::read(modules,"rain-snow")?;
            let path=package_path(&session.mount,"particle").context("missing original particle.pak")?;
            let reader=session.mount.open(&path)?;
            session.snow_trench=Some(crate::snow_surface::load(&rain,reader.as_ref(),PACKAGE_LIMIT)?);
        }
        let trench=session.snow_trench.as_ref().unwrap();
        let stamps=prints.entries.iter().filter(|p|p.material_kind==2).map(|p|
            crysirror_scene::surface_print::Stamp {
                center:p.center,forward:p.direction,
                // The stored footprint scales multiply the data definition.
                // Exact console SPU clip bounds are tracked separately.
                half_extents:[p.scales[0]*trench.authored[0],trench.authored[2],p.scales[1]*trench.authored[1]],
            }).collect();
        let field=crysirror_scene::surface_print::ProjectedNormals{kernel:trench.kernel.clone(),stamps};
        field.validate()?;
        // Paired diagnostic: remove only the receiver normal contribution,
        // without changing the original process, stamp ring, input, or camera.
        let field=std::env::var_os("ND_DIAG_OMIT_GROUND_PRINT_DRAW").is_none().then_some(field);
        world.push(json!({"op":"set_projected_normals","field":field}));
        session.snow_submitted=prints.submitted;
        Ok(())
    }

    fn serve_particle_requests(session: &mut Session, world: &mut Vec<serde_json::Value>) {
        for request in std::mem::take(&mut session.stage.particle_requests) {
            match request {
                crate::ss::ParticleRequest::Spawn { handle, group, position, rotation } => {
                    let Some(emitters) = session.particles.groups.get(&group).cloned() else {
                        session.stage.log(format!("script particles {group:#010x}: group not loaded"));
                        continue;
                    };
                    let placement = crate::particle::Placement { position: glam::Vec3::from_array(position), rotation: glam::Quat::from_array(rotation).normalize(), color: [1.; 3], alpha: 1., sprite_scale: 1., effect_scale: glam::Vec3::ONE };
                    Self::place_effect(session, &emitters, &placement, handle, &format!("script-particles-{handle:x}"),false);
                    session.stage.visible.insert(handle);
                }
                crate::ss::ParticleRequest::Kill { handle } => {
                    session.effects.retain(|e| {
                        if e.spawner != handle {
                            return true;
                        }
                        if e.live {
                            world.push(json!({"op": "despawn", "id": e.id}));
                        }
                        false
                    });
                    session.stage.visible.remove(&handle);
                }
            }
        }
    }

    /// Keep the `MAX_EFFECTS` nearest particle effects within
    /// `EFFECT_RANGE` of the camera live (spawned) and the rest asleep.
    fn automatic_particle_root(s:&SpawnerRecord)->bool {
        // High word of the original 64-bit +0x38 flags: 0x811c0 rejects
        // bits 62, 61, 60, 58 and 54 for ordinary births. Non-null parents
        // also require a native process permission check (0x7ecf0); don't
        // presume that permission for attached particles.
        s.process_type==sid("PartSpawner") && s.flags&0x7440_0000==0 && s.parent.is_none()
    }

    fn particle_region_owners(r:&crate::trigger::Region)->Vec<u32>{
        if !r.categories.contains(&sid("camera")){return Vec::new()}
        r.properties.iter().filter_map(|(key,v)|match v{crate::ss::Property::Sid(id) if *key==0x1cf0_4f9e=>Some(*id),_=>None}).collect()
    }

    fn update_effects(session: &mut Session, world: &mut Vec<serde_json::Value>) {
        let Some(eye) = session.stage.camera_eye.map(glam::Vec3::from_array).or_else(|| session.start.as_ref().map(|c| glam::Vec3::from_array(c.position))) else { return };
        let spatial=session.stage.active_particle_spawners(eye);
        let mut order: Vec<(f32, usize)> = session.effects.iter().enumerate().filter(|(_, e)| session.stage.visible.contains(&e.spawner)
            && (!e.spatial || session.game.is_none() || session.stage.script_part_spawners.contains(&e.spawner) || spatial.contains(&e.spawner))).map(|(i, e)| (e.at.distance(eye), i)).filter(|(d, _)| *d <= EFFECT_RANGE).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Diagnostic render isolation only. Keep ordinary culling/selection and
        // the script-visible owners intact; don't backfill masked effects
        // with emitters that did not appear in the unfiltered frame.
        static EXCLUDED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        let excluded = EXCLUDED.get_or_init(|| std::env::var("ND_DIAGNOSTIC_EXCLUDE_VFX_MATCH").ok().filter(|s| !s.is_empty()));
        let wanted: HashSet<usize> = order.into_iter().take(MAX_EFFECTS).map(|(_, i)| i).filter(|&i|
            !excluded.as_deref().is_some_and(|pattern| pattern=="*" ||
                session.effects[i].entity["name"].as_str().is_some_and(|name|name.contains(pattern)))
        ).collect();
        for (i, e) in session.effects.iter_mut().enumerate() {
            let yes=wanted.contains(&i);
            if let Some(l)=e.light.as_mut(){
                if !yes {
                    if e.live {world.push(json!({"op":"despawn","id":e.id}));}
                    e.live=false;l.last=None;continue;
                }
                if !e.live{l.since=session.stage.now;}
                let Some(def)=session.particles.effects.get(&l.emitter)else{continue;};
                let age=(session.stage.now-l.since).max(0.) as f32;
                let Some((local,rgb,radius))=def.light_sample(l.seed,age,session.stage.frame_seconds,l.tint,l.scale)else{continue;};
                let pos=l.frame.transform_point3(local.into()).to_array();
                let enabled=rgb.iter().any(|v|*v>0.) && radius>0. && (l.child_lifespan<0. || age<l.child_lifespan) && std::env::var_os("ND_DIAG_OMIT_PARTICLE_LIGHT").is_none();
                let sp=LightSpec{shape:LightShape::Point, color:rgb.map(|v|v.clamp(0.,1000.)),range:radius.clamp(0.01,100_000.),intensity:1.,enabled,
                    // Same bounded artist light as the host's script local light.
                    // The original full-screen per-pixel attenuation is not yet certified.
                    falloff:Falloff::Exponent{exponent:2.},..Default::default()};
                if !e.live{let mut ent=e.entity.clone();ent["light"]=json!(sp);ent["transform"]["translation"]=json!(pos);world.push(json!({"op":"spawn","entity":ent}));}
                else if let Some((old,last))=&l.last {
                    if pos!=*old{world.push(json!({"op":"set_transform","id":e.id,"transform":{"translation":pos}}));}
                    if sp!=*last{world.push(json!({"op":"set_light","id":e.id,"light":sp}));}
                }
                l.last=Some((pos,sp));e.live=true;continue;
            }
            match (e.live, yes) {
                (false, true) => world.push(json!({"op": "spawn", "entity": e.entity})),
                (true, false) => world.push(json!({"op": "despawn", "id": e.id})),
                _ => continue,
            }
            e.live = !e.live;
        }
    }

    fn npc_rig(actors: &ArchiveMount, base: &str, anims: &[String], wanted: &HashSet<u32>) -> Result<Option<(crate::skeleton::Skeleton, Vec<crate::anim::Clip>)>> {
        let read = |name: &str| -> Result<crate::mesh::Loaded> {
            let package = crysirror_core::service::MemoryAssetReader(read_all(actors.open(name)?.as_ref(), PACKAGE_LIMIT)?.into());
            crate::mesh::Loaded::read(&package, PACKAGE_LIMIT)
        };
        let path = format!("{base}.pak");
        if !actors.exists(&path) {
            return Ok(None);
        }
        let Some(skeleton) = crate::skeleton::of_package(&read(&path)?)? else { return Ok(None) };
        let mut clips = Vec::new();
        let packages = std::iter::once(path.clone()).chain(anims.iter().map(|a| format!("{a}.pak")));
        for package in packages {
            if !actors.exists(&package) {
                continue;
            }
            let loaded = read(&package)?;
            for (n, at) in crate::anim::items(&loaded).filter(|(n, _)| *n == "idle" || wanted.contains(&sid(n))) {
                if clips.iter().any(|c: &crate::anim::Clip| c.name == n) {
                    continue;
                }
                if let Ok(clip) = crate::anim::decode(&loaded, at, n, skeleton.animated) {
                    if clip.hierarchy == skeleton.hash {
                        clips.push(clip);
                    }
                }
            }
        }
        Ok(Some((skeleton, clips)))
    }

    /// Load the clips scripts started this frame and blend every running
    /// script animation over its entities' controller layers (weight ramps
    /// over the blend-in and blend-out times); an animation with a
    /// locator places its entities there when it starts. Animations whose
    /// clip cannot be found end at once (logged).
    fn combat_random(session: &mut Session) -> f32 {
        let r = &mut session.combat_rng;
        *r ^= *r << 13;
        *r ^= *r >> 17;
        *r ^= *r << 5;
        (*r >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Whether the segment between two points is free of level and prop
    /// collision.
    fn clear_line(session: &Session, from: glam::Vec3, to: glam::Vec3) -> bool {
        session.stage.ground.raycast(from.to_array(), to.to_array()).is_none_or(|t| t >= 0.98)
    }

    /// NPC perception and fire, the player's shots, health and death
    /// (`crate::combat`).
    fn step_combat(&self, session: &mut Session, dt: f32) {
        use crate::combat::{CHARACTER_HEIGHT, CHARACTER_RADIUS, aim_point, hit_chance, ray_capsule};
        let Some(data) = session.stage.combat.clone() else { return };
        let Some(player) = session.player.as_ref() else { return };
        let pad = session.stage.pad.filtered(player.controls, player.blocked_buttons);
        let (foot, controls) = (glam::Vec3::from_array(player.position), player.controls);
        let exposed = player.anim.as_ref().zip(session.anim_table.as_ref()).is_none_or(|(a, t)| a.mode(t) == crate::player::Mode::Ground);
        let invincible = session.game.as_ref().and_then(|g| g.rt.setting(crate::ss::player_natives::SETTING_INVINCIBLE)).is_some();
        // Death: two seconds of black, then the task restarts.
        if let Some(t) = session.death.as_mut() {
            *t += dt;
            if *t >= 2. {
                session.death = None;
                session.player_health = Default::default();
                if let Some(g) = session.game.as_mut() {
                    g.rt.inner.task_change = g.rt.inner.task;
                }
            }
            return;
        }
        session.player_health.step(dt);
        // NPCs: see the player, turn and fire bursts.
        let names: Vec<u32> = session.stage.agents.agents.keys().copied().collect();
        let chest = aim_point(foot);
        let mut hostile_contact=false;
        let mut grenade_candidates=Vec::new();
        let mut damage = 0.;
        for name in names {
            let Some(agent) = session.stage.agents.get(name).cloned() else { continue };
            // A full-body, locator-bound scripted performance owns this NPC.
            // Do not overlay autonomous aim, cover and weapon fire. Explicit
            // script shots below still run; ordinary combat resumes afterwards.
            if agent.faction == Some(0) || session.stage.animations.get(&name).is_some_and(|a| !a.failed && a.options.locator.is_some()
                && a.duration.is_none_or(|d| a.sample_time(a.elapsed(session.stage.now), d).is_some())) {
                continue;
            }
            let eye = glam::Vec3::from_array(agent.position) + glam::Vec3::Y * CHARACTER_HEIGHT * 0.9;
            let (archetype, skill, weapon) = data.npc_weapon(agent.archetype).map_or((None, None, None), |(a, s, w)| (Some(a), s, w));
            let vision = archetype.map_or(30., |a| a.vision);
            let distance = eye.distance(chest);
            let sees = distance < vision && !session.stage.player_focus_ignored && Self::clear_line(session, eye, chest) && {
                let to = chest - eye;
                let forward = glam::Quat::from_rotation_y(agent.yaw) * glam::Vec3::Z;
                agent.in_combat() || distance < 5. || glam::Vec3::new(to.x, 0., to.z).normalize_or_zero().dot(forward) > 0.5
            };
            let mut shot = false;
            if sees {
                if !agent.defunct && agent.health>0. && agent.prefer_target.is_none_or(|n|n==sid("player")) {
                    hostile_contact=true;
                    if archetype.is_some_and(|a|a.grenade_skill!=0)
                        && crate::grenade_director::Director::has_throw_capability(agent.config.skills)
                        && agent.bound.is_none() && agent.ap.is_none()
                        && agent.weapon_visible && !agent.weapon_lowered && !agent.grappled
                        && !agent.config.shooting_disabled && crate::grenade_director::Director::in_range(foot.distance_squared(glam::Vec3::from_array(agent.position))) {
                        grenade_candidates.push((name,eye.to_array()));
                    }
                }
                let r = Self::combat_random(session);
                let mut draw = || r;
                // On first sight, cover within 15 m that faces the player.
                if !agent.took_cover && agent.bound.is_none() && agent.order.is_none() && agent.ap.is_none() {
                    let here = agent.position;
                    let cover = World::closest_cover(&session.stage, here, Some(chest.to_array()))
                        .filter(|c| glam::Vec3::from_array(*c).distance(glam::Vec3::from_array(here)) < 15.);
                    let path = cover.and_then(|c| World::nav_path(&session.stage, here, c));
                    if let Some(a) = session.stage.agents.get_mut(name) {
                        a.took_cover = true;
                        if let Some(path) = path {
                            a.order = Some(crate::npc::Order::Cover { path });
                        }
                    }
                }
                if let Some(a) = session.stage.agents.get_mut(name) {
                    a.knowledge = crate::npc::KNOWLEDGE_COMBAT;
                    if a.order.is_none() {
                        let to = chest - eye;
                        a.yaw = to.x.atan2(to.z);
                    }
                    if weapon.is_some() && !a.config.shooting_disabled && !a.weapon_lowered && a.bound.is_none() {
                        shot = a.gun.step(dt, weapon, skill, &mut draw);
                        if shot {
                            a.last_shot = session.stage.now;
                        }
                    }
                }
            }
            let landed = shot && (agent.perfect_aim || Self::combat_random(session) < hit_chance(distance, vision, agent.accuracy_multiplier, exposed));
            if shot {
                let dir = (chest - eye).normalize_or_zero();
                let muzzle = eye + dir * 0.6;
                Self::shot_effects(&mut session.stage, weapon, muzzle, dir);
                let bullet = weapon.and_then(|w| data.bullets.get(&w.bullet));
                // A miss passes up to half a metre beside the player and
                // lands on what lies beyond.
                let impact = if landed {
                    Impact::Character(chest)
                } else {
                    let side = dir.cross(glam::Vec3::Y).normalize_or(glam::Vec3::X) * (Self::combat_random(session) - 0.5);
                    let dir = (chest + side - muzzle).normalize_or(dir);
                    Self::bullet_impact(session, muzzle, dir, 80., None)
                };
                Self::bullet_effects(&mut session.stage, bullet, muzzle, impact, true);
            }
            if landed {
                static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                if *TRACE.get_or_init(|| std::env::var_os("ND_TRACE_COMBAT").is_some()) {
                    let actor = session.stage.spawners.get(&name).map(|s| s.name.as_str()).unwrap_or("?");
                    eprintln!("combat t={:.2} shot={} actor={actor} scripted-clip={:?} lower={} controls={controls} invincible={invincible}", session.stage.now, data.player_damage[1] * agent.config.shot_damage_multiplier, session.stage.animations.get(&name).map(|a| a.clip), agent.weapon_lowered);
                }
                damage += data.player_damage[1] * agent.config.shot_damage_multiplier;
            }
        }
        let tick=(300.*session.stage.now).round() as i64;
        // Only a live opposing contact can start this interval. Do not
        // emit a projectile just because the profile was changed.
        if session.game.as_mut().is_some_and(|g|g.rt.inner.game.grenade_director.opportunity(tick,foot,hostile_contact,false)) && !grenade_candidates.is_empty() {
            let roll=Self::combat_random(session);
            let count=session.game.as_ref().unwrap().rt.inner.game.grenade_director.requests(roll);
            grenade_candidates.sort_by_key(|(name,_)|*name);
            for (owner,from) in grenade_candidates.into_iter().take(count) {
                if std::env::var_os("ND_TRACE_DIRECTOR").is_some() && let Some(agent)=session.stage.agents.get(owner) {
                    eprintln!("nd-grenade-request now={:.3} actor={owner:08x} arch={:08x} grenade-slot={:08x} skills={:016x} behavior={:08x} from={from:?} to={foot:?}",
                        session.stage.now,agent.archetype,data.archetypes.get(&agent.archetype).map_or(0,|a|a.grenade_skill),agent.config.skills,agent.combat_behavior);
                }
                World::throw_grenade(&mut session.stage,from,foot.to_array());
            }
            let roll=Self::combat_random(session);
            session.game.as_mut().unwrap().rt.inner.game.grenade_director.accepted(tick,roll);
        }
        // Scripted shots hit their target: the player takes an NPC
        // bullet, an NPC a pistol bullet of its damage class.
        for (shooter, target) in std::mem::take(&mut session.stage.script_shots) {
            let point = match target {
                crate::vehicle::Target::Object(o) if o == sid("player") => {
                    damage += data.player_damage[1];
                    if let Some(a) = session.stage.agents.get_mut(shooter) {
                        a.last_shot = session.stage.now;
                    }
                    continue;
                }
                crate::vehicle::Target::Object(o) => session.stage.agents.get(o).map(|a| (o, a.position)),
                crate::vehicle::Target::Point(_) => None,
            };
            if let Some((name, _)) = point {
                let class = session.stage.agents.get(name).and_then(|a| data.archetypes.get(&a.archetype)).map_or(sid("medium-class"), |a| a.damage_class);
                let dealt = data.damage(sid("pistol-semi-a"), class) as f32;
                session.stage.attacks.push((name, shooter, dealt));
                let killed = session.stage.agents.get_mut(name).is_some_and(|a| {
                    if a.can_be_hit {
                        a.hit_points -= dealt;
                        a.health = (a.hit_points / a.max_hit_points).clamp(0., 1.);
                    }
                    a.hit_points <= 0. && a.can_die
                });
                let from = World::locator(&session.stage, shooter).map_or(glam::Vec3::ZERO, |(p, _)| glam::Vec3::from_array(p));
                Self::npc_hit(session, name, from, killed, crate::npc::Hit::Bullet);
            }
        }
        let npc_only: Vec<[f32; 3]> = std::mem::take(&mut session.stage.npc_blasts);
        // Shell, missile and grenade blasts: linear falloff to
        // BLAST_RADIUS; NPC-only blasts spare the player.
        for (blast, npc_only) in std::mem::take(&mut session.stage.blasts).into_iter().map(|b| (b, false)).chain(npc_only.into_iter().map(|b| (b, true))) {
            let at = glam::Vec3::from_array(blast);
            let d = at.distance(foot + glam::Vec3::Y);
            if d < BLAST_RADIUS && !npc_only {
                damage += BLAST_DAMAGE * (1. - d / BLAST_RADIUS);
            }
            let hit: Vec<u32> = session.stage.agents.agents.iter().filter(|(_, a)| a.can_be_hit && glam::Vec3::from_array(a.position).distance(at) < BLAST_RADIUS).map(|(n, _)| *n).collect();
            for name in hit {
                let dealt = session.stage.agents.get(name).map_or(0., |a| a.max_hit_points * (1. - glam::Vec3::from_array(a.position).distance(at) / BLAST_RADIUS) * 1.5);
                session.stage.attacks.push((name, 0, dealt));
                let killed = session.stage.agents.get_mut(name).is_some_and(|a| {
                    a.hit_points -= dealt;
                    a.health = (a.hit_points / a.max_hit_points).clamp(0., 1.);
                    a.hit_points <= 0. && a.can_die
                });
                Self::npc_hit(session, name, at, killed, crate::npc::Hit::Explosion);
            }
        }
        let fell = std::mem::take(&mut session.fell);
        let scripted = std::mem::take(&mut session.scripted_death);
        damage += std::mem::take(&mut session.melee_damage);
        if fell && !invincible {
            session.stage.log("player fell to death".into());
        }
        session.hurt_now = damage > 0. && !invincible;
        let blasted = !session.stage.blasts.is_empty();
        if session.player_health.hurt(damage, invincible) || (fell && !invincible) || scripted {
            session.stage.log(format!("player killed: damage={damage:.2}, falling={fell}, scripted={scripted}, controls={controls}"));
            session.death_state = Some(if fell {
                "fall-death"
            } else if blasted {
                "death-stand-explosion-front"
            } else {
                "hero-multi-death-front"
            });
            World::kill_player(&mut session.stage, false, true, 0.);
            World::fade(&mut session.stage, [0.; 3], 1., 1.5);
            session.death = Some(0.);
            return;
        }
        // A melee strike: the NPC in front takes a third of its hit points,
        // a combo finisher all that remain (not native), and reacts.
        if let Some((target, finish)) = session.melee_target.take() {
            let dealt = session.stage.agents.get(target).map_or(0., |a| if finish { a.hit_points.max(1.) } else { a.max_hit_points / 3. });
            session.stage.attacks.push((target, sid("player"), dealt));
            let killed = session.stage.agents.get_mut(target).is_some_and(|a| {
                a.knowledge = crate::npc::KNOWLEDGE_COMBAT;
                if a.can_be_hit {
                    a.hit_points -= dealt;
                    a.health = (a.hit_points / a.max_hit_points).clamp(0., 1.);
                }
                a.hit_points <= 0. && a.can_die
            });
            Self::npc_hit(session, target, foot + glam::Vec3::Y, killed, crate::npc::Hit::Bullet);
        }
        // Narrow physical-contact path for installed WeaponPickup spawners.
        // PPU 0x8a0318 checks explicit weapon, then definition name, then
        // the original art-group map. 0x8a0bc8 uses a positive authored count
        // verbatim and 0x86f840 supplies a standard SP range otherwise.
        // Contextual reach animation and unlockable bonus multipliers are separate.
        let mut collected = false;
        if controls && pad.hit(crate::pad::TRIANGLE) {
            let held = session.stage.spawners.values().filter(|s| s.process_type == sid("WeaponPickup"))
                .filter(|s| session.stage.visible.contains(&sid(&s.name)))
                .filter_map(|s| {
                    let d = glam::Vec3::from_array(s.position) - foot;
                    let r2 = d.x*d.x+d.z*d.z;
                    if r2 > CHARACTER_RADIUS*CHARACTER_RADIUS || d.y < -CHARACTER_RADIUS || d.y > CHARACTER_HEIGHT { return None; }
                    let prop = |k| s.properties.iter().find(|(key,_)| *key==k).map(|(_,v)|v);
                    let name = sid(&s.name);
                    let w = match prop(sid("weapon")) {
                        Some(Property::Str(w)) => sid(w), Some(Property::Sid(id)) if *id!=0 => *id,
                        _ if data.weapons.contains_key(&name) => name,
                        _ => *data.pickup_models.get(&sid(s.art_group.as_deref()?))?,
                    };
                    if !data.weapons.contains_key(&w) { return None; }
                    let (fixed,limits) = match prop(sid("ammo-amount")) {
                        Some(Property::Int(n)) if *n>0 => (Some(*n),[0,0]),
                        _ => (None,*data.pickup_amounts.get(&w)?),
                    };
                    Some((r2,name,w,fixed,limits))
                }).min_by(|a,b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some((_,name,w,fixed,limits)) = held && session.game.is_some() {
                let easy = session.game.as_ref().is_some_and(|g| g.rt.inner.difficulty==0);
                // Consume a random draw only for a successful default-count pickup;
                // this is not a claim of retail RNG sequence/creation-time parity.
                let qty = fixed.unwrap_or_else(||crate::combat::CombatData::default_pickup_amount(w,limits,easy,Self::combat_random(session)));
                let g = session.game.as_mut().expect("active campaign");
                let have = g.rt.inner.weapons.entry(w).or_insert(0);
                if *have>=0 { *have = have.saturating_add(qty); }
                g.rt.inner.current_weapon=Some(w);
                g.rt.inner.holstered=false;
                World::kill(&mut session.stage,name);
                session.stage.log(format!("weapon pickup {name:08x} weapon {w:08x} ammo +{qty}"));
                if let Some(guard)=&mut session.train_replay { guard.snow.pickup(name,w,qty); }
                collected=true;
            }
        }
        // The normal PS3 profile in text1.psarc/2.common assigns R1 to fire,
        // R2 to reload, and triangle to contextual pickup.
        let forced = std::mem::take(&mut session.forced_fire);
        let Some(weapon_id) = session.game.as_ref().and_then(|g| g.rt.inner.current_weapon) else { return };
        let weapon = data.weapons.get(&weapon_id).cloned();
        let clip = weapon.as_ref().map_or(12, |w| w.clip.max(1));
        // The magazine belongs to the weapon, not the HUD's selected slot.
        if session.gun_weapon != Some(weapon_id) {
            if let Some(previous)=session.gun_weapon.replace(weapon_id) {
                session.magazine_by_weapon.insert(previous,session.player_gun.ammo);
            }
            let ammo=session.magazine_by_weapon.remove(&weapon_id).unwrap_or(clip).min(clip);
            session.player_gun = crate::combat::Gun { ammo, ..Default::default() };
        }
        let chest = foot + glam::Vec3::Y * 1.3;
        let remaining = session.game.as_ref().and_then(|g|g.rt.inner.weapons.get(&weapon_id)).copied();
        let loaded = remaining.filter(|n| *n>=0).map_or(clip,|n|clip.min(n as u32));
        session.player_gun.ammo = session.player_gun.ammo.min(loaded);
        let gun = &mut session.player_gun;
        let reload_started = controls && session.journal.is_none() && session.movie.is_none() && !collected
            && pad.hit(crate::pad::R2) && gun.request_player_reload(loaded);
        if reload_started {
            if let Some(s) = weapon.as_ref().map(|w| w.reload_sound).filter(|s| *s != 0) {
                World::play_sound(&mut session.stage, s, crate::ss::sound_natives::SoundAt::Point(chest.to_array()), 1., 0.);
            }
        }
        let gun = &mut session.player_gun;
        if gun.reloading > 0. {
            gun.reloading -= dt;
            if gun.reloading <= 0. {
                gun.ammo = loaded;
            }
        }
        gun.cooldown -= dt;
        let trigger = forced || if weapon.as_ref().is_some_and(|w| w.automatic) { pad.down(crate::pad::R1) } else { pad.hit(crate::pad::R1) };
        if !trigger || gun.cooldown > 0. || gun.reloading > 0. || !controls {
            return;
        }
        if gun.ammo == 0 {
            if loaded == 0 { return; }
            gun.reloading = 1.5;
            for s in weapon.as_ref().map(|w| [w.empty_sound, w.reload_sound]).into_iter().flatten().filter(|s| *s != 0) {
                World::play_sound(&mut session.stage, s, crate::ss::sound_natives::SoundAt::Point(chest.to_array()), 1., 0.);
            }
            return;
        }
        let no_reload = session.game.as_ref().is_some_and(|g| g.rt.setting(crate::ss::player_natives::SETTING_NO_RELOAD).is_some() || g.rt.setting(crate::ss::player_natives::SETTING_INFINITE_AMMO).is_some_and(|v| v != 0));
        let gun = &mut session.player_gun;
        if !no_reload {
            gun.ammo -= 1;
            if let Some(n) = session.game.as_mut().and_then(|g|g.rt.inner.weapons.get_mut(&weapon_id))
                && *n>0 { *n -= 1; }
        }
        gun.cooldown = weapon.as_ref().map_or(0.25, |w| w.interval.max(0.05));
        let Some((eye, forward, up, _)) = session.stage.camera_view else { return };
        let (eye, forward, up) = (glam::Vec3::from_array(eye), glam::Vec3::from_array(forward).normalize_or(glam::Vec3::Z), glam::Vec3::from_array(up));
        let muzzle = chest + forward * 0.6;
        Self::shot_effects(&mut session.stage, weapon.as_ref(), muzzle, forward);
        let bullet = weapon.as_ref().and_then(|w| data.bullets.get(&w.bullet));
        let pellets = weapon.as_ref().map_or(1, |w| w.pellets.clamp(1, 16));
        let spread = weapon.as_ref().map_or(0., |w| w.spread_degrees).to_radians();
        let right = forward.cross(up).normalize_or(glam::Vec3::X);
        let up = right.cross(forward);
        const RANGE: f32 = 200.;
        for k in 0..pellets {
            let (u, v) = if pellets > 1 { (Self::combat_random(session) * 2. - 1., Self::combat_random(session) * 2. - 1.) } else { (0., 0.) };
            let dir = (forward + right * (u * spread.tan()) + up * (v * spread.tan())).normalize();
            let surface = session.stage.ground.raycast_owned(eye.to_array(),(eye+dir*RANGE).to_array());
            let wall = surface.map_or(RANGE,|(_,h)|h.t*RANGE);
            let hit = session.stage.agents.agents.iter()
                .filter_map(|(n, a)| ray_capsule(eye, dir, glam::Vec3::from_array(a.position), CHARACTER_RADIUS, CHARACTER_HEIGHT, wall).map(|t| (t, *n)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if std::env::var_os("ND_TRACE_SHOT_RAY").is_some() && k == 0 {
                let actor = |n: &u32| session.stage.spawners.get(n).map(|s| s.name.as_str()).unwrap_or("?");
                let mut ahead: Vec<_> = session.stage.agents.agents.iter().filter_map(|(n,a)| {
                    let foot = glam::Vec3::from_array(a.position);
                    ray_capsule(eye,dir,foot,CHARACTER_RADIUS,CHARACTER_HEIGHT,RANGE).map(|t| (actor(n),t))
                }).collect();
                ahead.sort_by(|a,b| a.1.total_cmp(&b.1));
                eprintln!("nd-shot {} origin={eye:.3?} dir={dir:.3?} wall={wall:.3} pass={ahead:.3?} winner={:?}", session.stage.now, hit.map(|(_,n)| actor(&n)));
            }
            // Impacts for every pellet, one tracer per shot.
            let impact = Self::bullet_impact(session, eye, dir, RANGE, hit.map(|(t, _)| eye + dir * t));
            Self::bullet_effects(&mut session.stage, bullet, muzzle, impact, k == 0);
            let Some((_, name)) = hit else {
                // A reactive foreground prop is an actor too: the original
                // gate-lock's locked state in ss-global.bin listens for Attack.
                // Use its real frontmost PAT triangle; never its center/radius
                // or the nearest spawner behind opaque scenery.
                if let Some((Some(entity),_))=surface
                    && let Some(owner)=session.stage.entities.iter().find_map(|(&k,ids)|ids.contains(&entity).then_some(k))
                    && session.game.as_ref().is_some_and(|g|g.rt.listens_for_attack(owner).unwrap_or(false)) {
                    session.stage.attacks.push((owner,sid("player"),data.damage(weapon_id,sid("medium-class")) as f32));
                    session.stage.log(format!("foreground contact {owner:08x} entity {entity}"));
                    if let Some(g)=&mut session.train_replay {g.snow.gate_contact(owner);}
                }
                continue;
            };
            let class = session.stage.agents.get(name).and_then(|a| data.archetypes.get(&a.archetype)).map_or(sid("medium-class"), |a| a.damage_class);
            let dealt = data.damage(weapon_id, class) as f32;
            let mut killed = false;
            session.stage.attacks.push((name, sid("player"), dealt));
            if let Some(a) = session.stage.agents.get_mut(name) {
                a.knowledge = crate::npc::KNOWLEDGE_COMBAT;
                if a.can_be_hit {
                    a.hit_points -= dealt;
                    a.health = (a.hit_points / a.max_hit_points).clamp(0., 1.);
                    killed = a.hit_points <= 0. && a.can_die;
                }
            }
            if killed {
                session.stage.log(format!("npc {name:#010x} killed"));
            }
            Self::npc_hit(session, name, eye, killed, crate::npc::Hit::Bullet);
        }
    }

    /// Where a bullet from `from` along unit `dir` lands within `range`:
    /// on a character at `character` (already tested by the caller), on
    /// water, or on the first collision surface.
    fn bullet_impact(session: &Session, from: glam::Vec3, dir: glam::Vec3, range: f32, character: Option<glam::Vec3>) -> Impact {
        if let Some(at) = character {
            return Impact::Character(at);
        }
        let solid = session.stage.ground.raycast_hit(from.to_array(), (from + dir * range).to_array());
        let wall = solid.map_or(range, |h| h.t * range);
        if let Some(t) = crate::water::ray_hit(&session.stage.water, from, dir, wall) {
            return Impact::Water(from + dir * t);
        }
        match solid {
            Some(h) => Impact::Surface { at: from + dir * (h.t * range), pat: h.pat, normal: glam::Vec3::from_array(h.normal) },
            None => Impact::Miss(from + dir * range),
        }
    }

    /// A bullet's tracer from the muzzle toward its impact and the impact
    /// effect (`bullet-settings`: by surface name, `character`, water).
    /// Decals are not drawn.
    fn bullet_effects(stage: &mut Stage, bullet: Option<&crate::combat::BulletDef>, muzzle: glam::Vec3, impact: Impact, tracer: bool) {
        let Some(b) = bullet else { return };
        let (to, effect, facing) = match impact {
            Impact::Character(at) => (at, b.impact("character"), muzzle - at),
            Impact::Water(at) => (at, b.water, glam::Vec3::Y),
            Impact::Surface { at, pat, normal } => (at, b.impact(crate::collision::surface_name(pat)), normal),
            Impact::Miss(at) => (at, 0, glam::Vec3::Y),
        };
        let along = glam::Quat::from_rotation_arc(glam::Vec3::Z, (to - muzzle).normalize_or(glam::Vec3::Z)).to_array();
        let face = glam::Quat::from_rotation_arc(glam::Vec3::Z, facing.normalize_or(glam::Vec3::Y)).to_array();
        let (beam, smoke) = if tracer { (b.tracer, b.tracer_smoke) } else { (0, 0) };
        for (e, at, rot) in [(beam, muzzle, along), (smoke, muzzle, along), (effect, to, face)] {
            if e != 0 {
                let handle = World::spawn_particles(stage, e, at.to_array(), rot);
                stage.transient_effects.push((handle, stage.now + SHOT_EFFECT_SECONDS));
            }
        }
    }

    /// A shot's fire sound, muzzle flash and shell ejection at the muzzle
    /// (the weapon's `weapon-def` names; the effects face the shot).
    fn shot_effects(stage: &mut Stage, weapon: Option<&crate::combat::WeaponDef>, muzzle: glam::Vec3, dir: glam::Vec3) {
        let Some(w) = weapon else { return };
        let rot = glam::Quat::from_rotation_arc(glam::Vec3::Z, dir.normalize_or(glam::Vec3::Z)).to_array();
        if w.fire_sound != 0 {
            World::play_sound(stage, w.fire_sound, crate::ss::sound_natives::SoundAt::Point(muzzle.to_array()), 1., 0.);
        }
        for effect in [w.muzzle_effect, w.shell_effect].into_iter().filter(|e| *e != 0) {
            let handle = World::spawn_particles(stage, effect, muzzle.to_array(), rot);
            stage.transient_effects.push((handle, stage.now + SHOT_EFFECT_SECONDS));
        }
    }

    /// An NPC hit from `from`: a hit reaction when it survives (unless a
    /// script animation plays), otherwise it dies: it leaves the agents,
    /// plays a death clip and is hidden when the clip ends (no ragdoll or
    /// corpse).
    fn npc_hit(session: &mut Session, name: u32, from: glam::Vec3, killed: bool, hit: crate::npc::Hit) {
        let Some(agent) = session.stage.agents.get(name).cloned() else { return };
        let forward = glam::Quat::from_rotation_y(agent.yaw) * glam::Vec3::Z;
        let to = from - glam::Vec3::from_array(agent.position);
        let behind = glam::Vec3::new(to.x, 0., to.z).normalize_or_zero().dot(forward) < 0.;
        let seed = name ^ (session.stage.now * 30.) as u32;
        if killed {
            World::npc_die(&mut session.stage, name);
            session.stage.agents.agents.remove(&name);
            let clip = crate::npc::death_clip(hit, behind, agent.speed > 1., seed);
            if World::animate(&mut session.stage, name, sid(&clip), &crate::ss::Animate::default()) {
                session.stage.corpses.push((name, session.stage.now));
            } else {
                World::set_visible(&mut session.stage, name, false);
            }
        } else if World::animation_phase(&session.stage, name).is_none() {
            let clip = crate::npc::reaction_clip(hit, behind, seed);
            World::animate(&mut session.stage, name, sid(&clip), &crate::ss::Animate::default());
        }
    }

    /// A world point in the listener (camera) frame: +X right, +Y up, −Z
    /// forward.
    fn listener_point(stage: &Stage, point: [f32; 3]) -> Option<[f32; 3]> {
        let (eye, forward, up, _) = stage.camera_view?;
        let f = glam::Vec3::from_array(forward).normalize_or(glam::Vec3::Z);
        let r = f.cross(glam::Vec3::from_array(up)).normalize_or(glam::Vec3::X);
        let u = r.cross(f);
        let d = glam::Vec3::from_array(point) - glam::Vec3::from_array(eye);
        Some([d.dot(r), d.dot(u), -d.dot(f)])
    }

    /// Start and stop the scripts' sound effects: a bank sound's tone
    /// (chosen in turn) as a WAVE stream on a ring of channels, panned by
    /// its direction in the listener frame.
    fn serve_sounds(&self, host: &mut dyn HostServices, session: &mut Session) {
        use crate::ss::sound_natives::SoundAt;
        use crysirror_core::service::{AudioParameters, AudioPreparePhase, AudioRequest, EncodedAudio, PcmBus};
        let client = self.client;
        let channel = |handle: u32| SOUND_CHANNEL + (handle & 0x00ff_ffff) % SOUND_CHANNELS;
        let area_level = crate::sound::RainRegister::area_level(Self::camera_region_settings(&session.stage));
        let rain = session.stage.audio_rain.next(area_level);
        let wind=session.game.as_ref().and_then(|g|g.rt.inner.game.wind).and_then(|w|session.stage.camera_view
            .map(|(eye,_,_,_)|w.listener_gain(glam::Vec3::from_array(eye),session.stage.now as f32)));
        let strength=session.game.as_ref().and_then(|g| g.rt.inner.game.precipitation.override_values)
            .and_then(|v|session.stage.rain_curve.as_ref().map(|c|c.sound_register(v,session.stage.now as f32)));

        for handle in std::mem::take(&mut session.stage.sound_stops) {
            if handle >> 24 == 0x53 {
                let _ = host.submit_audio(client, AudioRequest::Stop { channel: channel(handle), fade_ms: 30. });
            }
        }
        for (handle, name, at, volume, pitch) in std::mem::take(&mut session.stage.sound_requests) {
            let Some((bank, sound)) = session.banks.playable(&name) else {
                session.stage.log(format!("sound {name}: in no bank"));
                continue;
            };
            for old in session.prop_streams.iter_mut().filter(|s|s.channel==channel(handle)){old.active=false;}
            if sound.tones.is_empty() {
                if let Some(stream)=sound.streams.get((handle as usize)%sound.streams.len().max(1)) {
                    let Ok(path)=VfsPath::new(Mount::Asset,&format!("{MAIN}/sound1/streams/{}",stream.file)) else {continue};
                    // A streaming grain supplies its authored multichannel mix;
                    // do not collapse it to the mono bank-tone panner.
                    let gain=volume.max(0.)*f32::from(sound.volume)/127.*f32::from(stream.volume.max(0))/127.;
                    let ch=channel(handle);
                    let parameters=AudioParameters{bus:PcmBus::Sfx,gain:gain.min(4.),rate:2f32.powf(pitch.clamp(-48.,48.)/12.),..Default::default()};
                    let req=AudioRequest::PlayAsset{channel:ch,source:crysirror_core::service::AudioAsset{path,frame_limit:None},intro:None,parameters};
                    match host.begin_audio(client,req){
                        Ok(t)=>{session.sound_pending.push(t);if session.prop_streams.len()==32{session.prop_streams.remove(0);}
                            session.prop_streams.push(StreamCueReadback{file:stream.file.clone(),scene_seconds:session.stage.now,channel:ch,gain,
                                ticket:t,active:true,ready:false,peak:0.,error:None});},
                        Err(e)=>session.stage.log(format!("stream {}: {e:#}",stream.file)),
                    }
                }
                continue;
            }
            let tone = sound.tones[(handle as usize) % sound.tones.len()];
            let point = match at {
                SoundAt::Listener => None,
                SoundAt::Point(p) => Some(p),
                SoundAt::Joint { object, joint } => World::joint_locator(&session.stage, object, joint).or_else(|| World::locator(&session.stage, object)).map(|(p, _)| p),
            };
            match bank.wave(tone) {
                Ok((wave, looping)) => {
                    // Placed sounds pan by their listener-frame direction
                    // and fall off as 5 m / distance beyond 5 m (not the
                    // native Scream attenuation curves).
                    let local = point.and_then(|p| Self::listener_point(&session.stage, p)).map(glam::Vec3::from_array);
                    let (pan, falloff) = local.map_or((0.5, 1.), |d| (0.5 + 0.5 * d.x / d.length().max(1e-3), (5. / d.length().max(5.))));
                    let parameters = AudioParameters {
                        bus: PcmBus::Sfx,
                        gain: (volume.max(0.) * f32::from(sound.volume) / 127. * tone.weather_gain(rain,strength,wind) * falloff).min(4.),
                        rate: 2f32.powf(pitch.clamp(-48., 48.) / 12.),
                        pan,
                        looping: looping.is_some(),
                        loop_start: looping.unwrap_or(0),
                        ..Default::default()
                    };
                    match host.begin_audio(client, AudioRequest::Play { channel: channel(handle), source: EncodedAudio { bytes: wave.into(), frame_limit: None }, intro: None, parameters }) {
                        Ok(ticket) => session.sound_pending.push(ticket),
                        Err(e) => session.stage.log(format!("sound {name}: {e}")),
                    }
                }
                Err(e) => session.stage.log(format!("sound {name}: {e:#}")),
            }
        }
        let mut keep = Vec::new();
        for ticket in std::mem::take(&mut session.sound_pending) {
            match host.audio_preparation(client, ticket) {
                Ok(p) if p.phase==AudioPreparePhase::Pending => keep.push(ticket),
                p => {
                    if let Some(stream)=session.prop_streams.iter_mut().find(|s|s.ticket==ticket){
                        match p {
                            Ok(info) if info.phase==AudioPreparePhase::Ready=>stream.ready=true,
                            Ok(info)=>{stream.active=false;stream.error=info.error;}
                            Err(e)=>{stream.active=false;stream.error=Some(e.to_string());}
                        }
                    }
                    let _ = host.release_audio(client, ticket);
                }
            }
        }
        session.sound_pending = keep;
        for stream in session.prop_streams.iter_mut().filter(|s|s.active && s.ready) {
            if let Ok(Some(info))=host.audio_info(client,stream.channel){
                stream.peak=stream.peak.max(info.source_peak);
                if !info.source_playing {stream.active=false;}
            }
        }
    }

    /// Start, stop and track the scripts' dialogue lines: the XVAG line
    /// becomes a WAVE stream the host decodes; the speaker speaks for the
    /// line's duration.
    fn serve_speech(&self, host: &mut dyn HostServices, session: &mut Session) {
        use crysirror_core::service::{AudioParameters, AudioPreparePhase, AudioRequest, EncodedAudio, PcmBus};
        let client = self.client;
        let read_line = |line: &str| -> Result<(Vec<u8>, f64)> {
            let speech = session.speech.as_ref().context("no speech archive")?;
            let bytes = read_all(speech.open(&format!("{line}.xvag"))?.as_ref(), MAX_LINE)?;
            let header = crysirror_audio::xvag::Header::parse(&bytes)?;
            Ok((crysirror_audio::xvag::to_wave(&bytes)?, header.frames as f64 / f64::from(header.rate)))
        };
        // Original pre-roll requests can precede speech by several seconds.
        // Bound resident decoded lines by both bytes and count. An evicted
        // variant simply uses the normal read on demand, never skips speech.
        const CACHE_BYTES: usize = 16 << 20;
        for line in std::mem::take(&mut session.stage.speech_prerolls) {
            if session.prepared_speech.iter().any(|(name, _, _)| name == &line) { continue; }
            if let Ok((wave, secs)) = read_line(&line) {
                if wave.len() > CACHE_BYTES { continue; }
                while session.prepared_speech.len() >= 16 || session.prepared_speech.iter().map(|(_, b, _)| b.len()).sum::<usize>() + wave.len() > CACHE_BYTES {
                    session.prepared_speech.pop_front();
                }
                session.prepared_speech.push_back((line, wave, secs));
            }
        }
        for speaker in std::mem::take(&mut session.stage.speech_stops) {
            if let Some(&channel) = session.speech_channels.get(&speaker) {
                for (_, _, ticket) in session.speech_pending.iter().filter(|(s, _, _)| *s == speaker) {
                    let _ = host.release_audio(client, *ticket);
                }
                session.speech_pending.retain(|(s, _, _)| *s != speaker);
                let _ = host.submit_audio(client, AudioRequest::Stop { channel, fade_ms: 50. });
            }
        }
        for (speaker, line) in std::mem::take(&mut session.stage.speech_requests) {
            let next = SPEECH_CHANNEL + session.speech_channels.len() as u32;
            let channel = *session.speech_channels.entry(speaker).or_insert(next);
            let wave = if let Some((_, bytes, secs)) = session.prepared_speech.iter().position(|(name, _, _)| name == &line)
                .and_then(|i| session.prepared_speech.remove(i)) {
                session.preroll_hits += 1;
                Ok((bytes, secs))
            } else { read_line(&line) };
            match wave {
                Ok((wave, seconds)) => {
                    let parameters = AudioParameters { bus: PcmBus::Voice, ..Default::default() };
                    match host.begin_audio(client, AudioRequest::Play { channel, source: EncodedAudio { bytes: wave.into(), frame_limit: None }, intro: None, parameters }) {
                        Ok(ticket) => {
                            // A real decoded stream was accepted by the voice bus;
                            // a script timing fallback alone cannot reach this branch.
                            if std::env::var_os("ND_TRACE_SPEECH").is_some() {
                                eprintln!("retail-speech {:.3} actor {speaker:08x} line {line} channel {channel} duration {seconds:.3}", session.stage.now);
                            }
                            session.speech_pending.push((speaker, channel, ticket));
                            session.stage.speaking.insert(speaker, session.stage.real_seconds + seconds);
                        }
                        Err(e) => {
                            session.stage.log(format!("vox {line}: {e}"));
                            session.stage.speaking.insert(speaker, session.stage.real_seconds + seconds);
                        }
                    }
                }
                Err(e) => {
                    session.stage.log(format!("vox {line}: {e:#}"));
                    session.stage.speaking.remove(&speaker);
                }
            }
        }
        let mut keep = Vec::new();
        for (speaker, channel, ticket) in std::mem::take(&mut session.speech_pending) {
            match host.audio_preparation(client, ticket).map(|p| (p.phase, p.error)) {
                Ok((AudioPreparePhase::Pending, _)) => keep.push((speaker, channel, ticket)),
                Ok((AudioPreparePhase::Failed, error)) => {
                    session.stage.log(format!("vox audio: {}", error.unwrap_or_default()));
                    let _ = host.release_audio(client, ticket);
                }
                _ => {
                    let _ = host.release_audio(client, ticket);
                }
            }
        }
        session.speech_pending = keep;
        let now = session.stage.real_seconds;
        session.stage.speaking.retain(|_, end| now < *end);
    }

    fn script_animations(&self, host: &mut dyn HostServices, session: &mut Session, world: &mut Vec<serde_json::Value>) {
        let objects: Vec<u32> = session.stage.animations.iter().filter(|(_, a)| a.source.is_none() && !a.failed).map(|(o, _)| *o).collect();
        for object in objects {
            let clip = session.stage.animations[&object].clip;
            let entities = Self::animation_entities(session, object);
            let rig = entities.iter().find_map(|e| session.entity_rigs.get(e).cloned());
            let loaded = match rig {
                Some(rig) => self.animation_library(host, session, &rig, clip),
                None => Err(anyhow::anyhow!("object has no skinned entity")),
            };
            // A reaction takes over from the current animated/controller
            // root, not the placement record. Otherwise the first hit sends
            // a guardian back to the upper ledge it jumped off in its intro.
            let current = if object == sid("player") {
                session.player.as_ref().map(|p| glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_y(p.yaw), glam::Vec3::from_array(p.position)))
            } else if let Some(agent) = session.stage.agents.get(object) {
                Some(glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_y(agent.yaw),glam::Vec3::from_array(agent.position)))
            } else {
                session.stage.poses.get(&object).copied().or_else(|| session.stage.spawners.get(&object)
                    .map(|s| glam::Mat4::from_rotation_translation(glam::Quat::from_array(s.rotation).normalize(), glam::Vec3::from_array(s.position))))
            };
            let a = session.stage.animations.get_mut(&object).expect("animation");
            match loaded {
                Ok(lib) => {
                    a.collision_clip = lib.collision_clip;
                    a.end_wrists = lib.end_wrists;
                    a.directed_clip = lib.directed_clip;
                    a.duration = Some(lib.seconds);
                    a.looping = lib.seconds > 0. && (lib.looping || a.options.force_loop);
                    a.additive = lib.additive;
                    a.source = Some((lib.asset.clone(), lib.name.clone()));
                    a.start = session.stage.now;
                    a.base = 0.;
                    // Clip space in the world: the locator stands where the
                    // clip's `apReference` starts; without one, the root
                    // starts where the entity stands.
                    let frame = |(t, r): (glam::Vec3, glam::Quat)| glam::Mat4::from_rotation_translation(r, t);
                    a.clip_reference = lib.ap_reference.first().map_or(glam::Mat4::IDENTITY, |ap| {
                        lib.align.first().copied().map_or(glam::Mat4::IDENTITY, frame) * frame(*ap)
                    });
                    let base = match (a.options.locator, lib.align.first(), current) {
                        (Some((pos, rot)), _, _) => {
                            let locator = glam::Mat4::from_rotation_translation(glam::Quat::from_array(rot).normalize(), glam::Vec3::from_array(pos));
                            Some(locator * a.clip_reference.inverse())
                        }
                        (None, Some(first), Some(now)) => Some(now * frame(*first).inverse()),
                        _ => None,
                    };
                    if let Some(base) = base.filter(|_|!a.additive_reaction()) {
                        let align = if lib.align.is_empty() { vec![(glam::Vec3::ZERO, glam::Quat::IDENTITY)] } else { lib.align.clone() };
                        a.root = Some((align, lib.fps, base));
                    }
                    session.stage.log(format!("animate {object:08x} {} {:.2}s", lib.name, lib.seconds));
                }
                Err(e) => {
                    a.failed = true;
                    session.stage.log(format!("animate {object:08x} clip {clip:08x}: {e:#}"));
                }
            }
        }
        let now = session.stage.now;
        // The same frame must continue to follow its binding even when
        // the owning script is suspended for the duration of the clip.
        let bindings: Vec<_> = session.stage.animations.iter().filter_map(|(&object, a)| Some((object, a.options.binding?))).collect();
        for (object, binding) in bindings {
            if let Some(pose) = binding.resolve(&session.stage) {
                let (_, q, p) = pose.to_scale_rotation_translation();
                session.stage.update_ap_ref(object, (p.to_array(), q.to_array()), Some(binding));
            } else if let Some(anim) = session.stage.animations.get_mut(&object) {
                anim.options.binding = None;
            }
        }
        let mut finished = Vec::new();
        let mut held = Vec::new();
        let mut moves = Vec::new();
        let mut edge_exit = None;
        let mut locomotion_exit = None;
        let mut prop_cues=Vec::new();
        session.prop_cue_clocks.retain(|k,_|session.stage.animations.contains_key(k));
        for (object, a) in &session.stage.animations {
            let (Some((asset, name)), Some(d)) = (&a.source, a.duration) else {
                if a.failed {
                    finished.push(*object);
                }
                continue;
            };
            let elapsed = a.elapsed(now);
            let sample = a.sample_time(elapsed, d);
            if let Some(tracks)=session.prop_track_assets.get(asset) {
                session.prop_cue_clocks.entry(*object).or_default().advance(tracks,a.serial as u32,name,sample.unwrap_or(d),
                    d,session.stage.frame_seconds,false,|cue|{
                        if let Some(id)=cue.sound(None,None){prop_cues.push((*object,id,cue));}
                    });
            }
            if !a.additive_reaction() && let Some(model) = &a.collision_clip && let Some(clip) = model.animations.first() && !model.skins.is_empty() {
                let t = sample.unwrap_or(d);
                let t = if a.looping && clip.duration > 0. { t.rem_euclid(clip.duration) } else { t };
                let mut local: Vec<_> = model.nodes.iter().map(|node| node.rest).collect();
                crysirror_asset::anim::sample_clip(model, clip, t, &mut local);
                let global = crysirror_asset::anim::global_pose(model, &local);
                let palette: Vec<_> = model.skins.iter().flat_map(|skin| skin.joints.iter().zip(&skin.inverse_bind)).map(|(&j, inverse)| global[j] * *inverse).collect();
                if let [rigid] = palette.as_slice() {
                    session.stage.spline_parent_joint.insert(*object, *rigid);
                }
                for entity in Self::animation_entities(session, *object) {
                    session.stage.ground.pose_body(entity, &palette);
                }
            }
            if let Some(m) = a.world_root(sample.unwrap_or(d)) {
                let (_, r, pos) = m.to_scale_rotation_translation();
                moves.push((*object, pos.to_array(), r));
                if *object == sid("player") && sample.is_none() {
                    match a.options.exit_mode {
                        2 => edge_exit = Some((a.end_wrists.map(|joints| joints.map(|p| m.transform_point3(p))), r * glam::Vec3::Z)),
                        // Animated-player exit, 0x66f364 → 0x2e7c38:
                        // the default request is 0x41c84248 (idle); mode 1
                        // requests 0x25a767cf (run). It does not return to
                        // the grip held before the located full-body action.
                        mode @ (0 | 1) => locomotion_exit = Some(mode),
                        _ => {},
                    }
                }
            }
            let Some(t) = sample else {
                finished.push(*object);
                let entities = Self::animation_entities(session, *object);
                let controlled = entities.iter().any(|e| session.player.as_ref().is_some_and(|p| p.entity == Some(*e)) || session.npcs.iter().any(|n| n.entity == *e));
                if !controlled {
                    held.push((*object, (asset.clone(), name.clone(), d)));
                }
                continue;
            };
            let (bin, bout) = (a.options.blend_in.unwrap_or(SCRIPT_BLEND), a.options.blend_out.unwrap_or(SCRIPT_BLEND));
            let w_in = if bin > 0. { elapsed / bin } else { 1. };
            let w_out = if !a.looping && bout > 0. { (d - t) / bout } else { 1. };
            let w = w_in.min(w_out).clamp(0., 1.);
            let additive=a.additive_reaction();
            let layer = json!({"clip": name, "source": asset, "time": t, "speed": 0.0, "weight": w.max(1e-3), "target_weight": w.max(1e-3), "looping": a.looping, "additive": additive});
            for e in Self::animation_entities(session, *object) {
                let found = world.iter_mut().rev().find(|op| op["op"] == "set_animation" && op["id"] == e);
                match found {
                    Some(op) => {
                        if let Some(layers) = op["animation"]["layers"].as_array_mut() {
                            for l in layers.iter_mut().filter(|_|!additive) {
                                for k in ["weight", "target_weight"] {
                                    if let Some(v) = l[k].as_f64() {
                                        l[k] = json!(v * f64::from(1. - w));
                                    }
                                }
                            }
                            layers.push(layer.clone());
                        }
                    }
                    None => world.push(json!({"op": "set_animation", "id": e, "animation": {"layers": [layer.clone()]}})),
                }
            }
        }
        for (object,id,cue) in prop_cues {
            if std::env::var_os("ND_TRACE_PROP_SOUNDS").is_some(){eprintln!("prop-eff {:.3} {object:08x} sound {id:08x}",session.stage.now);}
            let at=crate::ss::sound_natives::SoundAt::Joint{object,joint:cue.joint};
            World::play_sound(&mut session.stage,id,at,cue.gain,cue.pitch);
        }
        // Root motion: entities follow the clip's `align` channel; the
        // player keeps the position for its controller.
        for (object, pos, r) in moves {
            let yaw = yaw_of(r.to_array());
            if object == sid("player") {
                if let Some(p) = session.player.as_mut() {
                    if finished.contains(&object) {
                        let floor = session.stage.ground.height(pos[0], pos[2], pos[1] + 0.35);
                        session.stage.log(format!("player cinematic handoff at {pos:.2?}, controller at {:.2?}, floor {floor:.2?}", p.position));
                    }
                    p.position = pos;
                    p.yaw = yaw;
                    // Script locomotion supplies the root for this frame.
                    // Falling velocity accumulated by the ordinary controller
                    // must not be carried out of the cinematic.
                    p.fall = 0.;
                    p.air_top = None;
                    if let Some(c) = p.anim.as_mut() {
                        c.yaw = yaw;
                    }
                }
            }
            let (x, y, z) = r.to_euler(glam::EulerRot::XYZ);
            if object != sid("player") {
                // The controller resumes from the visibly animated root,
                // not the pre-intro spawn locator (also used for hit tests).
                if let Some(agent) = session.stage.agents.get_mut(object) {
                    agent.position = pos;
                    agent.yaw = yaw;
                }
                session.stage.poses.insert(object, glam::Mat4::from_rotation_translation(r, glam::Vec3::from_array(pos)));
            }
            let m = glam::Mat4::from_rotation_translation(r, glam::Vec3::from_array(pos)).to_cols_array();
            for e in Self::animation_entities(session, object) {
                session.stage.ground.move_body(e, m);
                world.push(json!({"op": "set_transform", "id": e, "transform": {"translation": pos, "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]}}));
            }
        }
        // Spawners placed in a moved object's frame (the rail, seats and
        // child cameras of `train-wreck-car-b-1`) move with it, unless they
        // play their own animation.
        let moved: Vec<u32> = session.stage.poses.keys().copied().filter(|o| session.stage.animations.contains_key(o)).collect();
        for parent in moved {
            Self::move_children(session, parent, world, 0);
        }
        // Read the current frame's posed collision, not last frame's train.
        // 0x66f364 exit mode 2 queries the right wrist and falls back to the
        // left before installing an edge-grab. Never resume a stale pipe.
        if let Some(p) = &mut session.player && let Some(mode) = locomotion_exit
            && let Some(state) = p.finish_scripted_traversal(mode) {
            session.stage.log(format!("cinematic exit mode {mode}: {state} from traversal at {:.2?}",p.position));
        }
        if let Some((wrists, facing)) = edge_exit && let Some(p) = &mut session.player {
            p.clear_traversal();
            p.grip = wrists.and_then(|points| cinematic_exit_grip(&session.stage.ground, points, facing));
            if let (Some(dir),Some(ends))=(std::env::var_os("ND_POSE_PROBE_DIR"),wrists) {
                let rows=ends.map(|point|session.stage.ground.feature_edges_near(point,1.5,|e|e.flags&0x24!=0).into_iter().take(256).map(|(i,e,b)|{
                    let d=e.p1-e.p0;let k=((point-e.p0).dot(d)/d.length_squared().max(1e-15)).clamp(0.,1.);
                    json!([b,i,point.distance(e.p0+k*d),e.flags,e.n1.dot(facing),glam::Vec3::new(e.n1.x,0.,e.n1.z).normalize_or(glam::Vec3::Z).dot(facing),e.p0,e.p1,e.n0,e.n1])
                }).collect::<Vec<_>>());
                if let Ok(v)=serde_json::to_vec(&json!({"wrists":ends,"facing":facing,"candidates":rows})){let _=std::fs::write(std::path::PathBuf::from(dir).join("exit-wrist-choices.json"),v);}
            }
            p.directed_grip_owner = p.grip.map(|g| g.body);
            let state = if p.grip.is_some() { "ledge-grab" } else { "idle" };
            if let Some(anim) = &mut p.anim { anim.anim.machine.force(sid(state), 0.); }
            if p.grip.is_some() {
                Self::follow_grip(p, &session.stage.ground, crate::player::Mode::Hang, None);
            } else {
                p.air_top = Some(p.position[1]);
            }
            session.stage.log(format!("cinematic exit mode 2: {state} grip {:?} at {:.2?}", p.grip,p.position));
        }
        for o in finished {
            session.stage.animations.remove(&o);
        }
        // A held pose is set once; the entity keeps it until replaced.
        for (object, (asset, name, t)) in held {
            for e in Self::animation_entities(session, object) {
                world.push(json!({"op": "set_animation", "id": e, "animation": {"layers": [{"clip": name, "source": asset, "time": t, "speed": 0.0, "weight": 1.0, "target_weight": 1.0, "looping": false}]}}));
            }
            if !session.stage.detached_platforms.contains(&object)
                && let Some(child) = session.stage.spawners.get(&object)
                && let Some(parent) = child.parent.as_deref()
                && let Some((pos, rot)) = session.stage.locator(sid(parent))
                && let Some(&child_frame) = session.stage.poses.get(&object)
            {
                let parent_frame = glam::Mat4::from_rotation_translation(glam::Quat::from_array(rot), glam::Vec3::from_array(pos));
                session.stage.held_frames.insert(object, parent_frame.inverse() * child_frame);
            }
        }
    }

    /// The skeleton with JH hash `hash` among the human base rigs and the
    /// loaded characters' skeleton packages.
    fn skeleton_for(session: &mut Session, hash: u32) -> Result<Option<crate::skeleton::Skeleton>> {
        let mut candidates: Vec<String> = vec!["npc-normal-base.pak".into(), "proto.pak".into()];
        for packages in session.npc_packages.values() {
            if let Some(base) = packages.first() {
                if !candidates.contains(base) {
                    candidates.push(base.clone());
                }
            }
        }
        for package in candidates {
            if !session.skeletons.contains_key(&package) {
                let skeleton = if session.actors.exists(&package) {
                    let reader = crysirror_core::service::MemoryAssetReader(read_all(session.actors.open(&package)?.as_ref(), PACKAGE_LIMIT)?.into());
                    crate::skeleton::of_package(&crate::mesh::Loaded::read(&reader, PACKAGE_LIMIT)?)?
                } else {
                    None
                };
                session.skeletons.insert(package.clone(), skeleton);
            }
            if let Some(Some(s)) = session.skeletons.get(&package) {
                if s.hash == hash {
                    return Ok(Some(s.clone()));
                }
            }
        }
        Ok(None)
    }

    /// The entities an animated object stands for: the player's, or its
    /// spawner's.
    /// Place a hanging or climbing player from its grip. Hanging: the
    /// clip's sideways root motion slides the grab point along the edge
    /// (onto the linked edge past an end) and the root stands at `edge ·
    /// AP⁻¹`. Climbing: the root follows `edge · AP⁻¹ · align(t)` from the
    /// edge frame where the climb began, or the clip's `align` motion for
    /// clips without a reference. A grip whose edge is gone is released.
    fn follow_grip(p: &mut Player, ground: &Ground, mode: crate::player::Mode, root: Option<&crate::player::Root>) {
        let Some(mut grip) = p.grip else { return };
        let Some(mut edge) = ground.edge(grip.body, grip.edge) else {
            p.grip = None;
            return;
        };
        let ap = |r: Option<&crate::player::Root>| r.and_then(|r| r.ap).map_or(glam::Mat4::from_translation(HANG_REACH), |(t, q)| glam::Mat4::from_rotation_translation(q, t));
        match mode {
            crate::player::Mode::Pipe | crate::player::Mode::Rope | crate::player::Mode::RopeTransfer | crate::player::Mode::WallRope => return,
            crate::player::Mode::Hang => {
                if let Some(r) = root {
                    let delta = r.align.0 - r.before.0;
                    if !r.clip.starts_with("swing-bars-") && r.clip!="idle^swing" && r.clip!="falling-ledge-grab" && !r.clip.starts_with("wall-vine-jump-right^ledge-grab") && delta.length() < 0.2 {
                        let frame = edge_frame(&edge, grip.s);
                        grip.s += frame.transform_vector3(glam::Vec3::new(delta.x, 0., 0.)).dot((edge.p1 - edge.p0).normalize_or_zero());
                    }
                }
                // Past an end: the linked edge, else the end.
                for _ in 0..4 {
                    let len = (edge.p1 - edge.p0).length();
                    let link = if grip.s < 0. { edge.prev } else if grip.s > len { edge.next } else { None };
                    let Some(next) = link.and_then(|i| ground.edge(grip.body, i).map(|e| (i, e))) else {
                        grip.s = grip.s.clamp(0., len);
                        break;
                    };
                    grip.s = if grip.s < 0. { (next.1.p1 - next.1.p0).length() + grip.s } else { grip.s - len };
                    (grip.edge, edge) = next;
                }
                let mut m = edge_frame(&edge, grip.s) * ap(root).inverse();
                if let Some(r) = root.filter(|r| r.clip.starts_with("wall-vine-jump-right^ledge-grab") || (r.clip.starts_with("jump-up-") || r.clip.starts_with("swing-bars-") || r.clip=="falling-ledge-grab" || r.clip=="idle^swing") && r.ap.is_some()) {
                    m *= glam::Mat4::from_rotation_translation(r.align.1, r.align.0);
                }
                let (_, _, t) = m.to_scale_rotation_translation();
                p.position = t.to_array();
            }
            crate::player::Mode::Climb => {
                let start = edge_frame(&edge, grip.s);
                match root {
                    Some(r) if r.ap.is_some() => {
                        let m = start * ap(Some(r)).inverse() * glam::Mat4::from_rotation_translation(r.align.1, r.align.0);
                        p.position = m.to_scale_rotation_translation().2.to_array();
                    }
                    Some(r) => {
                        let (_, q, _) = start.to_scale_rotation_translation();
                        p.position = (glam::Vec3::from_array(p.position) + q * (r.align.0 - r.before.0)).to_array();
                    }
                    None => {}
                }
            }
            crate::player::Mode::Ground | crate::player::Mode::Leap | crate::player::Mode::Cover | crate::player::Mode::Swim => return,
        }
        let f = edge_frame(&edge, grip.s).transform_vector3(glam::Vec3::Z);
        p.yaw = f.x.atan2(f.z);
        if let Some(c) = p.anim.as_mut() {
            c.yaw = p.yaw;
        }
        p.fall = 0.;
        p.air_top = None;
        p.grip = Some(grip);
    }

    /// The edge a hanging player can jump to: above (`toward` up: 0.4–2.5 m
    /// higher, within 0.8 m sideways) or to a side (0.5–2.5 m along
    /// `toward`, within 1 m of the height), facing the same way. Distances
    /// are not native (SATD-nd-retail-runtime).
    fn leap_target(ground: &Ground, grip: Grip, toward: glam::Vec3) -> Option<Grip> {
        let edge = ground.edge(grip.body, grip.edge)?;
        let frame = edge_frame(&edge, grip.s);
        let at = frame.transform_point3(glam::Vec3::ZERO);
        let facing = frame.transform_vector3(glam::Vec3::Z);
        let (up, down) = (toward.y > 0.5, toward.y < -0.5);
        let probe = at + toward * if up || down { 0.8 } else { 1.4 };
        let closest = |e: &crate::collision::Edge| {
            let d = (e.p1 - e.p0).normalize_or_zero();
            let s = (at - e.p0).dot(d).clamp(0., (e.p1 - e.p0).length());
            (e.p0 + d * s, s)
        };
        ground
            .edges_near(probe, 1.6)
            .into_iter()
            .filter(|(i, e, body)| !(*body == grip.body && *i == grip.edge) && glam::Vec3::new(-e.n1.x, 0., -e.n1.z).normalize_or_zero().dot(facing) > 0.7)
            .filter_map(|(i, e, body)| {
                let (q, s) = closest(&e);
                let d = q - at;
                let flat = glam::Vec3::new(d.x, 0., d.z);
                let hold = e.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) != 0 || e.flags == 0;
                let ok = hold && if up { (0.2..=2.5).contains(&d.y) && flat.length() < 0.8 } else if down { (-2.5..=-0.2).contains(&d.y) && flat.length() < 0.8 } else { d.y.abs() < 1. && (0.5..=2.5).contains(&flat.dot(toward)) };
                ok.then_some((d.length(), Grip { body, edge: i, s }))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, g)| g)
    }

    /// Place the spawners parented to `parent` (`SpawnerRecord::parent`)
    /// in its current frame: `child = parent now · parent spawner⁻¹ · child
    /// spawner`, recursively; their entities and bodies follow.
    fn move_children(session: &mut Session, parent: u32, world: &mut Vec<serde_json::Value>, depth: usize) {
        let (Some(now), Some(spawned)) = (session.stage.poses.get(&parent).copied(), session.stage.spawners.get(&parent)) else { return };
        if depth > 8 {
            return;
        }
        let frame = |s: &SpawnerRecord| glam::Mat4::from_rotation_translation(glam::Quat::from_array(s.rotation).normalize(), glam::Vec3::from_array(s.position));
        let delta = now * frame(spawned).inverse();
        let name = spawned.name.clone();
        let children: Vec<(u32, glam::Mat4)> = session.stage.spawners.iter().filter(|(c, s)| s.parent.as_deref() == Some(name.as_str()) && !session.stage.animations.contains_key(c) && !session.stage.detached_platforms.contains(c)).map(|(c, s)| (*c, session.stage.held_frames.get(c).map_or_else(|| delta * frame(s), |local| now * *local))).collect();
        for (child, m) in children {
            session.stage.poses.insert(child, m);
            let (_, r, t) = m.to_scale_rotation_translation();
            let (x, y, z) = r.to_euler(glam::EulerRot::XYZ);
            for e in session.stage.entities.get(&child).cloned().unwrap_or_default() {
                // A continue locator follows the train. Once spawned, the
                // player's entity follows its controller or cinematic instead.
                if session.player.as_ref().is_some_and(|p| p.entity == Some(e)) { continue; }
                session.stage.ground.move_body(e, m.to_cols_array());
                world.push(json!({"op": "set_transform", "id": e, "transform": {"translation": t.to_array(), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]}}));
            }
            Self::move_children(session, child, world, depth + 1);
        }
    }

    fn animation_entities(session: &Session, object: u32) -> Vec<u32> {
        if object == sid("player") {
            return session.player.as_ref().and_then(|p| p.entity).into_iter().collect();
        }
        session.stage.entities.get(&object).cloned().unwrap_or_default()
    }

    /// Upload (once per rig and clip) a library with `clip` decoded for
    /// `rig`'s skeleton, searched in the rig's packages and then the current
    /// task's level animation packages. Returns the asset, clip name and
    /// length.
    fn animation_library(&self, host: &mut dyn HostServices, session: &mut Session, rig: &RigRef, clip: u32) -> Result<LibraryClip> {
        let key = (format!("{rig:?}"), clip);
        if let Some(found) = session.libraries.get(&key) {
            return found.clone().context("clip not found earlier");
        }
        let mut packages: Vec<String> = match rig {
            RigRef::Player => PLAYER_CLIP_PACKAGES.iter().map(|p| p.to_string()).collect(),
            RigRef::Npc(k) => session.npc_packages.get(k).cloned().unwrap_or_default(),
            RigRef::Own(art) => vec![format!("{art}.pak")],
        };
        if let Some(plan) = &session.plan {
            for level in &plan.levels {
                // `pak22.txt` `actor` lines: the level's animation packages.
                for actor in session.all_levels.get(level).map(|l| l.actors.as_slice()).unwrap_or_default() {
                    let p = format!("{actor}.pak");
                    if !packages.contains(&p) {
                        packages.push(p);
                    }
                }
            }
        }
        let mut result = None;
        for package in &packages {
            if !session.actors.exists(package) {
                continue;
            }
            if !session.anim_packages.contains_key(package) {
                let reader = crysirror_core::service::MemoryAssetReader(read_all(session.actors.open(package)?.as_ref(), PACKAGE_LIMIT)?.into());
                session.anim_packages.insert(package.clone(), Arc::new(crate::mesh::Loaded::read(&reader, PACKAGE_LIMIT)?));
            }
            let loaded = session.anim_packages[package].clone();
            let Some((name, at)) = crate::anim::items(&loaded).find(|(n, _)| sid(n) == clip) else { continue };
            let skeleton = match rig {
                RigRef::Player => session.player_rig.as_ref().and_then(|r| r.as_ref()).map(|(s, _)| s),
                RigRef::Npc(k) => session.npc_rigs.get(k).and_then(|r| r.as_ref()).map(|(s, _)| s),
                RigRef::Own(art) => session.own_rigs.get(art),
            }
            .context("rig skeleton not loaded")?;
            let same_rig = skeleton.hash == crate::anim::hierarchy(&loaded, at)?;
            let mut skeleton = skeleton.clone();
            // A clip authored on another rig (the story's player clips name
            // the `npc-normal-base` hierarchy, the player models the
            // `proto.pak` rig) plays with that rig's joints; the entity binds
            // them by joint name.
            let hierarchy = crate::anim::hierarchy(&loaded, at)?;
            if hierarchy != skeleton.hash {
                match Self::skeleton_for(session, hierarchy)? {
                    Some(other) => skeleton = other,
                    None => continue,
                }
            }
            let skeleton = &skeleton;
            let decoded = crate::anim::decode(&loaded, at, name, skeleton.animated)?;
            let channels = decoded.joints.iter().take(skeleton.names.len()).filter(|j| j.rotation.is_some() || j.translation.is_some() || j.scale.is_some()).count();
            anyhow::ensure!(channels > 0, "clip {name} animates none of the {} joints (unsupported {:?})", skeleton.names.len(), decoded.unsupported);
            let seconds = crate::anim::duration(&loaded, at)?;
            let looping = crate::anim::looping(&loaded, at)?;
            let glb = scene::animation_library(&scene::Rig { skeleton, clips: std::slice::from_ref(&decoded) }).to_glb()?;
            session.next_model += 1;
            let asset = host.upload_model(self.client, 0x4e44_0000 + session.next_model, &glb)?;
            if let Some(lib)=session.stage.leg_libraries.get_mut(&format!("{rig:?}")){
                let source=crysirror_asset::pbr::load_geometry(&glb,|_|anyhow::bail!("external animation library"))?;
                lib.add_external(asset.relative(),&source);
            }
            if let RigRef::Npc(k)=rig && let Some(lib)=session.stage.accessory_rigs.get_mut(k) {
                // The skin renderer rebinds a directed clip on another rig
                // by name. Use that same transform chain for its hair anchor.
                let source=crysirror_asset::pbr::load_geometry(&glb,|_|anyhow::bail!("external animation library"))?;
                lib.add_external(asset.relative(),&source);
            }
            let collision_clip = if matches!(rig, RigRef::Own(_)) && same_rig {
                Some(Arc::new(crysirror_asset::pbr::load_geometry(&glb, |_| anyhow::bail!("external asset in internal animation library"))?))
            } else { None };
            let end_wrists = if matches!(rig, RigRef::Player) {
                terminal_wrists(skeleton, &decoded)
            } else { None };
            if let RigRef::Own(art)=rig {
                // EFFs belong to the actor's art group, not necessarily to
                // the package that supplies the skeletal animation.
                let key=format!("{art}.pak");
                if !session.prop_track_packages.contains_key(&key)
                    && let Some(src)=session.anim_packages.get(&key) {
                    let tracks=crate::motion_sound::Tracks::read(src).unwrap_or_default();
                    session.prop_track_packages.insert(key.clone(),Arc::new(tracks));
                }
                if let Some(t)=session.prop_track_packages.get(&key) {
                    session.prop_track_assets.insert(asset.relative().to_string(),t.clone());
                }
            }
            if std::env::var_os("ND_TRACE_PROP_SOUNDS").is_some(){eprintln!("prop-library {rig:?} {} {name} {clip:08x} => {} effect-track={}",
                package,asset.relative(),session.prop_track_assets.get(asset.relative()).is_some_and(|t|t.has_clip(clip)));}
            result = Some(LibraryClip { additive: decoded.additive, end_wrists, directed_clip: CameraClip::read(&loaded, at, decoded.fps).map(Arc::new), collision_clip, asset: asset.relative().to_string(), name: decoded.name.clone(), seconds, fps: decoded.fps.max(1.), looping, align: decoded.align.clone(), ap_reference: decoded.ap_reference.clone() });
            break;
        }
        session.libraries.insert(key, result.clone());
        result.with_context(|| format!("clip not in {}", packages.join(", ")))
    }

    /// The player skeleton from `actor27.psarc/proto.pak` and the clips
    /// named `wanted` (the controller states' blend-tree clips).
    fn player_rig(actors: &ArchiveMount, wanted: &HashSet<u32>, mirrored: &HashSet<u32>) -> Result<Option<(crate::skeleton::Skeleton, Vec<crate::anim::Clip>)>> {
        if !actors.exists("proto.pak") {
            return Ok(None);
        }
        let read = |name: &str| -> Result<crate::mesh::Loaded> {
            let package = crysirror_core::service::MemoryAssetReader(read_all(actors.open(name)?.as_ref(), PACKAGE_LIMIT)?.into());
            crate::mesh::Loaded::read(&package, PACKAGE_LIMIT)
        };
        let Some(skeleton) = crate::skeleton::of_package(&read("proto.pak")?)? else { return Ok(None) };
        let mut clips = Vec::new();
        for package in PLAYER_CLIP_PACKAGES {
            if !actors.exists(package) {
                continue;
            }
            let loaded = read(package)?;
            for (n, at) in crate::anim::items(&loaded).filter(|(n, _)| wanted.contains(&sid(n))) {
                if clips.iter().any(|c: &crate::anim::Clip| c.name == n) {
                    continue;
                }
                let clip = crate::anim::decode(&loaded, at, n, skeleton.animated)?;
                if clip.hierarchy == skeleton.hash {
                    if mirrored.contains(&sid(n)) {
                        clips.push(crate::anim::mirror(&clip, &skeleton));
                    }
                    clips.push(clip);
                }
            }
        }
        Ok(Some((skeleton, clips)))
    }

    /// sub_428558 loads two menu boards, the logo and the full-viewport edge shadow.
    fn load_menu_art(host: &mut dyn HostServices, client: ClientId, session: &mut Session) -> Result<()> {
        let Some(path) = package_path(&session.mount, "menu") else { return Ok(()) };
        let package = crysirror_core::service::MemoryAssetReader(read_all(session.mount.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into());
        let directory = Directory::read(&package)?;
        let descriptors = directory.items.iter().filter(|i| i.kind == "VRAM_DESC")
            .map(|item| crate::texture::VramDesc::read(&package, item.payload_offset)).collect::<Result<Vec<_>>>()?;
        let mut upload = |stem: &str, id: u32| -> Result<Option<(VfsPath, u32, u32)>> {
            let Some(image) = Self::menu_board(&package, directory.texture_base, &descriptors, stem)? else { return Ok(None) };
            let path = host.upload_rgba(client, id, image.width, image.height, &image.rgba)?;
            Ok(Some((path, image.width, image.height)))
        };
        session.logo = upload("logo2", 0x4e44_4c00)?;
        session.menu_edge = upload("edge-shadow", 0x4e44_4c01)?.map(|(path, _, _)| path);
        Ok(())
    }

    fn menu_board(package: &dyn crysirror_core::service::AssetReader, texture_base: u64, descriptors: &[crate::texture::VramDesc], stem: &str) -> Result<Option<crysirror_image::ImageSurface>> {
        let find = |suffix: &str| {
            let name = format!("/menu/{stem}{suffix}.tga");
            descriptors.iter().find(|d| d.name.contains(&name))
        };
        let Some(rgb) = find("") else { return Ok(None) };
        let mask = find("-alpha").with_context(|| format!("missing {stem} menu mask"))?.decode(package, texture_base)?;
        let mut image = rgb.decode(package, texture_base)?;
        ensure!((image.width, image.height) == (mask.width, mask.height), "{stem} menu mask size");
        // Material shader 1 samples the red channel of tex1 for coverage.
        for (pixel, coverage) in image.rgba.chunks_exact_mut(4).zip(mask.rgba.chunks_exact(4)) {
            pixel[3] = coverage[0];
        }
        // The board's screen-space texture coordinates read the bottom row first.
        image.rgba = image.rgba.chunks_exact(image.width as usize * 4).rev().flatten().copied().collect();
        Ok(Some(image))
    }

    fn leave_soundtrack(&self, host: &mut dyn HostServices, session: &mut Session) -> Result<()> {
        session.soundtrack.stop_menu(host, self.client)?;
        let next_movie = session.game.as_ref().and_then(|g| {
            let &(n, s) = session.tasks.get(session.current)?;
            match &g.rt.inner.tasks.nodes[n].subnodes[s].manager {
                Manager::PlayMovie(name) => Some(name),
                _ => None,
            }
        });
        // A script can start a film's sound while the previous task is still
        // running. The matching video adopts that voice on entry.
        session.movie_waiting_for_sound = None;
        session.soundtrack.keep_movie(host, self.client, next_movie.map(String::as_str))?;
        Ok(())
    }

    fn change_task(&self, host: &mut dyn HostServices, session: &mut Session, at: (usize, usize)) -> Result<()> {
        let Some(game) = session.game.as_mut() else { return Ok(()) };
        let name = game.rt.inner.tasks.nodes[at.0].subnodes[at.1].name.clone();
        session.stage.log(format!("task change to {name}"));
        let Some(index) = session.tasks.iter().position(|t| *t == at) else { return Ok(()) };
        if let Some(previous) = game.rt.inner.task {
            game.rt.finish_task(&mut session.stage, previous, false)?;
        }
        session.stage.walk_destination = None;
        session.current = index;
        let mut plan = Self::plan(session)?;
        // Spatial streaming appends levels to the original load list. A
        // natural advance to a checkpoint in the same base level is not a
        // restart: keep the live player, cast, active regions and their poses.
        // Reusing a movie's loaded map is not sufficient to start gameplay:
        // movie-intro-cliffhanger and the first climb share their map, but
        // the former has no continue-player, rig, entity or controller.
        // Use the normal player/cast setup on this handoff; never respawn
        // an already-live player at each checkpoint.
        let needs_playable_cast = plan.continue_player.is_some()
            && session.player.as_ref().and_then(|p| p.entity).is_none();
        if !needs_playable_cast && session.plan.as_ref().is_some_and(|p| p.level == plan.level &&
            (p.levels == plan.levels || (p.name != plan.name && p.levels.starts_with(&plan.levels)))) {
            self.leave_soundtrack(host, session)?;
            if let Some(old) = session.plan.take() {
                // An overlapping camera volume is not a cached answer to
                // its scheme lambda: predicate inputs include the current
                // story task. Native 0xbf890 tests containment (0x114d60)
                // then invokes its live scheme tag (0x110ad0). On actual
                // New Game this very same train volume switches from 1 to
                // 2. Keep already resident meshes, not the old selection.
                if old.name!=plan.name {session.active_load_volumes.clear();}
                plan.levels=old.levels; plan.regions=old.regions;
            }
            session.plan = Some(plan);
            session.ui = None;
            return self.enter_task(host, session);
        }
        self.begin(host, session)?;
        // A movie subnode plays while its levels load, as the original
        // covers the load with it.
        let manager = session.game.as_ref().map(|g| g.rt.inner.tasks.nodes[at.0].subnodes[at.1].manager.clone());
        if let (Some(Manager::PlayMovie(movie)), false) = (manager, session.pending.is_empty()) {
            if let Some((video, layer)) = self.start_movie(host, session, &movie)? {
                session.movie_early = Some(movie);
                host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": [layer], "world": [video]}))?)?;
            }
        }
        Ok(())
    }

    /// The retail level manager queries the camera bucket (0xBF890) and
    /// tests the point against each region (0x114D60) *before* evaluating
    /// its scheme. Keep displayed levels resident until the task unloads.
    fn update_load_regions(&self, session: &mut Session, point: [f32; 3]) -> Result<()> {
        let Some(game) = session.game.as_mut() else { return Ok(()) };
        let active: Vec<_> = session.load_volumes.iter().enumerate().filter_map(|(i, (r, _, _,origin))| {
            // Our task simulation uses its stored level frame. A world or
            // neighbouring level volume may have a different authored origin.
            let local=glam::Vec3::from(point)+session.task_origin-*origin;
            session.stage.holds_point(&session.stage.regions[*r].0, local.to_array()).then_some(i)
        }).collect();
        if active == session.active_load_volumes { return Ok(()); }
        let old = std::mem::replace(&mut session.active_load_volumes, active);
        for &i in session.active_load_volumes.iter().filter(|i| !old.contains(i)) {
            let (_, region, lambda, _) = &session.load_volumes[i];
            let scheme = match lambda {
                Some(at) => game.rt.run_lambda(&mut session.stage, *at, &[])?,
                None => 1,
            };
            let (shown, hidden) = crate::region::levels(region, scheme);
            let plan = session.plan.as_mut().context("task plan")?;
            for level in shown.iter().chain(&hidden) {
                session.stage.levels.insert(sid(level));
            }
            for level in &shown {
                if plan.levels.contains(level) {
                    continue;
                }
                plan.levels.push(level.clone());
                for p in session.all_levels.get(level).map(|l| l.packages.as_slice()).unwrap_or_default() {
                    let queued = session.pending.iter().any(|l| matches!(l, Load::Package(x) if x == p));
                    if !queued && !session.packages.contains(p) {
                        session.pending.push_back(Load::Package(p.clone()));
                    }
                }
            }
            session.stage.log(format!("load region {} scheme {scheme}: displayed {shown:?}, not displayed {hidden:?}", region.name));
            // Retain only the most recent evaluation per region.
            plan.regions.retain(|entry| entry.0 != region.name);
            plan.regions.push((region.name.clone(), scheme, shown, hidden));
        }
        // sub_BF890 returns both sets. 0xBA9D0 first adds requested resident
        // records, then 0xBA258 sets their no-display bit (0x80000000). A
        // level may be in both arrays; the later mask wins. Keep its data
        // resident, and change only the static scenery, including split GLBs.
        if !session.active_load_volumes.is_empty() {
            let mut next=HashSet::new();
            if let Some(plan)=&session.plan {
                for i in &session.active_load_volumes {
                    let region=&session.load_volumes[*i].1.name;
                    if let Some((_,_,_,names))=plan.regions.iter().find(|(id,_,_,_)| id==region) {
                        for level in names.iter().filter_map(|n|session.all_levels.get(n)) {
                            next.extend(level.packages.iter().cloned());
                        }
                    }
                }
            }
            for pkg in session.hidden_static_packages.symmetric_difference(&next) {
                let visible=!next.contains(pkg);
                if let Some(ids)=session.static_package_draws.get(pkg) {
                    for id in ids {session.stage.ops.push(json!({"op":"set_visible","id":id,"visible":visible}));}
                }
            }
            session.hidden_static_packages=next;
        }
        if session.started && !session.pending.is_empty() {
            session.stream_from.get_or_insert((session.records.len(), session.stage.regions.len()));
        }
        Ok(())
    }

    /// Third-person camera behind and above the player, pulled in front of
    /// the first surface between the player's head and the camera at once
    /// and easing back out (2 m/s).
    fn follow(p: &mut Player, ground: &Ground, settings: &crate::camera_settings::CameraSettings, seconds: f32) -> serde_json::Value {
        Self::follow_at(p,ground,settings,seconds,glam::Vec3::ZERO)
    }
    fn follow_at(p: &mut Player, ground: &Ground, settings: &crate::camera_settings::CameraSettings, seconds: f32, cover:glam::Vec3) -> serde_json::Value {
        let center=glam::Vec3::from_array(p.position)+glam::Vec3::Y*1.5;
        // Pull the selected shoulder in if a wall occupies that offset.
        let fraction=ground.raycast(center.to_array(),(center+cover).to_array()).unwrap_or(1.);
        let target=(center+cover*fraction).to_array();
        let far = settings.distance;
        // Blocked closer than 2.5 m (inside rooms or the hanging car), the
        // camera rises over the player toward the clearest pitch.
        let free_at = |yaw: f32, pitch: f32| {
            let cy = pitch.cos();
            let dir = [-yaw.sin() * cy, -pitch.sin(), yaw.cos() * cy];
            let want: [f32; 3] = std::array::from_fn(|k| target[k] + dir[k] * far);
            (dir, ground.raycast(target, want).map_or(far, |t| (t * far - 0.3).max(0.5)))
        };
        let (mut dir, mut free) = free_at(p.view_yaw, p.view_pitch);
        // Then over the shoulders, then rising; the view yaw follows a
        // sideways choice so the camera does not swing back next frame.
        // The shoulder camera has its own shorter collision ray below.
        // A wall behind that eye but inside the long follow orbit must not
        // steer the held aim away from the player's right-stick input.
        if free < 2.5 && p.aiming.is_none() {
            let mut best = (0., p.view_pitch);
            'search: for k in 0..=4 {
                let pitch = (p.view_pitch - 0.3 * k as f32).max(-1.4);
                for side in [0., 0.5, -0.5, 1., -1.] {
                    let (d, f) = free_at(p.view_yaw + side, pitch);
                    if f > free + 0.25 {
                        (dir, free, best) = (d, f, (side, pitch));
                    }
                    if free >= 2.5 {
                        break 'search;
                    }
                }
            }
            p.view_yaw += best.0 * seconds.min(1.) * 2.;
        }
        p.view_distance = if free < p.view_distance { free } else { (p.view_distance + 2. * seconds).min(free) };
        let d = p.view_distance;
        let eye: [f32; 3] = std::array::from_fn(|k| target[k] + dir[k] * d);
        let aspect = SCREEN[0] as f32 / SCREEN[1] as f32;
        // Aiming eases (0.2 s) to the over-the-shoulder offsets, looking
        // along the same view direction, pulled in front of walls.
        p.aim_blend = if p.aiming.is_some() { (p.aim_blend + seconds * 5.).min(1.) } else { (p.aim_blend - seconds * 5.).max(0.) };
        let aim = if p.aiming == Some(true) { settings.long_gun } else { settings.pistol };
        let w = p.aim_blend * p.aim_blend * (3. - 2. * p.aim_blend);
        let fov = crate::camera_settings::vertical_fov(settings.fov_h + (aim.fov_h - settings.fov_h) * w, aspect);
        let (pivot, back) = (glam::Vec3::from_array(target), glam::Vec3::from_array(dir));
        let forward = -back;
        let right = forward.cross(glam::Vec3::Y).normalize_or(glam::Vec3::X);
        let want = pivot - right * aim.offset.x + forward * aim.offset.y + glam::Vec3::Y * aim.offset.z;
        let reach = (want - pivot).length();
        let shoulder = pivot + (want - pivot) * ground.raycast(target, want.to_array()).map_or(1., |t| ((t * reach - 0.2) / reach).max(0.));
        let eye = glam::Vec3::from_array(eye).lerp(shoulder, w);
        let look = glam::Vec3::from_array(target).lerp(eye + forward * 10., w);
        json!({"op": "set_camera", "camera": {"eye": eye.to_array(), "target": look.to_array(), "up": [0.0, 1.0, 0.0], "fov_y_degrees": fov, "near": 0.1, "far": 20000.0}})
    }

    /// Player movement on the walkable surfaces, the script tick and the
    /// presentation of their effects.
    fn play(&self, host: &mut dyn HostServices, session: &mut Session, input: &InputFrame, seconds: f32) -> Result<()> {
        let mut world = Vec::new();
        let mut layers = Vec::new();
        let real = host.now_ms().saturating_sub(session.start_ms) as f64 / 1000.;
        let rate = session.game.as_mut().map_or(1., |g| g.rt.clock_rate_at(real));
        session.stage.advance_time(real, rate);
        session.stage.update_rope_collision();
        let wall_step = seconds;
        let seconds = seconds * rate;
        let physical=host.input_sources(self.client).ok();
        session.stage.read_pad(input,physical.as_ref().map(|sample|&sample.sources));
        if let Some(c) = session.stage.controls.take() {
            if let Some(p) = &mut session.player {
                p.controls = c;
                p.blocked_buttons = session.stage.blocked_buttons;
            }
        }
        if input.buttons_pressed & b::F1 != 0 && session.player.is_some() {
            session.free = !session.free;
            if session.free {
                let p = session.player.as_ref().expect("player");
                session.camera = Camera { eye: [p.position[0], p.position[1] + 2., p.position[2]], yaw: p.view_yaw, pitch: p.view_pitch, speed: 5. };
            }
        }
        if session.free {
            session.camera.step(input, wall_step);
            world.push(session.camera.op());
        } else if let Some(p) = &mut session.player {
            // Script requests (`crate::ss::player_natives::PlayerRequest`).
            let (mut forced_climb, mut forced_drop, mut forced_jump) = (false, false, false);
            let mut hide = false;
            for request in std::mem::take(&mut session.stage.player_requests) {
                use crate::ss::player_natives::PlayerRequest as R;
                match request {
                    R::Kill { fall } => {session.scripted_death=true; session.fell|=fall;},
                    R::SetHealth(v) => {
                        session.player_health.value = v.clamp(0., crate::combat::PLAYER_HEALTH);
                        if v <= 0. {
                            session.scripted_death = true;
                        }
                    }
                    R::TurnTo(t) | R::JumpAt(t) => {
                        let d = glam::Vec3::from_array(t) - glam::Vec3::from_array(p.position);
                        if d.x * d.x + d.z * d.z > 1e-6 {
                            p.yaw = d.x.atan2(d.z);
                            if let Some(a) = p.anim.as_mut() {
                                a.yaw = p.yaw;
                            }
                        }
                        forced_jump |= matches!(request, R::JumpAt(_));
                    }
                    R::ClimbUp => forced_climb = true,
                    R::EdgeFall => forced_drop = true,
                    R::Unparent => p.platform = None,
                    R::HideThisFrame => hide = true,
                    R::Fire => session.forced_fire = true,
                    R::MeleeDamage(_) => session.melee_damage += MELEE_DAMAGE,
                    R::Ragdoll => session.stage.log("player-go-ragdoll: no ragdoll".into()),
                }
            }
            if hide != session.player_hidden {
                session.player_hidden = hide;
                World::set_visible(&mut session.stage, sid("player"), !hide);
            }
            // The PS3 pad (`crate::pad`): the right stick turns the
            // camera, the left stick moves relative to it.
            use crate::pad as pb;
            let pad = session.stage.pad.filtered(p.controls, p.blocked_buttons);
            let previous_hold_owner=p.grip.and_then(|g|g.body);
            let turn = 1.8 * seconds;
            p.view_yaw += pad.right[0] * turn;
            p.view_pitch = (p.view_pitch - pad.right[1] * turn).clamp(-1.2, 0.6);
            let mode = p.anim.as_ref().zip(session.anim_table.as_ref()).map_or(crate::player::Mode::Ground, |(a, t)| a.mode(t));
            // While the director owns the displayed view, the hidden free
            // camera still follows the actor. It is not the control frame
            // for running on the ground (a held sideways stick otherwise
            // rotates its own axes, making Drake run in a circle).
            // Fixed spawners (retail 0xbe348d4d). Rails, semis and authored
            // performances have separate control/blend contracts.
            let authored=mode==crate::player::Mode::Ground && session.stage.named_follow.is_none() && session.stage.camera_rail.is_none() && session.stage.camera_semi.is_none()
                && session.stage.directed_camera.is_none() && session.stage.camera.is_some_and(|id|session.stage.spawners.contains_key(&id));
            let ground_forward=authored.then_some(session.stage.camera_view).flatten().map(|(_,f,u,_)|(f,u));
            let (fx,fz)=(p.view_yaw.sin(),-p.view_yaw.cos());
            let mut mv=if p.controls {ground_stick_heading(pad.left,(fx,fz),ground_forward)} else {[0.;2]};
            // The state script drives the regular walk, including while pad input is disabled.
            let scripted_walk = session.stage.walk_destination;
            if let Some(to) = scripted_walk {
                let delta = to - glam::Vec3::from_array(p.position);
                let dir = glam::Vec2::new(delta.x, delta.z).normalize_or_zero();
                mv = dir.to_array();
            }
            // Taking a weapon into the hand is distinct from the selected
            // inventory slot. An actual aim/fire input draws the selected gun;
            // a forced scene, journal or menu doesn't consume that button.
            let gun_input = p.controls && session.journal.is_none() && session.movie.is_none() && session.ui.is_none();
            if gun_input && (pad.down(pb::L1) || pad.down(pb::R1)) && let Some(g)=session.game.as_mut()
                && g.rt.inner.current_weapon.is_some_and(|w|session.stage.combat.as_ref().is_some_and(|c|c.weapons.contains_key(&w))) {
                g.rt.inner.holstered = false;
            }
            // The d-pad picks a weapon: left a pistol, right a long gun.
            if gun_input && (pad.hit(pb::LEFT) || pad.hit(pb::RIGHT)) {
                let want_pistol = pad.hit(pb::LEFT);
                if let (Some(g), Some(c)) = (session.game.as_mut(), session.stage.combat.as_ref()) {
                    let pick = g.rt.inner.weapons.keys().copied().find(|w| c.weapons.get(w).is_some_and(|d| (d.class == 0) == want_pistol && !GRENADES.iter().any(|n| sid(n) == *w)));
                    if pick.is_some() {
                        g.rt.inner.current_weapon = pick;
                        g.rt.inner.holstered = false;
                    }
                }
            }
            let len = (mv[0] * mv[0] + mv[1] * mv[1]).sqrt();
            let mut heading = (len > 0.).then(|| mv[0].atan2(mv[1]));
            if pad.hit(pb::CROSS) && p.controls && p.air_top.is_none() && p.fall==0. && mode==crate::player::Mode::Ground {
                use crate::ss::player_natives::{SETTING_JUMP_SPAWNER,SETTING_TARGET_SPAWNER_ANGLE,DEFAULT_TARGET_SPAWNER_ANGLE};
                if let (Some(stick),Some(game))=(heading,session.game.as_ref()) {
                    if let Some(id)=game.rt.setting(SETTING_JUMP_SPAWNER).filter(|id|*id!=0) {
                        if let Some(((target,_),parent))=session.stage.spawner_locator(id){
                            let gate=game.rt.setting(SETTING_TARGET_SPAWNER_ANGLE).map(f32::from_bits).unwrap_or(DEFAULT_TARGET_SPAWNER_ANGLE);
                            let resolved=authored_jump_heading(stick,p.position,target,gate);
                            if std::env::var_os("ND_TRACE_TRAIN_ROUTE").is_some(){eprintln!("jump-select spawner={id:08x} owner={parent:?} from={:?} target={target:?} stick={stick:.3} gate={gate:.3} heading={resolved:?}",p.position);}
                            if let Some(h)=resolved { heading=Some(h);p.yaw=h;if let Some(a)=p.anim.as_mut(){a.yaw=h;} }
                        }
                    }
                }
            }
            // Ride the platform's motion since the last frame.
            if let Some((id, before)) = p.platform {
                if let Some(now) = session.stage.ground.support_transform(id) {
                    let delta = now * before.inverse();
                    p.position = delta.transform_point3(glam::Vec3::from_array(p.position)).to_array();
                    let f = delta.transform_vector3(glam::Vec3::new(p.yaw.sin(), 0., p.yaw.cos()));
                    let turn = f.x.atan2(f.z) - p.yaw;
                    if turn.abs() > 1e-6 {
                        p.yaw += turn;
                        p.view_yaw -= turn;
                        if let Some(c) = p.anim.as_mut() {
                            c.yaw = p.yaw;
                        }
                    }
                    p.platform = Some((id, now));
                }
            }
            let movement = session.game.as_ref().map_or([0; 2], |g| g.rt.inner.movement);
            let below = session.stage.ground.height(p.position[0], p.position[2], p.position[1] + 0.6);
            let in_arc = p.wall_flight.and_then(|w| w.arc);
            let arc_grip = in_arc.filter(|a| a.elapsed >= a.seconds && session.stage.ground.edge(a.grip.body, a.grip.edge).is_some()).map(|a| a.grip);
            let grounded = in_arc.is_none() && p.fall >= 0. && below.is_some_and(|h| h >= p.position[1] - p.fall.max(0.) * seconds - 0.05);
            let dropped = p.air_top.map_or(0., |top| top - p.position[1]);
            let ahead = |d: f32| session.stage.ground.height(p.position[0] + p.yaw.sin() * d, p.position[2] + p.yaw.cos() * d, p.position[1] + 0.6);
            let slope = match (below, ahead(0.5)) {
                (Some(h0), Some(h1)) if grounded => (h1 - h0) / 0.5,
                _ => 0.,
            };
            // Hanging: sideways input along the edge, forward input over a
            // standable top (within 0.35 m of the edge height, 0.45 m in),
            // the drop key (C). Airborne: an edge in reach of the hands.
            let facing = glam::Vec3::new(p.yaw.sin(), 0., p.yaw.cos());
            let right = glam::Vec3::new(-facing.z, 0., facing.x);
            let stick = if len > 0. { glam::Vec3::new(mv[0], 0., mv[1]) / len } else { glam::Vec3::ZERO };
            let (mut lateral, mut climb, mut release) = (0., false, false);
            let mut leap_to = None;
            let mut step = 0i8;
            let mut corner = None;
            p.regrab = (p.regrab - seconds).max(0.);
            if mode == crate::player::Mode::Hang {
                if let Some(edge) = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| (g, e))).map(|(g, e)| edge_frame(&e, g.s)) {
                    let probe = edge.transform_point3(glam::Vec3::new(0., 0., 0.45));
                    let top = session.stage.ground.height(probe.x, probe.z, probe.y + 0.35).filter(|h| (h - probe.y).abs() < 0.35);
                    lateral = stick.dot(right);
                    let authored_top=p.grip.and_then(|g|session.stage.ground.edge(g.body,g.edge))
                        .is_some_and(|e|e.flags & crate::collision::EDGE_CAN_STAND!=0);
                    climb = stick.dot(facing) > 0.7 && if authored_top {
                        session.stage.ground.mantle_clear(edge.w_axis.truncate(),edge.z_axis.truncate())?
                    } else if let Some(h)=top {
                        // 0x587d08's non-standing path may find a *linked*
                        // standing lip, not invent one on walkable collision.
                        p.grip.is_some_and(|g| {
                            let db = g.body.map_or_else(|| session.stage.ground.level_edges(), |id| session.stage.ground.body_edges(id));
                            crate::collision::chain_has_standing_edge(db, g.edge)
                        }) && session.stage.ground.can_stand_at(glam::Vec3::new(probe.x,h,probe.z))?
                    }else{false};
                    // Jump: to an edge above, or to the side the stick
                    // points.
                    if pad.hit(pb::CROSS) {
                        let toward = if lateral.abs() > 0.5 { right * lateral.signum() } else { glam::Vec3::Y };
                        let aim = right * lateral + glam::Vec3::Y * stick.dot(facing);
                        leap_to = p.grip.and_then(|g| Self::leap_target(&session.stage.ground, g, toward)
                            .or_else(|| aimed_ledge(&session.stage.ground, g, aim.normalize_or(glam::Vec3::Y), session.game.as_ref().is_none_or(|game|game.rt.setting(crate::ss::player_natives::SETTING_DISABLE_EDGE_180).is_none()))));
                    } else if lateral.abs() > 0.5 && !climb {
                        if let Some((target, request)) = p.grip.and_then(|g| corner_target(&session.stage.ground, g, lateral, outside_corner_travel(&session.stage.player_clips))) {
                            leap_to = Some(target);
                            corner = Some(request);
                        }
                    } else if stick.dot(facing).abs() > 0.7 {
                        // A handhold on a climbing wall can have walkable collision
                        // immediately behind it. Climb to the next hold ahead of
                        // mantling across that collision unless the authored edge
                        // explicitly offers a standing surface.
                        let stand_edge = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge))
                            .is_some_and(|e| e.flags & crate::collision::EDGE_CAN_STAND != 0);
                        // Wall and ladder climbing: the hold above or below
                        // within a hand's reach (1 m).
                        let toward = if stick.dot(facing) > 0. { glam::Vec3::Y } else { -glam::Vec3::Y };
                        let here = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).transform_point3(glam::Vec3::ZERO)));
                        let target = p.grip.and_then(|g| Self::leap_target(&session.stage.ground, g, toward)).filter(|g| {
                            let there = session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).transform_point3(glam::Vec3::ZERO));
                            here.zip(there).is_some_and(|(a, b)| (b.y - a.y).abs() <= 1.)
                        });
                        if target.is_some() && !(climb && stand_edge) {
                            climb = false;
                            step = toward.y.signum() as i8;
                            leap_to = target;
                        }
                    }
                }
                release = pad.hit(pb::CIRCLE) || p.grip.is_some_and(|g| session.stage.ground.edge(g.body, g.edge).is_none());
            }
            climb |= forced_climb && mode == crate::player::Mode::Hang;
            release |= forced_drop && mode == crate::player::Mode::Hang;
            // On a bar: no climbing onto it or wall steps; the stick ahead
            // reaches for the next bar (level within 0.4 m, 1.5 m away).
            if !matches!(mode, crate::player::Mode::Hang | crate::player::Mode::Leap)
                || p.grip.map(|g| g.body) != p.directed_grip_owner {
                p.directed_grip_owner = None;
            }
            // Native 0x5ACD88 tests a 0.3 stick deadzone and 45 degree
            // forward cone before requesting the overhead swing controller.
            let bar_intent = len>0.3 && stick.dot(facing)>std::f32::consts::FRAC_1_SQRT_2;
            // The underside ray also misses the air below a cantilevered balcony.
            // Do not let that heuristic replace a supported, authored pull-up:
            // 0x587d08's enter/landing queries above actually accepted the lip.
            // Bare overhead holds, and platforms obstructed at the top, still swing.
            let supported_pullup = climb && p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge))
                .is_some_and(|e| e.flags & crate::collision::EDGE_CAN_STAND != 0);
            let on_bar = !supported_pullup && mode == crate::player::Mode::Hang && (p.directed_grip_owner.is_none() || bar_intent)
                && p.grip.is_some_and(|g| is_bar(&session.stage.ground, &g));
            if on_bar {
                climb = false;
                step = 0;
                leap_to = None;
                corner = None;
                if stick.dot(facing) > 0.7 {
                    let here = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).transform_point3(glam::Vec3::ZERO)));
                    leap_to = p.grip.and_then(|g| Self::leap_target(&session.stage.ground, g, facing)).filter(|g| {
                        let there = session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).transform_point3(glam::Vec3::ZERO));
                        here.zip(there).is_some_and(|(a, b)| (b.y - a.y).abs() < 0.4 && (b - a).length() < 1.5)
                    });
                }
            }
            // On a lateral wall-rope release the hands still reach toward the
            // wall, even while the character moves parallel to it.
            let grab_yaw = p.wall_flight.map_or(p.yaw, |w| w.wall_yaw);
            let grab_facing = glam::Quat::from_rotation_y(grab_yaw) * glam::Vec3::Z;
            let reach = glam::Vec3::from_array(p.position) + glam::Quat::from_rotation_y(grab_yaw) * HANG_REACH;
            let candidate = if in_arc.is_none() && mode == crate::player::Mode::Ground && p.regrab <= 0. && (p.fall > -1. || p.swing_flight.is_some()) && (p.air_top.is_some() || p.fall > 0.) {
                session.stage
                    .ground
                    .edges_near(reach, 0.45)
                    .into_iter()
                    .filter(|(i,_,b)| p.swing_flight.is_none_or(|(m,g)| (*b!=g.body || *i!=g.edge) && reach.distance(m.w_axis.truncate())>0.65))
                    .filter(|(_, e, _)| glam::Vec3::new(-e.n1.x, 0., -e.n1.z).normalize_or_zero().dot(grab_facing) > 0.3)
                    .filter(|(_, e, _)| e.flags == 0 || e.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) != 0)
                    .min_by(|a, b| crate::ground::segment_distance(reach, a.1.p0, a.1.p1).total_cmp(&crate::ground::segment_distance(reach, b.1.p0, b.1.p1)))
            } else {
                None
            };
            // Cover (Ctrl): the nearest cover point within 1.2 m on the
            // ground; Ctrl or a jump leaves it. The cover key is not the
            // native control scheme (SATD-nd-retail-runtime).
            use crate::ss::player_natives as pn;
            let setting = |id: u32| session.game.as_ref().and_then(|g| g.rt.setting(id));
            let no_jump = setting(pn::SETTING_DISABLE_JUMP).is_some()
                || (mode == crate::player::Mode::Hang && pad.hit(pb::CROSS) && setting(pn::SETTING_DISABLE_EDGE_JUMP).is_some());
            let no_cover = setting(pn::SETTING_DISABLE_COVER).is_some();
            let max_fall = setting(pn::SETTING_MAX_FALL_HEIGHT).map_or(pn::DEFAULT_MAX_FALL_HEIGHT, f32::from_bits);
            let ctrl = pad.hit(pb::CIRCLE) && p.controls && !no_cover;
            let mut take_cover = None;
            if ctrl && mode == crate::player::Mode::Ground && p.fall >= 0. {
                let here = glam::Vec3::from_array(p.position);
                let near = session.stage.cover.iter().filter(|c| c.player && c.position.distance(here) < 1.2).min_by(|a, b| a.position.distance(here).total_cmp(&b.position.distance(here))).cloned();
                if let Some(c) = near {
                    let back = c.position - c.direction.normalize_or_zero() * 0.35;
                    p.position = [back.x, here.y, back.z];
                    p.yaw = c.direction.x.atan2(c.direction.z);
                    if let Some(a) = p.anim.as_mut() {
                        a.yaw = p.yaw;
                    }
                    take_cover = Some(c.kind.min(3));
                    session.stage.player_cover_point=Some(c);
                }
            }
            // The held weapon's animation set (`pistol` for class 0,
            // `rifle` otherwise; names assumed, unknown ones fall back to
            // `no-weapon`).
            let held = session.game.as_ref().and_then(|g| g.rt.inner.current_weapon).and_then(|w| session.stage.combat.as_ref().and_then(|c| c.weapons.get(&w)).map(|d| d.class));
            // Aim (right mouse, L1) with a drawn weapon, facing the camera;
            // a grenade (Q, L2) when one is carried; melee (E, square) on
            // the nearest NPC within 1.6 m ahead; a hit reaction at most
            // every 1.5 s; the death state once.
            let holstered = session.game.as_ref().is_some_and(|g| g.rt.inner.holstered);
            let aim = (pad.down(pb::L1) && p.controls && held.is_some() && !holstered).then(|| fx.atan2(fz));
            p.aiming = aim.map(|_| held.is_some_and(|c| c != 0));
            let grenade = session.game.as_ref().and_then(|g| GRENADES.iter().map(|n| sid(n)).find(|w| g.rt.inner.weapons.get(w).is_some_and(|a| *a != 0)));
            let throw = pad.hit(pb::L2) && p.controls && grenade.is_some() && aim.is_none();
            if let (true, Some(w)) = (throw, grenade) {
                session.ammo_request.grenade_active(session.stage.now);
                if let Some(g) = session.game.as_mut() {
                    if let Some(a) = g.rt.inner.weapons.get_mut(&w) {
                        if *a > 0 {
                            *a -= 1;
                        }
                    }
                }
                let from = glam::Vec3::from_array(p.position) + glam::Vec3::Y * 1.7;
                let to = from + glam::Vec3::new(fx, 0., fz) * GRENADE_RANGE;
                let to = session.stage.ground.height(to.x, to.z, to.y + 5.).map_or(to, |h| glam::Vec3::new(to.x, h, to.z));
                World::throw_grenade(&mut session.stage, from.to_array(), to.to_array());
            }
            let melee_target = (pad.hit(pb::SQUARE) && p.controls && !session.stage.player_grappled).then(|| {
                let here = glam::Vec3::from_array(p.position);
                let ahead = glam::Quat::from_rotation_y(p.yaw) * glam::Vec3::Z;
                session.stage.agents.agents.iter().filter(|(_, a)| {
                    let d = glam::Vec3::from_array(a.position) - here;
                    !a.ignored && !a.grappled && d.length() < 1.6 && d.dot(ahead) > 0.
                }).min_by(|a, b| glam::Vec3::from_array(a.1.position).distance(here).total_cmp(&glam::Vec3::from_array(b.1.position).distance(here))).map(|(n, _)| *n)
            }).flatten();
            let melee = pad.hit(pb::SQUARE) && p.controls;
            // Against an NPC each press plays the combo's next paired
            // strike on both at the player's position, facing the NPC.
            session.melee_target = match (melee_target, session.combo.as_ref()) {
                (Some(target), Some(combo)) => {
                    let now = session.stage.now;
                    combo.next_stage(session.combo_state.as_ref(), target, now).map(|stage| {
                        let strikes = &combo.stages[stage];
                        let strike = strikes[(now * 13.) as usize % strikes.len()];
                        let finish = combo.is_finish(stage);
                        session.combo_state = Some(crate::combo::ComboState { target, stage, at: now });
                        if let Some(a) = session.stage.agents.get(target) {
                            let d = glam::Vec3::from_array(a.position) - glam::Vec3::from_array(p.position);
                            p.yaw = d.x.atan2(d.z);
                        }
                        let rotation = glam::Quat::from_rotation_y(p.yaw).to_array();
                        let options = crate::ss::Animate { blend_in: Some(0.1), blend_out: Some(0.2), locator: Some((p.position, rotation)), ..Default::default() };
                        World::animate(&mut session.stage, sid("player"), strike.hero, &options);
                        if strike.npc != 0 {
                            World::animate(&mut session.stage, target, strike.npc, &options);
                        }
                        (target, finish)
                    })
                }
                (target, _) => target.map(|t| (t, false)),
            };
            let hurt = (std::mem::take(&mut session.hurt_now) && session.stage.now - session.last_reaction > 1.5).then(|| {
                session.last_reaction = session.stage.now;
                ((session.stage.now * 7.) as i64 % 3 - 1) as i8
            });
            let death = session.death_state.take();
            let mut pipe_request = None;
            let mut pipe_entry = None;
            let mut new_hold = None;
            if mode == crate::player::Mode::Hang && p.controls && pad.hit(pb::CROSS) && !no_jump
                && leap_to.is_none() && len > 0. && !release
                && let Some(g) = p.grip && let Some(edge) = session.stage.ground.edge(g.body, g.edge) {
                let hands = edge_frame(&edge, g.s).w_axis.truncate();
                if let Some((id, distance, at)) = session.stage.nearest_pipe(hands, 0.75) {
                    let offset = at - hands;
                    if stick.dot(offset) > 0.03 || (offset.length() < 0.55 && pad.left[1] > 0.5) {
                        let frame = session.stage.spline_frame(&session.stage.splines[&id]);
                        pipe_entry = Some((id, distance, frame.inverse().transform_vector3(facing)));
                        pipe_request = Some(if offset.dot(right) > 0. { 0x4b11_14e2 } else { 0x34de_7305 });
                    }
                }
            }
            if mode == crate::player::Mode::Pipe {
                release = pad.hit(pb::CIRCLE) || p.pipe.is_none();
                if let Some(hold) = p.pipe.as_mut() && session.stage.inactive_splines.contains(&hold.id) {
                    let old = World::spline_at(&session.stage, hold.id, hold.distance).map(|(at, _)| glam::Vec3::from_array(at));
                    if let Some((id, d, _)) = old.and_then(|at| session.stage.nearest_pipe(at, 0.75)) {
                        let world_dir = session.stage.spline_frame(&session.stage.splines[&hold.id]).transform_vector3(hold.local_facing);
                        hold.local_facing = session.stage.spline_frame(&session.stage.splines[&id]).inverse().transform_vector3(world_dir);
                        hold.id = id;
                        hold.distance = d;
                    } else { release = true; }
                }
                if !release {
                    let state = p.anim.as_ref().map(|a| a.anim.machine.state);
                    let up = pad.left[1];
                    pipe_request = match state {
                        Some(n) if n == sid("stiff-vine-idle") && up > 0.45 => Some(0xfbc9_d5e6),
                        Some(n) if n == sid("stiff-vine-idle") && up < -0.45 => Some(0x3e0d_0961),
                        Some(n) if n == sid("stiff-vine-climb") && up < 0.45 || n == sid("stiff-vine-slide") && up > -0.45 => Some(0x41c8_4248),
                        _ => None,
                    };
                }
            }
            // A free rope within reach of the hands while airborne.
            let hands = glam::Vec3::from_array(p.position) + glam::Vec3::Y * ROPE_HANDS;
            let rope_found = if p.rope.is_none() && p.wall_rope.is_none() && p.wall_flight.is_none() && p.regrab <= 0. && (p.air_top.is_some() || p.fall != 0.) {
                session.stage.spawners.iter().filter(|(n, s)| s.process_type == TYPE_FREE_ROPE && session.stage.visible.contains(n)).find_map(|(_, s)| {
                    let anchor = glam::Vec3::from_array(s.position);
                    let length = s.art_group.as_deref().and_then(|a| a.strip_prefix("rope")).and_then(|a| a.strip_suffix('m')).and_then(|m| m.parse::<f32>().ok()).unwrap_or(5.);
                    let d = hands - anchor;
                    (glam::Vec2::new(d.x, d.z).length() < ROPE_REACH && d.y < 0. && -d.y < length).then_some(RopeHold { anchor, reach: (-d.y).max(0.5), angle: 0., rate: 0., yaw: p.yaw })
                })
            } else {
                None
            };
            // A wall rope: grabbed from the air within reach of the hands,
            // or from the ground walking into its foot.
            let grounded_now = p.air_top.is_none() && p.fall == 0.;
            if mode == crate::player::Mode::WallRope || mode == crate::player::Mode::Rope {
                release = pad.hit(pb::CIRCLE) && p.controls;
            }
            let side_input = len.min(1.) * stick.dot(p.wall_rope.map_or(right, |w| w.facing().cross(glam::Vec3::Y)));
            let from_edge = mode == crate::player::Mode::Hang && side_input.abs() > 0.5;
            let wall_found = if (mode == crate::player::Mode::Ground || from_edge) && p.wall_flight.is_none() && p.wall_rope.is_none() && p.rope.is_none() && p.regrab <= 0. {
                let grip_point = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).w_axis.truncate()));
                session.stage.spawners.iter().filter(|(n, s)| s.process_type == TYPE_WALL_ROPE && session.stage.visible.contains(n)).filter_map(|(id, s)| {
                    let top = session.stage.poses.get(id).map_or_else(|| glam::Vec3::from_array(s.position), |m| m.w_axis.truncate());
                    let length = s.properties.iter().find(|(k, _)| *k == TAG_ROPE_LENGTH).and_then(|(_, v)| match v {
                        crate::ss::Property::Float(f) => Some(*f),
                        _ => None,
                    }).unwrap_or(8.);
                    if !length.is_finite() || length < 0.2 {
                        return None;
                    }
                    let d = top - hands;
                    let flat = glam::Vec2::new(d.x, d.z).length();
                    let side = grip_point.map_or(0., |at| (top - at).dot(right));
                    let transfer = from_edge && side * side_input.signum() > 0.1 && flat < 1.05 && d.y > 0. && d.y < length;
                    let air = mode == crate::player::Mode::Ground && !grounded_now && flat < ROPE_REACH && d.y > 0. && d.y < length;
                    let foot = mode == crate::player::Mode::Ground && grounded_now && heading.is_some() && flat < 0.8 && d.y > 0. && d.y <= length + 0.3;
                    (transfer || air || foot).then(|| {
                        let yaw = if transfer || flat <= 0.05 { p.yaw } else { d.x.atan2(d.z) };
                        // The transfer's ending align is 0.47 m above its start.
                        let below = if transfer { d.y - 0.47 } else { d.y };
                        let hold = WallRopeHold { top, length, below: below.clamp(0.2, length), yaw, swing: 0., rate: 0., turned: false, left: false };
                        (flat, *id, hold, air)
                    })
                }).min_by(|a,b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            } else {
                None
            };
            let wall_rope_grab = wall_found.filter(|_| !from_edge).map(|(_, _, _, air)| air);
            let to_edge = p.wall_rope.filter(|w| mode == crate::player::Mode::WallRope && w.swing_speed() < 0.6 && side_input.abs() > 0.5)
                .and_then(|w| wall_rope_edge(&session.stage.ground, w, side_input));
            let rope_transfer = if from_edge && wall_found.is_some() {
                Some(crate::player::RopeTransfer::ToRope { right: side_input > 0. })
            } else {
                to_edge.map(|_| crate::player::RopeTransfer::ToEdge { right: side_input > 0. })
            };
            let wall_rope_climb = if p.controls && p.wall_rope.is_some_and(|w| w.swing.abs() < 0.15) && pad.left[1].abs() > 0.45 { pad.left[1].signum() as i8 } else { 0 };
            let wall_rope_swing = p.wall_rope.map_or(0., |w| w.swing_speed() * if w.left { -1. } else { 1. });
            let wall_rope_turn = p.wall_rope.is_some_and(|w| w.turned);
            let wall_rope_top = p.wall_rope.is_some_and(|w| w.below <= 0.35);
            let wall_rope_bottom = p.wall_rope.is_some_and(|w| w.below >= w.length - 0.2 || session.stage.ground.height(p.position[0], p.position[2], p.position[1] + 0.1).is_some_and(|h| p.position[1] - h < 0.3));
            let rope_grab = rope_found.is_some();
            if let Some(hold) = rope_found {
                p.rope = Some(hold);
            }
            let rope_swing = p.rope.map_or(0., |r| r.rate);
            let wall_jump = p.wall_rope.filter(|_| mode == crate::player::Mode::WallRope && pad.hit(pb::CROSS) && p.controls && !no_jump)
                .and_then(|w| wall_jump_target(&session.stage.ground, &session.stage.player_clips, w));
            // Same authored grip classification for input and animation; otherwise the
            // controller overwrites the explicit ledge-grab with an overhead swing.
            let bar = on_bar && lateral.abs()<0.5;
            // A wall 0.6 m ahead at chest height.
            let wall_ahead = {
                let chest = glam::Vec3::from_array(p.position) + glam::Vec3::Y * 1.2;
                let ahead = glam::Quat::from_rotation_y(p.yaw) * glam::Vec3::Z;
                session.stage.ground.character_ray(chest.to_array(), (chest + ahead * 0.6).to_array()).is_some()
            };
            let weapon_set = match held {
                Some(0) => "pistol",
                Some(_) => "rifle",
                None => "no-weapon",
            };
            // Deep water (surface more than 1.3 m above the feet; 1 m to
            // stay in): swim at the surface. Depths are not native.
            let surface = crate::water::surface_at(&session.stage.water, glam::Vec3::from_array(p.position));
            let depth = surface.map_or(0., |h| h - p.position[1]);
            let swim = depth > if mode == crate::player::Mode::Swim { 1.0 } else { 1.3 };
            let leave_cover = mode == crate::player::Mode::Cover && (ctrl || pad.hit(pb::CROSS));
            let hard_land = session.game.as_ref().and_then(|g| g.rt.setting(crate::ss::player_natives::SETTING_FORCE_HARD_LAND)).is_some();
            // Resolve before the press is consumed. 0x6d46f0 starts a
            // targeted climb from the ground and notifies its owner *then*.
            // The generic free/airborne grab controller never sends this event.
            let mut ground_ledge_start=if mode==crate::player::Mode::Ground && grounded && p.grip.is_none() &&
                p.ground_ledge.is_none() && !swim && !no_jump && p.controls && pad.hit(pb::CROSS) &&
                !session.stage.animations.get(&sid("player")).is_some_and(|a|!a.additive_reaction()) {
                targeted_ground_ledge(&session.stage.ground,glam::Vec3::from_array(p.position),
                    if len>0. {stick} else {facing},session.stage.player_speed.unwrap_or(0.)>2. ||
                        p.anim.as_ref().is_some_and(|a|a.anim.machine.state==sid("run")),
                    &session.stage.player_clips)
            } else {None};
            let ongoing_ledge=p.ground_ledge.filter(|a|session.stage.ground.edge(a.grip.body,a.grip.edge).is_some());
            let mut ground_speed = None;
            let mut step_mode = mode;
            let mut step_root = None;
            if let (Some(anim), Some(table), Some(graph), Some(id)) = (p.anim.as_mut(), session.anim_table.as_ref(), session.anim_graph.as_mut(), p.entity) {
                // The keyboard stick is fully deflected: run.
                let running = scripted_walk.is_none();
                let wanted = movement[usize::from(running)];
                let wanted = if wanted == 0 { sid(if running { "run" } else { "walk" }) } else { wanted };
                let mut frame = crate::player::Frame {
                    off_balance:session.stage.off_balance_frame(glam::Vec3::from_array(p.position)),heading,
                    ground_ledge:ground_ledge_start.map(|a|(a.state,a.yaw)),
                    ground_ledge_valid:ongoing_ledge.is_some(),
                    ground_ledge_finished:ongoing_ledge.is_some_and(|a|a.elapsed+0.00001>=a.total),
                    perch_heading: if grounded && heading.is_none() && !session.stage.animations.get(&sid("player")).is_some_and(|a|!a.additive_reaction()) {session.stage.parallel_perch_heading(p.position)} else {None},
                    jump: (pad.hit(pb::CROSS) && p.controls && !no_jump) || forced_jump,
                    grounded,
                    dropped,
                    slope,
                    movement: graph.movement_index(wanted).or_else(|| graph.movement_index(sid("run"))).unwrap_or(0),
                    weapon: graph.weapon_index(sid(weapon_set)).or_else(|| graph.weapon_index(sid("no-weapon"))).unwrap_or(1),
                    grab: arc_grip.is_some() || candidate.is_some(),
                    lateral,
                    climb,
                    drop: release,
                    leap: leap_to.is_some() && step == 0 && (!no_jump || (on_bar && !pad.hit(pb::CROSS)) || forced_jump),
                    pipe_request,
                    ledge_jump_offset: p.grip.zip(leap_to).and_then(|(from, to)| {
                        let start = edge_frame(&session.stage.ground.edge(from.body, from.edge)?, from.s);
                        let end = edge_frame(&session.stage.ground.edge(to.body, to.edge)?, to.s);
                        Some(start.inverse().transform_point3(end.w_axis.truncate()))
                    }),
                    step,
                    corner,
                    seconds,
                    cover: take_cover,
                    uncover: leave_cover,
                    swim,
                    movement_fast: running,
                    hard_land,
                    aim,
                    throw,
                    melee,
                    hurt,
                    death,
                    rope_grab,
                    rope_swing,
                    wall_rope_grab,
                    wall_rope_climb,
                    wall_rope_top,
                    wall_rope_bottom,
                    wall_rope_swing,
                    wall_rope_turn,
                    wall_rope_target: wall_jump.is_some(),
                    wall_rope_linear_speed: p.wall_rope.map_or(0., |w| w.below * w.rate),
                    wall_rope_left: p.wall_rope.map_or_else(|| p.wall_flight.is_some_and(|w| w.left), |w| w.left),
                    rope_transfer,
                    bar,
                    ground_speed: session.stage.player_speed.unwrap_or(0.),
                    wall_ahead,
                };
                if let Some(a)=ground_ledge_start.as_mut() {
                    if let Some(offset)=crate::player::Controller::ground_ledge_catch_root(graph,table,&session.stage.player_clips,&frame)? {
                        a.catch_offset=offset;
                    } else { ground_ledge_start=None;frame.ground_ledge=None; }
                }
                if let Some((id, distance, local_facing)) = pipe_entry {
                    if let Some(reference) = crate::player::Controller::pipe_reference(graph, table, &session.stage.player_clips, &frame)? {
                        new_hold = Some(PipeHold { id, distance, local_facing, reference, from: glam::Vec3::from_array(p.position) });
                    } else {
                        frame.pipe_request = None;
                    }
                }
                graph.foot_pose.clone_from(&session.stage.foot_pose);
                match anim.step(graph, table, &session.stage.player_clips, &frame) {
                    Ok(step) => {
                        step_mode = step.mode;
                        step_root = step.root.clone();
                        if let Some(state) = &step.state {
                            session.stage.log(format!("player state {state} at {:?} yaw {:.2}: {}", p.position.map(|v| (v * 100.).round() / 100.), anim.yaw, step.layers.iter().map(|l| format!("{}×{:.2}", l.clip, l.weight)).collect::<Vec<_>>().join(" ")));
                        }
                        if let Some(lift) = step.lift {
                            p.fall = -lift;
                        }
                        if let Some(root) = &step.root {
                            let clip = session.stage.player_clips.get(&sid(&root.clip));
                            let layer = step.layers.iter().rev().find(|l| l.clip == root.clip);
                            if let (Some(clip), Some(layer)) = (clip, layer) {
                                let profile = session.motion_mesh.and_then(|k| session.motion_profiles.get(&k));
                                let pos = glam::Vec3::from_array(p.position);
                                session.motion_clock.advance(&session.motion_tracks, anim.anim.machine.state,
                                    &root.clip, layer.time, clip.duration, seconds, depth > 0., |cue| {
                                    let anchor = p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| {
                                        let at = edge_frame(&e, g.s).w_axis.truncate();
                                        (at, e.n1.normalize_or_zero())
                                    }));
                                    let hit = cue.needs_contact().then(|| {
                                        if let Some((at, normal)) = anchor {
                                            let below = at - glam::Vec3::Y * 0.05;
                                            if let Some(hit) = session.stage.ground.character_ray((below + normal * 0.3).to_array(), (below - normal * 0.3).to_array()) {
                                                return Some(hit);
                                            }
                                        }
                                        session.stage.ground.character_ray((pos + glam::Vec3::Y * 0.4).to_array(), (pos - glam::Vec3::Y * 0.5).to_array())
                                    }).flatten();
                                    let Some(sound) = cue.sound(profile, hit.map(|h| h.pat)) else { return };
                                    let at = if cue.hand() && let Some((edge, _)) = anchor {
                                        crate::ss::sound_natives::SoundAt::Point(edge.to_array())
                                    } else if cue.joint != 0 {
                                        crate::ss::sound_natives::SoundAt::Joint { object: sid("player"), joint: cue.joint }
                                    } else { crate::ss::sound_natives::SoundAt::Point(p.position) };
                                    let handle = World::play_sound(&mut session.stage, sound, at, cue.gain, cue.pitch);
                                    if handle != 0 {
                                        session.motion_cue_count += 1;
                                        session.last_motion_cue = Some((root.clip.clone(), layer.time, sound));
                                    }
                                });
                            }
                        }
                        ground_speed = Some(step.speed);
                        p.yaw = anim.yaw;
                        let source = session.rig_libraries.get(&format!("{:?}", RigRef::Player));
                        let layers: Vec<_> = step.layers.iter().map(|l| json!({"clip": l.clip, "source": source, "time": l.time, "speed": 0.0, "weight": l.weight, "target_weight": l.weight, "looping": true, "additive": l.additive, "blend_layer":u32::from(l.partial)})).collect();
                        world.push(json!({"op": "set_animation", "id": id, "animation": {"layers": layers}}));
                        if let Some(pose) = &mut session.stage.foot_pose { pose.layers = step.layers.into(); }
                    }
                    Err(e) => session.stage.log(format!("player animation: {e:#}")),
                }
            }
            if let Some(a)=ground_ledge_start && p.anim.as_ref().is_some_and(|ctl|ctl.anim.machine.state==sid(a.state)) {
                p.ground_ledge=Some(a);
                if let Some(o)=a.grip.body.and_then(|body| session.stage.entities.iter().find(|(_,ids)|ids.contains(&body)).map(|(&id,_)|id))
                    && let Some(game)=session.game.as_mut() && game.rt.post_obstacle_targeted(o)? {
                    session.stage.log(format!("targeted climb event 68ca61f4 to {o:08x} from {}",a.state));
                }
            } else if let Some(a)=ongoing_ledge && step_mode==crate::player::Mode::Hang && a.elapsed+0.00001>=a.total {
                p.grip=Some(a.grip);p.ground_ledge=None;
            } else if p.ground_ledge.is_some() && p.anim.as_ref().zip(session.anim_table.as_ref()).is_none_or(|(a,t)|!crate::player::ground_ledge_state(&a.name(t))) {
                p.ground_ledge=None;
            }
            if mode == crate::player::Mode::Hang && step_mode == crate::player::Mode::Climb
                && p.anim.as_ref().is_some_and(|a|a.anim.machine.state==sid("ledge-climb-up"))
                && let Some(body)=p.grip.and_then(|g|g.body)
                && let Some(owner)=session.stage.entities.iter().find(|(_,ids)|ids.contains(&body)).map(|(&id,_)|id)
                && let Some(game)=session.game.as_mut() && game.rt.post_pullup_started(owner)? {
                session.stage.log(format!("pull-up event 928ac7fc to {owner:08x}"));
            }
            let swing_phase = p.anim.as_ref().and_then(|a| {
                let st=a.anim.machine.state;
                [(sid("ledge-overhead-swing-jump-long"), "swing-bars-jump"),
                (sid("ledge-overhead-swing-jump^fall"), "swing-bars-jump^fall")].into_iter()
                .find(|(id,_)|*id==st).map(|(_,name)|(name,a.anim.machine.time))
            });
            if mode==crate::player::Mode::Hang && swing_phase.is_some() && let Some(g)=p.grip &&
                let Some(e)=session.stage.ground.edge(g.body,g.edge) {
                p.swing_flight=Some((edge_frame(&e,g.s),g)); p.air_top=Some(p.position[1]);
                if let Some(name)=g.body.and_then(|body|session.stage.entities.iter()
                    .find(|(_,entities)|entities.contains(&body)).map(|(&owner,_)|owner)) &&
                    let Some(game)=session.game.as_mut() && game.rt.post_hold_release(name) {
                    session.stage.log(format!("overhead release event 380e50b8 to {name:08x}"));
                }
            }
            // These clips share the same world anchor but have different clip-space
            // origins. Removing align(t) here freezes the hips below the bar;
            // integrating another gravity/jump impulse on top doubles the motion.
            let swing_pose=p.swing_flight.zip(swing_phase).and_then(|((anchor,_),(name,time))| {
                let c=session.stage.player_clips.get(&sid(name))?;
                let at=|t|crate::player::bar_relative_root(c,t).map(|p|anchor.transform_point3(p));
                Some((at(time)?,(at(time)?-at((time-seconds).max(0.))?)/seconds.max(1e-6)))
            });
            if swing_phase.is_none() { p.swing_flight=None; }
            if mode != crate::player::Mode::RopeTransfer && step_mode == crate::player::Mode::RopeTransfer {
                p.transfer_from = Some(glam::Vec3::from_array(p.position));
                if let Some(grip) = to_edge {
                    p.grip = Some(grip);
                }
            }
            if matches!(step_mode, crate::player::Mode::WallRope | crate::player::Mode::RopeTransfer) {
                if let Some((_, _, hold, _)) = wall_found {
                    p.wall_rope = Some(hold);
                }
            }
            if mode == crate::player::Mode::RopeTransfer && step_mode != mode {
                p.transfer_from = None;
                if step_mode == crate::player::Mode::Hang {
                    p.wall_rope = None;
                } else {
                    p.grip = None;
                }
            }
            // A jump between edges eases the root from where it started
            // to the target edge's hang (over `LEAP_SECONDS`).
            if step_mode == crate::player::Mode::Pipe {
                if let Some(enter) = new_hold { p.pipe = Some(enter); }
                if let Some(hold) = p.pipe.as_mut() {
                    let path = &session.stage.splines[&hold.id];
                    let frame = session.stage.spline_frame(path);
                    let forward = frame.transform_vector3(hold.local_facing);
                    p.yaw = forward.x.atan2(forward.z);
                    let turn = glam::Quat::from_rotation_y(p.yaw);
                    let state = p.anim.as_ref().map(|a| a.anim.machine.state);
                    if state == Some(sid("stiff-vine-climb")) && let Some(root) = &step_root {
                        hold.distance += (root.align.0.y - root.before.0.y).max(0.);
                    } else if state == Some(sid("stiff-vine-slide")) {
                        p.fall = (p.fall + 9.8 * seconds).min(6.);
                        hold.distance -= p.fall * seconds;
                    }
                    hold.distance = hold.distance.clamp(0., path.length());
                    let anchor = frame.transform_point3(path.at(hold.distance).0);
                    let to = anchor - turn * hold.reference;
                    let entry_pose = step_root.as_ref().and_then(|root| {
                        let name = root.clip.strip_suffix(crate::anim::MIRROR_SUFFIX).unwrap_or(&root.clip);
                        if !name.starts_with("ledge-grab^wall-pipe") { return None; }
                        let m = if name.len() != root.clip.len() { crate::anim::MIRROR_SUFFIX } else { "" };
                        let first = session.stage.player_clips.get(&sid(&format!("ledge-grab^wall-pipe{m}")))?.align.first()?.0;
                        let last = session.stage.player_clips.get(&sid(&format!("ledge-grab^wall-pipe-idle{m}")))?.align.last()?.0;
                        Some(fit_rail_motion(first, last, root, p.yaw, hold.from, to).0)
                    });
                    p.position = entry_pose.unwrap_or(to).to_array();
                    if state != Some(sid("stiff-vine-slide")) { p.fall = 0.; }
                    p.platform = None;
                    p.air_top = None;
                    if let Some(anim) = &mut p.anim { anim.yaw = p.yaw; }
                }
            } else if p.pipe.take().is_some() && release {
                p.regrab = 0.4;
                p.air_top = Some(p.position[1]);
            }
            if step_mode == crate::player::Mode::Leap {
                if p.leap.is_none() {
                    p.leap = leap_to.map(|target| EdgeLeap { from: glam::Vec3::from_array(p.position), target, elapsed: 0., departure_yaw: p.yaw, corner: corner.is_some() });
                }
                if let Some(leap) = p.leap.as_mut() {
                    leap.elapsed += seconds;
                    if let Some(edge) = session.stage.ground.edge(leap.target.body, leap.target.edge) {
                        let target = edge_frame(&edge, leap.target.s).transform_point3(-HANG_REACH);
                        let pose = step_root.as_ref().and_then(|root| {
                            if leap.corner {
                                corner_pose(&session.stage.player_clips, root, leap.departure_yaw, leap.from, target)
                            } else {
                                ledge_jump_pose(&session.stage.player_clips, root, leap.departure_yaw, leap.from, target)
                            }
                        });
                        if let Some((position, yaw)) = pose {
                            p.position = position.to_array();
                            p.yaw = yaw;
                            if let Some(anim) = p.anim.as_mut() { anim.yaw = yaw; }
                        } else {
                            let x = (leap.elapsed / LEAP_SECONDS).clamp(0., 1.);
                            p.position = leap.from.lerp(target, x * x * (3. - 2. * x)).to_array();
                        }
                    }
                }
            } else if let Some(leap) = p.leap.take() {
                p.grip = Some(leap.target);
            }
            if step_mode == crate::player::Mode::Ground && p.grip.is_some() && mode == crate::player::Mode::Hang {
                p.regrab = 0.4;
            }
            if let Some(grip) = arc_grip.filter(|_| step_mode == crate::player::Mode::Hang) {
                p.grip = Some(grip);
                if let Some(flight) = &mut p.wall_flight { flight.arc = None; }
            }
            // On an edge the root follows the grip, not the ground.
            if matches!(step_mode, crate::player::Mode::Hang | crate::player::Mode::Climb) {
                if p.grip.is_none() {
                    // A grab (or a hang without a grip): the nearest edge
                    // in reach.
                    let found = candidate.or_else(|| session.stage.ground.edges_near(reach, 0.6).into_iter().min_by(|a, b| crate::ground::segment_distance(reach, a.1.p0, a.1.p1).total_cmp(&crate::ground::segment_distance(reach, b.1.p0, b.1.p1))));
                    p.grip = found.map(|(edge, e, body)| Grip { body, edge, s: (reach - e.p0).dot((e.p1 - e.p0).normalize_or_zero()).clamp(0., (e.p1 - e.p0).length()) });
                }
                Self::follow_grip(p, &session.stage.ground, step_mode, step_root.as_ref());
                // Activate the original owner subscription only on acquisition,
                // not every frame or on linked seams of the same moving body.
                if step_mode==crate::player::Mode::Hang && let Some(body)=p.grip.and_then(|g|g.body)
                    && previous_hold_owner!=Some(body)
                    && let Some(owner)=session.stage.entities.iter().find(|(_,ids)|ids.contains(&body)).map(|(&id,_)|id)
                    && let Some(game)=session.game.as_mut() && game.rt.post_hold_acquired(owner)? {
                    session.stage.log(format!("acquired hold event a3375591 to {owner:08x}"));
                }

            } else if step_mode != crate::player::Mode::RopeTransfer && p.grip.take().is_some() {
                p.air_top = (step_mode == crate::player::Mode::Ground && mode == crate::player::Mode::Hang).then_some(p.position[1]);
            }
            let on_edge = step_mode != crate::player::Mode::Ground && (p.grip.is_some() || p.leap.is_some() || p.pipe.is_some());
            let speed = match ground_speed {
                _ if on_edge || step_mode == crate::player::Mode::Cover => 0.,
                _ if step_mode == crate::player::Mode::Swim => {
                    if len > 0. { 2.8 } else { 0. }
                }
                Some(v) => v,
                None if len > 0. => {
                    p.yaw = mv[0].atan2(mv[1]);
                    6.
                }
                None => 0.,
            };
            let catching = step_mode == crate::player::Mode::Hang && p.anim.as_ref().is_some_and(|a| a.anim.machine.state == sid("wall-rope-jump-ledge-end"));
            if !catching && (step_mode != crate::player::Mode::Ground || swim || (grounded && p.fall >= 0.)) {
                p.wall_flight = None;
            }
            let carried = p.wall_flight.filter(|_| step_mode == crate::player::Mode::Ground);
            let in_flight = step_mode == crate::player::Mode::Ground && !swim && (p.air_top.is_some() || p.fall != 0. || carried.is_some());
            // The authored aim locomotion keeps the torso on the reticle even
            // while playing aim-run-backward. A clip's scalar root speed is
            // not a direction: translating along the torso made both sticks
            // move forward and let idle aim drift after a blend.
            let aim_locomotion = aim.is_some() && p.anim.as_ref().is_some_and(|a| {
                let st = a.anim.machine.state;
                st == sid("aim-idle") || st == sid("aim-run-forward") || st == sid("aim-run-backward")
            });
            let travel = (ground_travel_velocity(p.yaw, heading, speed, aim_locomotion)
                + carried.map_or(glam::Vec3::ZERO, |w| w.velocity)) * seconds;
            let mut trace_head=1.;
            let before_walk=p.position;
            if swing_pose.is_none() && in_arc.is_none() && travel.length_squared() > 0. {
                let mut travel = session.stage.limit_walk_step(p.position, travel);
                if step_mode==crate::player::Mode::Ground && !swim {
                    let slid=session.stage.ground.horizontal_head_step(p.position.into(),travel)?;
                    trace_head=slid.length()/travel.length().max(1e-9);
                    travel=slid;
                }
                session.stage.ground.move_character(&mut p.position, travel, grounded, in_flight);
            }
            static GROUND_PROBE_START: std::sync::OnceLock<Option<u64>>=std::sync::OnceLock::new();
            if let Some(first)=*GROUND_PROBE_START.get_or_init(||std::env::var("ND_TRACE_GROUND_FROM").ok()?.parse().ok()) {
                let tick=host.now_ms()/16;
                if tick>=first && tick%12==0 {
                    let source:Vec<_>=session.stage.foot_pose.iter().flat_map(|a|a.layers.iter()).map(|l|(&l.clip,l.weight)).collect();
                    eprintln!("ground-step {tick} pad={:?} motion={:?} heading={:.3} speed={speed:.3} delta={travel:.4?} head={trace_head:.3} actual={:.4?} position={:.2?} controlled={} base={:?}",pad.left,movement,p.yaw,glam::Vec3::from(p.position)-glam::Vec3::from(before_walk),p.position,p.controls,source);
                }
            }
            let support = if swing_pose.is_some() || on_edge || in_arc.is_some() { None } else { session.stage.ground.contact_at(p.position[0], p.position[2], p.position[1] + 0.6) };
            // Swimming holds the body 1.3 m under the surface, no fall.
            if let (true, Some(h)) = (swim, surface) {
                p.position[1] = h - 1.3;
                p.fall = 0.;
                p.air_top = None;
            }
            p.platform = None;
            match support.map(|(h, _)| h).filter(|_| !swim) {
                Some(h) if p.fall >= 0. && h >= p.position[1] - p.fall * seconds - 0.05 => {
                    // Landing after a drop beyond the maximum fall height
                    // (`set-player-max-fall-height`, default 8 m) kills.
                    if p.air_top.is_some_and(|top| top - h > max_fall) {
                        session.fell = true;
                    }
                    p.position[1] = h;
                    p.fall = 0.;
                    p.air_top = None;
                    p.platform = support.and_then(|(_, body)| body).and_then(|b| session.stage.ground.support_transform(b).map(|m| (b, m)));
                }
                // Climbing and hanging are not implemented: standing still
                // above a drop of more than 8 m (the hanging car at the
                // start of `train-wreck-climb`) holds the player in place.
                Some(h) if p.fall == 0. && p.air_top.is_none() && p.position[1] - h > 8. => {}
                // A leap may spend its entire ascent over empty collision
                // space. Integrate it until the next support or grip.
                floor if swing_pose.is_none() && (floor.is_some() || (in_flight && in_arc.is_none())) => {
                    let top = p.air_top.get_or_insert(p.position[1]);
                    *top = top.max(p.position[1]);
                    p.fall = (p.fall + 9.8 * seconds).min(30.);
                    let rise=-p.fall*seconds;
                    if rise>0. {
                        let fraction=session.stage.ground.head_travel(p.position.into(),glam::Vec3::Y*rise)?;
                        p.position[1]+=rise*fraction;
                        if fraction<1.{p.fall=0.;}
                    }else{p.position[1]+=rise;}
                }
                _ => {}
            }
            session.stage.finish_walk_step(p.position);
            // On a free rope: a pendulum about the anchor pushed by the
            // forward/back stick; leaving the rope states lets go.
            if step_mode == crate::player::Mode::Rope {
                if let Some(r) = p.rope.as_mut() {
                    let facing = glam::Quat::from_rotation_y(r.yaw) * glam::Vec3::Z;
                    let push = if mv[0] != 0. || mv[1] != 0. { glam::Vec3::new(mv[0], 0., mv[1]).normalize_or_zero().dot(facing) } else { 0. };
                    let dt = seconds.clamp(0., 0.1);
                    r.rate += (-(9.8 / r.reach) * r.angle.sin() + push * ROPE_PUSH) * dt;
                    r.rate *= 1. - ROPE_DAMPING * dt;
                    r.angle = (r.angle + r.rate * dt).clamp(-1.2, 1.2);
                    let hands = r.anchor + facing * r.angle.sin() * r.reach - glam::Vec3::Y * r.angle.cos() * r.reach;
                    p.position = (hands - glam::Vec3::Y * ROPE_HANDS).to_array();
                    p.yaw = r.yaw;
                    p.fall = 0.;
                    p.air_top = None;
                }
            } else if step_mode == crate::player::Mode::WallRope {
                // On a wall rope: hands at the climbed height, the body
                // just off the rope, facing it.
                if let Some(w) = p.wall_rope.as_mut() {
                    let dt = seconds.clamp(0., 0.1);
                    let climb = f32::from(wall_rope_climb);
                    w.below = (w.below - climb * WALL_ROPE_CLIMB * dt).clamp(0.2, w.length);
                    w.advance(if p.controls { side_input } else { 0. }, dt);
                    p.position = w.root().to_array();
                    p.yaw = w.yaw;
                    p.fall = 0.;
                    p.air_top = None;
                }
            } else if step_mode == crate::player::Mode::RopeTransfer {
                if let (Some(root), Some(from), Some(hold)) = (&step_root, p.transfer_from, p.wall_rope) {
                    let target = if root.clip.starts_with("ledge-grab^wall-rope") {
                        Some(hold.root())
                    } else {
                        p.grip.and_then(|g| session.stage.ground.edge(g.body, g.edge).map(|e| edge_frame(&e, g.s).transform_point3(-HANG_REACH)))
                    };
                    if let Some(target) = target {
                        if let Some(position) = transfer_root(&session.stage.player_clips, root, from, target, hold.yaw) {
                            p.position = position.to_array();
                        }
                    }
                }
            } else if let Some(w) = p.wall_rope.take() {
                let jumped = p.anim.as_ref().is_some_and(|a| [sid("wall-rope-jump"), sid("wall-rope-jump-miss")].contains(&a.anim.machine.state));
                if jumped || release {
                    let velocity = w.velocity();
                    p.wall_flight = Some(WallFlight { velocity: glam::Vec3::new(velocity.x, 0., velocity.z), wall_yaw: w.yaw, left: w.left, arc: wall_jump });
                    p.fall -= velocity.y;
                    p.air_top = Some(p.position[1]);
                }
                if !jumped && !release && w.below <= 0.35 && wall_rope_climb > 0 {
                    let facing = glam::Vec3::new(w.yaw.sin(), 0., w.yaw.cos());
                    let onto = w.top + facing * 0.6;
                    let h = session.stage.ground.height(onto.x, onto.z, onto.y + 1.).unwrap_or(w.top.y);
                    p.position = [onto.x, h, onto.z];
                    p.fall = 0.;
                    p.air_top = None;
                }
                // A rope jump may catch an edge immediately. Rope acquisition
                // is gated separately until the character has moved clear.
                p.regrab = if jumped { 0. } else { 0.6 };
            } else if let Some(r) = p.rope.take() {
                // Released: the swing's tangential speed carries upward.
                p.fall = -(r.rate * r.reach * r.angle.cos()).abs().min(6.);
                p.air_top = Some(p.position[1]);
                p.regrab = 0.6;
            }
            if let Some((at,velocity))=swing_pose {
                p.position=at.to_array(); p.fall=-velocity.y;
                p.air_top=Some(p.air_top.unwrap_or(at.y).max(at.y));
            }
            if let Some(flight) = p.wall_flight.as_mut() {
                if let Some(arc) = flight.arc.as_mut() {
                    if step_mode != crate::player::Mode::Ground || session.stage.ground.edge(arc.grip.body, arc.grip.edge).is_none() {
                        flight.arc = None;
                    } else {
                        arc.elapsed = (arc.elapsed + seconds).min(arc.seconds);
                        p.position = arc.position().to_array();
                        p.fall = 10. * arc.elapsed - ((arc.aim.y - arc.start.y) / arc.seconds + 5. * arc.seconds);
                        p.air_top = Some(p.air_top.unwrap_or(p.position[1]).max(p.position[1]));
                    }
                }
            }
            if let Some(a)=p.ground_ledge.as_mut() && let Some(edge)=session.stage.ground.edge(a.grip.body,a.grip.edge) {
                let before=glam::Vec3::from_array(p.position);
                a.elapsed=(a.elapsed+seconds).min(a.total);
                if let Some(at)=a.root(&edge,&session.stage.player_clips) {
                    p.position=at.to_array();p.fall=(before.y-at.y)/seconds.max(1e-5);
                    p.air_top=Some(p.air_top.unwrap_or(at.y).max(at.y));p.platform=None;p.yaw=a.yaw;
                }
            }
            // Script-animation presentation runs after the SS tick, because
            // the script can start new clips that frame. But active locator
            // performances (e.g. shift-01-drake) already own the actor BEFORE
            // the camera and region tests. The hanging controller can recalc
            // its old grip metres away from the visible actor here.
            if let Some(m)=session.stage.animations.get(&sid("player")).and_then(|a|a.directed_player_root(session.stage.now)) {
                let (_,r,t)=m.to_scale_rotation_translation();
                p.position=t.to_array(); p.yaw=yaw_of(r.to_array());
                p.fall=0.; p.air_top=None;
                if let Some(controller)=p.anim.as_mut(){controller.yaw=p.yaw;}
            }
            // Retail SP/MP falling updates (0x5bf260/0x6280c8) track
            // state time independently of the looped motion, landing and
            // the script-overridable 8 m damage threshold. The SP deadline
            // is 5 s (TOC 0xdb903c). A bottomless drop has no ground hit.
            // Do not time a scripted performance, a ledge transfer, a rope,
            // swimming, a supported actor or a movie as an uncontrolled fall.
            let falling_state=step_mode==crate::player::Mode::Ground && !swim
                && in_arc.is_none() && p.air_top.is_some() && p.fall>0.
                && p.anim.as_ref().is_some_and(|a|a.anim.machine.state==sid("fall"))
                && session.movie.is_none() && session.death.is_none()
                && !session.stage.animations.get(&sid("player")).is_some_and(|a|!a.failed && a.options.locator.is_some()
                    && a.duration.is_none_or(|d|a.sample_time(a.elapsed(session.stage.now),d).is_some()));
            if timed_out_freefall(&mut p.fall_state_seconds,falling_state,seconds) {
                session.fell=true;
            }
            let mut model_yaw = p.yaw;
            if let (Some(hold), Some(root)) = (p.wall_rope, &step_root) {
                if root.clip.starts_with("wall-vine-run-") || root.clip.starts_with("wall-vine-walk-") {
                    // The run clip advances on clip +Z; the turn's align track
                    // rotates it through 180 degrees before the reverse run.
                    let direction = if hold.left { -1. } else { 1. };
                    let side = if root.clip.contains("turn-180") { -direction } else { direction };
                    let rotation = glam::Quat::from_rotation_y(hold.yaw - side * std::f32::consts::FRAC_PI_2) * root.align.1;
                    let direction = rotation * glam::Vec3::Z;
                    model_yaw = direction.x.atan2(direction.z);
                }
            }
            if let Some(id) = p.entity {
                world.push(json!({"op": "set_transform", "id": id, "transform": {"translation": p.position, "rotation_degrees": [0.0, model_yaw.to_degrees(), 0.0], "scale": [1.0, 1.0, 1.0]}}));
            }
            // The camera drifts behind a player moving away from it unless
            // the view keys turn it.
            if heading.is_some() && pad.right[0] == 0. {
                let behind = std::f32::consts::PI - p.yaw;
                let d = (behind - p.view_yaw + std::f32::consts::PI).rem_euclid(2. * std::f32::consts::PI) - std::f32::consts::PI;
                if d.abs() < 2. {
                    p.view_yaw += d * (1.5 * seconds).min(1.);
                }
            }
            // A camera the scripts enabled (`cam-…` spawners) replaces the
            // follow camera.
            // Cameras parented to a moved object follow its pose.
            let scripted = session.stage.camera.filter(|_| session.stage.named_follow.is_none()).and_then(|c| {
                let mut cam = session.stage.spawners.get(&c)?.clone();
                if let Some(m) = session.stage.poses.get(&c) {
                    let (_, r, t) = m.to_scale_rotation_translation();
                    (cam.position, cam.rotation) = (t.to_array(), r.to_array());
                }
                Some(cam)
            });
            let mut camera = match scripted.as_ref() {
                Some(cam) => Self::spawner_camera(cam),
                None => {
                    let settings=session.stage.follow_settings(session.camera_settings);
                    let cover=session.stage.cover_camera_offset(step_mode == crate::player::Mode::Cover && p.aiming.is_none(),&settings);
                    Self::follow_at(p,&session.stage.ground,&settings,seconds,cover)
                },
            };
            if let Some(l)=session.stage.camera_semi.and_then(|s|s.sample(p.position.into(),&session.camera_settings)) {
                let vfov=crate::camera_settings::vertical_fov(l.hfov,SCREEN[0] as f32/SCREEN[1] as f32);
                camera=json!({"op":"set_camera","camera":{"eye":l.pos.to_array(),"target":(l.pos+l.rot*glam::Vec3::Z).to_array(),"up":(l.rot*glam::Vec3::Y).to_array(),"fov_y_degrees":vfov,"near":0.1,"far":20000.}});
            }
            if let Some(mut rail)=session.stage.camera_rail.take(){
                if let Some(spline)=session.stage.splines.get(&rail.path) {
                    let frame=session.stage.spline_frame(spline);
                    let point=frame.inverse().transform_point3(glam::Vec3::from_array(p.position));
                    if let Some(l)=rail.sample(spline,point,seconds,|k|{
                        let (pos,rot)=World::locator(&session.stage,k.id)?;
                        Some(crate::camera_rail::Lens{pos:pos.into(),rot:glam::Quat::from_array(rot).normalize(),hfov:k.hfov})
                    }){
                        let l=rail.framed(l,glam::Vec3::from_array(p.position),seconds,session.camera_settings.lock_rail_rotation);
                        let vfov=2.*((l.hfov.to_radians()*0.5).tan()*SCREEN[1] as f32/SCREEN[0] as f32).atan().to_degrees();
                        camera=json!({"op":"set_camera","camera":{"eye":l.pos.to_array(),"target":(l.pos+l.rot*glam::Vec3::Z).to_array(),"up":(l.rot*glam::Vec3::Y).to_array(),"fov_y_degrees":vfov,"near":0.1,"far":20000.}});
                    }
                }
                session.stage.camera_rail=Some(rail);
            }
            // Region-owned cinematic processes select the shot embedded in
            // the player's full-body clip; named actors can own their own shot.
            if let Some(owner) = session.stage.directed_camera {
                let animations = &session.stage.animations;
                // The director's waited prop can carry the same authored
                // shot past the end of the hero's performance (6.17 vs
                // 6.70 s in the first train slip). Never fall back to an
                // unrelated actor or to an arbitrary animation in the world.
                let shot = |a: &ScriptAnimation| a.directed_shot(session.stage.now);
                if let Some(shot) = animations.get(&session.stage.party_actor(owner)).and_then(shot)
                    .or_else(|| animations.get(&sid("player")).and_then(shot))
                    .or_else(|| animations.iter().filter(|(_,a)|a.options.producer==Some(owner) && a.options.waited && a.options.locator.is_some())
                        .filter_map(|(&id,a)|Some((id,shot(a)?))).min_by_key(|(id,_)|*id).map(|(_,s)|s)) {
                    camera = shot;
                }
            }
            session.stage.apply_camera_transition(&mut camera["camera"]);
            Self::animate_camera(session, &mut camera);
            session.stage.apply_script_camera(&mut camera["camera"]);
            Self::shake_camera(session, &mut camera);
            // `ND_FACE_CAMERA=<radians>`: 1 m from the head at that angle
            // off the facing, looking at it (diagnostic close-ups).
            if let Some((position, yaw)) = session.player.as_ref().map(|p| (p.position, p.yaw)).filter(|_| std::env::var_os("ND_FACE_CAMERA").is_some()) {
                let height = std::env::var("ND_FACE_HEIGHT").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.62);
                let head = glam::Vec3::from_array(position) + glam::Vec3::Y * height;
                let turn = std::env::var("ND_FACE_CAMERA").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.6);
                let ahead = glam::Quat::from_rotation_y(yaw + turn) * glam::Vec3::Z;
                let eye = head + ahead * 1.0;
                camera = json!({"op": "set_camera", "camera": {"eye": eye.to_array(), "target": head.to_array(), "up": [0.0, 1.0, 0.0], "fov_y_degrees": 40.0, "near": 0.05, "far": 20000.0}});
            }
            let eye = camera["camera"]["eye"].as_array().map(|a| [0, 1, 2].map(|k| a.get(k).and_then(|v| v.as_f64()).unwrap_or(0.) as f32));
            // Crossing into another render-settings region changes the
            // environment.
            let before = Self::render_settings_name(session);
            session.stage.camera_eye = eye;
            let vector = |k: &str| camera["camera"][k].as_array().map(|a| [0, 1, 2].map(|i| a.get(i).and_then(|v| v.as_f64()).unwrap_or(0.) as f32));
            session.stage.camera_view = match (eye, vector("target"), vector("up"), camera["camera"]["fov_y_degrees"].as_f64()) {
                (Some(e), Some(t), Some(u), Some(fov)) => Some((e, [t[0] - e[0], t[1] - e[1], t[2] - e[2]], u, fov as f32)),
                _ => None,
            };
            Self::serve_particle_requests(session, &mut world);
            Self::update_effects(session, &mut world);
            // Lighting transitions can replace the environment even when the
            // same persistent ground prints are still resident.

            if Self::render_settings_name(session) != before {
                if let Some(env) = Self::level_environment(session) {
                    world.push(env);
                }
            }
            let reset_prints=world.iter().any(|op|op.get("op").and_then(|v|v.as_str())==Some("set_environment"));
            Self::update_snow_surface(session,&mut world,reset_prints)?;
            if let Err(err)=self.update_precipitation(host,session,&camera["camera"],&mut world){
                let msg=format!("{err:#}");if session.rain_draw.problem.as_ref()!=Some(&msg){eprintln!("precipitation unavailable: {msg}");session.stage.log(format!("precipitation unavailable: {msg}"));session.rain_draw.problem=Some(msg);}
                for id in session.rain_draw.entities.drain(..){world.push(json!({"op":"despawn","id":id}));}
            }
            if let Some(g)=&session.game{
                let plane=g.rt.inner.game.water_reflection.resolve(&session.stage.water,|_|glam::Vec3::ZERO).map(|r|r.plane.to_array());
                if (reset_prints && plane.is_some()) || plane!=session.last_reflection_plane {
                    // Diagnostic control: keep the live camera trigger, VM and plane
                    // telemetry intact; freeze only the renderer on the first unit.
                    let draw_plane=match g.rt.inner.game.water_reflection {
                        crate::water::ReflectionChoice::Between(a,_,_) if std::env::var_os("ND_DIAG_PLANAR_FIRST_ENDPOINT").is_some() =>
                            crate::water::ReflectionChoice::Unit(a).resolve(&session.stage.water,|_|glam::Vec3::ZERO).map(|r|r.plane.to_array()),
                        _=>plane,
                    }.filter(|_|std::env::var_os("ND_DIAG_OMIT_PLANAR_CAPTURE").is_none());
                    session.stage.log(format!("water reflection {:?} -> {:?}",g.rt.inner.game.water_reflection,plane));
                    world.push(json!({"op":"set_planar_reflection","plane":draw_plane}));
                    session.last_reflection_plane=plane;
                }
                let field=g.rt.inner.game.wet_masks.player_draw_mask(g.rt.inner.frame as usize);
                if (reset_prints || session.last_body_mask.as_slice()!=field) && (!field.is_empty() || !session.last_body_mask.is_empty()){
                    let data=if field.iter().any(|v|*v!=0) && std::env::var_os("ND_DIAG_OMIT_BODY_WET_DRAW").is_none(){
                        Some(field.chunks_exact(4).map(|c|u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>())
                    }else{None};
                    world.push(json!({"op":"set_drawable_uv_mask","field":data}));
                    session.last_body_mask.clear();session.last_body_mask.extend_from_slice(field);
                }
            }

            // Re-use an earlier capture's world-space camera for a single
            // rendered frame. Keep input, culling policy and game state live.
            static REPLAY_CAMERA: std::sync::OnceLock<Option<(u64, crysirror_scene::Camera)>> = std::sync::OnceLock::new();
            if let Some((time, view)) = REPLAY_CAMERA.get_or_init(|| serde_json::from_str(&std::env::var("ND_CAPTURE_CAMERA").ok()?).ok())
                && *time == host.now_ms()
            {
                camera = json!({"op": "set_camera", "camera": view});
            }
            let active_water_settings=if session.river_draw.has_cascade(){Self::render_settings(session)}else{None};
            session.river_draw.update(session.stage.now as f32,active_water_settings,&camera["camera"],SCREEN,&mut session.next_model,&mut world)?;
            world.push(camera);
        }
        session.stage.player_state = session.player.as_ref().map(|p| {
            let mode = p.anim.as_ref().zip(session.anim_table.as_ref()).map_or(crate::player::Mode::Ground, |(a, t)| a.mode(t));
            let class = match mode {
                crate::player::Mode::Ground if p.air_top.is_some() => "Falling",
                crate::player::Mode::Ground => {
                    let performing = session.stage.animations.get(&sid("player")).is_some_and(|a|
                        !a.failed && !a.additive_reaction() && a.options.track == 0
                        && a.duration.is_none_or(|d|a.sample_time(a.elapsed(session.stage.now),d).is_some()));
                    if performing { "Normal" } else {
                        p.anim.as_ref().zip(session.anim_table.as_ref())
                            .and_then(|(a,t)|crate::player::ground_action_class(&a.name(t)))
                            .unwrap_or("Normal")
                    }
                },
                crate::player::Mode::Hang => "Edge",
                crate::player::Mode::Climb => "EdgeClimbUp",
                crate::player::Mode::Leap => "JumpAcross",
                crate::player::Mode::Cover => "Cover",
                crate::player::Mode::Swim => "Swimming",
                crate::player::Mode::Rope => "Rope",
                crate::player::Mode::WallRope => "WallRope",
                crate::player::Mode::Pipe => "StiffVine",
                crate::player::Mode::RopeTransfer => "RopeTransfer",
            };
            sid(class)
        });
        // Optional retail traversal trace. Each positive plane distance
        // identifies a face the player is outside, in world metres.
        static TRACED_REGION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        if let Some(name) = TRACED_REGION.get_or_init(|| std::env::var("ND_TRACE_REGION").ok())
            && host.now_ms() / 16 % 12 == 0
            && let Some(player) = &session.player
            && let Some((region, _)) = session.stage.regions.iter().find(|(r, _)| &r.name == name)
            && let Some((origin, rotation)) = session.stage.region_frame(region)
            && let Some(crate::trigger::Shape::Planes(planes)) = region.shapes.first()
        {
            let local = rotation.inverse() * (glam::Vec3::from_array(player.position) - origin);
            let outside = planes.iter().map(|(n, d)| {
                let normal = rotation * n.normalize_or_zero();
                ((n.dot(local) + d) / n.length().max(1e-6), normal)
            }).max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((distance, normal)) = outside {
                eprintln!("region {name} frame={} pos={:.2?} view={:.2} gap={distance:.3} normal={:.2?}", host.now_ms()/16, player.position, player.view_yaw, normal.to_array());
            }
        }
        if let Some(eye) = session.stage.camera_eye && !session.load_volumes.is_empty() {
            self.update_load_regions(session, eye)?;
        }
        let before = session.stage.player_locator.map(|(p, _)| glam::Vec3::from_array(p));
        session.stage.player_locator = session.player.as_ref().map(|p| (p.position, glam::Quat::from_rotation_y(p.yaw).to_array()));
        session.stage.player_support = session.player.as_ref().and_then(|p| p.platform.map(|(contact, _)| contact.entity).or(p.grip.and_then(|g| g.body)));
        session.stage.player_speed = session.player.as_ref().map(|p| {
            let d = before.map_or(glam::Vec3::ZERO, |b| glam::Vec3::from_array(p.position) - b);
            if seconds > 0. { glam::Vec2::new(d.x, d.z).length() / seconds as f32 } else { 0. }
        });
        session.stage.player_hit_age = session.player_health.since_damage;
        // The grabbable edge nearest the player (`player-get-closest-edge-
        // locator`), facing out of the wall.
        session.stage.player_edge = session.player.as_ref().and_then(|p| {
            let here = glam::Vec3::from_array(p.position) + glam::Vec3::Y;
            session.stage.ground.edges_near(here, 3.).into_iter()
                .filter(|(_, e, _)| e.flags == 0 || e.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) != 0)
                .map(|(_, e, _)| {
                    let (a, b) = (e.p0, e.p1);
                    let ab = b - a;
                    let t = if ab.length_squared() > 1e-6 { ((here - a).dot(ab) / ab.length_squared()).clamp(0., 1.) } else { 0. };
                    let at = a + ab * t;
                    let out = glam::Vec3::new(e.n1.x, 0., e.n1.z).normalize_or(glam::Vec3::Z);
                    (at.distance(here), at, glam::Quat::from_rotation_arc(glam::Vec3::Z, out))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, at, q)| (at.to_array(), q.to_array()))
        });
        if let Some((graph, table)) = session.npc_anim.as_mut() {
            for npc in &mut session.npcs {
                let Some(clips) = session.npc_clips.get(&npc.rig) else { continue };
                // The locomotion state for the agent's awareness and speed.
                if let Some(agent) = session.stage.agents.get(npc.name) {
                    let target = sid(&npc_state(agent));
                    if npc.animator.machine.state != target && table.get(target).is_some() {
                        let m = &mut npc.animator.machine;
                        m.previous = Some((m.state, m.time));
                        m.state = target;
                        m.time = 0.;
                        m.fade = 0.25;
                    }
                }
                let before = npc.animator.machine.state;
                let sets = &session.anim_sets;
                let chain = &npc.sets;
                match npc.animator.present(graph, table, clips, &|c| sets.resolve(chain, c), npc_inputs(), before, seconds) {
                    Ok((layers, _)) => {
                        let source = session.rig_libraries.get(&format!("{:?}", RigRef::Npc(npc.rig.clone())));
                        let layers: Vec<_> = layers.iter().map(|l| json!({"clip": l.clip, "source": source, "time": l.time, "speed": 0.0, "weight": l.weight, "target_weight": l.weight, "looping": true, "additive": l.additive, "blend_layer":u32::from(l.partial)})).collect();
                        world.push(json!({"op": "set_animation", "id": npc.entity, "animation": {"layers": layers}}));
                    }
                    Err(e) => session.stage.log(format!("npc animation: {e:#}")),
                }
            }
        }
        session.stage.frame_seconds = seconds as f32;
        session.stage.step_agents(seconds as f32);
        session.stage.step_vehicles(seconds as f32);
        session.stage.step_followers(seconds as f32);
        session.stage.step_grenades(seconds as f32);
        session.stage.step_hints();
        // Host one-shot effects end.
        let expired: Vec<u32> = session.stage.transient_effects.iter().filter(|(_, until)| *until <= session.stage.now).map(|(h, _)| *h).collect();
        session.stage.transient_effects.retain(|(h, _)| !expired.contains(h));
        for h in expired {
            World::kill_particles(&mut session.stage, h);
        }
        // Bodies go once their death clip ends (or after 6 s).
        let now = session.stage.now;
        let gone: Vec<u32> = session.stage.corpses.iter().filter(|(n, t)| now - t > 6. || (now - t > 0.2 && World::animation_phase(&session.stage, *n).is_none())).map(|(n, _)| *n).collect();
        session.stage.corpses.retain(|(n, _)| !gone.contains(n));
        for n in gone {
            World::set_visible(&mut session.stage, n, false);
        }
        self.step_combat(session, seconds as f32);
        // Events for native processes: hints.
        if let Some(game) = session.game.as_mut() {
            for (target, event, _) in std::mem::take(&mut game.rt.inner.native_events) {
                let line = format!("native event {event:#010x} to {target:#010x}");
                session.stage.native_event(target, event);
                if session.stage.log.len() < 300 {
                    session.stage.log(line);
                }
            }
        }
        // Hits reach the targets' scripts as `Attack` events.
        let attacks = std::mem::take(&mut session.stage.attacks);
        if let Some(game) = session.game.as_mut() {
            for (target, source, damage) in attacks {
                game.rt.post_attack(target, source, damage)?;
            }
            for name in std::mem::take(&mut session.stage.npc_death_events) {
                let listeners = game.rt.post_npc_death(name)?;
                session.stage.log(format!("npc-death {name:#010x}, {listeners} active script listeners"));
            }
        }
        // The object cache dispatches enter, inside and exit to both tag
        // lambdas and the region's own process (0x115500..0x115824).
        if session.player.is_some() && let Some(game) = session.game.as_mut() {
            let player = sid("player");
            // CameraManager constructs a separate event-emitting region cache
            // at +152 (0x35b534 → 0x1168f4). No actor is passed for that
            // cache: its category is the original event argument (0x1155cc).
            const CAMERA_SCRIPT:u32=0x7f9f90df;
            for subject in [player,CAMERA_SCRIPT] {
            for i in 0..session.stage.regions.len() {
                let (region, callbacks) = &session.stage.regions[i];
                let camera=subject==CAMERA_SCRIPT;
                let (held,previous)=if camera {
                    let Some(origin)=session.stage.region_origins.get(&i) else{continue;};
                    let held=session.stage.camera_eye.is_some_and(|p|session.stage.holds_point(region,(glam::Vec3::from(p)+session.task_origin-*origin).to_array()));
                    (held,session.stage.camera_script_regions.contains(&i))
                } else {(session.stage.holds(region,player),session.stage.player_regions.contains(&i))};
                if !held && !previous { continue; }
                let id = region.id;
                let bound = region.state_script.is_some();
                let callbacks = *callbacks;
                if held != previous {
                    let action = if held { "enter" } else { "exit" };
                    let line = format!("region {action} {}", region.name);
                    session.stage.log(line);
                    let cache=if camera{&mut session.stage.camera_script_regions}else{&mut session.stage.player_regions};
                    if held {cache.insert(i);}else{cache.remove(&i);}
                }
                for (fire, callback, event) in [
                    (held && !previous, callbacks[0], sid("enter")),
                    (held, callbacks[1], sid("inside")),
                    (!held && previous, callbacks[2], sid("exit")),
                ] {
                    if fire {
                        if let Some(lambda) = callback {
                            game.rt.run_lambda(&mut session.stage, lambda, &[]).with_context(|| format!("region {id:#010x} event {event:#010x}"))?;
                        }
                        if bound { game.rt.post_region_event(id, event, subject); }
                    }
                }
            }
            }
        }
        if let (Some(game), Some(modules)) = (session.game.as_mut(), session.modules.as_ref()) {
            if session.script_error.is_none() {
                let ticked = game.rt.tick(&mut session.stage).and_then(|_| game.load_requested(modules, &mut session.stage));
                if let Some(g)=session.train_replay.as_mut().filter(|g|g.observing() || g.window_pending() || g.exterior_pending() || g.summit_pending() || g.treadmill_pending() || g.snow.active()) && session.started {
                    let rt=&game.rt;
                    let state=rt.process_by_name(sid("ss-train-wreck-cliff-cam-1"))
                        .and_then(|p|rt.inner.procs[p].state).map(|p|rt.dc.mem.u32(p)).transpose()?;
                    g.observe(state)?;
                    if g.window_pending() {
                        let (on_d,jump,landed) = session.player.as_ref().map(|p| {
                            let body=p.grip.and_then(|g|g.body);
                            let owns=|name:&str|body.is_some_and(|b|session.stage.entities.get(&sid(name)).is_some_and(|ids|ids.contains(&b)));
                            (owns("car-b-seat-d-1"),session.stage.pad.filtered(p.controls,p.blocked_buttons).hit(crate::pad::CROSS),owns("car-b-seat-c-1") && p.controls)
                        }).unwrap_or_default();
                        let follow=session.stage.camera_rail.as_ref().is_some_and(|r|r.mode==crate::camera_rail::FOLLOW);
                        g.record_window(state, session.stage.camera, follow, on_d, jump, landed);
                    }
                    if g.exterior_pending(){
                        let scripted=rt.process_by_name(sid("ss-drake-window-bench-1")).and_then(|i|rt.inner.procs[i].state).map(|p|rt.dc.mem.u32(p)).transpose()?;
                        let clips=[("player","drake-bench-window"),("shutters-window-bench-1","drake-bench-window-break"),("car-b-seat-b-1","drake-bench-window-seat-b")];
                        let active=clips.iter().all(|&(owner,name)|session.stage.animations.get(&sid(owner)).is_some_and(|a|a.clip==sid(name)&&a.source.is_some()));
                        let on_car=session.player.as_ref().is_some_and(|p|{
                            let live=session.stage.pad.filtered(p.controls,p.blocked_buttons);
                            p.controls && live.left[0].hypot(live.left[1])>0.30 &&
                            !session.stage.animations.get(&sid("player")).is_some_and(|a|!a.additive_reaction()) &&
                            p.grip.and_then(|g|g.body).is_some_and(|id|session.stage.entities.get(&sid("train-wreck-car-b-1")).is_some_and(|ids|ids.contains(&id))) &&
                            p.anim.as_ref().is_some_and(|a|[sid("ledge-shimmy-left"),sid("ledge-shimmy-right")].contains(&a.anim.machine.state))
                        });
                        g.record_exterior(scripted,active,session.stage.camera,session.stage.camera_rail.is_some(),on_car);
                    }
                    if g.summit_pending() {
                        let climb=session.player.as_ref().and_then(|p|p.pipe.as_ref()).is_some_and(|h|h.id==0xfc91b62e && h.distance>2.);
                        let state=rt.process_by_name(0x8736c951).and_then(|i|rt.inner.procs[i].state).map(|p|rt.dc.mem.u32(p)).transpose()?;
                        let jumped=state==Some(0xd7de9bab) && session.stage.animations.get(&sid("player")).is_some_and(|a|a.source.is_some() &&
                            ["shift-03-drake-jump-state-1","shift-03-drake-jump-state-2","shift-03-drake-jump-state-3"].iter().any(|n|sid(n)==a.clip));
                        let door=session.player.as_ref().is_some_and(|p|p.controls && p.grip.and_then(|g|g.body).is_some_and(|id|
                            session.stage.entities.get(&sid("train-wreck-car-b-door-2")).is_some_and(|ids|ids.contains(&id))));
                        g.record_summit(climb,jumped,door);
                    }
                    if g.snow.active() && let Some(p)=&session.player {
                        let live=|who:&str,clip:&str|session.stage.animations.get(&sid(who)).filter(|a|a.clip==sid(clip) && a.source.is_some());
                        let player=|clip:&str|live("player",clip);
                        let late=player("drake-tight").is_some_and(|a|a.duration.is_some_and(|len|
                            a.elapsed(session.stage.now())>=len-0.035));
                        let sticks=session.stage.pad.filtered(p.controls,p.blocked_buttons).left;
                        let moving=sticks[0].abs()+sticks[1].abs()>0.1 && player("drake-get-up").is_none();
                        let four=player("drake-tight").is_some() && live("wrk-metal-beam-1","drake-tight-beam").is_some()
                            && live("wrk-metal-beam-2","drake-tight-beam-b").is_some() && live("wrk-motor-housing-1","drake-tight-motor").is_some();
                        let inside=g.snow.beat==9 && session.stage.regions.iter().enumerate().any(|(i,(r,_))|
                            session.stage.player_regions.contains(&i) && r.name=="rs-cam-cattle-car-interior-1");
                        g.snow.observe(p.position,player("drake-lie-idle").is_some(),player("drake-get-up").is_some(),moving,four,late,
                            player("cattle-car-entrance-drake").is_some() && live("cattle-car-entrance-door-1","cattle-car-entrance-door-anim").is_some(),inside);
                    }
                    if (10..=13).contains(&g.snow.beat) {
                        let at=|owner:&str,clip:&str|session.stage.animations.get(&sid(owner)).is_some_and(|a|a.clip==sid(clip) && a.source.is_some());
                        g.snow.gate(at("player","cattle-car-exit-drake-fail") && at("cattle-car-exit-1","cattle-car-exit-door-anim-a") && at("cattle-car-exit-lock-1","cattle-car-exit-lock-anim-a"),
                            at("cattle-car-exit-lock-1","cattle-car-exit-lock-anim-b") && at("cattle-car-exit-chain-1","cattle-car-exit-chain-anim-b"),
                            at("player","cattle-car-exit-drake-success") && at("cattle-car-exit-1","cattle-car-exit-door-anim-b"));
                    }
                    if g.treadmill_pending() {
                        let active=|owner:&str,name:&str|session.stage.animations.get(&sid(owner)).is_some_and(|a|a.clip==sid(name) && a.source.is_some());
                        let trio=|a,b,p|active("train-wreck-car-a-1",a) && active("train-wreck-car-b-1",b) && active("player",p);
                        let beat=match g.treadmill_beats {
                            0 if trio("car-a-mid-climb-shift","car-b-mid-climb-shift","drake-climb-stumble")=>1,
                            1 if trio("car-a-pre-slide-shift","car-b-pre-slide-shift","drake-pre-slide-stumble")=>2,
                            2 if active("train-wreck-car-a-1","treadmill-car-a") && active("train-wreck-car-b-1","treadmill-car-b")
                                && session.stage.camera_animations.iter().any(|a|a.clip==0x7454338c && a.stop.is_none()) && session.player.as_ref().is_some_and(|p|p.controls)=>3,
                            3 if active("player","drake-fall")=>4,
                            4 if active("player","drake-hang-climb")=>5,
                            _=>0,
                        };
                        g.record_treadmill(beat);
                    }

                }
                if let Err(e) = ticked {
                    session.script_error = Some(format!("{e:#}"));
                }
            }
        }
        if std::mem::take(&mut session.stage.primary_destroyed) {
            session.player=None; // not death: do not run the two-second respawn timer
            session.death=None;
        }
        self.script_animations(host, session, &mut world);
        if !session.stage.predicted_bindings.is_empty() {
            session.stage.ground.sample_bound_motion(seconds);
        }
        for (id,joint,m) in session.stage.ground.step_prop_motion(seconds)? {
            if let Some(name)=joint {
                let (_,r,t)=m.to_scale_rotation_translation();
                world.push(json!({"op":"set_node_pose","id":id,"name":name,"pose":{"translation":t.to_array(),"rotation":r.normalize().to_array()}}));
                continue;
            }
            let (_,q,p)=m.to_scale_rotation_translation();let (x,y,z)=q.to_euler(glam::EulerRot::XYZ);
            if let Some((&who,_))=session.stage.entities.iter().find(|(_,ids)|ids.contains(&id)) {session.stage.poses.insert(who,m);}
            world.push(json!({"op":"set_transform","id":id,"transform":{"translation":p.to_array(),
                "rotation_degrees":[x.to_degrees(),y.to_degrees(),z.to_degrees()],"scale":[1.,1.,1.]}}));
        }
        self.serve_speech(host, session);
        if let Some(game) = &mut session.game {
            if let Some((name, offset)) = game.rt.inner.game.movie_sound.take() {
                session.soundtrack.preroll(host, self.client, &name, offset)?;
            }
            for id in std::mem::take(&mut game.rt.inner.game.stingers) {
                if let Err(e) = session.soundtrack.stinger(host, self.client, &game.rt.dc, id) {
                    session.stage.log(format!("music stinger {id:#010x}: {e:#}"));
                }
            }
        }
        self.serve_sounds(host, session);
        session.stage.player_locator = session.player.as_ref().map(|p| (p.position, glam::Quat::from_rotation_y(p.yaw).to_array()));
        session.stage.publish_lights();
        // Props collide while spawned.
        for (name, ids) in &session.stage.entities {
            let on = session.stage.visible.contains(name) && !session.stage.inert.contains(name);
            let features = !session.stage.featureless.contains(name);
            for id in ids {
                session.stage.ground.enable_body(*id, on);
                session.stage.ground.enable_features(*id, features);
            }
        }
        world.append(&mut session.stage.ops);
        use crate::pad as pb;
        let pad = session.stage.pad;
        let skip = pad.hit(pb::START | pb::CROSS);
        let mut change = session.game.as_mut().and_then(|g| g.rt.inner.task_change.take());
        // Boot screens: Enter dismisses a message; the menu moves with
        // Up/Down and New Game starts the story.
        let pressed = |m: u32| pad.hit(m);
        let mut ui_changed = false;
        match &mut session.ui {
            Some(Ui::Message(_)) if pressed(pb::START | pb::CROSS) => {
                session.ui = None;
                ui_changed = true;
                let at = session.game.as_ref().and_then(|g| g.rt.inner.task);
                if let (Some(at), Some(game)) = (at, session.game.as_mut()) {
                    game.rt.finish_task(&mut session.stage, at, true)?;
                }
                change = change.or_else(|| at.and_then(|at| game_next(session, at)));
            }
            Some(Ui::Menu { stack, selected }) => {
                let page = stack.last().and_then(|i| session.menu_pages.get(*i));
                let visible: Vec<String> = page.map(|p| p.buttons.iter().filter(|b| b.condition == 0 || (session.has_save && matches!(b.name.as_str(), "BUTTON_CONTINUE" | "BUTTON_LOADGAME"))).map(|b| b.name.clone()).collect()).unwrap_or_default();
                let n = visible.len().max(1);
                if pressed(pb::DOWN) {
                    *selected = (*selected + 1) % n;
                    ui_changed = true;
                }
                if pressed(pb::UP) {
                    *selected = (*selected + n - 1) % n;
                    ui_changed = true;
                }
                if pressed(pb::CIRCLE) && stack.len() > 1 {
                    stack.pop();
                    *selected = 0;
                    ui_changed = true;
                }
                if pressed(pb::START | pb::CROSS) {
                    match visible.get(*selected).map(|b| menu_action(b)) {
                        Some(MenuAction::Page(target)) => {
                            if let Some(i) = session.menu_pages.iter().position(|p| p.name == target) {
                                stack.push(i);
                                // The difficulty page opens on Normal.
                                *selected = session.menu_pages[i].buttons.iter().filter(|b| b.condition == 0 || (session.has_save && matches!(b.name.as_str(), "BUTTON_CONTINUE" | "BUTTON_LOADGAME"))).position(|b| b.name.ends_with("_NORMAL")).unwrap_or(0);
                                ui_changed = true;
                            }
                        }
                        Some(MenuAction::NewGame(difficulty)) => {
                            if let Some(g)=session.train_replay.as_mut() {g.new_game=true;}
                            session.ui = None;
                            ui_changed = true;
                            if let Some(game) = session.game.as_mut() {
                                game.rt.reset_starting_weapons()?;
                                game.rt.inner.difficulty = difficulty;
                                change = game.story_task_address();
                            }
                        }
                        Some(MenuAction::Continue) => {
                            let path = VfsPath::new(Mount::Save, crate::save::PATH);
                            let saved = path.ok().and_then(|p| host.read(self.client, &p).ok()).and_then(|b| crate::save::Progress::from_bytes(&b).ok());
                            // A checkpoint inside the boot nodes (written by
                            // an earlier build) is not resumed.
                            let saved = saved.filter(|p| session.game.as_ref().is_none_or(|g| !g.rt.inner.tasks.nodes.iter().any(|n| p.task.is_some_and(|t| sid(&n.name) == t.0) && BOOT_NODES.contains(&n.name.as_str()))));
                            if let (Some(progress), Some(game)) = (saved, session.game.as_mut()) {
                                match progress.restore(&mut game.rt) {
                                    Ok(task) => {
                                        session.ui = None;
                                        ui_changed = true;
                                        change = task;
                                    }
                                    Err(e) => session.stage.log(format!("continue: {e:#}")),
                                }
                            }
                        }
                        Some(MenuAction::None) | None => {}
                    }
                }
            }
            _ => {}
        }
        if ui_changed {
            layers.extend(Self::ui_layers(session));
        }
        if let Some(end) = session.movie {
            if skip || session.stage.real_seconds >= end {
                session.movie = None;
                session.movie_waiting_for_sound = None;
                session.soundtrack.stop_movie(host, self.client)?;
                if std::mem::take(&mut session.movie_video) {
                    world.push(json!({"op": "set_video", "name": "movie", "video": null}));
                    layers.push(json!({"op": "remove", "id": MOVIE_LAYER}));
                }
                if let Some(game) = session.game.as_mut() {
                    if let Some(at) = game.rt.inner.task {
                        game.rt.finish_task(&mut session.stage, at, true)?;
                        change = change.or(game.rt.inner.tasks.next(at));
                    }
                }
            }
        }
        let st = &mut session.stage;
        if st.fade != st.fade_target {
            let step = if st.fade_rate > 0. { st.fade_rate * seconds } else { 1. };
            st.fade = if st.fade < st.fade_target { (st.fade + step).min(st.fade_target) } else { (st.fade - step).max(st.fade_target) };
            let [r, g, b] = st.fade_color;
            layers.push(json!({"op": "set_solid_color", "id": FADE_LAYER, "color": [r, g, b, (st.fade * 255.).round() as u8]}));
        }
        self.hud_layers(host, session, &mut layers);
        // Draw-ownership A/B: suppress a single placed entity only at the
        // requested host time (ms,id); no change to AI, VM, physics or pose.
        // Restore its actual stage visibility on the immediately following tick.
        static HIDE_AT: std::sync::OnceLock<Option<(u64,u32)>> = std::sync::OnceLock::new();
        if let Some(&(time,id)) = HIDE_AT.get_or_init(|| {
            let s = std::env::var("ND_CAPTURE_HIDE_ENTITY").ok()?;
            let (a,b) = s.split_once(',')?; Some((a.parse().ok()?,b.parse().ok()?))
        }).as_ref() {
            let now = host.now_ms();
            if (now == time || now == time.saturating_add(FRAME_MS))
                && let Some((actor, _)) = session.stage.entities.iter().find(|(_, v)| v.contains(&id)) {
                world.push(json!({"op":"set_visible", "id":id, "visible":now != time && session.stage.visible.contains(actor)}));
            }
        }
        limit_animation_layers(&mut world);
        session.stage.step_accessories(seconds as f32,&mut world)?;
        self.serve_journal(host,session,&mut world)?;
        Self::refresh_drawable_probes(session,&mut world);
        host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": layers, "world": world}))?)?;
        if let Some(at) = change {
            self.change_task(host, session, at)?;
            // Every story task start is a checkpoint; the boot nodes
            // (`pre-game`, `main-menu`) are not story.
            let boot = session.game.as_ref().and_then(|g| g.rt.inner.tasks.nodes.get(at.0)).is_some_and(|n| BOOT_NODES.contains(&n.name.as_str()));
            let story = !boot && session.plan.as_ref().is_some_and(|p| !p.menu) && session.movie.is_none() && session.ui.is_none();
            if story {
                if let Some(g) = session.game.as_mut() {
                    g.rt.inner.save_requested = true;
                }
            }
        }
        if session.game.as_ref().is_some_and(|g| g.rt.inner.save_requested) {
            self.write_save(host, session);
        }
        Ok(())
    }

    /// A HUD image (material path `…/Default`) from `hud.pak`: the colour
    /// texture with the material's second texture as alpha.
    fn hud_image(&self, host: &mut dyn HostServices, session: &mut Session, path: &str, ammo_quad: bool) -> Option<(String, u32, u32)> {
        let key = (path.to_owned(), ammo_quad);
        if let Some(found) = session.hud_images.get(&key) {
            return found.clone();
        }
        if session.hud_pak.is_none() {
            let loaded = (|| -> Result<_> {
                let path = package_path(&session.mount, "hud").context("no hud package")?;
                let reader = Arc::new(crysirror_core::service::MemoryAssetReader(read_all(session.mount.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into()));
                let directory = Directory::read(reader.as_ref())?;
                let loaded = crate::mesh::Loaded::read(reader.as_ref(), PACKAGE_LIMIT)?;
                let materials = crate::hud::materials(&loaded, &directory)?;
                Ok((reader, directory, materials))
            })();
            match loaded {
                Ok(h) => session.hud_pak = Some(h),
                Err(e) => {
                    session.stage.log(format!("hud.pak: {e:#}"));
                    session.hud_images.insert(key, None);
                    return None;
                }
            }
        }
        let (reader, directory, materials) = session.hud_pak.as_ref()?;
        let image = (|| -> Result<Option<(String, u32, u32)>> {
            let Some(&(color, mask)) = materials.get(&path.to_lowercase()) else { return Ok(None) };
            let desc = |id: u32| directory.items.iter().filter(|i| i.kind == "VRAM_DESC").filter_map(|i| crate::texture::VramDesc::read(reader.as_ref(), i.payload_offset).ok()).find(|d| d.id == id);
            let Some(c) = desc(color) else { return Ok(None) };
            let mut img = c.decode(reader.as_ref(), directory.texture_base)?;
            if let Some(a) = mask.and_then(desc).map(|d| d.decode(reader.as_ref(), directory.texture_base)).transpose()? {
                if a.width == img.width && a.height == img.height {
                    for (px, m) in img.rgba.chunks_exact_mut(4).zip(a.rgba.chunks_exact(4)) {
                        px[3] = m[0];
                    }
                }
            }
            if ammo_quad { crate::hud::ammo_quad_uv(&mut img); }
            session.next_model += 1;
            let asset = host.upload_rgba(self.client, 0x4e48_0000 + session.next_model, img.width, img.height, &img.rgba)?;
            Ok(Some((asset.relative().to_string(), img.width, img.height)))
        })();
        let image = image.unwrap_or_else(|e| {
            session.stage.log(format!("hud image {path}: {e:#}"));
            None
        });
        session.hud_images.insert(key, image.clone());
        image
    }

    /// The HUD: a red tint for lost health, the held weapon's ammo and
    /// the elements scripts show. Sent only when it changes.
    fn hud_layers(&self, host: &mut dyn HostServices, session: &mut Session, layers: &mut Vec<serde_json::Value>) {
        let now = session.stage.now;
        session.stage.hud_active.retain(|_, until| *until >= now);
        let hidden = session.game.as_ref().is_some_and(|g| g.rt.inner.game.hud_hidden(g.rt.inner.frame)) || session.player.is_none();
        let health = session.player_health.value / crate::combat::PLAYER_HEALTH;
        // The ammo count needs a player in a level (boot subnodes set a
        // weapon before any level).
        let in_level = session.player.is_some() && session.plan.as_ref().is_some_and(|p| !p.menu && !p.level.is_empty());
        // Restrict the two-handed cutscene exclusion to an authored player
        // full-body performance with its directed shot, not every locked pad.
        let directed_performance=session.stage.directed_camera.is_some() && session.stage.animations.get(&sid("player")).is_some_and(|a|!a.additive_reaction());
        let ammo_masked=hidden || !in_level || session.movie.is_some() || session.ui.is_some()
            || session.journal.is_some() || directed_performance;
        let ammo = session.game.as_ref().filter(|g|session.ammo_request.visible(now,!g.rt.inner.holstered,
                ammo_masked || g.rt.setting(0x00f5_0498).is_some_and(|v|v!=0)))
            .and_then(|g| g.rt.inner.current_weapon).and_then(|w| {
                let cap=session.stage.combat.as_ref()?.weapons.get(&w)?.clip;
                let left=session.game.as_ref()?.rt.inner.weapons.get(&w).copied();
                let loaded=left.filter(|v|*v>=0).map_or(session.player_gun.ammo,|n|session.player_gun.ammo.min(n as u32));
                Some((w,loaded.min(cap),cap))
            });
        let mut active: Vec<u32> = if hidden { Vec::new() } else { session.stage.hud_active.keys().copied().filter(|k| session.hud_defs.contains_key(k)).collect() };
        active.sort_unstable();
        active.truncate(HUD_ELEMENTS as usize);
        let tint = if hidden { 0 } else { ((1. - health).clamp(0., 1.) * 140.) as u8 };
        let reticle=session.game.as_ref().filter(|g|in_level&&!hidden&&g.rt.inner.game.reticle_frame==Some(g.rt.inner.frame))
            .and_then(|g|g.rt.inner.current_weapon).filter(|w|!matches!(*w,0x84713f65|0x515243b6));
        // Consecutive tutorials can replace the message in the SAME HUD slot.
        let active_text:Vec<_>=active.iter().map(|key|(*key,session.stage.hud_text.get(key).copied())).collect();
        let signature = format!("{hidden} {tint} {ammo:?} {active_text:?} {reticle:?}");
        if signature == session.hud_shown {
            return;
        }
        session.hud_shown = signature;
        let clear = |id: u32| json!({"op": "put", "layer": {"id": id, "rect": [0, 0, 1, 1], "paint": {"kind": "solid", "color": [0, 0, 0, 0]}}});
        let text = |id: u32, rect: [i32; 4], line: &str, color: [u8; 4], size: u16| json!({"op": "put", "layer": {"id": id, "rect": rect, "paint": {"kind": "text", "text": line, "font": "default", "size": size, "color": color, "layout": crysirror_core::service::SIMPLE_TEXT_LAYOUT}}});
        layers.push(json!({"op": "put", "layer": {"id": HUD_LAYER, "rect": [0, 0, SCREEN[0], SCREEN[1]], "paint": {"kind": "solid", "color": [150, 0, 0, tint]}}}));
        // Native ammo quad layout, in 1280x720 HUD units. Never substitute
        // a text counter when an original weapon has no authored profile.
        let panel=ammo.and_then(|(w,n,cap)|Some((session.ammo_panels.get(&w)?.clone(),n,cap)));
        let mut count=0;
        if let Some((panel,n,cap))=panel {
            for q in panel.quads(n,cap) {
                let id=HUD_LAYER+0x100+count as u32;
                let layer=self.hud_image(host,session,q.material,true).map(|(asset,_,_)|
                    json!({"op":"put","layer":{"id":id,"rect":q.rect,"paint":{"kind":"image","asset":asset,"tint":q.color}}}));
                layers.push(layer.unwrap_or_else(||clear(id)));
                count+=1;
            }
        }
        for i in count..session.ammo_quad_count {layers.push(clear(HUD_LAYER+0x100+i as u32));}
        session.ammo_quad_count=count;
        let p=reticle.and_then(|key|session.reticles.get(&key)).cloned();
        for i in 0..2 {
            let id=HUD_LAYER+2+2*HUD_ELEMENTS+i;
            let layer=p.as_ref().and_then(|p|{
                let asset=self.hud_image(host,session,&p.layers[i as usize],false)?.0;
                Some(p.command(id,asset,SCREEN))
            });
            layers.push(layer.unwrap_or_else(||clear(id)));
        }
        for k in 0..HUD_ELEMENTS {
            let (img_id, text_id) = (HUD_LAYER + 2 + 2 * k, HUD_LAYER + 3 + 2 * k);
            let Some(def) = active.get(k as usize).and_then(|n| session.hud_defs.get(n)).cloned() else {
                layers.push(clear(img_id));
                layers.push(clear(text_id));
                continue;
            };
            let rect = def.rect.map(|v| v.round() as i32);
            let source=active.get(k as usize).and_then(|slot|session.stage.hint_owner.get(slot)).and_then(|id|session.stage.spawners.get(id));
            // PPU D0448 calls display-button-hud only if CFB64 returns a
            // nonzero target: live Hint A5C80 event F30177D8 chooses its
            // schema +0x80/+0x7c target or its +0xa5 dpad-activate fallback.
            // The ordinary move/jump tutorial has none. Inline glyphs and
            // the catalogue message itself are a separate draw.
            let owned_hint=source.is_some();
            let button=source.is_none_or(|h|h.properties.iter().any(|(key,value)|
                [0x3b1b0b2d,0x3a45c6e1,0xa044fd86].contains(key) && match value {
                    crate::ss::Property::Int(n)=>*n!=0,crate::ss::Property::Sid(n)=>*n!=0,
                    crate::ss::Property::Str(t)=>!t.is_empty(),_=>false,
                }));
            let image = button.then(||def.images.first()).flatten().and_then(|p| self.hud_image(host, session, p, false));
            layers.push(match image {
                Some((asset, _, _)) => json!({"op": "put", "layer": {"id": img_id, "rect": rect, "paint": {"kind": "image", "asset": asset}}}),
                None => clear(img_id),
            });
            layers.push(match &def.text {
                Some(key) => {
                    let c = def.color.map(|v| (v.clamp(0., 1.) * 255.) as u8);
                    let line = match active.get(k as usize).and_then(|n| session.stage.hud_text.get(n)) {
                        Some(id) => session.text_id(*id),
                        None => session.text(key),
                    };
                    let r=[rect[0]+def.text_offset[0] as i32,rect[1]+def.text_offset[1] as i32,400,40];
                    // D0448 independent message draw: x=250, y=H-150 for
                    // ordinary hints (top objective messages have y=150).
                    let r=if owned_hint && def.text.as_deref()==Some("HINT_HINT") {[250,SCREEN[1] as i32-150,SCREEN[0] as i32-250,80]} else {r};
                    (owned_hint && line.contains('|')).then(||session.menu_font.layer(text_id,r,&line,c,crate::menu_font::LabelStyle::Tutorial(24),false))
                        .flatten().unwrap_or_else(||text(text_id,r,&line,c,24))
                }
                None => clear(text_id),
            });
        }
    }

    /// Write the checkpoint (`crate::save`).
    fn write_save(&self, host: &mut dyn HostServices, session: &mut Session) {
        let Some(game) = session.game.as_mut() else { return };
        game.rt.inner.save_requested = false;
        let bytes = crate::save::Progress::capture(&game.rt).to_bytes();
        let written = bytes.map_err(|e| format!("{e:#}")).and_then(|b| {
            let path = VfsPath::new(Mount::Save, crate::save::PATH).map_err(|e| e.to_string())?;
            host.write_atomic(self.client, &path, &b).map_err(|e| e.to_string())
        });
        match written {
            Ok(()) => session.has_save = true,
            Err(e) => session.stage.log(format!("save: {e}")),
        }
    }
}

impl NaughtyDogVm {
    /// Upload an art group's meshes once and spawn an entity per spawner.
    /// An art group without an installed package or render meshes is
    /// skipped. In task mode no-auto-birth spawners start hidden.

    /// The book is a separate skinned drawable, not a full-screen grading
    /// filter. 2.common supplies the Select prompt. Snapshot the per-drawable
    /// scale at process birth just like +0x1f20 in 0x625408.
    fn serve_journal(&self,host:&mut dyn HostServices,s:&mut Session,w:&mut Vec<serde_json::Value>)->Result<()> {
        use crate::{journal as j,pad as pb};
        let Some(g)=s.game.as_ref() else{return Ok(())};
        let Some(p)=s.player.as_ref() else{return Ok(())};
        let Some(leader)=p.entity else{return Ok(())};
        let pad=s.stage.pad.filtered(p.controls,p.blocked_buttons);
        let toggled=pad.hit(pb::SELECT);
        let allowed=g.rt.setting(0x00f5_0538).is_none() && s.ui.is_none() && s.movie.is_none();
        let now=s.stage.now;
        let animation=|id,clip:&str,looping|json!({"op":"set_animation","id":id,"animation":{"follow":leader,
                "attach":j::SOCKET,"layers":[{"clip":clip,"looping":looping}]}});
        let initial=s.journal.is_none();
        if initial {
            if !toggled || !allowed {return Ok(())}
            let Some(Some((hero,_)))=s.player_rig.as_ref() else{return Ok(())};
            let scale=g.rt.inner.game.journal_ambient;
            let pkg=s.actors.open("u2-journal-lod0.pak")?;
            // Measurement only: remove just the journal indirect override from the birth.
            let drawn=if std::env::var_os("ND_DIAG_OMIT_JOURNAL_AMBIENT").is_some(){None}else{scale};
            let book=j::build(pkg.as_ref(),PACKAGE_LIMIT,MAX_TEXTURE,hero,drawn)?;
            let glb=book.model.to_glb()?; anyhow::ensure!(glb.len()<=MODEL_LIMIT,"journal GLB exceeds asset limit");
            s.next_model+=1;let id=0x100+s.next_model;
            let asset=host.upload_model(self.client,0x4e44_0000+s.next_model,&glb)?;
            s.next_model+=1;let hero_source=host.upload_model(self.client,0x4e44_0000+s.next_model,&book.hero.to_glb()?)?;
            w.push(json!({"op":"spawn","entity":{"id":id,"name":"ProcessJournal:u2-journal-lod0","geometry":{"kind":"scene","asset":asset.relative()}}}));
            w.push(animation(id,"open",false));s.entities.push((id,asset));
            s.journal=Some(OpenJournal{id,hero_source,draws:book.draws,scale,start:now,opening:book.opening,closing:book.closing,close_at:None,idle:false});
            s.game.as_mut().unwrap().rt.inner.game.journal_open=true;
        }
        let book=s.journal.as_mut().unwrap();let id=book.id;
        if let Some(at)=book.close_at {
            if now>=at {
                w.push(json!({"op":"despawn","id":id}));
                if let Some(index)=s.entities.iter().position(|(e,_)|*e==id){let (_,asset)=s.entities.swap_remove(index);host.release_model(self.client,&asset)?;}
                let closed=s.journal.take().unwrap();host.release_model(self.client,&closed.hero_source)?; s.game.as_mut().unwrap().rt.inner.game.journal_open=false;return Ok(());
            }
        }else if !initial && (toggled || pad.hit(pb::CIRCLE) || !allowed){
            w.push(animation(id,"page-close",false));book.close_at=Some(now+f64::from(book.closing));
        }else if !book.idle && now>=book.start+f64::from(book.opening) {
            w.push(animation(id,"idle",true));book.idle=true;
        }
        // These are NOT book clips. The same original PAK carries a separate
        // 0xef94465d proto rig and its matching opening/reading/closing poses.
        let (clip,t,looping)=if let Some(at)=book.close_at {("hero-close",(now-at+f64::from(book.closing)).max(0.),false)}
            else if book.idle {("hero-read-journal-idle",(now-book.start-f64::from(book.opening)).max(0.),true)}
            else {("hero-read-journal",(now-book.start).max(0.),false)};
        w.push(json!({"op":"set_animation","id":leader,"animation":{"layers":[{"clip":clip,"source":book.hero_source.relative(),"time":t,"looping":looping}]}}));
        // The absolute entity frame follows the animated leader root; its
        // socket delta itself is evaluated by the renderer after animation.
        let transform=w.iter().rev().find(|op|op["id"]==leader && op["op"]=="set_transform").map(|op|op["transform"].clone())
            .unwrap_or_else(||json!({"translation":p.position,"rotation_degrees":[0.,p.yaw.to_degrees(),0.],"scale":[1.,1.,1.]}));
        w.push(json!({"op":"set_transform","id":id,"transform":transform}));Ok(())
    }

    fn load_actor(&self, host: &mut dyn HostServices, session: &mut Session, art: &str, spawners: &[SpawnerRecord], world: &mut Vec<serde_json::Value>) -> Result<()> {
        let path = format!("{art}.pak");
        if !session.actors.exists(&path) {
            return Ok(());
        }
        let package: Arc<dyn AssetReader> = Arc::new(crysirror_core::service::MemoryAssetReader(read_all(session.actors.open(&path)?.as_ref(), PACKAGE_LIMIT)?.into()));
        let directory = Directory::read(package.as_ref())?;
        let loaded = crate::mesh::Loaded::read(package.as_ref(), PACKAGE_LIMIT)?;
        let mut meshes = scene::meshes_of(&loaded, &directory)?;
        if meshes.iter().all(|m| m.fragments.iter().all(|f| f.triangles.is_empty())) {
            return Ok(());
        }
        scene::place_art_group(&mut meshes);
        // Skinned models without their own skeleton bind to their
        // character's skeleton package (`spawn-character.bin`): the player
        // models to the `proto.pak` rig, NPCs to their `*-base` package.
        let skinned = meshes.iter().any(|m| m.skinned);
        let own = crate::skeleton::of_package(&loaded)?;
        let binding = if skinned && own.is_none() { crate::characters::rig_of(&session.characters, art) } else { None };
        if matches!(binding, Some((None, _))) && session.player_rig.is_none() {
            let mut wanted: HashSet<u32> = [sid("idle")].into();
            // Clips of states whose mirror lambda holds are also built
            // mirrored.
            let mut mirrored: HashSet<u32> = HashSet::new();
            if let (Some(graph), Some(table)) = (session.anim_graph.as_mut(), session.anim_table.as_ref()) {
                for state in crate::player::STATES {
                    if let Some(s) = table.get(sid(state)) {
                        wanted.extend(graph.clips(s.tree));
                        wanted.extend(&s.phase_clips);
                        if graph.mirrored(s.mirror) || matches!(*state, "wall-rope-swing" | "wall-rope-jump" | "wall-rope-jump-miss" | "wall-rope-swing-180" | "wall-rope-jump-ledge-end") {
                            mirrored.extend(graph.clips(s.tree));
                        }
                    }
                }
            }
            wanted.insert(sid("wall-pipe-idle"));
            crate::player::ledge_jump_clips(&mut wanted, &mut mirrored);
            session.player_rig = Some(Self::player_rig(&session.actors, &wanted, &mirrored).unwrap_or_else(|e| {
                session.stage.log(format!("player rig: {e:#}"));
                None
            }));
            if let Some(Some((skeleton, clips))) = &session.player_rig {
                session.stage.joints.insert(sid("player"), joint_frames(skeleton));
                session.stage.foot_pose = scene::ankle_library(&scene::Rig { skeleton, clips })?;
                session.stage.player_clips = clip_infos(clips);
                session.stage.log(format!("player rig: {} of {} blend-tree clips", clips.len(), wanted.len()));
            }
        }
        // An NPC's clips are its anim set's mapping of the NPC states'
        // tree leaves (`*NAME-anim-set*` by art group, its dash prefixes, then
        // character: `flynn-heist`, `flynn`).
        let character = crate::characters::character_of(&session.characters, art).map(|c| c.name.clone());
        let prefixes: Vec<&str> = art.match_indices('-').map(|(i, _)| &art[..i]).rev().collect();
        let npc_sets = session.anim_sets.sets_for([art].into_iter().chain(prefixes).chain(character.as_deref()));
        let npc_key = binding.as_ref().and_then(|b| b.0.as_ref()).map(|base| format!("{base}:{:08x?}", npc_sets));
        if let (Some((Some(base), anims)), Some(key)) = (&binding, &npc_key) {
            if !session.npc_rigs.contains_key(key) {
                let mut wanted = HashSet::new();
                if let Some((graph, table)) = &session.npc_anim {
                    for state in NPC_STATES {
                        if let Some(s) = table.get(sid(state)) {
                            wanted.extend(graph.clips(s.tree).into_iter().map(|c| session.anim_sets.resolve(&npc_sets, c)));
                        }
                    }
                }
                let rig = Self::npc_rig(&session.actors, base, anims, &wanted).unwrap_or_else(|e| {
                    session.stage.log(format!("rig {base}: {e:#}"));
                    None
                });
                if let Some((_, clips)) = &rig {
                    session.npc_clips.insert(key.clone(), clip_infos(clips));
                }
                session.npc_packages.insert(key.clone(), std::iter::once(format!("{base}.pak")).chain(anims.iter().map(|a| format!("{a}.pak"))).collect());
                session.npc_rigs.insert(key.clone(), rig);
            }
        }
        if let (Some(skeleton), true) = (&own, skinned) {
            session.own_rigs.insert(art.to_owned(), skeleton.clone());
        }
        let rig_ref = match (&binding, &own) {
            (Some((None, _)), _) => Some(RigRef::Player),
            (Some((Some(_), _)), _) => npc_key.clone().map(RigRef::Npc),
            (None, Some(_)) if skinned => Some(RigRef::Own(art.to_owned())),
            _ => None,
        };
        // SimpleActor birth (sub_160428) requests "idle" on the base layer.
        // Read it from the same art group's hierarchy before a spawn script
        // can replace it, e.g. with a level-authored bird flight.
        let own_idle = if skinned && spawners.iter().any(|s| s.process_type == sid("SimpleActor")) {
            match (own.as_ref(), crate::anim::items(&loaded).find(|(name, _)| *name == "idle")) {
                (Some(skeleton), Some((name, at))) if crate::anim::hierarchy(&loaded, at)? == skeleton.hash => {
                    Some((crate::anim::decode(&loaded, at, name, skeleton.animated)?, crate::anim::looping(&loaded, at)?))
                }
                _ => None,
            }
        } else {
            None
        };
        let rig = match (&binding, &session.player_rig) {
            (Some((None, _)), Some(Some((skeleton, clips)))) => Some(scene::Rig { skeleton, clips }),
            (Some((Some(_), _)), _) => npc_key.as_ref().and_then(|k| session.npc_rigs.get(k)).and_then(|r| r.as_ref()).map(|(skeleton, clips)| scene::Rig { skeleton, clips }),
            // Skinned art groups with their own skeleton (doors, props)
            // get its joints for script animations.
            _ => own.as_ref().filter(|_| skinned).map(|skeleton| scene::Rig { skeleton, clips: own_idle.as_ref().map_or(&[], |(clip, _)| std::slice::from_ref(clip)) }),
        };
        let idle = rig.as_ref().and_then(|r| r.clips.iter().find(|c| c.name == "idle")).map(|c| c.name.clone());
        // The rig's clips go to a shared library once; the model gets the
        // joints and skin only.
        let library = match (&rig, &rig_ref) {
            (Some(r), Some(rr)) if !r.clips.is_empty() => {
                let key = format!("{rr:?}");
                if !session.rig_libraries.contains_key(&key) {
                    let glb = scene::animation_library(r).to_glb()?;
                    session.next_model += 1;
                    let asset = host.upload_model(self.client, 0x4e44_0000 + session.next_model, &glb)?;
                    session.stage.log(format!("rig library {key}: {} clips, {} KiB", r.clips.len(), glb.len() / 1024));
                    session.rig_libraries.insert(key.clone(), asset.relative().to_string());
                }
                session.rig_libraries.get(&key).cloned()
            }
            _ => None,
        };
        // BCAS20097 rescuer actor virtual 0x1fb51c supplies the ponytail
        // package (StringId 0x623ba3a8), distinct from the body's physics.
        let accessory_key=match (&binding,&npc_key,&rig) {
            (Some((Some(base),_)),Some(key),Some(r)) if base=="rescuer-base" && character.as_deref()==Some("Rescuer") => {
                if !session.stage.accessory_rigs.contains_key(key) {
                    let reader=session.actors.open("rescuer-havok-ponytail.pak")?;
                    let p=crate::mesh::Loaded::read(reader.as_ref(),PACKAGE_LIMIT)?;
                    let d=crate::collision::jointed_accessory(&p,r.skeleton)?;
                    let lib=crate::gadget::Library::new(r,d)?;
                    session.stage.accessory_rigs.insert(key.clone(),lib);
                }
                Some(key.clone())
            }
            _=>None
        };
        if accessory_key.is_some() && !session.stage.leg_surfaces.contains_key(art) && let Some(r)=rig.as_ref(){
            let inv=r.skeleton.inverse_bind.iter().map(glam::Mat4::from_cols_array).collect::<Vec<_>>();
            session.stage.leg_surfaces.insert(art.to_owned(),Arc::new(crate::external_legs::Surface::read(&meshes,&inv)));
        }
        // The three retail script uses all name the Rescuer in the ice
        // cave. Register its checkpoint's other animated characters as
        // leg-ray sources, independently of whether a given foot touches.
        let leg_key=if session.plan.as_ref().is_some_and(|p|p.name.starts_with("ice-cave"))
            && accessory_key.is_none() && let (Some(r),Some(rr))=(&rig,&rig_ref)
            && let Some(keep)=crate::external_legs::tracked(r.skeleton) {
            let k=format!("{rr:?}");
            if !session.stage.leg_libraries.contains_key(&k){
                session.stage.leg_libraries.insert(k.clone(),crate::gadget::PoseLibrary::new(r,Some(&keep))?);
            }Some(k)
        }else{None};
        let rig = rig.map(|r| scene::Rig { skeleton: r.skeleton, clips: &[] });
        if skinned && own.is_none() {
            session.stage.log(format!("art {art}: rig {:?}, {} clips, anim set {:?}", binding.as_ref().map(|b| b.0.clone().unwrap_or_else(|| "proto".into())), rig.as_ref().map_or(0, |r| r.clips.len()), npc_sets.iter().map(|s| format!("{s:08x}")).collect::<Vec<_>>()));
        }
        let glb = scene::document_lit(art, &meshes, package.as_ref(), &directory, MAX_TEXTURE, None, rig.as_ref())?.to_glb()?;
        session.next_model += 1;
        let asset = host.upload_model(self.client, 0x4e44_0000 + session.next_model, &glb)?;
        let triangles: usize = meshes.iter().flat_map(|m| &m.fragments).map(|f| f.triangles.len()).sum();
        let task = session.game.is_some();
        // Native prop collision in the art-group frame (bind pose of the
        // collision joints) and its climb edges.
        let bind = |j: usize| own.as_ref().and_then(|s| s.inverse_bind.get(j)).map(|m| glam::Mat4::from_cols_array(m).inverse());
        let collision = if task && binding.is_none() {
            crate::collision::prop_objects(&loaded, &bind).unwrap_or_else(|e| {
                session.stage.log(format!("art {art}: collision: {e:#}"));
                Vec::new()
            })
        } else {
            Vec::new()
        };
        let has_collision = collision.iter().any(|o| !o.triangles.is_empty() || !o.features.edges.is_empty());
        let directional = meshes.iter().any(|m|m.groups.iter().any(|g|g.material.directional_probe_blinn || g.material.foreground_diffuse.is_some()
            || (g.material.actor_frost_slots.is_some_and(|a|a.uv==crate::rsx::FrostUv::Diffuse) && std::env::var_os("ND_DIAG_INLINE_ACTOR_AMBIENT").is_none())));
        for s in spawners {
            session.next_model += 1;
            let id = 0x100 + session.next_model;
            let q = glam::Quat::from_array(s.rotation).normalize();
            let (x, y, z) = q.to_euler(glam::EulerRot::XYZ);
            let visible = !task || s.flags & NO_AUTO_BIRTH == 0;
            // BCAS20097 prop bodies come from native foreground Havok records.
            // A render mesh is not an implicit collider. The animated train
            // lamps have zero foreground collision items; their bind-pose
            // render triangles used to wall off the playable car A doorway.
            if task && binding.is_none() && has_collision {
                let m=glam::Mat4::from_rotation_translation(q,glam::Vec3::from_array(s.position));
                session.stage.ground.add_art_collision(id,&collision,m.to_cols_array(),visible);
                if session.stage.predicted_bindings.contains(&sid(&s.name)) {session.stage.ground.predict_bound_motion(id,true);}
                if session.stage.frozen_nonphysical_bindings.contains(&sid(&s.name)) {session.stage.ground.freeze_nonphysical_binding(id,true);}
            }
            let diffuse_probe = if directional {
                session.drawable_probes.insert(id,(s.position,session.probes.len()));
                let value=session.probes.drawable_irradiance(s.position);
                if std::env::var_os("ND_TRACE_BOUND_MODEL_AMBIENT").is_some(){
                    eprintln!("UC2 model ambient art={art} id={id} spawn={} at={:?} sh0={:?}",s.name,s.position,value.as_ref().map(|v|v[0]));
                }
                value
            } else { None };
            world.push(json!({"op": "spawn", "entity": {"id": id, "diffuse_probe":diffuse_probe, "name": format!("{art}:{}", s.name), "visible": visible, "transform": {"translation": s.position, "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]}, "geometry": {"kind": "scene", "asset": asset.relative()}}}));
            // Weapon pickups have a rig for their moving parts, not a live NPC.
            let driven = npc_key.as_ref().filter(|k| s.process_type != sid("WeaponPickup") && session.npc_clips.get(*k).is_some_and(|c| !c.is_empty()) && session.npc_anim.is_some());
            if let Some(key) = driven {
                let machine = crate::anim_state::Machine { state: sid(NPC_STATES[0]), time: 0., previous: None, fade: 0. };
                session.npcs.push(Npc { entity: id, name: sid(&s.name), animator: crate::player::Animator::new(machine), sets: npc_sets.clone(), rig: key.clone() });
                session.stage.npc_spawners.insert(sid(&s.name));
            } else if let (Some(clip), Some(source)) = (&idle, &library)
                && (own_idle.is_none() || s.process_type == sid("SimpleActor"))
            {
                let looping = own_idle.as_ref().is_none_or(|(_, looping)| *looping);
                world.push(json!({"op": "set_animation", "id": id, "animation": {"layers": [{"clip": clip, "source": source, "looping": looping}]}}));
            }
            session.entities.push((id, asset.clone()));
            if let Some(r) = &rig_ref {
                session.entity_rigs.insert(id, r.clone());
            }
            let name = sid(&s.name);
            if let Some(key)=&leg_key {session.stage.leg_readers.insert(id,(name,key.clone(),vec![]));}
            if let Some(key)=&accessory_key {
                session.stage.leg_targets.insert(id,session.stage.leg_surfaces[art].new_target());
                let def=session.stage.accessory_rigs[key].def.clone();
                session.stage.accessories.insert(id,(name,key.clone(),crate::gadget::Instance::new(def)));
            }
            if let Some(r) = &rig {
                session.stage.joints.insert(name, joint_frames(r.skeleton));
            }
            session.stage.entities.entry(name).or_default().push(id);
            if visible {
                session.stage.visible.insert(name);
            }
            session.triangles += triangles;
        }
        session.packages.push(format!("{art}×{}", spawners.len()));
        Ok(())
    }
}

impl VmAdapter for NaughtyDogVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(&mut self, host: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        let fail = |e: anyhow::Error| Error::Io(format!("{e:#}"));
        if self.state.is_none() {
            let session = self.boot(host).map_err(fail)?;
            self.state = Some(session);
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        let mut session = self.state.take().expect("booted");
        // Optional deterministic boundary trace, sampled before this tick's
        // input/update. The same host clock spans the movie, package loading
        // and new script VM (whose local frame count restarts at the load).
        static TASK_TRACE: std::sync::OnceLock<Option<(u64,u64)>> = std::sync::OnceLock::new();
        let tick = host.now_ms() / FRAME_MS;
        if let Some(&(lo,hi)) = TASK_TRACE.get_or_init(|| {
            let v = std::env::var("ND_TRACE_TASK_WINDOW").ok()?;
            let (a,b) = v.split_once(':')?; Some((a.parse().ok()?,b.parse().ok()?))
        }).as_ref() && (lo..=hi).contains(&tick) && let Some(game) = &session.game &&
            let Some(at) = game.rt.inner.task {
            let rt = &game.rt;
            let side: Vec<_> = rt.inner.tasks.parallel_scripts(at).into_iter().filter_map(|(n,j)| {
                let sub = &rt.inner.tasks.nodes[n].subnodes[j];
                let i = rt.process_by_name(sub.state_script?)?;
                Some(format!("{}:{i}:{:08x}",sub.name,rt.state_name(i).unwrap_or(0)))
            }).collect();
            eprintln!("nd-boundary tick={tick} ms={} vm={} task={} started={} loads={} movie={} end_ms={:?} side={side:?} keys={:x} pos={:.3?}",
                host.now_ms(),rt.inner.frame,rt.inner.tasks.nodes[at.0].subnodes[at.1].name,session.started,session.pending.len(),
                session.movie_video,session.movie.map(|s|(s*1000.).round() as u64),input.buttons_down,session.player.as_ref().map(|p|p.position));
        }
        // Optional sampled gameplay telemetry: does not mutate state or input.
        static COMBAT_TRACE: std::sync::OnceLock<Option<(u64,u64)>> = std::sync::OnceLock::new();
        if let Some(&(lo,hi)) = COMBAT_TRACE.get_or_init(|| {
            let v = std::env::var("ND_TRACE_ENCOUNTER").ok()?;
            let (a,b) = v.split_once(':')?; Some((a.parse().ok()?,b.parse().ok()?))
        }).as_ref() && (lo..=hi).contains(&tick) && tick % 24 == 0 {
            let mut npcs: Vec<_> = session.stage.agents.agents.iter().filter(|(_,a)|a.faction!=Some(0)).map(|(n,a)| {
                (session.stage.spawners.get(n).map_or("?",|r|r.name.as_str()), a.position, a.hit_points, a.faction, a.can_be_hit, a.can_die)
            }).collect();
            npcs.sort_by(|a,b|a.0.cmp(b.0));
            eprintln!("nd-encounter {tick} hp={:.1} player={:.2?} view={:.2?} gun={:x?} ammo={} guardians={npcs:.2?}",
                session.player_health.value,session.player.as_ref().map(|p|p.position),session.stage.camera_view.map(|(e,f,_,_)|(e,f)),
                session.gun_weapon,session.player_gun.ammo);
        }
        // Page Down / Page Up: next / previous level or task subnode.
        let step = i32::from(input.buttons_pressed & b::PAGE_DOWN != 0) - i32::from(input.buttons_pressed & b::PAGE_UP != 0);
        if step != 0 {
            let n = if session.game.is_some() { session.tasks.len() } else { session.levels.len() } as i32;
            session.current = (session.current as i32 + step).rem_euclid(n) as usize;
            let begun = self.begin(host, &mut session);
            self.state = Some(session);
            begun.map_err(fail)?;
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        session.soundtrack.update(host, self.client).map_err(fail)?;
        if session.movie_waiting_for_sound.is_some() {
            let time_ms = session.soundtrack.picture_time(host, self.client).map_err(fail)?;
            if time_ms >= 0 {
                let asset = session.movie_waiting_for_sound.take().expect("waiting movie");
                let play = json!({"world":[{"op":"set_video","name":"movie","video":{"asset":asset,"playing":true,"time_ms":time_ms}}]});
                host.submit_engine(self.client, 1, &serde_json::to_vec(&play).map_err(|e| fail(e.into()))?)?;
            }
        }
        // The kiosk loading subnode can have no level packages of its own.
        // The movie's on-end callback clears the request, even if its queue
        // drained earlier.
        let loading = !session.pending.is_empty()
            || session.plan.as_ref().is_some_and(|p| p.level.is_empty() && !p.menu);
        let backdrop = LoadingBackdrop::select(Self::needs_backdrop(&session), loading, session.stage.e3_loading_screen, self.config.language);
        if backdrop != session.backdrop {
            session.backdrop = backdrop;
            let bytes = serde_json::to_vec(&json!({"layers": [backdrop.layer()], "world": []})).map_err(|e| fail(e.into()))?;
            host.submit_engine(self.client, 1, &bytes)?;
        }
        if !session.pending.is_empty() {
            let resource = match session.pending.front() {
                Some(Load::Package(n) | Load::Part(n,_,_) | Load::Actor(n,_)) => n.clone(),
                Some(Load::Particles(_)) => "resident particle resources".into(),
                None => String::new(),
            };
            let loaded = self.load_next(host, &mut session).with_context(||format!("loading {resource}"));
            self.state = Some(session);
            loaded.map_err(fail)?;
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        let now = host.now_ms();
        let seconds = (now.saturating_sub(session.last_ms)).min(100) as f32 / 1000.;
        session.last_ms = now;
        // A subnode without levels starts as soon as its (empty) load is
        // done.
        if !session.started && session.game.is_some() {
            let mut world = Vec::new();
            let started = self.start_task(&mut session, &mut world).and_then(|_| {
                host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": [], "world": world}))?)?;
                self.enter_task(host, &mut session)
            });
            self.state = Some(session);
            started.map_err(fail)?;
            return Ok(VmYield::WaitUntil(now + FRAME_MS));
        }
        if session.started {
            let played = self.play(host, &mut session, &input, seconds);
            self.state = Some(session);
            played.map_err(fail)?;
            return Ok(VmYield::WaitUntil(now + FRAME_MS));
        }
        let moved = session.camera.step(&input, seconds);
        let op = session.camera.op();
        self.state = Some(session);
        if moved {
            host.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"layers": [], "world": [op]})).map_err(|e| Error::Io(e.to_string()))?)?;
        }
        Ok(VmYield::WaitUntil(now + FRAME_MS))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Naughty Dog session snapshots"))
    }
    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Naughty Dog session snapshots"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let v = match &self.state {
            None => json!({"loaded": false, "config": {"level": self.config.level, "task": self.config.task}}),
            Some(s) => {
                let mut v = json!({"loaded": s.pending.is_empty(), "pending": s.pending.len(), "packages": s.packages, "triangles": s.triangles, "eye": s.camera.eye});
                match (&s.game, &s.plan) {
                    (Some(game), Some(plan)) => {
                        let rt = &game.rt;
                        let states: Vec<_> = rt.inner.procs.iter().enumerate().filter(|(_, p)| !p.dead).take(64).map(|(i, p)| format!("{:08x}:{:08x}", p.name, rt.state_name(i).unwrap_or(0))).collect();
                        v["task"] = json!(plan.name);
                        if let Some(g)=&s.train_replay {v["train_route_verified"]=json!(g.verified);v["train_interior_views"]=json!(g.interior_views);v["train_window_playable"]=json!(g.window_playable);v["train_shutter_beats"]=json!(g.shutter_beats);v["train_exterior_playable"]=json!(g.exterior_playable);v["train_summit_beats"]=json!(g.summit_beats);v["train_roof_playable"]=json!(g.roof_playable);v["train_treadmill_beats"]=json!(g.treadmill_beats);v["train_treadmill_playable"]=json!(g.treadmill_playable);v["train_treadmill_checkpoint_reloads"]=json!(g.treadmill_reloads);v["train_snow_beats"]=json!(g.snow.beat);}
                        v["task_chapter"] = json!(rt.inner.task.map(|(i,_)| &rt.inner.tasks.nodes[i].name));
                        v["level"] = json!(plan.level);
                        v["levels"] = json!(plan.levels);
                        v["load_regions"] = json!(plan.regions);
                        if let Some((eye, forward, up, fov)) = s.stage.camera_view {
                            v["presented_camera"] = json!({"eye":eye, "forward":forward, "up":up, "vertical_fov":fov});
                        }
                        v["animated_camera_owner"] = json!(s.stage.directed_camera.map(|owner| format!("{owner:08x}")));

                        v["parallel_task_scripts"] = json!(rt.inner.task.into_iter().flat_map(|at|rt.inner.tasks.parallel_scripts(at)).filter_map(|(node,sub)| {
                            let task = &rt.inner.tasks.nodes[node].subnodes[sub];
                            let i = rt.process_by_name(task.state_script?)?;
                            Some(json!({"task":task.name,"process":i,"state":rt.state_name(i).map(|id|format!("{id:08x}"))}))
                        }).collect::<Vec<_>>());
                        v["preroll_cache"] = json!({"ready":s.prepared_speech.len(), "played_from_cache":s.preroll_hits});
                        v["cast_tracks"] = json!(["player","chloe","elena"].iter().filter_map(|role| {
                            let actor = s.stage.party_actor(sid(role));
                            let a = s.stage.animations.get(&actor)?;
                            Some(json!({"actor":role, "clip":a.source.as_ref().map(|(_, n)|n), "id":a.clip,
                                "elapsed":a.elapsed(s.stage.now), "duration":a.duration, "locator":a.options.locator.map(|l|l.0),
                                "failed":a.failed}))
                        }).collect::<Vec<_>>());
                        v["modules"] = json!(game.loaded.len());
                        v["processes"] = json!(rt.inner.procs.iter().filter(|p| !p.dead).count());
                        v["states"] = json!(states);
                        v["missing_natives"] = json!(rt.missing());
                        v["script_errors"] = json!(rt.inner.errors.iter().take(32).collect::<Vec<_>>());
                        v["script_error"] = json!(s.script_error);
                        v["log"] = json!(s.stage.log);
                        v["player"] = json!(s.player.as_ref().map(|p| p.position));
                        if let Some(dir)=std::env::var_os("ND_POSE_PROBE_DIR") && let Some(p)=&s.player {
                            let grip=p.grip.as_ref().and_then(|g|s.stage.ground.edge(g.body,g.edge).map(|e|
                                json!([g.body,g.edge,g.s,e.p0.to_array(),e.p1.to_array(),e.n0.to_array(),e.n1.to_array()])));
                            let rows=s.stage.ground.contact_probe(p.position);
                            // Scenery and articulated objects without any traversal features
                            // can still block a physical doorway. Resolve each intersecting
                            // collider independently of the nearby handhold list.
                            let surface_owners=rows.as_array().into_iter().flatten().filter_map(|r|r[0].as_u64())
                                .collect::<std::collections::BTreeSet<_>>().into_iter().filter_map(|body|{
                                    let (id,ent)=s.stage.entities.iter().find(|(_,e)|e.contains(&(body as u32)))?;
                                    let owner=s.stage.spawners.get(id);
                                    Some((body.to_string(),json!({"id":id,"name":owner.map(|s|&s.name),"index":ent.iter().position(|e|*e==body as u32)})))
                                }).collect::<std::collections::BTreeMap<_,_>>();
                            let nearby=s.stage.ground.feature_edges_near(glam::Vec3::from_array(p.position)+glam::Vec3::Y,6.,|_|true);
                            let features=nearby.iter().map(|(i,e,b)| {
                                let owner=b.and_then(|id|s.stage.entities.iter().find(|(_,ids)|ids.contains(&id)).and_then(|(key,_)|s.stage.spawners.get(key))).map(|s|s.name.as_str());
                                json!({"body":b,"owner":owner,"index":i,"links":[e.prev,e.next],"flags":e.flags,"p0":e.p0,"p1":e.p1,"n0":e.n0,"n1":e.n1})
                            }).collect::<Vec<_>>();
                            let query=std::env::var("ND_CONTACT_REGION").ok();
                            let regions=s.stage.regions.iter().filter(|(r,_)|query.as_ref().is_some_and(|q|r.name.contains(q))).filter_map(|(r,_)|{
                                let (at,rot)=s.stage.region_frame(r)?;
                                let local=rot.inverse()*(glam::Vec3::from_array(p.position)-at);
                                let shapes:Vec<_>=r.shapes.iter().map(|v|match v{
                                    crate::trigger::Shape::Planes(list)=>json!({"planes":list}),
                                    crate::trigger::Shape::Sphere(c,rad)=>json!({"sphere":[c.x,c.y,c.z,rad]}),
                                    crate::trigger::Shape::Cylinder{base,rotation,radius,height}=>json!({"base":base,"rotation":rotation,"radius":radius,"height":height}),
                                    crate::trigger::Shape::Quads=>json!("quads"),
                                }).collect();
                                Some(json!({"name":r.name,"origin":at,"rotation":rot,"local":local,"in":r.contains_local(local),"flags":r.flags,"shapes":shapes}))
                            }).collect::<Vec<_>>();
                            let mantle=p.grip.and_then(|g|{
                                let e=s.stage.ground.edge(g.body,g.edge)?;
                                let frame=edge_frame(&e,g.s); let probe=frame.transform_point3(glam::Vec3::new(0.,0.,0.45));
                                let surface=s.stage.ground.contact_at(probe.x,probe.z,probe.y+0.35);
                                let at=surface.map(|(h,_)|glam::Vec3::new(probe.x,h,probe.z));
                                let (lx,ly)=(s.stage.pad.left[0],s.stage.pad.left[1]);
                                let (sn,cs)=p.view_yaw.sin_cos();let dir=glam::Vec3::new(sn*ly+cs*lx,0.,-cs*ly+sn*lx).normalize_or_zero();
                                let face=glam::Vec3::new(p.yaw.sin(),0.,p.yaw.cos());
                                Some(json!({"probe":probe,"top":surface.map(|(h,_)|h),"support":surface.and_then(|(_,o)|o).map(|o|o.entity),"standable":at.and_then(|v|s.stage.ground.can_stand_at(v).ok()),"direction":dir,"into":dir.dot(face),"controls":p.controls,"yaw":p.view_yaw,"flags":e.flags}))
                            });
                            let hands=glam::Vec3::from_array(p.position)+glam::Vec3::Y*1.5;
                            let nearby_curves=s.stage.splines.values().filter_map(|v|{
                                let frame=s.stage.spline_frame(v); let at=v.closest_distance(frame.inverse().transform_point3(hands));
                                let point=frame.transform_point3(v.at(at).0);let dist=point.distance(hands);
                                (dist<10.).then(||json!({"id":v.id,"parent":v.parent,"properties":v.properties,"pipe":v.fixed_pipe(),"active":!s.stage.inactive_splines.contains(&v.id),
                                    "t":at,"at":point,"tangent":frame.transform_vector3(v.at(at).1),"dist":dist,"len":v.length()}))
                            }).collect::<Vec<_>>();
                            let camera_tracks=s.stage.animations.iter().filter_map(|(&id,a)|{
                                let t=a.sample_time(a.elapsed(s.stage.now),a.duration?)?;
                                let root=a.world_root(t);
                                let at=a.directed_clip.as_ref().and_then(|c|c.samples.get((t*c.fps).max(0.) as usize).or_else(||c.samples.last()));
                                Some(json!({"id":id,"name":a.source.as_ref().map(|v|&v.1),"t":t,"wait":a.options.waited,
                                    "producer":a.options.producer,"mode":a.options.exit_mode,"track":a.options.track,"delta":a.additive_reaction(),"locator":a.options.locator,"ap":a.clip_reference.to_cols_array(),
                                    "base":a.root.as_ref().map(|r|r.2.to_cols_array()),"actor":root.map(|m|m.to_cols_array()),
                                    "local_eye":at.map(|(_,_,eye)|eye),"local_rot":at.map(|(_,q,_)|q),"shot":a.directed_shot(s.stage.now)}))
                            }).collect::<Vec<_>>();
                            let probed_locator=std::env::var("ND_CONTACT_LOCATOR").ok().and_then(|name| {
                                let id=sid(&name);let (target,owner)=s.stage.spawner_locator(id)?;
                                let selected=s.game.as_ref().and_then(|g|g.rt.setting(crate::ss::player_natives::SETTING_JUMP_SPAWNER));
                                Some(json!({"name":name,"owner":owner,"position":target.0,"rotation":target.1,"setting":selected}))
                            });
                            let state=json!({"entity":p.entity,"root":p.position,"grip":grip,"locator":probed_locator,"surfaces":rows,"surface_owners":surface_owners,"features":features,"regions":regions,"mantle":mantle,"curves":nearby_curves,
                                "shots":camera_tracks,"camera_owner":s.stage.directed_camera,"camera_view":s.stage.camera_view});
                            if let Ok(b)=serde_json::to_vec(&state){let _=std::fs::write(std::path::PathBuf::from(dir).join("contact.json"),b);}
                        }
                        v["fixed_pipe"] = json!(s.player.as_ref().and_then(|p| p.pipe.as_ref()).map(|hold| {
                            (hold.id, hold.distance, s.stage.splines.get(&hold.id).map(|path| path.length()))
                        }));
                        v["player_state"] = json!(s.player.as_ref().map(|p| {
                            let state = p.anim.as_ref().zip(s.anim_table.as_ref()).map_or_else(String::new, |(a, t)| a.name(t));
                            format!("{state} yaw {:.2} view {:.2} grip {} fall {:.2}", p.yaw, p.view_yaw, p.grip.as_ref().map_or("-".into(), |g| format!("{:?}#{} s{:.2}", g.body, g.edge, g.s)), p.fall)
                        }));
                        // Edges within 3 m of the player: height above the
                        // feet, horizontal distance, flags, facing.
                        // Where hint/jump regions lie around the player:
                        // the centre of the grid samples (0.5 m) inside.
                        v["region_probe"] = json!(s.player.as_ref().map(|p| {
                            let feet = glam::Vec3::from_array(p.position);
                            s.stage.regions.iter().filter(|(r, _)| r.name.contains("hint") || r.name.contains("jump") || r.name.starts_with("rs-shift-")).filter_map(|(r, _)| {
                                let (mut sum, mut n) = (glam::Vec3::ZERO, 0u32);
                                for i in -16..=16 {
                                    for k in -16..=16 {
                                        for j in -4..=8 {
                                            let at = feet + glam::Vec3::new(i as f32, j as f32, k as f32) * 0.5;
                                            if s.stage.holds_point(r, at.to_array()) {
                                                sum += at;
                                                n += 1;
                                            }
                                        }
                                    }
                                }
                                (n > 0).then(|| {
                                    let d = sum / n as f32 - feet;
                                    format!("{} h{:+.2} d{:.2} yaw{:+.2} samples {n}", r.name, d.y, glam::Vec2::new(d.x, d.z).length(), d.x.atan2(d.z))
                                })
                            }).collect::<Vec<_>>()
                        }));
                        v["edges_dump"] = json!(s.player.as_ref().map(|p| {
                            let feet = glam::Vec3::from_array(p.position);
                            s.stage.ground.edges_near(feet + glam::Vec3::Y, 5.).into_iter().map(|(_, e, body)| json!({"p0": e.p0.to_array(), "p1": e.p1.to_array(), "n0": e.n0.to_array(), "n1": e.n1.to_array(), "flags": e.flags, "body": body})).collect::<Vec<_>>()
                        }));
                        v["edges_near_player"] = json!(s.player.as_ref().map(|p| {
                            let feet = glam::Vec3::from_array(p.position);
                            let mut out: Vec<String> = s.stage.ground.edges_near(feet + glam::Vec3::Y, 3.).into_iter().map(|(_, e, _)| {
                                let mid = (e.p0 + e.p1) * 0.5;
                                let d = mid - feet;
                                // Bearing in the player's yaw convention (atan2(x, z)).
                                format!("h{:+.2} d{:.2} yaw{:+.2} len{:.2} flags{:#x} n({:.2},{:.2},{:.2})", d.y, glam::Vec2::new(d.x, d.z).length(), d.x.atan2(d.z), (e.p1 - e.p0).length(), e.flags, e.n1.x, e.n1.y, e.n1.z)
                            }).collect();
                            out.sort();
                            out.truncate(24);
                            out
                        }));
                        if let Some(game)=&s.game {
                            v["planar_water"]=json!({"choice":format!("{:?}",game.rt.inner.game.water_reflection),"mirror":s.last_reflection_plane,"resident_units":s.stage.water.iter().map(|w|w.id).collect::<Vec<_>>(),"camera_trigger_count":s.stage.camera_script_regions.len()});
                            let prints=&game.rt.inner.game.ground_prints;
                            let masks=&game.rt.inner.game.wet_masks;
                            v["character_ground_snow"]=json!({"enabled":masks.ground_enabled,
                                "contact_writes":masks.ground_writes,"pending":masks.pending_contacts,
                                "body_nonzero":masks.mask_nonzero(0,game.rt.inner.frame as usize),
                                "head_nonzero":masks.mask_nonzero(1,game.rt.inner.frame as usize)});
                            v["ground_prints"]=json!({"submitted":prints.submitted,"live":prints.entries.len(),
                                "submitted_to_renderer":if std::env::var_os("ND_DIAG_OMIT_GROUND_PRINT_DRAW").is_none(){s.snow_submitted}else{0},
                                "last":prints.entries.back().map(|p|json!({"center":p.center,"kind":p.material_kind}))});
                        }
                        v["journal"]=s.journal.as_ref().map(|b|json!({"entity":b.id,"draws":b.draws,"ambient_override":b.scale,"attached":"l_hand_prop_attachment","open_elapsed":s.stage.now-b.start,"closing":b.close_at.is_some()})).unwrap_or(serde_json::Value::Null);
                        v["external_leg_mesh_rays"]=json!({"enabled_drawables":s.stage.leg_targets.values().filter(|t|t.enabled()).count(),
                            "rays":s.stage.leg_rays,"contacts":s.stage.leg_contacts,"current_node_overrides":s.stage.leg_overrides.len()});
                        v["jointed_accessories"]=json!(s.stage.accessories.iter().map(|(id,(who,rig,g))|json!({
                            "id":id,"spawner":format!("{who:08x}"),"rig":rig,"enabled":g.enabled,
                            "physics_steps":g.steps,"live_node_updates":g.updates,
                            "bodies":g.def.bodies.len(),"constraints":g.def.cones.len()
                        })).collect::<Vec<_>>());
                        v["ground_triangles"] = json!(s.stage.ground.len());
                        v["movie"] = json!(s.movie);
                        v["soundtrack"] = s.soundtrack.diagnostics();
                        v["recent_sfx_streams"] = json!(s.prop_streams);
                        v["player_motion_audio"] = json!({"requests": s.motion_cue_count, "last": s.last_motion_cue});
                        v["ui"] = json!(format!("{:?}", s.ui));
                        v["has_save"] = json!(s.has_save);
                        v["hud"] = json!({"active": s.stage.hud_active.iter().map(|(k, t)| format!("{k:08x}@{t:.1}")).collect::<Vec<_>>(), "now": s.stage.now, "hidden": s.game.as_ref().is_some_and(|g| g.rt.inner.game.hud_hidden(g.rt.inner.frame)), "known": s.hud_defs.len(), "ammo_quads":s.ammo_quad_count, "gun":s.gun_weapon.map(|w|format!("{w:08x}")), "clip":s.player_gun.ammo, "reload_seconds":s.player_gun.reloading, "drawn":s.game.as_ref().is_some_and(|g|!g.rt.inner.holstered), "journal":s.journal.is_some(), "movie":s.movie.is_some(), "shown": s.hud_shown});
                        let eye = s.stage.camera_eye.map(glam::Vec3::from_array);
                        let mut near: Vec<(f32, String)> = s.effects.iter().filter(|e| e.live).map(|e| (eye.map_or(0., |c| c.distance(e.at)), e.entity["name"].as_str().unwrap_or("").to_string())).collect();
                        near.sort_by(|a, b| a.0.total_cmp(&b.0));
                        near.truncate(12);
                        v["effects"] = json!({"placed": s.effects.len(), "live": s.effects.iter().filter(|e| e.live).count(), "visible": s.effects.iter().filter(|e| s.stage.visible.contains(&e.spawner)).count(),  "nearest": near,"script_spawners": s.stage.script_part_spawners.iter().filter_map(|id|s.stage.spawners.get(id).map(|rec|(&rec.name,s.effects.iter().filter(|e|e.spawner==*id && e.live).count(),s.effects.iter().filter(|e|e.spawner==*id).count()))).collect::<std::collections::BTreeSet<_>>()});
                    }
                    _ => v["level"] = json!(s.levels[s.current].0),
                }
                v
            }
        };
        serde_json::to_vec(&v).unwrap_or_default()
    }
}

#[cfg(feature = "runtime")]
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}

#[cfg(feature = "runtime")]
struct Factory;

#[cfg(feature = "runtime")]
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "the Naughty Dog player executes no data actions");
        Ok(Box::new(NaughtyDogVm::new(client, serde_json::from_value(spec.config.clone())?)?))
    }
}

/// Keep each `set_animation` within the scene's layer limit
/// (`MAX_ANIMATION_LAYERS`): the heaviest layers stay. A blend of the
/// controller's layers with a script animation or additive parts can
/// exceed it, which the host rejects and which ended the session.
fn limit_animation_layers(world: &mut [serde_json::Value]) {
    let max = crysirror_scene::components::MAX_ANIMATION_LAYERS;
    for op in world.iter_mut().filter(|op| op["op"] == "set_animation") {
        if let Some(layers) = op["animation"]["layers"].as_array_mut().filter(|l| l.len() > max) {
            layers.sort_by(|a, b| b["weight"].as_f64().unwrap_or(0.).total_cmp(&a["weight"].as_f64().unwrap_or(0.)));
            layers.truncate(max);
        }
    }
}

/// The animation controller uses the authored action-pack reference, independent
/// of the visible hand pose or which skeleton is bound to the clip.
fn clip_infos(clips: &[crate::anim::Clip]) -> HashMap<u32, crate::player::ClipInfo> {
    clips
        .iter()
        .map(|c| {
            // The action-pack reference in clip space, `align(0) ·
            // apReference(0)`; clips without one store zeros.
            let ap = match (c.align.first(), c.ap_reference.first()) {
                (Some(&(at, ar)), Some(&(pt, pr))) if pt.length_squared() > 1e-8 => Some((at + ar * pt, ar * pr)),
                _ => None,
            };
            let info = crate::player::ClipInfo { name: c.name.clone(), duration: if c.frames > 1 { c.frames as f32 / c.fps.max(1.) } else { 0. }, speed: c.root_speed, additive: c.additive,
                // These named part tracks have real (absolute) sparse transforms,
                // not additive deltas. In particular the injured left arm has one
                // frame for just 30 of the original 204 animated joints.
                partial:c.name.trim_end_matches(crate::anim::MIRROR_SUFFIX).ends_with("-part")
                    && c.joints.iter().any(|j| j.rotation.is_none() && j.translation.is_none() && j.scale.is_none()), fps: c.fps, phase_per_frame: c.phase_per_frame, ankles: c.ankles.clone(), phase_frames: c.phase_frames, align: c.align.clone(), ap };
            (sid(&c.name), info)
        })
        .collect()
}

/// Actor-local joint transforms at the actual terminal animation key, not the
/// skeleton bind pose or a standing hand-height approximation.
fn terminal_wrists(skel: &crate::skeleton::Skeleton, clip: &crate::anim::Clip) -> Option<[glam::Vec3; 2]> {
    let right = skel.names.iter().position(|j| j == "r_wrist")?;
    let left = skel.names.iter().position(|j| j == "l_wrist")?;
    let mut pose = vec![glam::Mat4::IDENTITY; skel.rest.len()];
    for j in skel.order() {
        let (mut t, mut q, mut s) = skel.rest[j];
        if let Some(track) = clip.joints.get(j) {
            if let Some(&v) = track.translation.as_ref().and_then(|v|v.last()) { t=v; }
            if let Some(&v) = track.rotation.as_ref().and_then(|v|v.last()) { q=v; }
            if let Some(&v) = track.scale.as_ref().and_then(|v|v.last()) { s=v; }
        }
        let local = glam::Mat4::from_scale_rotation_translation(s,q,t);
        pose[j] = skel.parents[j].map_or(local,|p|pose[p]*local);
    }
    Some([right,left].map(|j|pose[j].w_axis.truncate()))
}

/// The installed program calls 0x50c4a8 once per wrist, not once at their
/// midpoint: only feature bits 0x24 qualify; its failure text names 1.5m.
fn cinematic_exit_grip(ground: &Ground, wrists: [glam::Vec3;2], facing: glam::Vec3) -> Option<Grip> {
    // 0x50c4a8 does not dot a raw, tilted +0x24 side normal with the
    // animation's 3-D facing. 0x378cbc first transforms it into world
    // space, masks Y, normalizes XZ and falls back to +Z if degenerate.
    let front=|n:glam::Vec3| {let f=glam::Vec3::new(n.x,0.,n.z);
        if f.length_squared()>1e-30 {f.normalize()}else{glam::Vec3::Z}};
    wrists.into_iter().find_map(|p| ground.feature_edges_near(p, 1.5, |e|
        e.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) != 0 &&
        front(e.n1).dot(facing) <= 0.).into_iter().filter_map(|(edge,e,body)| {
        if !ground.query_edge(body, edge, &e) { return None; }
        let v=e.p1-e.p0; let length=v.length();
        if length <= 1e-6 { return None; }
        let d=(p-e.p0).dot(v/length).clamp(0.,length);
        let miss=p.distance_squared(e.p0+v*(d/length));
        (miss<1.5*1.5).then_some((miss,Grip{body,edge,s:d}))
    }).min_by(|a,b|a.0.total_cmp(&b.0).then(a.1.body.cmp(&b.1.body)).then(a.1.edge.cmp(&b.1.edge))).map(|(_,g)|g))
}

/// A grip on a climb edge: the edge (a body's or the level's), the grab
/// point's distance from `p0` in the edge’s current frame.
#[derive(Clone, Copy, Debug)]
struct Grip {
    body: Option<u32>,
    edge: usize,
    s: f32,
}

#[derive(Clone, Copy, Debug)]
struct PipeHold {
    id: u32,
    distance: f32,
    local_facing: glam::Vec3,
    reference: glam::Vec3,
    from: glam::Vec3,
}

/// The ascent clips carry the authored launch/flight root; the selected
/// obstacle is a moving reference. Only the difference between the authored
/// end and this edge's hanging position is fitted along the clip.
#[derive(Clone,Copy)]
struct GroundLedgeAction {
    grip:Grip, start:glam::Vec3,yaw:f32,state:&'static str,
    launch:u32, flight:u32,elapsed:f32,total:f32,catch_offset:glam::Vec3,
}

impl GroundLedgeAction {
    fn root(self,e:&crate::collision::Edge,clips:&HashMap<u32,crate::player::ClipInfo>)->Option<glam::Vec3>{
        let launch=clips.get(&self.launch)?;let flight=clips.get(&self.flight)?;
        let delta=|c:&crate::player::ClipInfo,t:f32| c.align_at(t).0-c.align_at(0.).0;
        let end_launch=delta(launch,launch.duration);
        let here=if self.elapsed<=launch.duration {delta(launch,self.elapsed)}
            else {end_launch+delta(flight,self.elapsed-launch.duration)};
        let full=end_launch+delta(flight,flight.duration);
        let end=edge_frame(e,self.grip.s).transform_point3(self.catch_offset);
        let rot=glam::Quat::from_rotation_y(self.yaw);
        let weight=if self.elapsed<=launch.duration {0.} else {
            let rise=delta(flight,flight.duration).y;
            if rise.abs()>1e-6 {(delta(flight,self.elapsed-launch.duration).y/rise).clamp(0.,1.)}
            else {((self.elapsed-launch.duration)/flight.duration).clamp(0.,1.)}
        };
        Some(self.start+rot*here+(end-self.start-rot*full)*weight)
    }
}

/// 0x6d5d60, 0x6d6ac0 and 0x6d70d4: a forward sector, the receiving
/// wall side, authored edge flags, relative height and clearance. Unlike
/// a falling grab there is an identified destination before the launch.
fn targeted_ground_ledge(ground:&Ground,from:glam::Vec3,aim:glam::Vec3,running:bool,
    clips:&HashMap<u32,crate::player::ClipInfo>)->Option<GroundLedgeAction>{
    use glam::Vec3;
    let flat=|p:Vec3| Vec3::new(p.x,0.,p.z);
    let aim=flat(aim).try_normalize()?;
    static TRACE:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
    let trace=*TRACE.get_or_init(||std::env::var_os("ND_TRACE_GROUND_ACQUIRE").is_some());
    if trace {eprintln!("nd-ground-acquire from={from:?} aim={aim:?} running={running}");}
    let mut choices=ground.feature_edges_near(from+Vec3::Y*2.5,2.7,|e|e.flags&0x24!=0 && e.n0.y>=0.707)
        .into_iter().filter_map(|(i,e,body)|{
            let span=e.p1-e.p0;let line=flat(span);
            let t=if line.length_squared()>1e-8 {(-flat(e.p0-from).dot(line)/line.length_squared()).clamp(0.,1.)}else{0.};
            let at=e.p0+t*span;let d=at-from;let h=flat(d);let dist=h.length();
            let dir=h.try_normalize()?;let normal=flat(e.n1).try_normalize()?;
            if trace {eprintln!("nd-ground-candidate edge={body:?}:{i} at={at:?} height={:.2} distance={dist:.2} cos={:.3} side={:.3},{:.3}",d.y,dir.dot(aim),d.dot(e.n1),h.dot(normal));}
            if !(1.5..=3.5).contains(&d.y) || dist>2.5 || dir.dot(aim)<40f32.to_radians().cos()
                || d.dot(e.n1)>0. || h.dot(normal)>0. {return None;}
            // 0x6ccb08 class +0x90 = -0.5. Cast the playable hull
            // from half a metre above the feet to the near side of the edge.
            let start=from+Vec3::Y*0.5;
            let target=at+normal*0.4-Vec3::Y*0.6;
            if let Some(hit)=ground.sphere_cast(start,target-start,0.2).ok()? {
                if trace {eprintln!("nd-ground-clearance edge={body:?}:{i} nearest={:.3} pat={:08x} normal={:?}",hit.t,hit.pat,hit.normal);}
                return None;
            }
            let (state,entry,mid)=match (dist<1.5,running){
                (true,false)=>("idle-climb-ledge-grab-close","idle^jump-onto-1m-close","jump-onto-1m-close"),
                (true,true)=>("run-climb-ledge-grab-close","run^jump-onto-1m-close","jump-onto-1m-close"),
                (false,false)=>("idle-climb-ledge-grab","idle^jump-onto-1m","jump-onto-1m"),
                (false,true)=>("run-climb-ledge-grab","run^jump-onto-1m","jump-onto-1m"),
            };
            let launch=sid(entry);let flight=sid(mid);
            if trace {eprintln!("nd-ground-clips edge={body:?}:{i} entry={entry} flight={mid} available={:?},{:?}",clips.get(&launch).map(|c|(c.align.len(),c.duration)),clips.get(&flight).map(|c|(c.align.len(),c.duration)));}
            let a=clips.get(&launch)?;let b=clips.get(&flight)?;
            if a.align.len()<2 || b.align.len()<2 || a.duration<=0. || b.duration<=0. {return None;}
            Some((dist,i,body,GroundLedgeAction{grip:Grip{body,edge:i,s:t*span.length()},start:from,
                yaw:(-normal.x).atan2(-normal.z),state,launch,flight,elapsed:0.,total:a.duration+b.duration,catch_offset:-HANG_REACH}))
        }).collect::<Vec<_>>();
    choices.sort_by(|a,b|a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)).then(a.1.cmp(&b.1)));
    choices.first().map(|x|x.3)
}

struct EdgeLeap {
    from: glam::Vec3,
    target: Grip,
    elapsed: f32,
    departure_yaw: f32,
    corner: bool,
}

/// Original jump-selector 0x6fefd0: resolve the spawner/physical parent, mask
/// the vertical component (0xb125b0), normalize both directions, reject if
/// dot < target-spawner-angle * 0.017453292. No target means the original
/// ordinary ground jump, not steering openly toward a nearby world edge.
fn authored_jump_heading(stick:f32,from:[f32;3],target:[f32;3],gate:f32)->Option<f32>{
    let d=glam::Vec2::new(target[0]-from[0],target[2]-from[2]).try_normalize()?;
    (d.dot(glam::Vec2::new(stick.sin(),stick.cos()))>=gate.to_radians()).then(||d.x.atan2(d.y))
}

/// Ground input uses the visible camera projected onto the world floor.
fn ground_stick_heading(stick:[f32;2],orbit:(f32,f32),authored:Option<([f32;3],[f32;3])>)->[f32;2] {
    let f=authored.and_then(|(f,u)|glam::Vec2::new(f[0],f[2]).try_normalize().or_else(||glam::Vec2::new(u[0],u[2]).try_normalize()))
        .unwrap_or(glam::Vec2::new(orbit.0,orbit.1));
    [f.x*stick[1]-f.y*stick[0],f.y*stick[1]+f.x*stick[0]]
}

/// The controller owns translation direction separately from the sight line.
fn ground_travel_velocity(facing: f32, stick_heading: Option<f32>, speed: f32, aim_locomotion: bool) -> glam::Vec3 {
    let Some(direction) = (if aim_locomotion { stick_heading } else { Some(facing) }) else {
        return glam::Vec3::ZERO;
    };
    glam::Vec3::new(direction.sin(), 0., direction.cos()) * speed
}

/// The three ledge-jump parts use a continuous align track. Keep the
/// authored take-off and catch, correcting the travel for the receiving rail.
fn ledge_jump_pose(clips: &HashMap<u32, crate::player::ClipInfo>, root: &crate::player::Root, yaw: f32, from: glam::Vec3, to: glam::Vec3) -> Option<(glam::Vec3, f32)> {
    let (name, mirror) = root.clip.strip_suffix(crate::anim::MIRROR_SUFFIX).map_or((root.clip.as_str(), ""), |c| (c, crate::anim::MIRROR_SUFFIX));
    if !name.starts_with("ledge-jump-") { return None; }
    let base = name.strip_suffix("--end").or_else(|| name.strip_suffix("--mid")).unwrap_or(name);
    let start = clips.get(&sid(&format!("{base}{mirror}")))?.align.first()?.0;
    let end = clips.get(&sid(&format!("{base}--end{mirror}")))?.align.last()?.0;
    Some(fit_rail_motion(start, end, root, yaw, from, to))
}

/// The begin and settle clips share a continuous root track. Preserve its
/// height and turn, correcting the total displacement for the rail spacing.
fn corner_pose(clips: &HashMap<u32, crate::player::ClipInfo>, root: &crate::player::Root, yaw: f32, from: glam::Vec3, to: glam::Vec3) -> Option<(glam::Vec3, f32)> {
    let (name, mirror) = root.clip.strip_suffix(crate::anim::MIRROR_SUFFIX).map_or((root.clip.as_str(), ""), |c| (c, crate::anim::MIRROR_SUFFIX));
    let base = name.strip_suffix("-begin").or_else(|| name.strip_suffix("^idle"))?;
    let start = clips.get(&sid(&format!("{base}-begin{mirror}")))?.align.first()?.0;
    let end = clips.get(&sid(&format!("{base}^idle{mirror}")))?.align.last()?.0;
    Some(fit_rail_motion(start, end, root, yaw, from, to))
}

fn fit_rail_motion(start: glam::Vec3, end: glam::Vec3, root: &crate::player::Root, yaw: f32, from: glam::Vec3, to: glam::Vec3) -> (glam::Vec3, f32) {
    let total = end - start;
    let offset = root.align.0 - start;
    let progress = (offset.dot(total) / total.length_squared().max(1e-8)).clamp(0., 1.);
    let turn = glam::Quat::from_rotation_y(yaw);
    let heading = turn * root.align.1 * glam::Vec3::Z;
    (from + turn * offset + (to - from - turn * total) * progress, heading.x.atan2(heading.z))
}

/// Explicit dyno-jump only. sub_508030 compares the stick's aim segment
/// with the candidate edge segment. sub_504830 checks hang/ladder bits
/// and approach relative to the receiving face. The cone and range used
/// here are bounded by the horizontal/diagonal clips supported above.
fn aimed_ledge(ground: &Ground, grip: Grip, aim: glam::Vec3, allow_reverse: bool) -> Option<Grip> {
    let source = ground.edge(grip.body, grip.edge)?;
    let from = edge_frame(&source, grip.s).w_axis.truncate();
    let reach = 2.8;
    ground.feature_edges_near(from, reach, |e| {
        e.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) != 0
            && e.n1.y.abs() < 0.7 && e.n0.y > 0.
    }).into_iter().filter_map(|(index, edge, body)| {
        if index == grip.edge && body == grip.body { return None; }
        // sub_5AD27C refuses the reverse catch when script flag 0xF504E3
        // is active. Keep the ordinary forward/parallel ledge path eligible.
        let side = |n: glam::Vec3|glam::Vec3::new(n.x,0.,n.z).normalize_or_zero();
        if !allow_reverse && side(source.n1).dot(side(edge.n1)) < -0.7 { return None; }
        let span = edge.p1 - edge.p0;
        let axis = span.try_normalize()?;
        // This controller catches horizontal handholds. A vertical pipe
        // needs a different hand attachment and climb animation.
        if axis.y.abs() > 0.7 { return None; }
        let base = edge.p0 - from;
        let across = axis - aim * axis.dot(aim);
        let s = if across.length_squared() > 1e-6 {
            -base.dot(across) / across.length_squared()
        } else {
            (aim * reach - base).dot(axis)
        }.clamp(0., span.length());
        let at = edge.p0 + axis * s;
        let delta = at - from;
        let forward = delta.dot(aim);
        let distance = delta.length();
        if forward < 0.5 || distance > reach || forward < 0.83 * distance
            || delta.dot(edge.n1) > 0.5 * distance { return None; }
        // Check the open space on the hand side, not the steel surface
        // that owns either edge.
        let departure = from + source.n1 * 0.15;
        let arrival = at + edge.n1 * 0.15;
        if ground.raycast(departure.to_array(), arrival.to_array()).is_some() { return None; }
        let miss = (delta - aim * forward).length_squared();
        Some((miss, distance, Grip { body, edge: index, s }))
    }).min_by(|a,b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.body.cmp(&b.2.body)).then(a.2.edge.cmp(&b.2.edge))).map(|(_,_,g)| g)
}

/// Cross the small seam between two rails on adjacent faces of the same
/// object. Native `anim-player` has separate requests for each handedness
/// and for convex/concave corners. The prologue railing uses disconnected
/// endpoints about 0.12 m apart. Reject parallel/opposite faces, rails in
/// the middle of their span, and near rails on unrelated moving bodies.
fn outside_corner_travel(clips: &HashMap<u32,crate::player::ClipInfo>)->Option<glam::Vec3> {
    let start=clips.get(&sid("ledge-hang-corner-out-90-begin"))?.align.first()?.0;
    let finish=clips.get(&sid("ledge-hang-corner-out-90^idle"))?.align.last()?.0;
    Some((finish-start).abs())
}

fn corner_target(ground: &Ground, grip: Grip, lateral: f32, authored:Option<glam::Vec3>) -> Option<(Grip, u32)> {
    let edge = ground.edge(grip.body, grip.edge)?;
    let frame = edge_frame(&edge, grip.s);
    let right = frame.transform_vector3(glam::Vec3::NEG_X);
    let travel = right * lateral.signum();
    let segment = edge.p1 - edge.p0;
    let forward = travel.dot(segment) > 0.;
    let end = if forward { edge.p1 } else { edge.p0 };
    if end.distance(frame.transform_point3(glam::Vec3::ZERO)) > 0.12 {
        return None;
    }
    let out = -frame.transform_vector3(glam::Vec3::Z);
    let radius=authored.map_or(0.22, |v| v.x.hypot(v.z));
    ground.edges_near(end, radius).into_iter().filter_map(|(index, other, body)| {
        if body != grip.body || index == grip.edge || other.flags & crate::collision::EDGE_CAN_HANG == 0 {
            return None;
        }
        let n = glam::Vec3::new(other.n1.x, 0., other.n1.z).normalize_or_zero();
        if n.dot(out).abs() > 0.5 || n.dot(travel).abs() < 0.8 {
            return None;
        }
        let (near, far) = if end.distance_squared(other.p0) < end.distance_squared(other.p1) { (other.p0, other.p1) } else { (other.p1, other.p0) };
        let distance = near.distance(end);
        if distance > radius || (near.y - end.y).abs() > 0.18 || (near - end).dot(travel) < -0.08 {
            return None;
        }
        let convex = n.dot(travel) > 0.;
        let outgoing = (far - near).normalize_or_zero().dot(out);
        if (convex && outgoing > -0.5) || (!convex && outgoing < 0.5) {
            return None;
        }
        let request = match (convex, lateral > 0.) {
            (true, false) => 0x4a90_1f95,
            (true, true) => 0x355f_7872,
            (false, false) => 0x021d_142b,
            (false, true) => 0x7dd2_73cc,
        };
        let length = near.distance(far);
        // Complete the turn one hand into the receiving rail.
        let inset = (length * 0.5).min(0.22);
        let s = if near == other.p0 { inset } else { length - inset };
        // An outside turn on separate protrusions is not necessarily a welded
        // mesh seam. Compare the CHARACTER root-to-root travel, including
        // the quarter turn away from the two faces, against the actual
        // two-clip motion. Do not bridge an arbitrary gap via distance alone.
        if distance>0.22 {
            let cap=authored?;
            if !convex {return None;}
            let from=frame.transform_point3(-HANG_REACH);
            let to=edge_frame(&other,s).transform_point3(-HANG_REACH);
            let local=frame.inverse().transform_vector3(to-from);
            if local.x * -lateral.signum()<=0. || local.x.abs()>cap.x || local.z.abs()>cap.z {return None;}
            let chest=glam::Vec3::Y*0.85;
            if ground.raycast((from+chest).to_array(),(to+chest).to_array()).is_some() {return None;}
        }
        Some((distance, Grip { body, edge: index, s }, request))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, target, request)| (target, request))
}

/// Candidates for WallRopeToParallelEdgeJump (sub_7058CC). The actor
/// travels along the wall and catches an edge facing back towards it.
fn wall_jump_target(ground: &Ground, clips: &HashMap<u32, crate::player::ClipInfo>, rope: WallRopeHold) -> Option<WallJumpArc> {
    let forward = rope.facing();
    let direction = forward.cross(glam::Vec3::Y) * if rope.left { -1. } else { 1. };
    let hand = rope.root() + glam::Vec3::Y * ROPE_HANDS + forward * WALL_ROPE_OFFSET;
    let probe = hand + direction * 2.5;
    let name = if rope.left { "wall-vine-jump-right^ledge-grab@mirror" } else { "wall-vine-jump-right^ledge-grab" };
    let clip = clips.get(&sid(name))?;
    let (reference, orientation) = clip.ap?;
    let (start, rotation) = *clip.align.first()?;
    let offset = glam::Mat4::from_rotation_translation(orientation, reference).inverse() * glam::Mat4::from_rotation_translation(rotation, start);
    ground.edges_near(probe, 5.).into_iter().filter_map(|(index, edge, body)| {
        if edge.flags != 0 && edge.flags & crate::collision::EDGE_CAN_HANG == 0 { return None; }
        let axis = edge.p1 - edge.p0;
        let s = (probe - edge.p0).dot(axis.normalize_or_zero()).clamp(0., axis.length());
        let frame = edge_frame(&edge, s);
        let point = frame.w_axis.truncate();
        let delta = point - hand;
        let flat = glam::Vec3::new(delta.x, 0., delta.z);
        let distance = flat.length();
        if flat.dot(direction) <= 0. || forward.dot(frame.z_axis.truncate()) < 0.7
            || flat.normalize().dot(edge.n1).abs() > 0.3 || delta.y > 1. - 3. * ((distance - 2.5) * 0.25).powi(2) {
            return None;
        }
        let grip = Grip { body, edge: index, s };
        // sub_4F6BD8 measures clearance below the candidate, out from
        // its front face (-10 up + 2.68 normal). It does not set a 2 m
        // minimum on the horizontal jump distance.
        let normal = -frame.z_axis.truncate();
        let start = point + 0.3 * normal;
        let cast = -10. * glam::Vec3::Y + 2.68 * normal;
        if ground.raycast(start.to_array(), (start + cast).to_array()).is_some_and(|fraction| fraction * cast.length() < 2.) {
            return None;
        }
        let arc = WallJumpArc::new(grip, rope.root(), (frame * offset).w_axis.truncate());
        // Query the broad-phase candidate against solid collision along
        // the arc before committing the selected grip.
        let mut previous = arc.start;
        for part in 1..=8 {
            let next = WallJumpArc { elapsed: arc.seconds * part as f32 / 8., ..arc }.position();
            if ground.raycast(previous.to_array(), next.to_array()).is_some() { return None; }
            previous = next;
        }
        Some((point.distance_squared(probe), arc))
    }).min_by(|a,b| a.0.total_cmp(&b.0).then_with(|| a.1.grip.body.cmp(&b.1.grip.body)).then_with(|| a.1.grip.edge.cmp(&b.1.grip.edge))).map(|(_, arc)| arc)
}

/// Lateral reach of the two authored hand-over clips. Test the closest
/// point to the reaching hand, so a long rail parallel to the swing wall
/// can be caught away from its endpoints.
fn wall_rope_edge(ground: &Ground, rope: WallRopeHold, side_input: f32) -> Option<Grip> {
    let facing = rope.facing();
    let side = facing.cross(glam::Vec3::Y) * side_input.signum();
    let hands = rope.root() + glam::Quat::from_rotation_y(rope.yaw) * HANG_REACH;
    let probe = hands + side * 0.5 - glam::Vec3::Y * 0.47;
    ground.edges_near(probe, 0.55).into_iter().filter_map(|(index, edge, body)| {
        if edge.flags != 0 && edge.flags & (crate::collision::EDGE_CAN_HANG | crate::collision::EDGE_LADDER) == 0 {
            return None;
        }
        let axis = edge.p1 - edge.p0;
        let s = (probe - edge.p0).dot(axis.normalize_or_zero()).clamp(0., axis.length());
        let frame = edge_frame(&edge, s);
        let point = frame.w_axis.truncate();
        (frame.z_axis.truncate().dot(facing) > 0.7 && (point - hands).dot(side) > 0.1)
            .then_some((point.distance_squared(probe), Grip { body, edge: index, s }))
    }).min_by(|a,b| a.0.total_cmp(&b.0).then_with(|| a.1.body.cmp(&b.1.body)).then_with(|| a.1.edge.cmp(&b.1.edge))).map(|(_, g)| g)
}

/// The begin and settle clips share one align coordinate system. Preserve
/// their measured trajectory, fitting its endpoints to the actual two grips.
fn transfer_root(clips: &HashMap<u32, crate::player::ClipInfo>, root: &crate::player::Root, from: glam::Vec3, to: glam::Vec3, yaw: f32) -> Option<glam::Vec3> {
    let (clip, suffix) = root.clip.strip_suffix(crate::anim::MIRROR_SUFFIX).map_or((root.clip.as_str(), ""), |base| (base, crate::anim::MIRROR_SUFFIX));
    let base = clip.strip_suffix("-begin").unwrap_or(clip);
    let start = clips.get(&sid(&format!("{base}-begin{suffix}")))?.align.first()?.0;
    let end = clips.get(&sid(&format!("{base}{suffix}")))?.align.last()?.0;
    let total = end - start;
    let displacement = root.align.0 - start;
    let progress = (displacement.dot(total) / total.length_squared().max(1e-8)).clamp(0., 1.);
    let rotation = glam::Quat::from_rotation_y(yaw);
    Some(from + rotation * displacement + (to - from - rotation * total) * progress)
}

/// Whether a grip is on a bar: a hang edge without `EdgeNoSwing` and no
/// wall under it (nothing within 0.5 m into the wall 0.9 m below the grab
/// point). Wall holds such as the prologue car's floor beams lack
/// `EdgeNoSwing` too, so the flag alone does not make a bar; the wall test
/// is not native.
fn is_bar(ground: &Ground, g: &Grip) -> bool {
    let Some(e) = ground.edge(g.body, g.edge) else { return false };
    if e.flags & crate::collision::EDGE_CAN_HANG == 0 || e.flags & crate::collision::EDGE_NO_SWING != 0 {
        return false;
    }
    let frame = edge_frame(&e, g.s);
    let into = frame.transform_vector3(glam::Vec3::Z);
    let grip = frame.transform_point3(glam::Vec3::ZERO);
    // The two wrists of swing-bars-swing span 0.675 m along the bar.
    // The 0.16 m end cap on the train underside can be held, but cannot
    // accommodate that pose. Closely stacked handholds on the same face
    // likewise form a climbing wall even when the bottom rung overhangs.
    let axis = (e.p1 - e.p0).normalize_or_zero();
    let mut span = e.p0.distance(e.p1);
    for forward in [false, true] {
        let mut segment = e;
        for _ in 0..32 {
            if span >= 0.67 { break; }
            let Some(next) = (if forward { segment.next } else { segment.prev }) else { break };
            let Some(rail) = ground.edge(g.body, next).filter(|_| next != g.edge) else { break };
            let delta = rail.p1 - rail.p0;
            if rail.flags & crate::collision::EDGE_CAN_HANG == 0 || delta.normalize_or_zero().dot(axis) < 0.94 {
                break;
            }
            span += delta.dot(axis);
            segment = rail;
        }
    }
    if span < 0.67 || ground.edges_near(grip + glam::Vec3::Y * 0.55, 0.55).into_iter().any(|(index, other, body)| {
        if body != g.body || index == g.edge || other.flags & crate::collision::EDGE_CAN_HANG == 0 || e.n1.dot(other.n1) < 0.7 {
            return false;
        }
        let d = other.p1 - other.p0;
        let at = other.p0 + d * ((grip - other.p0).dot(d) / d.length_squared().max(1e-8)).clamp(0., 1.);
        let delta = at - grip;
        delta.y > 0.2 && delta.x.hypot(delta.z) < 0.3
    }) {
        return false;
    }
    let below = grip - glam::Vec3::Y * 0.9;
    ground.raycast((below - into * 0.3).to_array(), (below + into * 0.5).to_array()).is_none()
}

/// The frame of an edge at `s` metres from `p0`: at the grab point, +z
/// into the wall (against the wall normal `n1`), +y up.
fn edge_frame(e: &crate::collision::Edge, s: f32) -> glam::Mat4 {
    let d = (e.p1 - e.p0).normalize_or_zero();
    let mut f = glam::Vec3::new(-e.n1.x, 0., -e.n1.z);
    if f.length_squared() < 1e-6 {
        f = d.cross(glam::Vec3::Y);
    }
    let f = f.normalize_or_zero();
    glam::Mat4::from_rotation_translation(glam::Quat::from_rotation_y(f.x.atan2(f.z)), e.p0 + d * s)
}

/// Auto-exposure compensation (stops) under a render-settings record:
/// the menu temple matches the original title screen at 0.46 and the
/// prologue's earlier adaptation used 0.5.
const EXPOSURE_CALIBRATION: f32 = 0.5;

// Retail light record RGB x intensity, THEN fixed exponent per channel.
pub(crate) fn material_key_radiance(rgb:[f32;3], intensity:f32)->[f32;3]{
    rgb.map(|v| (v*intensity).max(0.).powf(2.2))
}

/// Scale of the environment ambient for meshes without baked probes
/// (instanced meshes, characters), relative to the record's
/// `ambient-scale` (calibrated with [`EXPOSURE_CALIBRATION`]).
const UNBAKED_AMBIENT: f32 = 0.25;

/// Seconds a jump between edges takes to move the root (the
/// `ledge-jump-up-long` begin, mid and end clips last about 1.2 s).
const LEAP_SECONDS: f32 = 0.9;

/// The root of the default hang (`ledge-grab-idle-hurt`): the edge 1.53 m
/// above and 0.5 m ahead.
const HANG_REACH: glam::Vec3 = glam::Vec3::new(-0.046, 1.525, 0.5);

/// NPC tree inputs without AI: the look (info +140 left–right, +144
/// up–down) and aim (+92, +96) sweeps the phase lambdas read sit at their
/// centre phase.
fn npc_inputs() -> crate::anim_tree::Inputs {
    crate::anim_tree::Inputs { info: vec![(92, 0.5), (96, 0.5), (140, 0.5), (144, 0.5)], ..Default::default() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn original_snow_fire_cleanup_does_not_cancel_fullbody_squeeze() {
        for select in 2..=5 { assert!(!stop_selects_animation(select,0)); assert!(stop_selects_animation(select,select)); }
        assert!(!stop_selects_animation(1,0));assert!(stop_selects_animation(0,0));assert!(stop_selects_animation(6,0));
        for layer in 1..=5 { assert!(stop_selects_animation(1,layer)); assert!(!stop_selects_animation(0,layer)); }
    }

    #[test]
    fn script_reports_ground_action_classes_not_the_generic_ground_mode() {
        use crate::player::ground_action_class as action;
        for state in ["idle", "idle-run-fr", "run", "run-idle"] { assert_eq!(action(state), Some("Move")); }
        assert_eq!(action("aim-run-backward"), Some("GunMove"));
        assert_eq!(action("ambient-stand-a1"), Some("IdleAmbient"));
        for state in ["fall", "perch", "fall-death", "ledge-grab", "jump-long", "drake-tight"] {
            assert_eq!(action(state), None, "{state}");
        }
        assert_eq!((sid("Move"),sid("GunMove"),sid("IdleAmbient")), (0xe1939f43,0x12d842c0,0x7861af68));
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore = "requires installed BCAS20097 via UNCHARTED2_ROOT"]
    fn installed_director_requests_require_a_granted_native_receiver() -> Result<()> {
        let data = installed_archive("director-npc-skills", "dc1.psarc")?;
        let ai = read_all(data.open("ai.bin")?.as_ref(), PACKAGE_LIMIT)?;
        let combat = crate::combat::CombatData::parse(&[("ai", &ai)])?;
        let eligible = crate::grenade_director::Director::has_throw_capability;
        let guard = &combat.archetypes[&sid("sla-grenade")];
        assert_eq!(guard.grenade_skill, 1, "the nonzero archetype field alone is insufficient");
        assert_eq!(guard.granted_skills, (1<<2)|(1<<22)|(1<<23)|(1<<25));
        assert!(!eligible(guard.granted_skills));
        assert!(combat.archetypes.values().any(|a| a.grenade_skill != 0 && eligible(a.granted_skills)));
        assert!(eligible(1<<9) && eligible(1<<16) && eligible(1<<18));
        Ok(())
    }

    #[test]
    fn full_body_perch_exit_preserves_final_root_and_only_releases_the_requested_state() {
        let pos=[13.97,-6.36,1.09];
        let old=Grip{body:Some(1296),edge:1,s:0.14};
        let mut p=Player{entity:None,position:pos,yaw:2.27,fall:0.,view_yaw:4.55,view_pitch:0.,
            controls:true,blocked_buttons:0,anim:None,air_top:None,fall_state_seconds:0.,view_distance:4.,
            aiming:None,aim_blend:0.,platform:None,grip:Some(old),directed_grip_owner:Some(old.body),
            swing_flight:None,ground_ledge:None,leap:None,pipe:None,regrab:0.,rope:None,wall_rope:None,transfer_from:None,wall_flight:None};
        // Throwing away mode 2's old edge belongs to its own wrist test
        // (mode 4, used for a pipe, is not a default ground exit either).
        for mode in [2,3,4,5,6]{assert_eq!(p.finish_scripted_traversal(mode),None); assert!(p.grip.is_some());}
        for (mode,request,hash) in [(0,"idle",0x41c84248),(1,"run",0x25a767cf)] {
            p.grip=Some(old);p.directed_grip_owner=Some(old.body);
            assert_eq!(sid(request),hash); assert_eq!(p.finish_scripted_traversal(mode),Some(request));
            assert_eq!(p.position,pos);assert_eq!(p.yaw,2.27);assert!(p.grip.is_none() && p.directed_grip_owner.is_none());
            assert_eq!(p.finish_scripted_traversal(mode),None);
        }
    }

    #[test]
    fn ground_stick_uses_shown_camera_not_the_hidden_follow_heading() {
        let f=Some(([0.,0.3,-0.95],[0.,0.95,0.3]));
        assert_eq!(ground_stick_heading([0.,1.],(-1.,0.),f),[0.,-1.]);
        assert_eq!(ground_stick_heading([1.,0.],(-1.,0.),f),[1.,0.]);
        assert_eq!(ground_stick_heading([0.,1.],(-1.,0.),None),[-1.,0.]);
    }
    #[test]
    fn aim_strafes_relative_to_the_stick_without_rotating_the_torso() {
        let face = 0.67_f32;
        let velocity = |axis: Option<f32>| super::ground_travel_velocity(face, axis, 2., true);
        let forward = velocity(Some(face));
        assert!((forward + velocity(Some(face + std::f32::consts::PI))).length() < 1e-6);
        assert!(forward.dot(velocity(Some(face + std::f32::consts::FRAC_PI_2))).abs() < 1e-6);
        assert_eq!(velocity(None), glam::Vec3::ZERO);
        // One-shot hit/performance root motion is still directed by the body.
        assert_eq!(super::ground_travel_velocity(face, None, 2., false), forward);
    }
    use super::*;
    use crate::{dc::Dc, ss::Runtime};
    use crysirror_scene::world::{World as Scene, WorldCommand};

    const CLIENT: ClientId = ClientId(1);

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_train_director_waits_for_a_longer_export_of_the_same_camera() -> Result<()> {
        use glam::{Mat4,Quat,Vec3};
        let arcs=installed_archive("train-camera-handoff","actor27.psarc")?;
        let p=crate::mesh::Loaded::read(arcs.open("anim-train-wreck-climb.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let load=|name:&str|->Result<_>{
            let (_,at)=crate::anim::items(&p).find(|(n,_)|*n==name).context("train shift take")?;
            let a=crate::anim::decode(&p,at,name,200)?;
            let c=CameraClip::read(&p,at,a.fps).context("camera track")?;
            let to_m=|(t,q):(Vec3,Quat)|Mat4::from_rotation_translation(q,t);
            let base=(to_m(a.align[0])*to_m(a.ap_reference[0])).inverse();
            Ok((a,c,base))
        };
        // The exterior timed jump exports its own camera in Drake's space
        // and an independent copy in the bending rail's world space. Both
        // packets omit the CONSTANT scale; that is not an absent film lens.
        let (idle,ic,ibase)=load("shift-03-drake-rail-idle-1")?;
        let (bend,bc,bbase)=load("shift-03-top-rail-bend-1")?;
        assert_eq!(ic.samples[0].0,Some(35.));
        assert_eq!(bc.samples[0].0,Some(35.));
        for i in [0usize,4,15,30,40] {
            let key=|a:&[(Vec3,Quat)],base:Mat4|base*Mat4::from_rotation_translation(a[i].1,a[i].0);
            let one=ic.shot_at(i as f32/ic.fps,key(&idle.align,ibase)).unwrap();
            let two=bc.shot_at(i as f32/bc.fps,key(&bend.align,bbase)).unwrap();
            let v=|j:&serde_json::Value,k:&str|Vec3::from_array([0,1,2].map(|h|j["camera"][k][h].as_f64().unwrap() as f32));
            assert!(v(&one,"eye").distance(v(&two,"eye"))<0.025,"exterior camera frame {i}");
            assert!((v(&one,"target")-v(&one,"eye")).dot(v(&two,"target")-v(&two,"eye"))>0.999);
        }
        let (hero,h,hb)=load("shift-01-drake")?;
        let (car,c,cb)=load("shift-01-car-b")?;
        assert_eq!((hero.frames,hero.fps,car.frames,car.fps),(186,30.,68,10.));
        // Compare in the common locator's frame, not raw local camera keys.
        for i in [0,5,10,30,55,60]{
            let fh=hero.align[i*3];let fc=car.align[i];
            let a=h.shot_at(i as f32/10.,hb*Mat4::from_rotation_translation(fh.1,fh.0)).unwrap();
            let b=c.shot_at(i as f32/10.,cb*Mat4::from_rotation_translation(fc.1,fc.0)).unwrap();
            let pt=|j:&serde_json::Value,key:&str|Vec3::from_array([0,1,2].map(|k|j["camera"][key][k].as_f64().unwrap() as f32));
            assert!(pt(&a,"eye").distance(pt(&b,"eye")) <0.10,"{i}: {} vs {}",a["camera"]["eye"],b["camera"]["eye"]);
            assert!((pt(&a,"target")-pt(&a,"eye")).dot(pt(&b,"target")-pt(&b,"eye"))>0.99);
        }
        let last=car.align[65];let after=c.shot_at(6.5,cb*Mat4::from_rotation_translation(last.1,last.0)).unwrap();
        assert!(after["camera"]["eye"][1].as_f64().unwrap() < -16.);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_shambhala_actor_camera_matches_separate_platform_export() -> Result<()> {
        use glam::{Mat4, Vec3};
        let archive = installed_archive("shambhala-camera", "actor27.psarc")?;
        let bytes = read_all(archive.open("anim-sham-vista.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let pak = crate::mesh::Loaded::read(&crysirror_core::service::MemoryAssetReader(bytes.into()), PACKAGE_LIMIT)?;
        let inputs = installed_archive("shambhala-camera-anchor", "pak22.psarc")?;
        let bytes = read_all(inputs.open("sham-vista-ingame10.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let level = crate::mesh::Loaded::read(&crysirror_core::service::MemoryAssetReader(bytes.into()), PACKAGE_LIMIT)?;
        let anchor = level.directory.items.iter().filter(|i| i.kind == "SPAWNER_GROUP")
            .flat_map(|i| scene::spawner_records(&level, i.payload_offset as usize).unwrap()).find(|s| s.name == "ap-pos-13").context("director anchor")?;
        let anchor = Mat4::from_rotation_translation(glam::Quat::from_array(anchor.rotation).normalize(), Vec3::from_array(anchor.position));
        let load = |name: &str| -> Result<_> {
            let (_, at) = crate::anim::items(&pak).find(|(n,_)| *n == name).context("authored clip")?;
            let anim = crate::anim::decode(&pak, at, name, 2)?;
            let cam = CameraClip::read(&pak, at, anim.fps).context("camera channel")?;
            Ok((anim,cam))
        };
        let (_, world) = load("platform-building-begin-collapse")?;
        assert_eq!(world.samples.len(), 97);
        for name in ["drake-building-begin-collapse", "chloe-building-begin-collapse"] {
            let (anim, camera) = load(name)?;
            let m = |(t,q)| Mat4::from_rotation_translation(q,t);
            let root = anchor * (m(anim.align[0]) * m(anim.ap_reference[0])).inverse();
            for (i,(_,q,p)) in world.samples.iter().enumerate() {
                let t = i as f32 / anim.fps;
                let shot = camera.shot_at(t,root*m(anim.align[i])).context("presented camera")?;
                let v = |key:&str| Vec3::from_array(std::array::from_fn(|j| shot["camera"][key][j].as_f64().unwrap() as f32));
                assert!(v("eye").distance(*p) < 0.02, "{name} frame {i}");
                assert!((v("target")-v("eye")).normalize().dot(*q * -Vec3::Z) > 0.999, "{name} direction {i}");
                assert!(v("up").normalize().dot(*q * Vec3::Y) > 0.999, "{name} roll {i}");
            }
        }
        let wide = world.shot_at(0.,Mat4::IDENTITY).unwrap();
        let tight = world.shot_at(64./world.fps,Mat4::IDENTITY).unwrap();
        assert!(tight["camera"]["fov_y_degrees"].as_f64() < wide["camera"]["fov_y_degrees"].as_f64());
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_vista_places_the_two_rock_columns_with_their_own_skin_matrices() -> Result<()> {
        let a=installed_archive("sham-vista-placed-columns","pak22.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(a.open("sham-vista.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let pak=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;
        let meshes=scene::meshes_of(&pak,&pak.directory)?;
        let m=&meshes[10]; assert_eq!(m.instances.len(),2);
        assert_eq!(m.groups[0].material.name,"levels/temple/stone/tmp-stone-column-to-moss/tmp-pillar-stone");
        let doc=scene::document_lit("stone",std::slice::from_ref(m),&src,&pak.directory,32,None,None)?;
        assert_eq!(doc.roots.len(),2);assert_eq!(doc.meshes.len(),2);
        let encoded=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external image"))?;
        assert!(encoded.dropped.is_empty(),"{:?}",encoded.dropped);
        let pm=pak.directory.items.iter().find(|i|i.kind=="PM_COLLECTION_2").unwrap();
        let rec=pak.ptr(pm.payload_offset as usize+4+10*4)?;
        let header=pak.ptr(rec)?; assert_eq!(pak.u16(header+2)?,6);
        for (i,&start) in [0x903e40usize,0x903bc0].iter().enumerate() {
            let inst=pak.ptr(pak.ptr(rec+4)?+4*i)?;
            assert_eq!(pak.ptr(inst+16)?,start);
            let sphere=pak.ptr(inst+20)?;
            let node=&doc.nodes[doc.roots[i]];
            let g=doc.nodes[node.children[0]].mesh.unwrap();
            let world=glam::Mat4::from_cols_array(&m.instances[i]);
            let mut dropped=0;let mut rotated=0;let mut max_gap=0f32;
            for (fidx, f) in m.fragments.iter().enumerate() {
                let q=&doc.meshes[g].1[fidx];
                let center=glam::Vec3::new(pak.f32(sphere+16*fidx)?,pak.f32(sphere+16*fidx+4)?,pak.f32(sphere+16*fidx+8)?);
                let radius=pak.f32(sphere+16*fidx+12)?;
                for (v,&p) in f.positions.iter().enumerate() {
                    let mut expected=[0.;3];let mut weight=0.;
                    for &(j,w) in &f.skin[v] {
                        for c in 0..3 { let row=start+usize::from(j)*48+c*16;
                            expected[c] += w*(pak.f32(row)?*p[0]+pak.f32(row+4)?*p[1]+pak.f32(row+8)?*p[2]+pak.f32(row+12)?);
                        }weight+=w;
                    }
                    let e=glam::Vec3::from_array(expected)/weight;
                    assert!(e.distance(glam::Vec3::from_array(q.positions[v]))<1e-4);
                    if p[1]-e.y > 3. {dropped+=1}
                    if let Some(n)=q.normals.get(v) {let n=glam::Vec3::from_array(*n); assert!((n.length()-1.).abs()<1e-3);if n.distance(glam::Vec3::from_array(f.normals[v]))>0.2{rotated+=1}}
                    max_gap=max_gap.max(world.transform_point3(e).distance(center)-radius);
                }
            }
            assert!(dropped>80,"{i}: {dropped}");
            if i==1 {assert!(rotated>30,"missing rotated stone normals: {rotated}")}
            assert!(max_gap<0.03,"instance {i}: excess beyond original conservative fragment bounds {max_gap}");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_courtyard_grass_roots_meet_the_placed_terrace() -> Result<()> {
        let a=installed_archive("sham-court-grass-roots","pak22.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(a.open("sham-courtyard.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let pak=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;
        let meshes=scene::meshes_of(&pak,&pak.directory)?;
        let (tile,grass)=(&meshes[0],&meshes[125]);
        assert_eq!(grass.groups[0].material.name,"levels/shambala/foliage/shm-grass-gen/default");
        let pose=grass.placed_poses.id(1);assert!(pose>0);
        // This supporting structure is the original placed level mesh, not its
        // simplified physics floor or an infinite plane added for the test.
        let tile_world=glam::Mat4::from_cols_array(&tile.instances[0]);
        let triangles:Vec<_>=tile.fragments.iter().flat_map(|f| f.triangles.iter().map(|t|
            t.map(|v|tile_world.transform_point3(glam::Vec3::from_array(f.positions[v as usize]))))).collect();
        let height_above=|p:glam::Vec3|->f32 {
            triangles.iter().filter_map(|[v0,v1,v2]|{
                let (a,b,q)=(*v1-*v0,*v2-*v0,p-*v0);
                let det=a.x*b.z-a.z*b.x;if det.abs()<1e-7{return None}
                let (s,t)=((q.x*b.z-q.z*b.x)/det,(a.x*q.z-a.z*q.x)/det);
                if s<0.||t<0.||s+t>1.{return None}
                let h=q.y-s*a.y-t*b.y;(h>=-0.2).then_some(h)
            }).fold(f32::INFINITY,f32::min)
        };
        fn root(parent:&mut[usize],i:usize)->usize { if parent[i]!=i {parent[i]=root(parent,parent[i]);}parent[i] }
        let world=glam::Mat4::from_cols_array(&grass.instances[1]);
        let mut parts=0;
        for f in &grass.fragments {
            let mut parent:Vec<_>=(0..f.positions.len()).collect();
            for tri in &f.triangles { let j=tri.map(|i|i as usize);for other in &j[1..] {
                let a=root(&mut parent,j[0]);let b=root(&mut parent,*other);parent[b]=a;
            }}
            let mut patches=std::collections::BTreeMap::<_,Vec<_>>::new();
            for i in 0..f.positions.len(){patches.entry(root(&mut parent,i)).or_default().push(i);}
            for ids in patches.values(){
                let base=|pose:usize|{
                    let mut pts:Vec<_>=ids.iter().map(|&i| world.transform_point3(glam::Vec3::from_array(
                        grass.placed_poses.vector(pose,f,i,f.positions[i],false)))).collect();
                    pts.sort_by(|a,b|a.y.total_cmp(&b.y));
                    pts.iter().take(2).copied().sum::<glam::Vec3>()/pts.len().min(2) as f32
                };
                let (before,after)=(height_above(base(0)),height_above(base(pose)));
                assert!((1.75..2.31).contains(&before) && after.abs()<=0.2,"root above authored terrace: {before}/{after}");
                parts+=1;
            }
        }
        assert_eq!(parts,62);Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_window_uses_one_foreground_mesh_at_each_original_distance() -> Result<()> {
        let a=installed_archive("warzone-window-distance","actor27.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(a.open("wz-bldng-bigwindow-break.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let p=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;let mut meshes=scene::meshes_of(&p,&p.directory)?;
        assert_eq!(meshes.len(),2);assert_eq!(meshes[0].distance_lod,Some([25.,f32::MAX]));assert_eq!(meshes[1].distance_lod,Some([0.,25.]));
        assert!(meshes[0].groups.iter().any(|g|g.material.name.contains("collapse-unbroken")));
        assert!(meshes[1].groups.iter().any(|g|g.material.name.ends_with("/default-copy")));
        scene::place_art_group(&mut meshes);
        let doc=scene::document_lit("window",&meshes,&src,&p.directory,32,None,None)?;
        let model=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external resource"))?;
        assert_eq!(model.mesh_distance_lods.len(),2);
        for(d,near)in [(0.,true),(2.,true),(24.999,true),(25.,false),(25.001,false),(200.,false)]{
            assert_eq!(model.mesh_visible_at(1,d),near);
            assert_eq!(model.mesh_visible_at(0,d),!near);
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_warzone_stairwell_window_blends_authored_trans_map_and_cube_only_on_glass() -> Result<()> {
        let a=installed_archive("warzone-window","actor27.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(a.open("wz-bldng-bigwindow-break.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let p=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;let meshes=scene::meshes_of(&p,&p.directory)?;
        let doc=scene::document_lit("window",&meshes,&src,&p.directory,32,None,None)?;
        let gpu=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external resource"))?;
        let(mut glass,mut frames)=(0,0);
        for g in meshes.iter().flat_map(|m|&m.groups){
            let m=&g.material;let mat=&gpu.materials[doc.materials.iter().position(|q|q.name==m.name).context("installed window group")?];
            if !m.name.contains("/transparency/"){
                assert!(m.window_glass.is_none());assert_ne!(mat.alpha_mode,crysirror_asset::pbr::AlphaMode::Blend);
                frames+=1;continue
            }
            let([mask,norm,color,cube],key)=m.window_glass.context("native alpha/texture units not bound")?;
            let cracked=m.name.ends_with("/default-copy");
            assert_eq!(m.samplers[mask],if cracked{0x0d4dc605}else{0x0e43b4f5});
            assert_eq!(m.samplers[norm],if cracked{0x19a8bc8e}else{0x60489b95});
            assert_eq!(m.samplers[color],if cracked{0xc30bebdc}else{0x9f62c491});
            assert_eq!(m.samplers[cube],0xfe907126);
            assert_eq!(key,!m.name.contains("unbroken"));assert_eq!(mat.alpha_mode,crysirror_asset::pbr::AlphaMode::Blend);
            let Some(crysirror_scene::effect::ShaderEffect::WindowGlass{env,sun,incidence,..})=mat.effect else{anyhow::bail!("missing glass effect")};
            assert_eq!(key,sun);assert!((env-if key{0.3}else{0.25}).abs()<0.001);
            assert!((incidence[0]-if key{1.}else{0.872}).abs()<0.001 && incidence[1]==0.);
            assert!(!gpu.images[mat.occlusion_texture.context("green trans mask")?].srgb);
            assert!(gpu.images[mat.base_color_texture.context("window colour")?].srgb);
            assert!(mat.emissive_texture.is_some() && !mat.raster_queue.as_ref().unwrap().depth_write);
            glass+=1;
        }
        assert_eq!((glass,frames),(3,2));Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_title_banners_bind_original_albedo_light_and_preinterpolated_vertex_ao() -> Result<()> {
        let archive=installed_archive("title-banners","actor27.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(archive.open("temple-cloth-banner-single.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let p=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;
        let mut meshes=scene::meshes_of(&p,&p.directory)?;
        scene::place_art_group(&mut meshes);
        let rig=crate::skeleton::of_package(&p)?.context("original banner skeleton")?;
        let own=scene::Rig{skeleton:&rig,clips:&[]};
        let doc=scene::document_lit("title-banners",&meshes,&src,&p.directory,16,None,Some(&own))?;
        let gpu=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external resource"))?;
        let mut found=std::collections::BTreeSet::new();
        let mut uploaded=doc.meshes.iter().flat_map(|(_,draws)|draws);
        for mesh in &meshes {
            for g in &mesh.groups {
                let m=&g.material;
                let expected=if m.name.ends_with("/brite-ruffle-redo"){0x8626eb03}else if m.name.ends_with("/brite-ruffle-color"){0xbaee64f2}else{anyhow::bail!("unrecognised banner group {}",m.name)};
                found.insert(expected);
                let slot=m.foreground_diffuse.context("diffuse light buffers and native vertex AO")?;
                assert_eq!(m.samplers[slot],expected);
                let material=&gpu.materials[doc.materials.iter().position(|q|q.name==m.name).context("original material")?];
                let Some(crysirror_scene::effect::ShaderEffect::ForegroundDiffuse{occluded})=material.effect else {anyhow::bail!("missing original banner resolve")};
                for (v,expected) in occluded.iter().zip([0.0040775,0.0050042,0.000354]) {assert!((v-expected).abs()<1e-5);}
                assert!(gpu.images[material.base_color_texture.context("bound original banner colour")?].srgb);
                for f in &mesh.fragments[g.fragments.clone()] {
                    if f.triangles.is_empty(){continue}
                    let q=uploaded.next().context("missing uploaded banner fragment")?;
                    assert_eq!(q.aux.len(),f.masks.len());assert!(!q.aux.is_empty());
                    for (a,m) in q.aux.iter().zip(&f.masks) {assert!((a[3]-m[1].clamp(0.,1.).powf(2.2)).abs()<1e-5);}
                }
            }
        }
        assert!(uploaded.next().is_none()); assert_eq!(found.len(),2); Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_title_willow_resolves_authored_screen_light_and_probe_blinn() -> Result<()> {
        let archive=installed_archive("title-vine","actor27.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(archive.open("title-vine-d.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let p=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;
        let meshes=scene::meshes_of(&p,&p.directory)?;
        let groups:Vec<_>=meshes.iter().flat_map(|m|&m.groups).filter(|g|g.material.directional_probe_blinn).collect();
        assert_eq!(groups.len(),1);
        let m=&groups[0].material;
        assert_eq!(m.name,"objects/vines/fma-willow-leaf/default");
        assert_eq!(m.samplers.get(2),Some(&0x838b4197));
        let doc=scene::document_lit("title-vine",&meshes,&src,&p.directory,16,None,None)?;
        let gpu=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external resource"))?;
        let mat=&gpu.materials[doc.materials.iter().position(|q|q.name==m.name).context("authored title leaf")?];
        let Some(crysirror_scene::effect::ShaderEffect::DirectionalProbeBlinn{strength,exponent})=mat.effect else{anyhow::bail!("lost title leaf light resolve")};
        assert!((strength-4.68).abs()<0.001 && (exponent-104.).abs()<0.001);
        assert!(gpu.images[mat.base_color_texture.context("willow base")?].srgb);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_title_foreground_probe_uses_serialized_positive_child_first() -> Result<()> {
        let archive=installed_archive("title-spatial-environment","pak22.psarc")?;
        let source=crysirror_core::service::MemoryAssetReader(read_all(archive.open("menu-temple.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let pak=crate::mesh::Loaded::read(&source,PACKAGE_LIMIT)?;
        let light=pak.directory.items.iter().find(|i|i.kind=="LIGHT_TABLE_1").context("light table")?;
        let mut field=crate::probes::ProbeField::default();
        field.add_table(&pak,light.payload_offset as usize,crate::region::package_origin(&pak)?.to_array())?;
        assert_eq!(field.len(),874);
        // Independent native traversal for the two pennants and the willow.
        // The willow chooses IDs 529,524,523,528,845, not every nearby grid cell.
        for (position,expected_raw) in [
            ([-71.14,34.67,-17.55],[0.193,0.175,0.148]),
            ([-73.59,34.67,-15.13],[0.110,0.102,0.089]),
            ([-78.59,33.53,-26.4],[2.794,1.609,1.293]),
        ] {
            let sh=field.drawable_irradiance(position).context("irradiance")?;
            for (actual,expected) in sh[0].into_iter().zip(expected_raw) {
                assert!((actual-(expected*std::f32::consts::PI*0.282095)).abs()<0.0012,"{position:?}: {sh:?}");
            }
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_title_mask_paint_uses_bound_colour_mask_uv_and_linear_data() -> Result<()> {
        let archive=installed_archive("title-material-colour","pak22.psarc")?;
        let source=crysirror_core::service::MemoryAssetReader(read_all(archive.open("menu-temple.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let loaded=crate::mesh::Loaded::read(&source,PACKAGE_LIMIT)?;
        let meshes=scene::meshes_of(&loaded,&loaded.directory)?;
        let doc=scene::document_lit("menu-temple",&meshes,&source,&loaded.directory,16,None,None)?;
        let pbr=crysirror_asset::pbr::load_pbr(&doc.to_glb()?,|_|anyhow::bail!("unexpected external resource"))?;
        let mut matched=0;
        for (i,m) in doc.materials.iter().enumerate(){
            if m.name.ends_with("/tmp-pillar-stone") {
                let mat=&pbr.materials[i];
                let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{mask_layer:Some(k),resolved_diffuse:true,..})=&mat.effect else{anyhow::bail!("pillar lost original 2nd tint")};
                assert_eq!(mat.base_color_texture,mat.emissive_texture);
                assert_eq!(k.mask_uv_scale,1.);assert_eq!(k.mix_tint,[1.;3]);
                for (v,want) in k.tint.iter().zip([0.477,0.459,0.421]){assert!((v-want).abs()<0.001);}
                assert!(!pbr.images[mat.occlusion_texture.context("pillar mask")?].srgb);matched+=1;continue;
            }
            if !m.name.contains("tmp-stone-crumpled-blend-cheaper/"){continue}
            let mat=&pbr.materials[i];
            let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{mask_layer:Some(mask),resolved_diffuse:true,..})=&mat.effect else{anyhow::bail!("{} lost its authored mask",m.name)};
            assert_eq!(mask.mask_uv_scale,2.0);
            for (c,want) in mask.mix_tint.iter().zip([0.223,0.220,0.212]){assert!((c-want).abs()<0.001);}
            assert!(pbr.images[mat.base_color_texture.context("paint base")?].srgb);
            assert!(pbr.images[mat.emissive_texture.context("paint top")?].srgb);
            assert!(!pbr.images[mat.occlusion_texture.context("paint mask")?].srgb);
            matched+=1;
        }
        assert_eq!(matched,3); Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_vista_water_vertices_match_native_waterdisp() -> Result<()> {
        let a=installed_archive("vista-waterdisp","pak22.psarc")?;
        let pak=crate::mesh::Loaded::read(a.open("sham-vista.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let h=pak.directory.items.iter().find(|v|v.kind=="WATER_DATA").context("vista water")?.payload_offset as usize;
        let records=pak.ptr(h+8)?;
        let counts=(0..pak.u32(h+4)? as usize).map(|j|{
            let r=records+112*j; Ok((pak.u32(r+12)?,pak.u32(r+68)?))
        }).collect::<Result<Vec<_>>>()?;
        assert_eq!(counts,[(475,268),(476,154),(477,65),(479,114)]);
        let at=pak.ptr(records+76)?;
        let v=crate::water::SurfaceVertex::unpack(pak.data.get(at..at+40).context("source water vertex")?.try_into()?,[0.;3],1.);
        assert_eq!(v.normal,[0.054992676,0.99316406,0.10253906]);
        assert_eq!(v.flow_mask,[0.5527954,0.8324585,1.,1.]);
        assert_eq!(v.detail_uv,[0.55493164,4.2539063]);
        assert_eq!(v.primary_uv,[v.position[0],v.position[2]]);
        assert_eq!(v.tangent,[1.,0.,0.]);
        assert_eq!(v.bitangent,[0.,0.,1.]);
        let modules=installed_archive("river-params","dc1.psarc")?;
        let profiles=crate::game::ModuleSource::read(&modules,"water-parameters")?;
        assert_eq!(crate::water_program::surface_profiles(&profiles)?[6].uv_scale,0.04);
        let reader=a.open("sham-vista.pak")?;
        let mut state=crate::water_program::State::default();
        let mut packages=vec![];
        let mut i=0;
        let units=state.load(&pak,reader.as_ref(),||Ok(profiles),|bin|{
            if let Ok((p,data))=crysirror_scene::program::decode_package(bin){
                assert_eq!(data.len()as u32,p.indices.unwrap()[1]);packages.push(p.vertex_count);
                if p.vertex_count==154 {
                    // Unit 476 vertex 1: native type-4 path, not the 0xc18 fast path.
                    let foam=f32::from_le_bytes(data[80+56..80+60].try_into()?);
                    assert!((foam-0.7).abs()<1e-6);
                }
                for source in [p.vertex,p.fragment]{
                    let module=naga::front::wgsl::parse_str(&source).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&source)))?;
                    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::all())
                        .validate(&module).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&source)))?;
                }
            }
            i+=1;Ok(format!("river-{i}"))
        })?;
        assert_eq!(units,[475,476,477,479]);assert_eq!(packages,[268,154,65,114]);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_vista_cascade_translates_both_authored_sheets() -> Result<()> {
        let a=installed_archive("vista-cascade","pak22.psarc")?;
        let reader=a.open("sham-vista.pak")?;
        let p=crate::mesh::Loaded::read(reader.as_ref(),PACKAGE_LIMIT)?;
        let mut meshes=scene::meshes_of(&p,&p.directory)?;
        let mut state=crate::water_program::State::default();
        let original_verts=meshes.iter().flat_map(|m|m.groups.iter().filter(|g|g.material.name.ends_with("/falla")).map(|g|g.fragments.clone().map(|i|m.fragments[i].positions.len()).sum::<usize>())).collect::<Vec<_>>();
        let mut actual=vec![];let mut uploads=0;
        let mut colour_counts=[0usize;3];
        let names=state.load_cascade(&p,reader.as_ref(),&mut meshes,|bin|{
            if let Ok((pr,data))=crysirror_scene::program::decode_package(bin){
                actual.push(pr.vertex_count as usize);
                assert_eq!(pr.streams[0].stride,84);
                let stream=pr.streams[0].bytes;
                for v in data[stream[0] as usize..stream[1] as usize].chunks_exact(84) {
                    let f=|o:usize| f32::from_le_bytes(v[o..o+4].try_into().unwrap());
                    assert_eq!((f(52),f(60),f(64)),(0.,64./255.,1.));
                    colour_counts[0]+=1;
                    colour_counts[1]+=usize::from(f(56)==0.);
                    colour_counts[2]+=usize::from(f(56)==1.);
                }
                for code in [pr.vertex,pr.fragment]{
                    let m=naga::front::wgsl::parse_str(&code).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&code)))?;
                    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::all()).validate(&m).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(&code)))?;
                }
            }
            uploads+=1;Ok(format!("cascade-{uploads}"))
        })?;
        assert_eq!(names.len(),2);assert_eq!(actual,original_verts);assert!(actual.iter().all(|n|*n>500));
        assert_eq!(colour_counts,[2497,195,1963],"native U8 RGB waterfall stream");
        assert_eq!(uploads,5);
        Ok(())
    }

    #[test]
    fn authored_mantle_requires_low_entry_and_support_not_upright_clearance()->Result<()>{
        let tri=|x:f32,y:f32,z:f32|crate::collision::Triangle{
            vertices:[glam::vec3(-2.+x,y,z),glam::vec3(x,y,z+2.),glam::vec3(2.+x,y,z)],pat:16};
        let mut g=Ground::default(); let e=glam::Vec3::ZERO; let f=glam::Vec3::Z;
        g.add_body_collision(1,&[tri(0.,0.,0.),tri(0.,1.2,-0.2)],&[],glam::Mat4::IDENTITY.to_cols_array(),true);
        assert!(!g.can_stand_at(f*0.45)?);
        assert!(g.mantle_clear(e,f)?,"crouched entry fits with 1.2m of headroom");
        g.add_body_collision(2,&[tri(0.,0.70,-0.05)],&[],glam::Mat4::IDENTITY.to_cols_array(),true);
        assert!(!g.mantle_clear(e,f)?,"an obstruction across the entry still blocks");
        g.enable_character_collision(2,false);g.enable_character_collision(1,false);
        assert!(!g.mantle_clear(e,f)?,"no top to pull onto");
        Ok(())
    }

    #[test]
    fn tilted_train_carriage_lip_blocks_headroom_without_blocking_open_beam() -> Result<()> {
        // The character-enabled undercarriage triangles 1/7, in their actual
        // deformed frame at 8445, and the foot target on rail #2. A vertical
        // ray at the feet misses this lip; an upright shoulder/head does not.
        let tri=|v:[[f32;3];3]|crate::collision::Triangle{vertices:v.map(glam::Vec3::from_array),pat:0x08000093};
        let under=[
            tri([[13.01236,-17.71077,-0.42545],[11.95469,-14.36105,-1.93669],[12.27529,-17.83951,-1.78061]]),
            tri([[15.14488,-17.66591,-3.35787],[13.03169,-17.72949,-0.43418],[12.29462,-17.85823,-1.78934]]),
        ];
        let mut g=Ground::default();g.add_body_collision(1,&under,&[],glam::Mat4::IDENTITY.to_cols_array(),true);
        let foot=glam::vec3(12.22161,-19.22425,-1.62935);
        assert!(g.character_ray(foot.to_array(),(foot+glam::Vec3::Y*1.8).to_array()).is_none());
        assert!(!g.can_stand_at(foot)?);
        assert!(g.can_stand_at(foot-glam::Vec3::X)?);
        assert!(g.head_travel(foot-glam::Vec3::Y*0.7,glam::Vec3::Y*1.2)?<1.);
        g.enable_character_collision(1,false);
        assert!(g.can_stand_at(foot)?);
        assert_eq!(g.head_travel(foot-glam::Vec3::Y*0.7,glam::Vec3::Y*1.2)?,1.);
        Ok(())
    }

    #[test]
    fn angled_train_door_blocks_the_inward_component_not_the_entire_aisle() -> Result<()> {
        // Ordinary New Game tick 26020: car A PA collision triangle #88,
        // 0.389 m from the player's head (radius 0.4). The old uniform TOI
        // multiplier returned zero even for motion nearly along the jamb.
        let tri=crate::collision::Triangle{vertices:[
            [15.048468,3.499243,3.743666],[15.131706,6.356796,3.879359],[15.775978,6.185345,7.094713]
        ].map(glam::Vec3::from_array),pat:0x10008015};
        let mut g=Ground::default();g.add_body_collision(1258,&[tri],&[],glam::Mat4::IDENTITY.to_cols_array(),true);
        let foot=glam::vec3(15.579119,3.963147,4.227725);
        let step=glam::vec3(-0.0113,0.,-0.0273);
        let normal=glam::vec3(0.980,0.,-0.197).normalize();
        assert_eq!(g.head_travel(foot,step)?,0.);
        let slid=g.horizontal_head_step(foot,step)?;
        assert!(slid.z< -0.025 && slid.y==0. && normal.dot(slid).abs()<0.0001,"{slid:?}");
        assert!(g.horizontal_head_step(foot,-normal*0.03)?.length()<0.001);
        assert!((g.horizontal_head_step(foot,normal*0.03)?-normal*0.03).length()<1e-4);
        Ok(())
    }

    #[test]
    fn uninterrupted_freefall_deadline_is_not_a_landing_or_clip_loop(){
        let mut t=0.;
        for _ in 0..20{assert!(!timed_out_freefall(&mut t,true,0.25));}
        assert!(timed_out_freefall(&mut t,true,0.01));
        assert!(!timed_out_freefall(&mut t,false,2.));assert_eq!(t,0.);
        assert!(!timed_out_freefall(&mut t,true,4.));
        assert!(!timed_out_freefall(&mut t,false,0.));
        assert!(!timed_out_freefall(&mut t,true,1.1));
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_parent_particle_lifespans_keep_menu_ambient_and_end_train_debris()->Result<()>{
        let archive=installed_archive("particle-emission-lifespan", "dc1.psarc")?;
        for (module, name, seconds, repeat) in [
            ("part-trainwreck-climb","igc-train-wreck-shift00/Dust-emitter",14.6,false),
            ("part-trainwreck-climb","igc-train-wreck-shift00/Dust-emitter3",2.,false),
            ("part-menu","menu-light-dust/paper-emitter1",197./30.,true),
        ] {
            let bytes=crate::game::ModuleSource::read(&archive,module)?;
            let lib=crate::particle::Library::parse(module,&bytes)?;
            let effect=lib.effects.values().find(|e|e.name==name).context("installed effect")?;
            let (t,looping)=effect.emission_span();
            assert!((t-seconds).abs()<0.001 && looping==repeat,"{name} {t} {looping}");
            let p=crate::particle::Placement {position:glam::Vec3::ZERO,rotation:glam::Quat::IDENTITY,color:[1.;3],alpha:1.,sprite_scale:1.,effect_scale:glam::Vec3::ONE};
            let (e,_)=crate::particle::emitter(effect,name,&p,None,crysirror_vfx::BlendMode::Additive,0.,1);
            assert_eq!((e.spawn.looping,e.spawn.duration),(repeat,t));
        }
        Ok(())
    }
    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_particle_births_are_camera_region_links_not_every_level_spawner()->Result<()>{
        let files=installed_archive("spatial-particle-links","pak22.psarc")?;
        for (file,eye,yes,no) in [
            ("train-wreck-ingame10.pak",[10.68827,-4.46412,-4.70638],"fx-fog-100","fx-igc-shift04-1"),
            ("menu-temple-ingame10.pak",[-78.2667,26.8947,-29.7005],"fx-menu-godray-2","fx-igc-shift04-1"),
        ]{
            let mut stage=Stage::default();let pack=crate::mesh::Loaded::read(files.open(file)?.as_ref(),PACKAGE_LIMIT)?;
            let origin=crate::region::package_origin(&pack)?;
            for item in pack.directory.items.iter().filter(|x|x.kind=="REGION_TREE"){
                for r in crate::trigger::regions(&pack,item.payload_offset as usize)?{
                    let owners=NaughtyDogVm::particle_region_owners(&r);
                    if !owners.is_empty(){stage.particle_volumes.push((stage.regions.len(),origin,owners));}
                    stage.regions.push((r,[None;3]));
                }
            }
            assert!(stage.particle_volumes.iter().any(|(_,_,ids)|ids.contains(&sid(yes))),"{file} known authored birth");
            assert!(!stage.particle_volumes.iter().any(|(_,_,ids)|ids.contains(&sid(no))),"{file} scripted effect is not ambient");
            let active=stage.active_particle_spawners(glam::Vec3::from_array(eye));assert!(active.contains(&sid(yes)),"{file} ordinary camera missing {yes}: {}",active.len());
            assert!(stage.active_particle_spawners(glam::Vec3::splat(100000.)).is_empty(),"out of camera volumes");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_tanker_uses_scream_stream_at_prop_eff_frames()->Result<()>{
        let actor=installed_archive("tanker-prop-eff","actor27.psarc")?;
        let data=installed_archive("tanker-stream-names","dc1.psarc")?;
        let bank=installed_archive("tanker-external-grains","sound1/banks.psarc")?;
        let b=crate::sound::Bank::read("train-wreck-local",bank.open("train-wreck-local.bnk")?)?;
        let names=crate::sound::SoundTable::parse(&crate::game::ModuleSource::read(&data,"audio")?)?;
        for (pak,clip,frame,id,filename) in [
            ("wrk-exploding-tanker-b.pak",0xb6c036ca,0.,0x5dda3754,"wrk-tanker-explode-v2.xvag"),
            ("wrk-passenger-car-02.pak",0x16fd0cec,119.,0x5099118d,"wrk-tanker-explode-02.xvag")
        ]{
            let pack=crate::mesh::Loaded::read(actor.open(pak)?.as_ref(),PACKAGE_LIMIT)?;
            let t=crate::motion_sound::Tracks::read(&pack)?;
            assert!(t.explicit_frames(clip).contains(&(frame,id)));
            let e=&b.sounds[&names.names[&id]];
            assert!(e.tones.is_empty());assert_eq!(e.streams.len(),1);assert_eq!(e.streams[0].file,filename);
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_tanker_volume_binds_authored_inputs_and_frontloads_fireball_births()->Result<()>{
        let a=installed_archive("tanker-volume","dc1.psarc")?;
        let lib=crate::particle::Library::parse("part-trainwreck",&crate::game::ModuleSource::read(&a,"part-trainwreck")?)?;
        let files=installed_archive("tanker-volume-textures","pak22.psarc")?;
        let p=crate::mesh::Loaded::read(files.open("particle.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let d=p.directory.items.iter().find(|r|r.kind=="MATERIAL_TABLE_1").context("particle materials")?;
        let mat=crate::particle::materials(&p,d.payload_offset as usize)?;
        let smoke=lib.effects.values().find(|e|e.name=="igc-train-wreck-tanker-fire-a/volumeSmoke-emitter").context("volume smoke")?;
        let heat = lib.effects.values().find(|e|e.name=="fire-debris-med-tw/distortion-emitter").context("native heat emitter")?;
        assert_eq!(heat.pass_bucket,6);
        let hmat=&mat[&heat.material];
        let source=hmat.billow_source.context("regular heat source program and samplers")?;
        assert_eq!((source.color_slot,source.mask_slot,source.current_depth_unit,source.depth_blend),(1,2,11,0.5));
        assert_eq!((hmat.samplers[source.color_slot],hmat.samplers[source.mask_slot]),(0x109b97c8,0x646b0c0e));
        assert!(mat[&smoke.material].billow_source.is_none());
        let dust=lib.effects.values().find(|e|e.name=="igc-train-wreck-tanker-a-dust/blowOut-emitter").context("tanker blowout")?;
        let fireball=lib.effects.values().find(|e|e.name=="igc-train-wreck-tankerexplode-a/fireballOut-emitter").context("tanker fireball")?;
        assert!(mat[&fireball.material].forward_density_fog);
        assert!(!hmat.forward_density_fog && !mat[&smoke.material].forward_density_fog);
        assert!(mat[&fireball.material].tint_vertex_color && mat[&fireball.material].distorted.is_some());
        let pass=mat[&dust.material].wispy.as_ref().context("native ambient smoke")?;
        assert_eq!(pass.slots,[1,3,4,2]);assert_eq!(pass.warp,[0.75,0.75,-0.18,-0.30]);
        assert_eq!(pass.uv,[[1.25,1.25,0.,0.],[0.5,0.5,-0.1,0.2],[1.,1.,0.2,-0.5]]);
        assert!(crate::particle::shader_profile_mask(dust,1).is_some(),"VP phase input V5.x");
        let mut dc=crate::dc::Dc::default();
        dc.load(sid("render-settings"),&crate::game::ModuleSource::read(&a,"render-settings")?)?;
        let settings=crate::render_settings::read(&dc,0xf8cd5e96)?.context("train wreck pre-battle settings")?;
        assert_eq!(settings.snow_angles,[0.4,-0.1,0.6,1.]);
        assert_eq!(settings.snow_rim_irgb,[1.,0.5,0.5,0.5]);
        assert_eq!(settings.snow_scatter_irgb,[1.,0.5,0.5,0.5]);
        assert_eq!(settings.particle_ambient,[0.125,0.13,0.15]);
        // Original 7588D0 replay on this installed pre-battle record.
        let light=settings.particle_field_lighting().context("native forward fog bank")?;
        assert_eq!(light.range,[0.020018706,0.10009353,-0.00025,1.]);
        assert_eq!(light.floor_height,[-0.02,-1.]);
        assert_eq!(light.density,[0.45,0.55]);
        assert_eq!(light.fog_color,[0.05,0.11,0.2]);assert_eq!(light.fog_scatter_add,0.625);
        let post=settings.post_fog().context("distinct native post fog bank")?;
        assert_eq!(post.range,light.range);assert_eq!(post.floor_height,light.floor_height);
        assert_eq!(post.density,[0.45,0.55,0.71999997,0.28000003]);
        assert_eq!(post.remote_color,[0.3,0.56,1.]);assert_eq!(post.remote_density,0.3);
        assert_eq!(post.remote_range,[0.001501403,0.,-0.0009090909,1.2363636]);
        let mut gate=settings;gate.fog.multiplier=2.;
        assert_eq!(gate.post_fog().unwrap().density,[0.,1.,0.,1.]);
        assert_eq!(gate.post_fog().unwrap().remote_density,post.remote_density);
        let title=crate::render_settings::read(&dc,0xc26c65c1)?.context("menu temple settings")?.post_fog().context("title post fog bank")?;
        assert_eq!(title.remote_color,[0.32941,0.3098,0.24706]);assert_eq!(title.remote_density,0.9);
        assert!(smoke.shader_sources[1].is_none());
        let keys=crate::particle::shader_profile_mask(smoke,0b1101).context("native vx/heat/opacity")?;
        assert!(keys.windows(2).any(|p|p[0]!=p[1]));
        let v=mat[&smoke.material].volume.as_ref().context("volume program not recognized")?;
        assert_eq!(v.slots,[1,7,4,5,6,2,3]);
        assert!(!v.linear_heat);
        let out=lib.effects.values().find(|e|e.name=="igc-train-wreck-tankerexplode-a/smokeOut-emitter").context("tanker smokeOut")?;
        let lin=mat[&out.material].volume.as_ref().context("tanker FP151 source")?;
        assert!(lin.linear_heat && mat[&out.material].premultiplied_coverage);
        assert_eq!(lin.slots,[1,7,4,5,6,2,3]);assert_eq!(lin.params[5][0],4.05);assert_eq!(lin.params[0][3],0.);
        assert!(crate::particle::shader_profile_mask(out,0b1101).is_some());
        assert_eq!(v.uv[1],[1.,1.,-0.2,-2.]);
        assert_eq!(v.params[5][0],0.);assert!(v.params[4][2]>50. && v.params[3][0]<0.11);
        let pl=crate::particle::Placement{position:glam::Vec3::ZERO,rotation:glam::Quat::IDENTITY,color:[1.;3],alpha:1.,sprite_scale:1.,effect_scale:glam::Vec3::ONE};
        let (out_spec,_)=crate::particle::emitter(out,&out.name,&pl,None,crysirror_vfx::BlendMode::Premultiplied,0.25,1);
        let q=crate::particle::volume_material_children(out,&out_spec.spawn,out_spec.seed).context("finite FP151 geometry-independent shader child profiles")?;
        assert_eq!(q.len(),4);assert!((q[0].at(0.)[0]-q[3].at(0.)[0]).abs()>1.);
        for(id,c)in q.iter().enumerate(){
            let mut p=out.birth(crysirror_vfx::random_u32(out_spec.seed,id as u64,29) as u16);let j=59;
            let t=j as f32/(c.samples.len()-1) as f32;let age=t*c.duration;
            assert!((5. ..6.).contains(&c.duration));let mut off=0;let birth_time=out_spec.spawn.bursts.iter().find_map(|b|{off+=b.count;(off>id as u32).then_some(b.time)}).unwrap();
            out.run(&out.update,&mut p,crate::particle::Clock{age,effect_time:birth_time+age,dt:1./60.});
            for(i,src)in out.shader_sources.iter().enumerate(){let actual=match src.unwrap(){crate::particle::ColorSource::Constant(v)=>v,
                crate::particle::ColorSource::Attribute(x)=>p.attrs[x],crate::particle::ColorSource::Ramp(x)=>out.ramps[x].cull_vertex(t,&p.attrs)};
                assert!((actual-c.at(age)[i]).abs()<0.00002);}
        }
        let master=lib.effects.values().find(|e|e.name=="igc-train-wreck-tankerexplode-a/blastMaster-emitter").context("master")?;
        let (flash,_)=crate::particle::emitter(master,"flash",&pl,None,crysirror_vfx::BlendMode::Additive,0.,1);
        assert_eq!(flash.spawn.bursts,vec![crysirror_vfx::Burst{time:0.1,count:3}]);assert!(!flash.spawn.looping);
        for (n,t0,t1) in [("fireballOut",0.02,0.32),("fireballUp",0.01,0.16)]{
            let id=format!("igc-train-wreck-tankerexplode-a/{n}-emitter");
            let e=lib.effects.values().find(|e|e.name==id).context("fireball")?;
            let (x,_)=crate::particle::emitter(e,&id,&pl,None,crysirror_vfx::BlendMode::Additive,0.,1);
            assert_eq!(x.spawn.bursts.len(),16,"{id}"); assert!(!x.spawn.looping);
            let crysirror_vfx::SpawnShape::ScheduledBoxes{births}=&x.initialize.shape else {anyhow::bail!("frozen birth volume {id}")};
            assert_eq!(births.len(),16);assert!(births.last().unwrap().offset[2]>if n=="fireballUp"{3.3}else{1.6});
            let per=crate::particle::density_children(e,&pl,&x.spawn,x.seed).context("per-child tint/threshold/UV")?;
            assert_eq!(per.len(),16);
            let mine=&per[3]; let j=17; let age=j as f32/(mine.samples.len()-1) as f32*mine.lifetime;
            let mut real=e.birth(crysirror_vfx::random_u32(x.seed,3,29) as u16);
            e.run(&e.update,&mut real,crate::particle::Clock{age,effect_time:x.spawn.bursts[3].time+age,dt:1./60.});
            assert!((mine.samples[j][3]-real.attrs[e.slot("alpha").unwrap()]).abs()<1e-5);
            assert!((mine.samples[j][4]-real.attrs[e.slot("scaleX").unwrap()]).abs()<1e-5);
            for lane in 0..4{let Some(crate::particle::ColorSource::Ramp(index))=e.shader_sources[lane] else {anyhow::bail!("native flame shader lane {lane}")};
                let r=&e.ramps[index];let value=r.cull_vertex(age/mine.lifetime,&real.attrs);
                assert!((value-mine.samples[j][6+lane]).abs()<1e-5);
            }
            // Installed emitter bytecode with seed 2 produces two negative
            // phases at birth. Expected V5 was obtained with the original SPU
            // shader-attribute generator using those exact unmodified inputs.
            let mut born=e.birth(2);e.run(&e.update,&mut born,crate::particle::Clock{age:0.,effect_time:0.,dt:1./60.});
            assert!(born.attrs[11]<0. && born.attrs[12]<0.);
            let expected=if n=="fireballOut"{[0.,0.9228515625,0.,1.]}else{[0.,2.19921875,0.,1.]};
            for (lane, native) in e.shader_sources.iter().zip(expected) {
                let Some(crate::particle::ColorSource::Ramp(ix))=lane else {anyhow::bail!("missing native V5 ramp")};
                assert!((e.ramps[*ix].cull_vertex(0.,&born.attrs)-native).abs()<0.002, "{id} {lane:?}");
            }
            let motion=x.initialize.volume_motion.as_ref().context("native volume launch")?;
            if n=="fireballOut"{
                assert_eq!((motion.direction,motion.directional,motion.horizontal,motion.upward,motion.jitter),([0.,1.,0.],1.,3.8,0.,1.));
                let compiled=x.compile(&Default::default())?;
                for i in 0..16{
                    let p=crysirror_vfx::spawn_particle(&compiled,i,glam::Mat4::IDENTITY.to_cols_array_2d())?;
                    let pos=glam::Vec3::from(p.position)-glam::Vec3::from(births[i as usize].offset);
                    let hori=glam::Vec3::new(pos.x,0.,pos.z).normalize();
                    let vel=glam::Quat::from_array(motion.rotation).inverse()*glam::Vec3::from(p.velocity);
                    assert!((0.50..=1.50).contains(&vel.y) && (3.30..=4.30).contains(&vel.dot(hori)));
                    assert!(vel.dot(glam::Vec3::Y.cross(hori)).abs()<1e-5,"horizontal velocity is radial");
                }
            }else{assert_eq!((motion.directional,motion.radial,motion.horizontal),(6.,0.2,0.));}
            // The reference was evaluated on the real SPU instruction blocks with fixed seed/bounds.
            let (p1,v1)=crysirror_vfx::sample_volume_motion(motion,glam::vec3(2.,3.,5.),73);
            let (rp,rv)=if n=="fireballUp"{(glam::vec3(0.70252324,-1.04515743,0.01229225),glam::vec3(-0.70449728,1.04809415,4.14892817))}
                else{(glam::vec3(0.50261218,-0.00879435,-0.03158568),glam::vec3(3.54917836,0.22304127,0.69354248))};
            assert!((p1-rp).abs().max_element()<1e-5);
            assert!((v1-rv).abs().max_element()<1e-5);

            let half0=births[0].half_extent[0];let half1=births.last().unwrap().half_extent[0];
            assert!(if n=="fireballUp"{half1<half0}else{half1>half0});
            assert!((x.spawn.bursts[0].time-t0).abs()<1e-6);
            assert!((x.spawn.bursts.last().unwrap().time-t1).abs()<1e-6);
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_tanker_prefire_is_root_process_independent_of_director_blast()->Result<()> {
        let files=installed_archive("tanker-sustained-fire","pak22.psarc")?;
        let p=crate::mesh::Loaded::read(files.open("train-wreck-a-fg-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let records:Vec<_>=p.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP")
            .flat_map(|g|scene::spawner_records(&p,g.payload_offset as usize).unwrap()).collect();
        for n in [2,6,7,8,9,11] {
            let r=records.iter().find(|r|r.name==format!("fx-fire-tanker-{n}")).context("prefire spawner")?;
            assert!(NaughtyDogVm::automatic_particle_root(r) && r.flags==0 && r.parent.is_none());
        }
        for n in 2..=4 {
            let r=records.iter().find(|r|r.name==format!("fx-igc-tankerexplosion-{n}")).context("blast spawner")?;
            assert!(!NaughtyDogVm::automatic_particle_root(r));
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_tanker_explosion_spawners_are_director_births_not_scene_loads()->Result<()>{
        let files=installed_archive("tanker-script-partspawner","pak22.psarc")?;
        let pack=crate::mesh::Loaded::read(files.open("train-wreck-a-fg-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let mut stage=Stage::default();
        for item in pack.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP"){
            for s in scene::spawner_records(&pack,item.payload_offset as usize)? {stage.spawners.insert(sid(&s.name),s);}
        }
        let names=["fx-igc-tankerexplosion-2","fx-igc-tankerexplosion-3","fx-igc-tankerexplosion-4"];
        for name in names{
            let id=sid(name);let s=&stage.spawners[&id];
            assert_eq!(s.process_type,sid("PartSpawner"));assert_ne!(s.flags&NO_AUTO_BIRTH,0);
            assert!(s.properties.iter().any(|(k,v)|*k==sid("particle-group") && matches!(v,crate::ss::Property::Str(_))));
            stage.visible.insert(id); // spatial template, not a spawned process
            assert!(!World::object_spawned(&stage,id));
            assert!(World::spawn(&mut stage,id)); assert!(stage.script_part_spawners.contains(&id));assert!(World::object_spawned(&stage,id));
            assert!(World::kill(&mut stage,id)); assert!(!World::object_spawned(&stage,id));
        }
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_train_shadow_proxy_retains_its_triangles_but_is_not_a_colour_subset() -> Result<()> {
        let a=installed_archive("train-shadow-subset","actor27.psarc")?;
        let r=a.open("train-wreck-car-b.pak")?;
        let p=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let mut meshes=scene::meshes_of(&p,&p.directory)?;
        scene::place_art_group(&mut meshes);
        let raw:Vec<_>=meshes.iter().flat_map(|m|&m.groups).filter(|g|g.material.name=="general/ik-only/shadowblocker").collect();
        assert_eq!(raw.len(),1);
        assert_eq!(raw[0].draw_flags,0x800);
        assert_eq!(raw[0].fragments,179..180);
        let doc=scene::document_lit("train-wreck-car-b",&meshes,r.as_ref(),&p.directory,64,None,None)?;
        let marked:Vec<_>=doc.materials.iter().filter(|m|m.engine.as_ref().is_some_and(|e|e.shadow_only)).collect();
        assert_eq!(marked.len(),1);assert_eq!(marked[0].name,raw[0].material.name);
        assert!(doc.meshes.iter().flat_map(|(_,primitives)|primitives).any(|q|
            q.material.and_then(|i|doc.materials.get(i)).is_some_and(|m|m.name==marked[0].name)&&!q.indices.is_empty()));
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_tanker_particle_map_is_a_local_light_not_a_white_sprite()->Result<()> {
        let a=installed_archive("particle-light-map","dc1.psarc")?;
        let module="part-trainwreck";
        let lib=crate::particle::Library::parse(module,&crate::game::ModuleSource::read(&a,module)?)?;
        let e=lib.effects.values().find(|e|e.name=="igc-train-wreck-tankerexplode-a/light-emitter").context("tanker explosion light")?;
        assert!(e.stationary_light()); assert_eq!(e.light_map,Some([0,1,2,9,10,11,12]));
        let seed=1432; let mut peak=0f32;
        assert!((e.stationary_child_lifespan(seed)-1.8).abs()<1e-4);
        let module="particle-u2-gameparts";
        let common=crate::particle::Library::parse(module,&crate::game::ModuleSource::read(&a,module)?)?;
        let flicker=common.effects.values().find(|e|e.name=="light-fire-flicker/light-emitter").context("common flicker")?;
        assert!(flicker.stationary_light());assert!(flicker.stationary_child_lifespan(seed)<0.);
        assert!(!flicker.emission_span().1 && flicker.emission_span().0<2.);
        let (_,color,radius)=flicker.light_sample(seed,19.,0.016,[1.;3],1.).unwrap();assert!(color[0]>1. && radius>0.);
        for age in [0.,0.1,0.2,0.4,0.6,1.,1.3,1.6,1.8] {
            let mut raw=e.birth(seed); e.run(&e.update,&mut raw,crate::particle::Clock{age,effect_time:age,dt:1./60.});
            let (pos,rgb,radius)=e.light_sample(seed,age,1./60.,[1.,0.5,1.],1.).unwrap();
            assert_eq!(pos,[raw.attrs[0],raw.attrs[1],raw.attrs[2]]);
            assert_eq!(rgb,[raw.attrs[9],0.5*raw.attrs[10],raw.attrs[11]].map(|v|v.max(0.)));
            assert_eq!(radius,(raw.attrs[12]*0.5).max(0.));peak=peak.max(rgb[0]);
        }
        assert!(peak>5.);let smoke=lib.effects.values().find(|e|e.name=="igc-train-wreck-tanker-fire-a/volumeSmoke-emitter").unwrap();assert!(!smoke.stationary_light());Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_boulder_carries_native_rock_snow_thresholds_through_glb()->Result<()> {
        let a=installed_archive("train-snow-boulder","pak22.psarc")?;
        let r=a.open("train-wreck-a.pak")?;
        let p=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let mut meshes=scene::meshes_of(&p,&p.directory)?;
        meshes.retain(|m| m.groups.iter().any(|g|g.material.name.contains("trnwrk-snow-boulder-med/default")));
        let doc=scene::document_lit("boulder",&meshes,r.as_ref(),&p.directory,16,None,None)?;
        let check=|mat:&crysirror_scene::effect::ShaderEffect|->Result<()> {
            let (mode,q)=mat.uniforms(); anyhow::ensure!((mode==8. || mode==9.) && q[1][3]==1. && q[2][3]==2. && q[3]==[0.63,0.83,0.39,0.71],"wrong boulder uniforms: {mat:?} {mode} {q:?}"); Ok(())
        };
        let m=doc.materials.iter().find(|m|m.name.ends_with("trnwrk-snow-boulder-med/default")).context("authored boulder")?;
        check(m.engine.as_ref().and_then(|e|e.effect.as_ref()).context("original rock-snow effect")?)?;
        let public=crysirror_asset::pbr::load_geometry(&doc.to_glb()?, |_|anyhow::bail!("unexpected external texture"))?;
        let mut modes=std::collections::BTreeSet::new();
        for (j,m) in doc.materials.iter().enumerate().filter(|(_,m)|m.name.ends_with("trnwrk-snow-boulder-med/default")) {
            let e=public.materials.get(j).and_then(|e|e.effect.as_ref()).context("public rock-snow effect")?;
            check(e)?;check(m.engine.as_ref().and_then(|m|m.effect.as_ref()).unwrap())?;modes.insert(e.uniforms().0 as u8);
        }
        anyhow::ensure!(modes==[8].into(),"all authored installed boulders have placed lighting: {modes:?}");
        // A missing per-vertex stream remains the ordinary dynamic path; never
        // invent another placement's irradiance as a fallback.
        let mut missing=meshes.into_iter().next().context("boulder prototype")?;
        missing.light_ids.clear();missing.light_palettes.clear();
        for f in &mut missing.fragments {f.placed_light.clear();}
        let fallback=scene::document_lit("boulder-missing",&[missing],r.as_ref(),&p.directory,16,None,None)?;
        let fallback=fallback.materials.iter().find(|m|m.name.ends_with("trnwrk-snow-boulder-med/default"))
            .and_then(|m|m.engine.as_ref()?.effect.as_ref()).context("dynamic boulder")?;
        check(fallback)?;assert_eq!(fallback.uniforms().0,9.);Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_snow_instances_keep_their_own_irradiance_and_sun_visibility() -> Result<()> {
        let a=installed_archive("train-placed-bake","pak22.psarc")?;
        let r=a.open("train-wreck-a.pak")?;
        let p=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let m=scene::meshes_of(&p,&p.directory)?.into_iter().nth(30).context("boulder prototype 30")?;
        assert_eq!(m.instances.len(),10);
        let receiver=m.groups.iter().find(|g|g.material.name.ends_with("trnwrk-snow-boulder-med/default")).context("boulder receiver")?;
        assert!(receiver.material.angular_snow && receiver.material.screen_local_diffuse);
        assert_eq!(m.fragments[0].positions.len(),234);
        let doc=scene::document_lit("boulder",std::slice::from_ref(&m),r.as_ref(),&p.directory,16,None,None)?;
        assert_eq!(doc.roots.len(),10);
        let light=doc.materials.iter().find(|m|m.name.ends_with("trnwrk-snow-boulder-med/default"))
           .and_then(|m|m.engine.as_ref()?.effect.as_ref()).context("baked angular receiver")?.uniforms();
        assert_eq!((light.0,light.1[0][3],light.1[2][3]),(8.,1.,2.));
        let geometry=|i:usize| doc.nodes[doc.nodes[doc.roots[i]].children[0]].mesh.unwrap();
        assert_ne!(geometry(3),geometry(9));
        let f=&doc.meshes[geometry(9)].1[0];let other=&doc.meshes[geometry(3)].1[0];
        assert_eq!(f.positions,other.positions);assert_eq!(f.indices,other.indices);
        assert_eq!(f.aux.len(),234);assert_eq!(f.baked_sun.len(),234);
        for (i,expected) in [(3,[0.019,0.028,0.050,0.0]),(9,[0.045,0.068,0.122,1.0])] {
            let l=&m.light_palettes[m.light_ids[i]][0];let prim=&doc.meshes[geometry(i)].1[0];
            for (k,want) in expected.into_iter().enumerate(){
                let mut q=l.iter().map(|v|v[k]).collect::<Vec<_>>();q.sort_unstable_by(f32::total_cmp);
                let median=(q[116]+q[117])*0.5;
                assert!((median-want).abs()<0.003,"instance {i}, channel {k}: {median} vs {want}");
            }
            for ((rgb,sun),original) in prim.aux.iter().zip(&prim.baked_sun).zip(l){
                for k in 0..3 {assert!((rgb[k]-original[k]*std::f32::consts::PI).abs()<1e-6);}
                assert_eq!(sun[0],original[3]);
            }
        }
        assert!(f.aux.iter().zip(&other.aux).all(|(a,b)|a[3]==b[3]));
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_boxcar_local_light_uses_accumulated_diffuse_without_a_second_brdf()->Result<()>{
        let a=installed_archive("train-boxcar-receives-local-diffuse","actor27.psarc")?;
        let src=crysirror_core::service::MemoryAssetReader(read_all(a.open("wrk-box-car-01.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let p=crate::mesh::Loaded::read(&src,PACKAGE_LIMIT)?;
        let mut meshes=scene::meshes_of(&p,&p.directory)?;
        let target="levels/train-wreck/trnwrk-cars/boxcar/trnwrk-boxcar-01-lod1-tex/default";
        let g=meshes[1].groups.iter().find(|g|g.material.name==target).context("actual LOD1 car")?;
        assert!(g.material.screen_local_diffuse && g.material.uses_actor_light_buffers);
        let g_normal=g.material.local_normal;
        assert!(meshes.iter().flat_map(|m|&m.groups).any(|g|!g.material.screen_local_diffuse));
        scene::place_art_group(&mut meshes);
        let doc=scene::document_lit("wreck-train",&meshes,&src,&p.directory,16,None,None)?;
        let mat=doc.materials.iter().find(|v|v.name==target).context("exported boxcar")?.engine.as_ref().context("engine material")?;
        assert!(matches!(mat.effect,Some(crysirror_scene::effect::ShaderEffect::ScreenLocalDiffuse{normal_exponent:8.})));
        assert_eq!(g_normal,Some([0x7e3082c7,0x7edc34f5]));
        assert!(mat.normal_texture.is_some() && mat.opacity_texture.is_some());
        assert!(mat.base_color_texture.is_some());
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_snow_wreck_marks_only_the_shadow_subset_of_the_boxcar_proxy()->Result<()> {
        let a=installed_archive("train-snow-shadow-subsets","pak22.psarc")?;
        let r=a.open("train-wreck-a.pak")?;
        let p=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let meshes=scene::meshes_of(&p,&p.directory)?;
        let m=&meshes[56];
        let name="general/shadowblocker/shadowblocker";
        let flags:Vec<_>=m.groups.iter().filter(|g|g.material.name==name).map(|g|g.draw_flags).collect();
        assert_eq!(flags,[0x5800,0x4000]);
        let doc=scene::document_lit("train-wreck-a",std::slice::from_ref(m),r.as_ref(),&p.directory,32,None,None)?;
        let flags:Vec<_>=doc.materials.iter().filter(|m|m.name==name)
            .map(|m|m.engine.as_ref().is_some_and(|e|e.shadow_only)).collect();
        assert_eq!(flags,[true,false]);
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_gate_uses_class_tag_default_and_instance_override_separately()->Result<()>{
        let src=installed_archive("cattle-tag-defaults","dc1.psarc")?;
        let files=installed_archive("cattle-tag-defaults","pak22.psarc")?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        rt.dc.load(sid("ss-global"),&read_all(src.open("ss-global.bin")?.as_ref(),PACKAGE_LIMIT)?)?;
        let pak=crate::mesh::Loaded::read(files.open("train-wreck-a-fg-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let mut s=Stage::default();for item in pak.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP"){
            for record in scene::spawner_records(&pak,item.payload_offset as usize)?{
                s.spawners.insert(sid(&record.name),record);
            }
        }
        let owner=sid("cattle-car-exit-1");
        let gate=rt.spawn(owner,sid("kickable-gate"),Some(owner))?;
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"tag-boolean",&[0x902e1bd4])?,1);
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"tag-symbol",&[0xd2bf7cf2])?,sid("self"));
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"tag-symbol",&[0xca132033])?,sid("cattle-car-exit-lock-1"));
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"tag-specified?",&[0x902e1bd4])?,1);
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"tag-specified?",&[0x1b2b3b4b])?,0);
        rt.call_in_process_for_test(&mut s,Some(gate),"set-boolean",&[sid("ready"),0xffff,sid("self")])?;
        assert_eq!(rt.inner.procs[gate].vars[&sid("ready")],1);
        assert_eq!(rt.call_in_process_for_test(&mut s,Some(gate),"wait-boolean",&[sid("ready"),0xffff])?,0);
        assert!(!rt.inner.procs[gate].vars.contains_key(&0x902e1bd4));
        Ok(())
    }

    #[test]
    fn native_foreground_contact_retains_nearest_owner_and_world_occlusion(){
        use glam::{vec3,Mat4};
        let tri=|z|crate::collision::Triangle{vertices:[vec3(-1.,-1.,z),vec3(1.,-1.,z),vec3(0.,1.,z)],pat:0};
        let mut g=Ground::default();g.add_collision(&[tri(2.)]);
        for (id,z) in [(23,1.),(24,3.)]{g.add_body_collision(id,&[tri(z)],&[],Mat4::IDENTITY.to_cols_array(),true);}
        g.prepare();let line=|g:&Ground|g.raycast_owned([0.;3],[0.,0.,4.]).unwrap();
        assert_eq!(line(&g).0,Some(23));
        g.enable_body(23,false);let (o,h)=line(&g);assert_eq!(o,None);assert!((h.t-0.5).abs()<1e-6);
        assert!(g.raycast_owned([4.,0.,0.],[4.,0.,4.]).is_none());
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_cattle_interior_follow_is_a_profile_not_a_world_camera()->Result<()>{
        let ar=installed_archive("train-cattle-follow","pak22.psarc")?;
        let pak=crate::mesh::Loaded::read(ar.open("train-wreck-a-fg-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let cam=pak.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP")
            .flat_map(|it|scene::spawner_records(&pak,it.payload_offset as usize).unwrap())
            .find(|c|c.name=="cam-follow-tight-1").context("follow owner")?;
        let id=sid(&cam.name);
        let mut stage=Stage::default();stage.spawners.insert(id,cam);
        stage.camera_view=Some(([12.,-2.,10.],[0.,0.,1.],[0.,1.,0.],45.));
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        rt.call_for_test(&mut stage,"camera-enable",&[id,sid("follow"),2f32.to_bits(),12])?;
        assert_eq!(stage.camera,Some(id));assert_eq!(stage.named_follow,Some((Some(2.5),Some(90.))));
        assert!(stage.camera_transition.is_some());
        let src=stage.follow_settings(crate::camera_settings::CameraSettings::default());
        assert_eq!((src.distance,src.fov_h),(2.5,90.));
        rt.call_for_test(&mut stage,"camera-fade-out",&[id,2f32.to_bits()])?;
        assert!(stage.camera.is_none() && stage.named_follow.is_none());
        assert!(stage.camera_transition.is_some_and(|t| t.source.is_none()));
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_semi_fixed_train_camera_projects_on_authored_axes_and_tracks_actor()->Result<()>{
        use glam::{Quat,Vec3};
        let ar=installed_archive("train-camera-semi-fixed","pak22.psarc")?;
        let a=ar.open("train-wreck-climb-fg-ingame10.pak")?;
        let pak=crate::mesh::Loaded::read(a.as_ref(),PACKAGE_LIMIT)?;
        let cam=pak.directory.items.iter().filter(|f|f.kind=="SPAWNER_GROUP")
            .flat_map(|f|scene::spawner_records(&pak,f.payload_offset as usize).unwrap())
            .find(|c| c.name=="cam-backside-bottom-1").context("camera missing")?;
        let pos=Vec3::from(cam.position);let rot=Quat::from_array(cam.rotation).normalize();
        let actor=Vec3::new(11.53,-19.27,-2.24);
        let target=actor+rot*Vec3::new(0.,2.,0.);
        let axis=rot*Vec3::X; // real 'yz': remove only normal to its plane
        let projected=target-axis*axis.dot(target-pos);
        let expect=projected+rot*Vec3::new(3.,-4.,-3.5);
        let id=sid(&cam.name);
        let mut stage=Stage::default();
        stage.spawners.insert(id,cam);stage.semi_fixed_camera(id,0.);
        let semi=stage.camera_semi.context("wrong controller")?;
        let settings=crate::camera_settings::CameraSettings::default();
        let a=semi.sample(actor,&settings).unwrap();
        assert!(a.pos.distance(expect)<1e-4);assert!((a.hfov-100.).abs()<1e-4);
        assert!((a.rot*Vec3::Z).dot((target-expect).normalize())>0.99999);
        let b=semi.sample(actor+axis,&settings).unwrap();assert!(b.pos.distance(a.pos)<1e-4);
        let b=semi.sample(actor+rot*Vec3::Y,&settings).unwrap();assert!(b.pos.distance(a.pos+rot*Vec3::Y)<1e-4);
        stage.camera_disable(None);assert!(stage.camera_semi.is_none());Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_train_camera_is_six_ordered_locators_on_the_moving_car() -> Result<()> {
        use crate::camera_rail::{self as rail, Lens};
        let a=installed_archive("train-camera-rail","pak22.psarc")?;
        let r=a.open("train-wreck-climb-fg-ingame10.pak")?;
        let pak=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let mut stage=Stage::default();
        for group in pak.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP"){
            for cam in scene::spawner_records(&pak,group.payload_offset as usize)? {
                stage.spawners.insert(sid(&cam.name),cam);
            }
        }
        let path=0xabcb4e5d;
        for spline in crate::nav::splines(&pak,&pak.directory)? {stage.splines.insert(spline.id,spline);}
        assert!(!stage.spawners.contains_key(&path)); // this is a rail symbol, not an entity
        stage.camera_rail(path,rail::FOLLOW,0.,0.3,10.);
        let q=stage.camera_rail.as_ref().context("rail not resolved")?;
        assert_eq!(q.keys.iter().map(|k|k.ordinal).collect::<Vec<_>>(),[0,1,2,3,4,5]);
        for (i,k) in q.keys.iter().enumerate(){
            assert_eq!(stage.spawners[&k.id].name,format!("cam-backside-bottom2-{i}"));
            assert_eq!(stage.spawners[&k.id].parent.as_deref(),Some("train-wreck-car-b-1"));
        }
        let spine=&stage.splines[&path];
        assert_eq!(spine.parent,Some(sid("train-wreck-car-b-1")));
        let sample=|j:usize|{
            let mut r=q.clone();
            let lens=|k:&rail::Key|{let src=&stage.spawners[&k.id];Some(Lens{pos:src.position.into(),rot:glam::Quat::from_array(src.rotation).normalize(),hfov:k.hfov})};
            let out=r.sample(spine,spine.points[j],1./60.,lens).unwrap();
            let expected=lens(&q.keys[j]).unwrap();
            assert!(out.pos.distance(expected.pos)<0.04,"node {j}: {:?} != {:?}",out.pos,expected.pos);
            assert!(out.rot.dot(expected.rot).abs()>0.999);
            assert!((out.hfov-expected.hfov).abs()<0.1);
            out.pos
        };
        let p0=sample(0); let p5=sample(5); assert!(p0.distance(p5)>3.);
        stage.camera_disable(None);
        assert!(stage.camera_rail.is_none());
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires installed Uncharted 2 disc"]
    fn installed_courtyard_materials_keep_native_water_targets() -> Result<()> {
        let a=installed_archive("courtyard-river","pak22.psarc")?;
        let r=a.open("sham-courtyard.pak")?;
        let p=crate::mesh::Loaded::read(r.as_ref(),PACKAGE_LIMIT)?;
        let modules=installed_archive("court-river-params","dc1.psarc")?;
        let profiles=crate::game::ModuleSource::read(&modules,"water-parameters")?;
        let mut state=crate::water_program::State::default();
        let mut packages=vec![];let mut uploads=0;
        let ids=state.load(&p,r.as_ref(),||Ok(profiles),|b|{
            if let Ok((pr,_))=crysirror_scene::program::decode_package(b){
                let count=pr.vertex_count;assert_eq!(pr.streams[0].stride,if count==45{80}else{84});
                for source in [&pr.vertex,&pr.fragment]{
                    let m=naga::front::wgsl::parse_str(source)
                        .map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(source)))?;
                    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::all())
                        .validate(&m).map_err(|e|anyhow::anyhow!("{}",e.emit_to_string(source)))?;
                }
                packages.push(pr.vertex_count);
            }
            uploads+=1;Ok(format!("courtyard-water-{uploads}"))
        })?;
        assert_eq!(ids,[448,447,449]);assert_eq!(packages,[246,164,45]);
        let cam=json!({"eye":[0.,1.,3.],"target":[0.,0.,0.],"up":[0.,1.,0.],"fov_y_degrees":60.,"near":0.1,"far":1000.});
        let mut draws=vec![];state.update(1.,None,&cam,[1280,720],&mut 0,&mut draws)?;
        assert_eq!(draws.len(),3);
        for (i,c) in draws.iter().enumerate(){
            let spec=&c["entity"]["geometry"]["program"];
            let object=spec.as_object().and_then(|x|x.get("state")).unwrap_or(&c["entity"]["geometry"]["state"]);
            assert_eq!(object["write_mask"].as_u64(),Some(if i<2{15}else{7}),"{c}");
        } Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_courtyard_spawn_is_not_submerged_in_remote_water_geometry() -> Result<()> {
        let a=installed_archive("courtyard-water","pak22.psarc")?;
        let source=crysirror_core::service::MemoryAssetReader(read_all(a.open("sham-courtyard.pak")?.as_ref(),PACKAGE_LIMIT)?.into());
        let directory=Directory::read(&source)?;
        let pak=crate::mesh::Loaded::read(&source,PACKAGE_LIMIT)?;
        let water=crate::water::bodies(&pak,&directory)?;
        assert_eq!(water.len(),3);
        let spawn=glam::vec3(3.824161,-5.099148,-14.805710);
        assert!(water.iter().all(|w|w.max.y < -27.));
        assert!(water.iter().all(|w|w.surface(spawn.x,spawn.z).is_none()));
        // Tile corner in the original, flat third basin (not the bounding box corner).
        assert!((water[2].surface(3.56545,-18.05530).context("basin vertex")?+27.1422).abs()<0.01);
        assert!(crate::water::surface_at(&water,spawn).is_none());
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_clothing_and_skin_are_not_metal_surfaces() -> Result<()> {
        let archive = installed_archive("hero-cloth", "actor27.psarc")?;
        let source = crysirror_core::service::MemoryAssetReader(read_all(archive.open("hero-parka.pak")?.as_ref(), PACKAGE_LIMIT)?.into());
        let directory = Directory::read(&source)?;
        let pak = crate::mesh::Loaded::read(&source, PACKAGE_LIMIT)?;
        let meshes = scene::meshes_of(&pak,&directory)?;
        let doc = scene::document_lit("hero-parka", &meshes,&source,&directory,32,None,None)?;
        for (part,metal) in [("hero-parka-cloth/",0.),("hero-parka-cloth-jeans/",0.),("hero-parka-cloth-pants/",0.),
                            ("hero-head/",0.),("hero-arms/",0.),("hero-parka-metal/",0.45)] {
            let m = doc.materials.iter().find(|m| m.name.contains(part)).context("authored surface")?.engine.as_ref().context("engine surface")?;
            assert!((m.metallic_factor-metal).abs() < 1e-4, "{part}: {}",m.metallic_factor);
            if metal==0. {
                let local = matches!(m.effect, Some(crysirror_scene::effect::ShaderEffect::MaskedLocalGloss { strength, .. }) if strength > 0.);
                assert!((local || m.specular_factor > 0.) && m.specular_texture.is_some(), "lost masked highlight: {part}");
            }
        }
        Ok(())
    }

    #[test]
    fn joint_bodies_keep_their_own_climb_links_and_follow_the_mesh_pose() {
        use crate::collision::{Edge, FeatureDb, Object, Triangle, EDGE_CAN_HANG};
        use glam::{Mat4, Vec3};
        let edge = Edge { p0: Vec3::ZERO, p1: Vec3::X, n0: Vec3::Y, n1: Vec3::Z, prev: None, next: Some(1), flags: EDGE_CAN_HANG };
        let triangle = Triangle { vertices: [Vec3::ZERO, Vec3::Z, Vec3::X], pat: 0 };
        let object = |joint| Object { attachments:vec![],render_joint:None,mass_frame:None, motion_type:None, joint, triangles: vec![triangle], features: FeatureDb { edges: vec![edge, Edge { prev: Some(0), next: None, ..edge }], ..FeatureDb::default() } };
        let mut ground = Ground::default();
        let entity = Mat4::from_translation(Vec3::new(4., 0., 1.));
        ground.add_art_collision(17, &[object(None), object(Some(0))], entity.to_cols_array(), true);
        let joint = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(0.5), Vec3::Y * 2.);
        ground.pose_body(17, &[joint]);
        let fixed = ground.edge(Some(17), 0).unwrap();
        let moving = ground.edge(Some(17), 2).unwrap();
        assert_eq!((fixed.next, moving.next, ground.edge(Some(17), 3).unwrap().prev), (Some(1), Some(3), Some(2)));
        assert_eq!(fixed.p0, entity.transform_point3(Vec3::ZERO));
        assert!(moving.p1.distance((entity * joint).transform_point3(Vec3::X)) < 1e-5);
        assert!(moving.n1.distance(joint.transform_vector3(Vec3::Z)) < 1e-5);
        let probe = (entity * joint).transform_point3(Vec3::new(0.2, 0., 0.2));
        let (height, Some(contact)) = ground.contact_at(probe.x, probe.z, 3.).unwrap() else { panic!("expected moving platform") };
        assert_eq!(height, 2.);
        assert_eq!(contact.entity, 17);
        let previous = ground.support_transform(contact).unwrap();
        let fixed_contact = ground.contact_at(4.1, 1.1, 1.).unwrap().1.unwrap();
        let offset = Mat4::from_translation(Vec3::X * 0.75);
        ground.pose_body(17, &[offset * joint]);
        let carried = (ground.support_transform(contact).unwrap() * previous.inverse()).transform_point3(probe);
        assert!(carried.distance(probe + Vec3::X * 0.75) < 1e-5);
        assert_eq!(ground.support_transform(fixed_contact), Some(entity));
        ground.pose_body(17, &[joint]);
        assert_eq!(ground.edge(Some(17), 2), Some(moving));
        ground.move_body(17, Mat4::IDENTITY.to_cols_array());
        assert_eq!(ground.edge(Some(17), 2).unwrap().p0, Vec3::Y * 2.);
    }

    #[cfg(feature = "runtime")]
    fn installed_archive(name: &str, archive: &str) -> Result<ArchiveMount> {
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let dir = std::path::Path::new(&root).join("PS3_GAME/USRDIR/build/main");
        let writable = std::env::temp_dir().join(format!("crysirror-actor-{name}-{}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&dir, &writable)?;
        vfs.register(CLIENT, "naughty-dog", name)?;
        let mut ctx = DecodeContext::new(CLIENT);
        ctx.limits.max_entry_size = PACKAGE_LIMIT;
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let reader = vfs.storage(CLIENT)?.open_asset(&VfsPath::new(Mount::Asset, archive)?)?;
        let (_, archive) = registry.open(reader, Some("sony/psarc"), &ctx)?;
        ArchiveMount::new(archive, ctx)
    }

    #[test]
    fn live_cast_names_resolve_independently_of_render_visibility() {
        let mut stage = Stage::default();
        let (role, actor) = (sid("chloe"), sid("continue-ally-example"));
        stage.entities.insert(actor, vec![17]);
        stage.agents.party_roles.insert(role, actor);
        stage.party_spawners.insert(actor);
        assert!(stage.object_spawned(role));
        assert!(!stage.object_spawned(sid("elena")));
        assert!(!stage.object_spawned(sid("player")));
        stage.player_locator = Some(([0.; 3], glam::Quat::IDENTITY.to_array()));
        assert!(stage.object_spawned(sid("player")));
        stage.set_visible(role, true);
        stage.set_visible(role, false);
        assert!(stage.object_spawned(role));
        assert!(stage.kill(role));
        assert!(!stage.object_spawned(role));
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_gompa_and_stairwell_camera_regions_request_original_sky() -> Result<()>{
        let a=installed_archive("weather-sky-regions","pak22.psarc")?;
        let load=|n:&str|crate::mesh::Loaded::read(a.open(n)?.as_ref(),PACKAGE_LIMIT);
        for (world,start,eye,region,sky) in [
            ("world-gompa-ingame10.pak","gompa-main-b-3-ingame10.pak",[149.950,59.233,-255.732],"level-load-gompa-main-6","sky-gompa-main"),
            ("world-warzone-ingame10.pak","war-rooftops-stairwell-ingame10.pak",[-48.181,2.935,-275.623],"regionshape-3687","sky-warzone-wide")
        ]{
            let (world,start)=(load(world)?,load(start)?);
            let at=world.directory.items.iter().find(|i|i.kind=="REGION_TREE").context("world region tree")?.payload_offset as usize;
            let r=crate::trigger::regions(&world,at)?.into_iter().find(|r|r.name==region).context("target region")?;
            let p=glam::Vec3::from(eye)+crate::region::package_origin(&start)?-crate::region::package_origin(&world)?;
            assert!(r.categories.contains(&sid("camera"))&&r.contains_local(p));
            let plan=crate::region::load_regions(&world,at)?.into_iter().find(|q|q.name==region).context("streaming metadata")?;
            assert!(crate::region::levels(&plan,2).0.iter().any(|n|n==sky));
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_hurt_walk_retains_root_under_native_slope_additive() -> Result<()> {
        let dc = installed_archive("wreck-slope-anim-tree", "dc1.psarc")?;
        let a = installed_archive("wreck-slope-player", "actor27.psarc")?;
        let bytes = read_all(dc.open("anim-player.bin")?.as_ref(), PACKAGE_LIMIT)?;
        let mut graph = crate::anim_tree::Graph::new(&bytes)?;
        let table = crate::anim_state::parse_loaded(&graph.dc)?;
        let run = table.get(sid("run")).context("run state")?.tree;
        let wanted = graph.clips(run).into_iter().collect();
        let (_, clips) = NaughtyDogVm::player_rig(&a, &wanted, &HashSet::new())?.context("player rig")?;
        let info = clip_infos(&clips);
        let spine = &info[&sid("run-spine-down")];
        let walk = &info[&sid("walk-hurt-long")];
        assert!(spine.additive && spine.speed == 0.);
        assert!(!walk.additive && (walk.speed - 1.85).abs() < 0.01);
        let movement = graph.movement_index(sid("walk-hurt")).context("movement")?;
        let weapon = graph.weapon_index(sid("no-weapon")).context("weapon")?;
        for blend in [0., 0.5, 1.] {
            let input = crate::anim_tree::Inputs { info: vec![(44, blend)], instance: vec![(48, movement), (52, weapon)], ..Default::default() };
            let layers = graph.evaluate_layered(run, &input, &|id| info.get(&id).is_some_and(|c| c.additive), &|id| info.get(&id).is_some_and(|c| c.partial))?;
            assert!(layers.iter().any(|l| l.clip == sid("walk-hurt-long") && !l.additive && (l.weight - 1.).abs() < 1e-4));
            if blend > 0. { assert!(layers.iter().any(|l| l.clip == sid("run-spine-down") && l.additive && (l.weight - blend).abs() < 1e-4)); }
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_wreck_boxcar_nodisplay_shell_is_not_a_second_climb_wall()->Result<()>{
        let a=installed_archive("wreck-alternate-display","pak22.psarc")?;
        let load=|name:&str|crate::mesh::Loaded::read(a.open(name)?.as_ref(),PACKAGE_LIMIT);
        let world=load("world-train-wreck-first-ingame10.pak")?;
        let at=world.directory.items.iter().find(|i|i.kind=="REGION_TREE").context("world regions")?.payload_offset as usize;
        let volume=crate::region::load_regions(&world,at)?.into_iter().find(|r|r.name=="level-load-train-wreck-first-1").context("streaming volume")?;
        let (resident,invisible)=crate::region::levels(&volume,3);
        assert!(resident.iter().any(|s|s=="train-wreck-a-low") && invisible.iter().any(|s|s=="train-wreck-a-low"));
        assert!(!invisible.iter().any(|s|s=="train-wreck-a"));
        let low=load("train-wreck-a-low.pak")?;
        assert!(crate::collision::level_object(&low)?.triangles.is_empty());
        assert!(!NaughtyDogVm::graphics_collision_fallback(&low.directory,true));
        let full=load("train-wreck-a.pak")?;
        let original=crate::collision::level_object(&full)?;
        assert!(original.triangles.len()>45_000);
        let mut g=Ground::default();g.add_collision(&original.triangles);g.prepare();
        let start=glam::vec3(-16.171675,8.208182,-66.106735);
        let target=glam::vec3(-15.246621,10.235497,-66.11295)+glam::vec3(-0.90204793,0.,-0.43163443).normalize()*0.4-glam::Vec3::Y*0.6;
        assert!(g.sphere_cast(start,target-start,0.2)?.is_none(),"retail crate lip is clear");
        let mut invented=Ground::default();
        invented.add(&scene::meshes_of(&low,&low.directory)?);invented.prepare();
        let hit=invented.sphere_cast(start,target-start,0.2)?.context("previously invented graphics wall")?;
        assert!((hit.t-0.426).abs()<0.003);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_first_train_stream_scheme_changes_without_leaving_camera_volume() -> Result<()> {
        let levels=installed_archive("real-first-train-stream","pak22.psarc")?;
        let world=crate::mesh::Loaded::read(levels.open("world-train-wreck-first-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let at=world.directory.items.iter().find(|i|i.kind=="REGION_TREE").context("original world camera buckets")?.payload_offset as usize;
        let load=crate::region::load_regions(&world,at)?.into_iter().find(|r|r.name=="level-load-train-wreck-first-1").context("persistent volume")?;
        let modules=installed_archive("first-train-active-task","dc1.psarc")?;
        let mut stage=Stage::default(); let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        let rt=&mut game.rt;
        let base=rt.dc.map_package(sid("world-train-wreck-first-ingame10.pak"),&world.data,world.pointers())?;
        let code=base+u32::try_from(load.scheme.context("retail scheme lambda")?)?;
        for (name,want) in [("train-wreck-climb",1),("train-wreck-treadmill",2)] {
            let task=rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid(name)).context("retail task")?;
            rt.select_task(task)?;
            let selected=rt.run_lambda(&mut stage,code,&[])?;
            assert_eq!(selected,want,"{name}");
            let (shown,_)=crate::region::levels(&load,selected);
            assert_eq!(shown.iter().any(|s|s=="train-wreck-a-fg"),want==2,"cliff handoff");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_flynn_role_is_not_the_varying_continue_spawner_name() -> Result<()> {
        let modules = installed_archive("flynn-party-slot", "dc1.psarc")?;
        let mut game = crate::game::Game::boot(&modules, &mut Stage::default())?;
        let select = |g: &mut crate::game::Game, name: &str| -> Result<Vec<(u32, String)>> {
            let (n,s) = g.select(name)?;
            Ok(g.rt.inner.tasks.nodes[n].subnodes[s].continue_roles.clone())
        };
        for (name, actor) in [("museum-start","continue-flynn-start-1"),
            ("museum-steam","continue-flynn-steam-1"),
            ("gompa-tunnel-with-flynn","continue-ally-start-position-113")] {
            assert!(select(&mut game,name)?.contains(&(sid("flynn"), actor.into())), "{name}");
        }
        // The real museum opening previously hit the generic one-second
        // "did not play" wait. Check the actual English asset, not just a
        // non-null role or the existence of this numeric dialogue ID.
        let vox = read_all(modules.open("vox.bin")?.as_ref(), PACKAGE_LIMIT)?;
        let table = crate::vox::VoxTable::parse(&vox)?;
        let line = table.line(0x24017e79, &[sid("flynn")], 0).context("Flynn opening line")?;
        let speech = installed_archive("museum-opening-speech", "sound1/speech/english.psarc")?;
        let xvag = read_all(speech.open(&format!("{line}.xvag"))?.as_ref(), MAX_LINE)?;
        let h = crysirror_audio::xvag::Header::parse(&xvag)?;
        let wave = crysirror_audio::xvag::to_wave(&xvag)?;
        assert!(wave.starts_with(b"RIFF") && h.rate > 0 && h.frames > 0);
        let peak = wave[44..].chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 0);
        eprintln!("Flynn opening {line}: {} frames, {} Hz, PCM peak {peak}", h.frames, h.rate);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires installed Uncharted 2 disc"]
    fn installed_shambhala_checkpoints_select_distinct_spatial_load_regions() -> Result<()> {
        let modules = installed_archive("shambhala-cast", "dc1.psarc")?;
        let mut game = crate::game::Game::boot(&modules, &mut Stage::default())?;
        let (node, sub) = game.select("sham-vista-intro")?;
        let cast = &game.rt.inner.tasks.nodes[node].subnodes[sub].continue_roles;
        assert_eq!(cast, &[(sid("elena"), "continue-elena-sham-1".into()), (sid("chloe"), "continue-chloe-sham-1".into())]);
        let archive = installed_archive("spatial-load-regions", "pak22.psarc")?;
        let read = |name: &str| crate::mesh::Loaded::read(archive.open(name)?.as_ref(), PACKAGE_LIMIT);
        let world = read("world-sham-ingame10.pak")?;
        let tree = world.directory.items.iter().find(|item| item.kind == "REGION_TREE").context("world regions")?;
        let volumes = crate::trigger::regions(&world, tree.payload_offset as usize)?;
        let loads = crate::region::load_regions(&world, tree.payload_offset as usize)?;
        assert_eq!(loads.len(), 6);
        let stage = Stage::default();
        for (level, player, wanted) in [
            ("sham-vista", "continue-player-sham-1", "level-load-region-9"),
            ("sham-courtyard", "continue-player-sham-3", "level-load-region-10"),
            ("sham-stormdrain", "continue-player-sham-8", "level-load-region-12"),
        ] {
            let package = read(&format!("{level}-ingame10.pak"))?;
            let mut origin = None;
            for group in package.directory.items.iter().filter(|item| item.kind == "SPAWNER_GROUP") {
                if let Some(record) = scene::spawner_records(&package, group.payload_offset as usize)?.into_iter().find(|s| s.name == player) {
                    origin = Some(record.position);
                    break;
                }
            }
            let point = origin.context("authored continue spawner")?;
            let found: Vec<_> = volumes.iter().filter(|v| v.categories.contains(&sid("camera")) && stage.holds_point(v, point))
                .map(|v| v.name.as_str()).collect();
            assert_eq!(found, [wanted], "{player}");
            assert!(loads.iter().any(|load| load.name == wanted));
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_walk_matches_live_ankles_and_advances_by_travelled_distance() -> Result<()> {
        let actors = installed_archive("locomotion", "actor27.psarc")?;
        let packages = crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let skeleton = crate::skeleton::of_package(&packages)?.context("player rig")?;
        let (name, at) = crate::anim::items(&packages).find(|(n, _)| *n == "walk").context("walk")?;
        let walk = crate::anim::decode(&packages, at, name, skeleton.animated)?;
        assert_eq!((walk.phase_frames, walk.ankles.len()), (31, 31));
        let mut stage = Stage::default();
        let clips = std::slice::from_ref(&walk);
        stage.foot_pose = scene::ankle_library(&scene::Rig { skeleton: &skeleton, clips })?;
        stage.player_clips = clip_infos(clips);
        let mut rt = Runtime::new(Dc::default());
        let id = sid(name);
        for key in [4usize, 12, 24] {
            let time = key as f32 / 30.;
            stage.foot_pose.as_mut().context("ankle rig")?.layers = vec![crate::player::Layer {
                clip: name.into(), time, weight: 1., partial:false, additive: false,
            }].into();
            let feet = stage.player_ankles().context("live feet")?;
            for (joint, sample) in feet.iter().zip(walk.ankles[key]) {
                assert!(joint.distance(sample) < 0.01, "walk key {key}: rendered {joint:?} / raw {sample:?}");
            }
            let start = f32::from_bits(rt.call_for_test(&mut stage, "calc-start-phase", &[id])?);
            assert!((start - time).abs() < 0.04, "walk key {key}: phase {start}");
            let capped = f32::from_bits(rt.call_for_test(&mut stage, "calc-start-phase-max-frames", &[id, 4])?);
            assert!(capped <= 0.1 || capped >= 29./30.);
            let range = f32::from_bits(rt.call_for_test(&mut stage, "calc-start-phase-range", &[id, 0.3f32.to_bits(), 0.6f32.to_bits()])?);
            assert!((0.3..=0.6).contains(&range));
        }
        let scripts = installed_archive("phase-script", "dc1.psarc")?;
        let bytes = crate::game::ModuleSource::read(&scripts, "anim-player")?;
        let mut graph = crate::anim_tree::Graph::new(&bytes)?;
        let table = crate::anim_state::parse_loaded(&graph.dc)?;
        let run = table.get(sid("run")).context("run state")?;
        assert_ne!((run.entry_phase, run.update_phase), (0, 0));
        graph.foot_pose = stage.foot_pose.clone();
        let movement = graph.movement_index(sid("walk")).context("walk movement")?;
        let dt = 1. / 30.;
        graph.set_inputs(&crate::anim_tree::Inputs { info: vec![(60, walk.root_speed)], instance: vec![(48, movement)], phase: 0. })?;
        assert!((graph.state_phase(run, true, &stage.player_clips, 0., 1., dt)? - 0.8).abs() < 0.04);
        let next = graph.state_phase(run, false, &stage.player_clips, 0.5, 1., dt)?;
        assert!((next - (0.5 + dt)).abs() < 0.002, "run state bytecode returned {next}");
        let crossed = f32::from_bits(rt.call_for_test(&mut stage, "calc-new-phase-from-speed", &[
            0.99f32.to_bits(), walk.root_speed.to_bits(), id, dt.to_bits(),
        ])?);
        assert!((crossed - (0.99 + dt)).abs() < 0.002);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_injured_grip_matches_native_joint_rotations() -> Result<()> {
        let actors = installed_archive("grip", "actor27.psarc")?;
        let rig = crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let skeleton = crate::skeleton::of_package(&rig)?.context("player rig")?;
        let animations = crate::mesh::Loaded::read(actors.open("anim-proto-hurt.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let (name, at) = crate::anim::items(&animations).find(|(name, _)| *name == "ledge-grab-idle-hurt").context("hurt hang")?;
        let clip = crate::anim::decode(&animations, at, name, skeleton.animated)?;
        // CalcInfluences output for frame 16 of the retail clip, XYZW.
        for (joint, expected) in [
            ("l_shoulder", [0.17098, -0.47036, -0.74206, 0.44594]),
            ("r_shoulder", [0.22998, -0.37215, -0.76987, 0.46464]),
            ("l_elbow", [-0.00741, 0.29722, -0.03278, -0.95423]),
            ("r_elbow", [-0.00965, 0.36223, -0.03219, -0.93150]),
            ("l_wrist", [-0.12759, 0.16616, 0.39971, 0.89239]),
            ("r_wrist", [-0.10053, 0.05481, 0.37152, 0.92135]),
            ("l_indexa", [0.23394, -0.052394, -0.114024, 0.964119]),
        ] {
            let index = skeleton.names.iter().position(|name| name == joint).context(joint)?;
            let keys = clip.joints[index].rotation.as_ref().context(joint)?;
            let actual = keys.get(16).or_else(|| keys.first().filter(|_| keys.len() == 1)).context(joint)?;
            assert!(actual.to_array().into_iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.0001), "{joint}: {actual:?}");
        }
        let group = actors.open("hero-dirty-beatup.pak")?;
        let meshes = scene::package_meshes(group.as_ref(), &Directory::read(group.as_ref())?, PACKAGE_LIMIT)?;
        for joint in ["l_wrist", "r_wrist", "l_indexc", "r_indexc"] {
            let index = skeleton.names.iter().position(|name| name == joint).context(joint)? as u16;
            assert!(meshes.iter().flat_map(|m| &m.fragments).any(|f| f.skin.iter().flatten().any(|&(j, w)| j == index && w > 0.)), "{joint} weights");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_animation_reference_keeps_unkeyed_transforms() -> Result<()> {
        let actors = installed_archive("channels", "actor27.psarc")?;
        let rig = crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let skel = crate::skeleton::of_package(&rig)?.context("proto rig")?;
        let shifts = crate::mesh::Loaded::read(actors.open("anim-train-wreck-climb.pak")?.as_ref(), PACKAGE_LIMIT)?;
        for name in ["shift-01-drake", "shift-02-drake"] {
            let (_, offset) = crate::anim::items(&shifts).find(|(clip, _)| *clip == name).context("train shift clip")?;
            let clip = crate::anim::decode(&shifts, offset, name, skel.animated)?;
            assert_eq!(clip.ap_reference.len(), clip.frames);
            let forward = glam::Vec3::new(-0.333, 0., 0.943);
            for (_, rotation) in clip.ap_reference {
                assert!((rotation * glam::Vec3::Z).distance(forward) < 0.003, "{name} lost its constant reference yaw");
            }
        }

        let (_, at) = crate::anim::items(&shifts).find(|(n, _)| *n == "idle-03-car-a").context("idle car")?;
        let reference = crate::anim::decode(&shifts, at, "idle-03-car-a", 18)?.ap_reference;
        assert_eq!(reference.len(), 151);
        assert!(reference.iter().all(|pose| *pose == reference[0]));
        assert!(reference[0].0.distance(glam::Vec3::new(-13.2, -4., 7.7)) < 0.12);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_injured_face_keeps_its_eyes_hair_coverage_and_joint_identities() -> Result<()> {
        let actors = installed_archive("face", "actor27.psarc")?;
        let rig = crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let skel = crate::skeleton::of_package(&rig)?.context("proto rig")?;
        for (target, source) in [(204, 23), (211, 5), (216, 67), (221, 3), (226, 24), (227, 6), (228, 68), (229, 4)] {
            assert_eq!(skel.parents[target], Some(source));
        }
        let group = actors.open("hero-dirty-beatup.pak")?;
        let directory = Directory::read(group.as_ref())?;
        let mut meshes = scene::package_meshes(group.as_ref(), &directory, PACKAGE_LIMIT)?;
        scene::place_art_group(&mut meshes);
        let rig = scene::Rig { skeleton: &skel, clips: &[] };
        let model = scene::document_lit("injured", &meshes, group.as_ref(), &directory, 512, None, Some(&rig))?;
        let library = scene::animation_library(&rig);
        for j in [194, 201] {
            assert_eq!(skel.names[j], "l_front_hair_b_dynamic");
            let name = &library.nodes[j].name;
            assert_eq!(model.nodes.iter().filter(|node| &node.name == name).count(), 1);
        }
        assert_ne!(library.nodes[194].name, library.nodes[201].name);
        let mat = |suffix: &str| model.materials.iter().find(|m| m.name.ends_with(suffix)).context("missing material");
        let img = |suffix| -> Result<crysirror_image::ImageSurface> {
            let i = mat(suffix)?.base_color_texture.context("missing base map")?;
            Ok(crysirror_image::decode_standard(&model.images[i].0)?)
        };
        assert_eq!(mat("/eyes/default")?.alpha_mode, "OPAQUE");
        assert!(img("/eyes/default")?.rgba.chunks_exact(4).any(|p| p[0] != p[1]));
        assert_eq!(mat("/new-hair-frost-no-alpha/default")?.alpha_mode, "OPAQUE");
        for suffix in ["/new-hair-frost/default", "/eyelashes/default"] {
            assert_eq!(mat(suffix)?.alpha_mode, "BLEND");
            let image = img(suffix)?;
            assert!(image.rgba.chunks_exact(4).any(|p| p[3] == 0));
            assert!(image.rgba.chunks_exact(4).any(|p| p[3] > 200));
            if suffix == "/eyelashes/default" {
                assert_eq!((image.width, image.height), (256, 256));
                assert!(image.rgba.chunks_exact(4).all(|p| p[..3] == [252, 208, 170]));
            }
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_courtyard_foreground_bush_keeps_its_authored_depth_cutout() -> Result<()> {
        let arc = installed_archive("courtyard-foreground-bush", "pak22.psarc")?;
        let src = arc.open("sham-courtyard.pak")?;
        let dir = Directory::read(src.as_ref())?;
        let meshes = scene::package_meshes(src.as_ref(), &dir, PACKAGE_LIMIT)?;
        let mesh = &meshes[148];
        let group = mesh.groups.iter().find(|g| g.material.name.ends_with("dig-plant-leaf-no-normal/type-bush")).context("bush leaf draw")?;
        assert_eq!(group.material.depth_cutout, Some((0x5e87ac38, 127)));
        let doc = scene::document_lit("foreground-bush", std::slice::from_ref(mesh), src.as_ref(), &dir, 512, None, None)?;
        let m = doc.materials.iter().find(|m|m.name == group.material.name).unwrap();
        assert_eq!(m.alpha_mode, "MASK");
        let params = m.engine.as_ref().unwrap();
        assert!(params.alpha_cutoff > 127./255. && params.alpha_cutoff < 128./255.);
        assert!(matches!(params.effect, Some(crysirror_scene::effect::ShaderEffect::LeafBlinn { exponent: 500., strength, .. }) if (strength-1.31).abs()<1e-4));
        assert_eq!(params.specular_factor, 0.);
        assert!(params.specular_texture.is_some());
        params.validate()?;
        let surface = crysirror_image::decode_standard(&doc.images[m.base_color_texture.unwrap()].0)?;
        let cut = surface.rgba.chunks_exact(4).filter(|p|p[3] <= 127).count();
        assert!(cut > surface.rgba.len()/4/3 && cut < surface.rgba.len()/4*3/4, "discarded {cut} texels");
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_task_reset_invalidates_player_without_death_and_resets_weather() -> Result<()> {
        let data=installed_archive("task-reset21","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let module=rt.dc.load(sid("tasks"),&read_all(data.open("tasks.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let actor=sid("continue-player");
        stage.entities.insert(actor,vec![17,19]);stage.visible.insert(actor);
        stage.primary_spawner=Some(actor);
        stage.player_locator=Some(([1.,2.,3.],[0.,0.,0.,1.]));
        rt.inner.game.wet_masks.period=0.33;
        rt.inner.game.wet_masks.slots[4].fill(1.);
        rt.inner.game.wet_masks.slots[4].enable(false);
        rt.inner.game.precipitation.enabled=[true,true];rt.inner.game.water_reflection=crate::water::ReflectionChoice::Unit(5);
        rt.inner.disc=Some(0x8efe50cd); // guard in the original task lambda
        rt.run_lambda(&mut stage,module+0x162b8,&[])?;
        assert!(stage.primary_destroyed && stage.player_locator.is_none() && !stage.visible.contains(&actor));
        assert!(stage.player_killed.is_none());assert_eq!(stage.ops.iter().filter(|a|a["op"]=="set_visible" && a["visible"]==false).count(),2);
        assert!(rt.inner.game.wet_masks.slots_cleared());assert_eq!(rt.inner.game.wet_masks.period,0.33);
        assert_eq!(rt.inner.game.precipitation.enabled,[false;2]);assert_eq!(rt.inner.game.water_reflection,Default::default());
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_gompa_well_uses_original_predecessors_not_ai_shortcut() -> Result<()> {
        let modules=installed_archive("gompa-well-progress","dc1.psarc")?;
        let mut stage=Stage::default();let mut g=crate::game::Game::boot(&modules,&mut stage)?;
        let mid=g.select("gompa-main-buddha-base-mid")?;
        let find=|s|g.rt.inner.tasks.find(sid(s)).unwrap();
        let start=find("gompa-main-buddha-base-start");let well=find("gompa-main-buddha-base-inspect-well");
        let movie=find("movie-gom-tunnel-entrance-revealed");let ai=find("gompa-main-buddha-base-ai");
        let read=|rt:&crate::ss::Runtime, at:(usize,usize)|->Result<u32>{
            rt.dc.mem.u32(rt.dc.mem.u32(rt.inner.tasks.nodes[at.0].subnodes[at.1].address+0x1c)?)
        };
        assert_eq!((read(&g.rt,start)?,read(&g.rt,mid)?,read(&g.rt,ai)?,read(&g.rt,well)?,read(&g.rt,movie)?),(3,2,2,0,0));
        g.rt.select_task(well)?;
        assert_eq!((read(&g.rt,mid)?,read(&g.rt,ai)?,read(&g.rt,well)?,read(&g.rt,movie)?),(3,3,2,0));
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_guardian_calls_toggle_foreign_mesh_foot_contact_without_disabling_own_animation() -> Result<()> {
        use glam::{Mat4,Vec3};
        let arc=installed_archive("leg-actor","actor27.psarc")?;
        let read=|p:&str|crate::mesh::Loaded::read(arc.open(p)?.as_ref(),PACKAGE_LIMIT);
        let sk=crate::skeleton::of_package(&read("rescuer-base.pak")?)?.context("rescuer rig")?;
        let art=read("rescuer-frosty.pak")?;
        let meshes=scene::meshes_of(&art,&art.directory)?;
        let inv=sk.inverse_bind.iter().map(Mat4::from_cols_array).collect::<Vec<_>>();
        let surf=Arc::new(crate::external_legs::Surface::read(&meshes,&inv));
        let source=installed_archive("leg-ss","dc1.psarc")?;let mut rt=Runtime::new(Dc::default());
        let module=rt.dc.load(sid("ss-ice-cave"),&read_all(source.open("ss-ice-cave.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let who=sid("rescuer");let mut st=Stage::default();
        st.leg_targets.insert(42,surf.new_target()); st.entities.insert(who,vec![42]);st.visible.insert(who);
        let bind=inv.iter().map(|m|m.inverse()).collect::<Vec<_>>();
        let o=Vec3::new(0.,2.2,0.);let end=o-Vec3::Y*2.3;
        st.leg_targets.get_mut(&42).unwrap().pose(Mat4::IDENTITY,&bind,&inv);
        assert!(st.leg_targets[&42].cast(o,end).is_none());
        rt.run_lambda(&mut st,module+0x17bd4,&[])?;
        st.leg_targets.get_mut(&42).unwrap().pose(Mat4::IDENTITY,&bind,&inv);
        let h=st.leg_targets[&42].cast(o,end).context("authored skinned rescuer mesh hit")?;let contact=o.lerp(end,h.0);
        let actor=read("proto.pak")?;let rig=crate::skeleton::of_package(&actor)?.context("player rig")?;
        let (name,at)=crate::anim::items(&actor).find(|(n,_)|*n=="walk").context("original player walk")?;
        let walk=crate::anim::decode(&actor,at,name,rig.animated)?;
        let lib=crate::gadget::PoseLibrary::new(&scene::Rig{skeleton:&rig,clips:&[walk]},Some(&crate::external_legs::tracked(&rig).unwrap()))?;
        let cmd=json!({"op":"set_animation","id":7,"animation":{"layers":[{"clip":name,"time":0.133,"speed":0,"weight":1.0}]}});
        let mut track=vec![];let pose=lib.evaluate(&mut track,Some(&cmd),0.)?;
        let leg=crate::external_legs::legs(&lib.base,&pose,Mat4::IDENTITY)[0].take().context("left foot")?;
        let shift=contact-leg.global[2].w_axis.truncate()+Vec3::Y*0.015;
        let hero=sid("player");st.leg_libraries.insert("proto".into(),lib);
        st.leg_readers.insert(7,(hero,"proto".into(),vec![]));st.visible.insert(hero);
        st.player_locator=Some((shift.to_array(),[0.,0.,0.,1.]));
        let mut w=vec![cmd.clone()];st.step_external_legs(1./30.,&mut w)?;
        assert!(st.leg_contacts>0);assert!(w.iter().any(|w|w["id"]==7 && w["name"]=="l_knee" && !w["pose"].is_null()));
        assert!(!w.iter().any(|w|w["id"]==42 && w["op"]=="set_node_pose"));
        rt.run_lambda(&mut st,module+0x17c24,&[])?;
        let mut off=vec![cmd];st.step_external_legs(1./30.,&mut off)?;
        assert!(!st.leg_targets[&42].enabled());assert!(off.iter().any(|w|w["id"]==7 && w["name"]=="l_knee" && w["pose"].is_null()));
        println!("guardian encounter 17bd4/17c24: actual Rescuer triangle hit {:?}, normal {:?}; {} real rig leg contacts -> release",contact,h.1,st.leg_contacts);
        Ok(())
    }
    #[cfg(feature="runtime")]
    #[test]
    #[ignore = "requires UNCHARTED2_ROOT original disc"]
    fn installed_body_wetmask_sampler_is_scoped_to_matching_uv_and_rsx_program() -> Result<()>{
        let a=installed_archive("contact-mask-shader","actor27.psarc")?;
        for n in ["hero-parka-frosty","hero-parka","elena-winter-beatup-wet"]{
            let src=a.open(&format!("{n}.pak"))?;let p=crate::mesh::Loaded::read(src.as_ref(),PACKAGE_LIMIT)?;
            let d=Directory::read(src.as_ref())?;let meshes=scene::meshes_of(&p,&d)?;
            let model=scene::document_lit(n,&meshes,src.as_ref(),&d,32,None,None)?;
            let applied=model.materials.iter().filter_map(|m|m.engine.as_ref()?.uv_mask_diffuse.map(|v|(&m.name,v))).collect::<Vec<_>>();
            println!("{n} authored TEX0 player wet albedo binding: {applied:?}");
            if n.contains("frosty"){assert!(applied.iter().any(|(m,v)|m.contains("cloth-pants") && *v==0.25));}
            else if n=="hero-parka" {assert!(applied.iter().any(|(m,v)|m.contains("cloth-jeans") && *v==0.25));}
            else {assert!(applied.is_empty(),"never send Drake's mask to Elena");}
            assert!(applied.iter().all(|(m,_)|!m.contains("hair")&&!m.contains("eyes")));
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires UNCHARTED2_ROOT original disc"]
    fn installed_actor_frost_carries_second_uv_from_original_mesh_through_glb() -> Result<()> {
        let a=installed_archive("contact-secondary","actor27.psarc")?;
        let src=a.open("hero-parka-frosty.pak")?;
        let p=crate::mesh::Loaded::read(src.as_ref(),PACKAGE_LIMIT)?;
        let d=Directory::read(src.as_ref())?;let mut meshes=scene::meshes_of(&p,&d)?;scene::place_art_group(&mut meshes);
        let group=meshes.iter().flat_map(|m| m.groups.iter().map(move|g|(m,g))).find(|(m,g)| g.material.actor_frost_slots.is_some() && m.fragments[g.fragments.clone()].iter().any(|f|f.secondary_uvs.iter().any(|uv|uv[1]>0.9))).unwrap();
        let (mesh,g)=group;
        assert!(g.material.name.ends_with("hero-parka-cloth-frost/default"));
        let fragments=&mesh.fragments[g.fragments.clone()];
        assert!(fragments.iter().any(|f|f.positions.len()==f.secondary_uvs.len() && f.uvs != f.secondary_uvs));
        let mut extremes=([0.0f32,0.0f32],[0usize;2]);
        for f in fragments {for (xyz,uv) in f.positions.iter().zip(&f.secondary_uvs) {
            let k=if uv[1]<0.1 {0}else if uv[1]>0.9{1}else{continue};
            extremes.0[k]+=xyz[1];extremes.1[k]+=1;
        }}
        assert!(extremes.1.iter().all(|&n|n>0));
        assert!(extremes.0[0]/(extremes.1[0] as f32) < extremes.0[1]/(extremes.1[1] as f32)-0.5,"lower atlas band maps to ankle, not collar");
        println!("original actor color VP v12 secondary UV: lower/upper strips {:?}, mean model Y {:?}",extremes.1,[0,1].map(|k|extremes.0[k]/extremes.1[k] as f32));
        let rig_source=crate::mesh::Loaded::read(a.open("proto.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let skel=crate::skeleton::of_package(&rig_source)?.expect("installed hero skeleton");
        let model=scene::document_lit("hero-parka-frosty",&meshes,src.as_ref(),&d,32,None,Some(&scene::Rig{skeleton:&skel,clips:&[]}))?;
        let mat=model.materials.iter().position(|m|m.engine.as_ref().is_some_and(|e|matches!(e.effect,Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{..})))).expect("source color shader and its three real sampler slots");
        assert!(model.meshes.iter().flat_map(|(_,prims)|prims).any(|p|p.material==Some(mat) && !p.joints.is_empty() && p.aux.len()==p.positions.len() && p.aux.iter().zip(&p.uvs).any(|(a,u)|a[..2]!=u[..])));
        let public=crysirror_asset::pbr::load_geometry(&model.to_glb()?,|_|anyhow::bail!("unexpected external asset"))?;
        assert!(public.materials.iter().any(|m|matches!(m.effect,Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{..}))));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires UNCHARTED2_ROOT original disc"]
    fn installed_train_tanker_weather_fork_runs_native_body_and_head_initializers() -> Result<()> {
        let modules=installed_archive("train-weather-fork","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut g=crate::game::Game::boot(&modules,&mut stage)?;
        let task=|n:&str|g.rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid(n)).unwrap();
        let (intro,checkpoint,weather)=(task("movie-intro-cliffhanger"),task("train-wreck-tanker-exp"),task("train-wreck-weather"));
        let owner=&g.rt.inner.tasks.nodes[weather.0].subnodes[weather.1];
        assert_eq!(owner.level,"train-wreck");assert!(owner.continue_player.is_none());
        assert!(!g.rt.inner.tasks.parallel_scripts(intro).contains(&weather));
        assert!(g.rt.inner.tasks.parallel_scripts(checkpoint).contains(&weather));
        g.rt.select_task(checkpoint)?;
        g.start(&modules,&mut stage,&[])?;
        stage.levels.insert(sid("train-wreck"));stage.player_locator=Some(([0.;3],[0.,0.,0.,1.]));
        let proc=g.rt.start_task_process(weather)?.context("missing train weather")?;
        for i in 0..12 {stage.now=i as f64*0.016;g.rt.tick(&mut stage)?;}
        assert_eq!(g.rt.state_name(proc),Some(sid("waiting")),"{:?}",g.rt.inner.errors);
        let m=&g.rt.inner.game.wet_masks;
        assert!(g.rt.inner.game.accumulates_snow);
        assert_eq!(m.period,80.0);
        assert_eq!(m.mask_nonzero(0,g.rt.inner.frame as usize),4096);
        assert_eq!(m.mask_nonzero(1,g.rt.inner.frame as usize),4096);
        assert_eq!(m.player_draw_mask(g.rt.inner.frame as usize)[0],191);
        Ok(())
    }
    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires UNCHARTED2_ROOT original disc"]
    fn installed_tanker_injured_outfit_samples_frost_at_its_diffuse_uv_not_parkas_atlas() -> Result<()> {
        let a=installed_archive("tanker-contact-uv","actor27.psarc")?;
        let src=a.open("hero-dirty-beatup.pak")?;
        let p=crate::mesh::Loaded::read(src.as_ref(),PACKAGE_LIMIT)?;
        let d=Directory::read(src.as_ref())?; let mut meshes=scene::meshes_of(&p,&d)?; scene::place_art_group(&mut meshes);
        let g=meshes.iter().flat_map(|m|&m.groups).find(|g|g.material.name.ends_with("/hero-main-outfit-cloth-frost/cloth-injured-low")).context("active injured shirt")?;
        assert_eq!(g.material.actor_frost_slots.context("matched original VP/FP")?.uv,crate::rsx::FrostUv::Diffuse);
        let ps=crate::mesh::Loaded::read(a.open("proto.pak")?.as_ref(),PACKAGE_LIMIT)?;let rig=crate::skeleton::of_package(&ps)?.context("hero rig")?;
        let doc=scene::document_lit("hero-dirty-beatup",&meshes,src.as_ref(),&d,32,None,Some(&scene::Rig{skeleton:&rig,clips:&[]}))?;
        let id=doc.materials.iter().position(|m|m.name==g.material.name).context("shirt not drawn")?;
        assert!(matches!(doc.materials[id].engine.as_ref().and_then(|m|m.effect.as_ref()),Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{..})));
        let e=doc.materials[id].engine.as_ref().unwrap();
        println!("injured cloth original state {:#06x}; exported {} / {:?} base alpha {} metal {}",g.material.state,doc.materials[id].alpha_mode,e.alpha_mode,e.base_color_factor[3],e.metallic_factor);
        assert!(g.material.solid_actor_depth && g.material.uses_actor_light_buffers && g.material.state & crate::mesh::STATE_BLEND==0);
        assert_eq!(doc.materials[id].alpha_mode,"OPAQUE");
        assert!(matches!(e.alpha_mode,crysirror_asset::pbr::AlphaMode::Opaque));assert_eq!(e.base_color_factor[3],1.);
        assert_eq!(g.material.parameter("g_fSpecularScale_fSpecularExponentMax_fMetalness").unwrap()[2],0.5);
        assert!(matches!(e.effect,Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{per_model_ambient:true,..})));
        assert_eq!(e.metallic_factor,0.,"retail +0xc00/+0xc20 tinters touch only specular; no diffuse energy loss");
        let used:Vec<_>=doc.meshes.iter().flat_map(|(_,prims)|prims).filter(|q|q.material==Some(id)&&!q.positions.is_empty()).collect();
        assert!(!used.is_empty());
        assert!(used.iter().all(|q|q.aux.len()==q.positions.len() && q.uvs.len()==q.aux.len() &&
            q.aux.iter().zip(&q.uvs).all(|(a,t)|a[..2]==t[..])));
        assert!(doc.materials.iter().filter(|m|m.name!=g.material.name).all(|m|!matches!(m.engine.as_ref().and_then(|m|m.effect.as_ref()),Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{..}))));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires UNCHARTED2_ROOT original disc"]
    fn installed_temple_journal_indirect_is_scoped_to_original_held_book() -> Result<()>{
        let actors=installed_archive("journal-draw","actor27.psarc")?;
        let hero=crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let hero=crate::skeleton::of_package(&hero)?.unwrap();
        let src=actors.open("u2-journal-lod0.pak")?;
        let dc=installed_archive("journal-calls","dc1.psarc")?;let mut rt=Runtime::new(Dc::default());
        let m=rt.dc.load(sid("ss-temple"),&read_all(dc.open("ss-temple.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let mut stage=Stage::default();
        rt.run_lambda(&mut stage,m+0x15014,&[])?;assert_eq!(rt.inner.game.journal_ambient,Some(4.));
        let four=crate::journal::build(src.as_ref(),PACKAGE_LIMIT,48,&hero,rt.inner.game.journal_ambient)?;
        rt.run_lambda(&mut stage,m+0x149d4,&[])?;assert_eq!(rt.inner.game.journal_ambient,None);
        let base=crate::journal::build(src.as_ref(),PACKAGE_LIMIT,48,&hero,rt.inner.game.journal_ambient)?;
        assert!(four.draws>0 && four.draws==base.draws && four.model.materials.len()==base.model.materials.len());
        assert!(four.opening>0. && four.closing>0.);
        for (a,b) in four.model.materials.iter().zip(&base.model.materials){
            let mut mat=a.engine.clone().unwrap();assert_eq!(mat.indirect_light_scale,4.);mat.indirect_light_scale=1.;
            assert_eq!(&mat,b.engine.as_ref().unwrap(),"no direct light, texture or alpha changes");
        }
        let public=crysirror_asset::pbr::load_geometry(&four.model.to_glb()?,|_|anyhow::bail!("unexpected external asset"))?;
        assert!(public.materials.iter().any(|m|m.indirect_light_scale==4.));
        println!("ss-temple 0x15014→0x149d4: 4.0→default, {} book draws/{} materials. Opening {}, closing {}, source turns L{} R{}",four.draws,base.model.materials.len(),four.opening,four.closing,four.left,four.right);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_rescuer_gadgetry_preserves_main_skeleton_and_releases_secondary_joints() -> Result<()> {
        let arc=installed_archive("gadget-actor","actor27.psarc")?;
        let read=|p:&str|crate::mesh::Loaded::read(arc.open(p)?.as_ref(),PACKAGE_LIMIT);
        let sk=crate::skeleton::of_package(&read("rescuer-base.pak")?)?.context("rescuer skeleton")?;
        let def=crate::collision::jointed_accessory(&read("rescuer-havok-ponytail.pak")?,&sk)?;
        assert_eq!(def.bodies.iter().map(|b|b.joint).collect::<Vec<_>>(),[181,182,186,187,18,18,84]);
        assert_eq!(def.cones.len(),3);let dynamic:Vec<_>=def.bodies.iter().filter(|b|b.mass.is_some()).map(|b|def.names[b.joint].clone()).collect();
        assert_eq!(dynamic,["hair_b","hair_f","hair_g"]);
        let lib=crate::gadget::Library::new(&scene::Rig{skeleton:&sk,clips:&[]},def)?;
        let mut st=Stage::default();let who=sid("rescuer");let id=101;
        st.accessories.insert(id,(who,"t".into(),crate::gadget::Instance::new(lib.def.clone())));st.accessory_rigs.insert("t".into(),lib);
        st.poses.insert(who,glam::Mat4::IDENTITY);st.visible.insert(who);st.entities.insert(who,vec![id]);
        let source=installed_archive("gadget-off-on","dc1.psarc")?;let mut rt=Runtime::new(Dc::default());
        let m=rt.dc.load(sid("ss-ice-cave"),&read_all(source.open("ss-ice-cave.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let mut boot=crate::game::Game::boot(&source,&mut Stage::default())?;
        let (node,sub)=boot.select("ice-cave-2-guardian-fight-mid")?;
        assert!(boot.rt.inner.tasks.nodes[node].subnodes[sub].continue_roles.contains(&(who,"continue-rescuer-ice-cave-2-guardian-mid-1".into())));
        let frame=|st:&mut Stage|->Result<Vec<serde_json::Value>>{let mut w=vec![];st.step_accessories(1./30.,&mut w)?;Ok(w)};
        let driven=frame(&mut st)?;assert_eq!(driven.len(),3);
        // A real position change drives the kinematic anchor but neither a
        // script nor the secondary solver is allowed to move the body root.
        st.poses.insert(who,glam::Mat4::from_translation(glam::Vec3::X*0.12));
        assert_ne!(driven, frame(&mut st)?);
        rt.run_lambda(&mut st,m+0x159c4,&[])?;let released=frame(&mut st)?;
        assert_eq!(released.len(),3);assert!(released.iter().all(|c|c["pose"].is_null() && c["op"]=="set_node_pose"));
        assert!(frame(&mut st)?.is_empty());
        rt.run_lambda(&mut st,m+0x159f4,&[])?;assert_eq!(frame(&mut st)?.len(),3);
        assert_eq!(st.poses[&who].w_axis.x,0.12);
        println!("Ice-cave owner 12755341 original 159c4→159f4: 7 capsules 3 cones, {dynamic:?} drive→release→drive.");
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_train_ground_accumulation_changes_contact_mask_not_airborne_skin() -> Result<()> {
        let data=installed_archive("ground-contact-dc","dc1.psarc")?;
        let actors=installed_archive("ground-contact-player","actor27.psarc")?;
        let pak=crate::mesh::Loaded::read(actors.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let skel=crate::skeleton::of_package(&pak)?.context("player rig")?;
        let (name,at)=crate::anim::items(&pak).find(|(n,_)|*n=="walk").context("walk")?;
        let walk=crate::anim::decode(&pak,at,name,skel.animated)?;
        let mut stage=Stage::default(); let mut runtime=Runtime::new(Dc::default());
        let module=runtime.dc.load(sid("ss-train-wreck"),&read_all(data.open("ss-train-wreck.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let p=scene::ankle_library(&scene::Rig{skeleton:&skel,clips:std::slice::from_ref(&walk)})?.context("pose")?;
        stage.foot_pose=Some(p);
        stage.foot_pose.as_mut().unwrap().layers=vec![crate::player::Layer{clip:name.into(),time:4./30.,weight:1.,partial:false,additive:false}].into();
        let j=stage.foot_pose.as_ref().unwrap().snow_joints();assert!(j.iter().all(Option::is_some));
        let j=j.map(Option::unwrap);
        // Mid-stance ankle just touching a retail-tagged collision triangle
        // in this controlled placement, face and upper body in free air.
        let at=j[0].lerp(j[1],0.1); let y=at.y-0.10;
        let v=|x,z|glam::Vec3::new(x,y,z);
        let tri=crate::collision::Triangle{vertices:[v(-4.,-3.),v(0.,4.),v(4.,-3.)],pat:crate::collision::PAT_SNOW|27};
        stage.ground.add_collision(&[tri]);stage.ground.prepare();
        stage.player_locator=Some(([0.;3],[0.,0.,0.,1.]));
        runtime.inner.game.wet_masks.ground_enabled=false;
        runtime.tick(&mut stage)?;
        assert_eq!(runtime.inner.game.wet_masks.pending_contacts,0);
        // SS train wreck's own setup calls object-spawned?(player), enables
        // ground accumulation with integer 1, then configures sky separately.
        runtime.run_lambda(&mut stage,module+0x176e8,&[])?;
        assert!(runtime.inner.game.wet_masks.ground_enabled);
        assert_eq!(runtime.inner.game.wet_masks.ground_writes,0);
        runtime.tick(&mut stage)?;
        assert_ne!(runtime.inner.game.wet_masks.pending_contacts&1,0,"left ankle at {at:?}");
        runtime.tick(&mut stage)?;
        assert!(runtime.inner.game.wet_masks.ground_writes>0);
        assert!(runtime.inner.game.wet_masks.mask_nonzero(0,0)>0);
        assert_eq!(runtime.inner.game.wet_masks.mask_nonzero(1,0),0);
        let hits=runtime.inner.game.wet_masks.ground_writes;
        runtime.inner.game.wet_masks.ground_enabled=false;
        runtime.tick(&mut stage)?;
        assert_eq!(runtime.inner.game.wet_masks.ground_writes,hits);
        assert!(runtime.inner.game.wet_masks.mask_nonzero(0,1)>0); // disabling does not erase snow.
        stage.player_locator=Some(([0.,10.,0.],[0.,0.,0.,1.]));
        assert_eq!(World::player_ground_snow_contacts(&stage)?,0);
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_gompa_c6_placed_uv_before_lighting_does_not_skip_mesh() -> Result<()> {
        let lv=installed_archive("test-gompa-c6-mesh", "pak22.psarc")?;
        let source=lv.open("gompa-main-c-6.pak")?;
        let pak=crate::mesh::Loaded::read(source.as_ref(),PACKAGE_LIMIT)?;
        let item=pak.directory.items.iter().find(|i|i.kind=="PM_COLLECTION_2" && pak.u32(i.payload_offset as usize).is_ok_and(|x|x<4096)).context("Gompa C6 prototype")?;
        let meshes=crate::mesh::prototype_meshes(&pak,item.payload_offset as usize)?;
        let f=&meshes[0].fragments[30];
        assert_eq!((f.positions.len(),f.placed_light.len()),(200,200));
        assert!(f.placed_light.iter().any(|v|v!=&f.placed_light[0]));
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_gompa_snow_disturb_submits_original_trench_kind() -> Result<()> {
        let dc = installed_archive("script21-gompa-snow-dc", "dc1.psarc")?;
        let b = read_all(dc.open("ss-gompa.bin")?.as_ref(), PACKAGE_LIMIT)?;
        let mut rt = crate::ss::Runtime::new(crate::dc::Dc::default());
        let base = rt.dc.load(sid("ss-gompa"), &b)?.base;
        let owner = rt.spawn(sid("Gompa script test"), 0x6923788f, None)?;
        let mut stage = Stage::default();
        // Preserve original placed locator rather than supplying a synthetic
        // spot on the floor. The owner process controls whether it is used.
        let lv = installed_archive("script21-gompa-snow-pak", "pak22.psarc")?;
        let level = crate::mesh::Loaded::read(lv.open("gompa-main-b-3-ingame10.pak")?.as_ref(), PACKAGE_LIMIT)?;
        for group in level.directory.items.iter().filter(|i| i.kind == "SPAWNER_GROUP") {
            for spawner in scene::spawner_records(&level, group.payload_offset as usize)? {
                stage.spawners.insert(sid(&spawner.name), spawner);
            }
        }
        let target = sid("ap-ref-dharma-wheel-floor-1");
        assert_eq!(target, 0xa934f30b);
        let center = glam::Vec3::from_array(stage.spawners[&target].position);
        assert!((center - glam::Vec3::new(147.27, 56., -252.5)).length() < 0.02);
        rt.run_owned_lambda_for_test(&mut stage, owner, base + 0x2fa14)?;
        assert!(rt.inner.game.ground_prints.entries.is_empty());
        rt.inner.procs[owner].vars.insert(0x52a5457d, 1);
        rt.run_owned_lambda_for_test(&mut stage, owner, base + 0x2fa14)?;
        let p = rt.inner.game.ground_prints.entries.back().expect("authored ground print");
        let d = glam::Vec3::from_array(p.center) - center;
        assert!((d.y - 0.2).abs() < 1e-5 && (glam::Vec2::new(d.x, d.z).length() - 1.45).abs() < 3e-5);
        assert_eq!((p.material_kind, p.scales), (2, [0.8; 2]));
        assert_eq!(rt.inner.game.ground_prints.submitted, 1);
        let rain=read_all(dc.open("rain-snow.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let particle=lv.open("particle.pak")?;
        let trench=crate::snow_surface::load(&rain,particle.as_ref(),PACKAGE_LIMIT)?;
        assert_eq!(trench.authored,[0.45,0.5,0.25]);
        assert_eq!(trench.kernel.size,[128,128]);assert_eq!(trench.kernel.texels.len(),16384);
        assert!(trench.kernel.texels.iter().any(|p|((p>>8)&255)>165));

        assert!(!rt.inner.game.flags.contains_key(&sid("spawn-snow-disturb")));
        let mut w = rt.inner.game.ground_prints.clone();
        for i in 0..2600 { w.snow_disturb([i as f32,0.,0.], 0., 0.); }
        assert_eq!(w.entries.len(), 2559);
        assert_eq!(w.entries.front().unwrap().center[0], 41.);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_warzone_original_moving_spawner_drives_balance_clips()->Result<()> {
        use glam::{Mat4,Vec3,Quat};
        let data=installed_archive("script21-bal-dc","dc1.psarc")?;
        let lv=installed_archive("script21-bal-pak","pak22.psarc")?;
        let a=installed_archive("script21-bal-actor","actor27.psarc")?;
        let area=crate::mesh::Loaded::read(lv.open("war-rooftops-stairwell-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let mut stage=Stage::default();let rtdata=read_all(data.open("ss-warzone.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());let b=rt.dc.load(sid("ss-warzone"),&rtdata)?.base;
        let own=rt.spawn(sid("balance fixture"),0xa5704c76,None)?;
        rt.run_owned_lambda_for_test(&mut stage,own,b+0x2c26c)?;
        assert_eq!(stage.off_balance,Some((0xfedbf19e,9)));assert!(stage.off_balance_frame(Vec3::ZERO).is_none());
        for group in area.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP"){
            for s in scene::spawner_records(&area,group.payload_offset as usize)?{stage.spawners.insert(sid(&s.name),s);}
        }
        let sp=&stage.spawners[&0xfedbf19e];
        assert_eq!(sp.name,"current-spawner-3");assert_eq!(sp.parent.as_deref(),Some("wz-bldng-collapse-floor-1"));
        let at=Vec3::from_array(sp.position);
        let target=stage.off_balance_frame(at).unwrap();
        let p=&stage.spawners[&sid("wz-bldng-collapse-floor-1")];
        let pose=Mat4::from_rotation_translation(Quat::from_array(p.rotation).normalize(),Vec3::from_array(p.position));
        stage.poses.insert(sid(&p.name),Mat4::from_translation(Vec3::X*2.)*pose);
        let after=stage.off_balance_frame(at).unwrap();assert!(target.distance(after)>0.3,"child locator follows actually moving parent");
        let bytes=read_all(data.open("anim-player.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let mut graph=crate::anim_tree::Graph::new(&bytes)?;let table=crate::anim_state::parse_loaded(&graph.dc)?;
        let ids=["off-balance-enter","off-balance","idle"].map(sid);
        assert_eq!(ids[0],0xfeaa73d1);assert_eq!(ids[1],0xdb1142dc);
        let wanted=ids.into_iter().flat_map(|id|graph.clips(table.get(id).unwrap().tree)).collect();
        let (_,clips)=NaughtyDogVm::player_rig(&a,&wanted,&HashSet::new())?.context("player rig")?;
        let clips=clip_infos(&clips);let mut c=crate::player::Controller::new(&table,0.);
        let frame=crate::player::Frame{seconds:1./60.,grounded:true,weapon:1,off_balance:Some(after),..Default::default()};
        let begin=c.step(&mut graph,&table,&clips,&frame)?;
        assert_eq!(c.anim.machine.state,ids[0]);assert!(begin.layers.iter().any(|l|sid(&l.clip)==0x29c6bc07));
        let mut weighted=std::collections::BTreeMap::new();
        for step in 0..480{
            let f=crate::player::Frame{heading:Some(c.yaw+if step<240{1.5}else{-1.5}),..frame.clone()};
            let pose=c.step(&mut graph,&table,&clips,&f)?;
            if step==215 || step==455 {
                weighted.insert(step,pose.layers.iter().filter(|l|l.weight>0.02).map(|l|(l.clip.clone(),(l.weight*100.)as i32)).collect::<Vec<_>>());
            }
        }
        assert_eq!(c.anim.machine.state,ids[1]);assert_ne!(weighted[&215],weighted[&455],"opposite stick directions must change authored pose weights");
        eprintln!("retail warzone off-balance layers: {weighted:?}");
        stage.now=9./300.;assert!(stage.off_balance_frame(at).is_some());stage.now=10./300.;assert!(stage.off_balance_frame(at).is_none());
        c.step(&mut graph,&table,&clips,&crate::player::Frame{off_balance:None,..frame})?;assert_eq!(c.anim.machine.state,ids[2]);Ok(())
    }
    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires BCAS20097 retail installation"]
    fn installed_warzone_five_suspended_lights_and_predicted_prop_release()->Result<()> {
        use glam::{Mat4,Quat,Vec3};
        let actor=installed_archive("script21-pendulum","actor27.psarc")?;
        let level=installed_archive("script21-war-level","pak22.psarc")?;
        let data=installed_archive("script21-motion-dc","dc1.psarc")?;
        let lamp=crate::mesh::Loaded::read(actor.open("wz-hanging-light-a-hk.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let objects=crate::collision::prop_objects(&lamp,&|_|None)?;
        assert_eq!(objects.len(),2);
        let body=&objects[1];
        assert_eq!(body.render_joint.as_ref().unwrap().name,"lamp");
        assert_eq!(body.attachments.len(),2);
        let m=body.mass_frame.unwrap();
        assert!((m.inverse_mass.recip()-21.488).abs()<0.01);
        assert!((body.attachments[0].rest-1.1170).abs()<0.0001 && (body.attachments[1].rest-1.1162).abs()<0.0001);
        assert_eq!(body.triangles.len(),12);
        let area=crate::mesh::Loaded::read(level.open("war-rooftops-stairwell-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());let mut stage=Stage::default();
        let war=rt.dc.load(sid("ss-warzone"),&read_all(data.open("ss-warzone.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let temple=rt.dc.load(sid("ss-temple"),&read_all(data.open("ss-temple.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        for gr in area.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP") {
            for s in scene::spawner_records(&area,gr.payload_offset as usize)? {stage.spawners.insert(sid(&s.name),s);}
        }
        let owner_name=sid("ss-hk-light-collapse-controller-1");
        let owner=rt.spawn(owner_name,0xec6d80c4,Some(owner_name))?;
        let mut key=vec![];
        for lamp in 9..=13 {
            let name=sid(&format!("hk-light-{lamp}"));let s=&stage.spawners[&name];
            assert_eq!(s.art_group.as_deref(),Some("wz-hanging-light-a-hk"));
            let world=Mat4::from_rotation_translation(Quat::from_array(s.rotation).normalize(),Vec3::from_array(s.position));
            stage.entities.insert(name,vec![lamp]);stage.visible.insert(name);
            stage.ground.add_art_collision(lamp,&objects,world.to_cols_array(),true);key.push((name,lamp,world));
        }
        assert!(stage.spawners.contains_key(&0x5d779c99));
        rt.run_owned_lambda_for_test(&mut stage,owner,war+0x30acc)?;
        let mut furthest=0f32;let mut worst=0f32;
        for _ in 0..180 {
            let poses=stage.ground.step_prop_motion(1./60.)?;
            assert_eq!(poses.len(),5,"all original for-group members receive impulses");
            for (_id,j,q) in poses {
                assert_eq!(j.as_deref(),Some("lamp"));
                furthest=furthest.max(q.transform_point3(m.local_center).distance(m.bind.transform_point3(m.local_center)));
                for a in &body.attachments {worst=worst.max((q.transform_point3(a.at).distance(a.fixed)-a.rest).abs());}
            }
        }
        eprintln!("retail lamps: max center displacement {furthest:.4}m, max spring error {worst:.5}m");
        assert!(furthest>0.04,"actual swing, not a registered event");
        assert!(worst<0.025,"two authored attachment distances remain enforced");
        // A second independent fixture runs the actual temple process entry,
        // then releases its moving body with zero extra impulse. Difference
        // in its first simulated pose comes only from the predicted velocity.
        let mut slices=vec![];
        for predict in [false,true] {
            let name=sid(if predict{"predict-enabled"}else{"predict-disabled"});
            let id=if predict{89}else{88};
            stage.entities.insert(name,vec![id]);stage.visible.insert(name);
            let mut free=body.clone();free.attachments.clear();
            stage.ground.add_art_collision(id,&[free],Mat4::IDENTITY.to_cols_array(),true);
            if predict{let own=rt.spawn(name,0xd27cf87c,Some(name))?;
                rt.run_owned_lambda_for_test(&mut stage,own,temple+0x1a0d4)?;
                assert!(stage.predicted_bindings.contains(&name));}
            stage.ground.move_body(id,Mat4::from_translation(Vec3::X*0.3).to_cols_array());
            stage.ground.sample_bound_motion(0.1); // measured 3 m/s parallel to X
            assert_eq!(stage.ground.explosion_impulse(id,Vec3::NEG_Z*5.,0.)?,1);
            let start=stage.ground.step_prop_motion(1./60.)?.into_iter().find(|p|p.0==id).unwrap().2;
            slices.push(start.w_axis.x);
            stage.ground.enable_body(id,false);
            assert!(!stage.ground.step_prop_motion(1./60.)?.iter().any(|p|p.0==id));
        }
        assert!((slices[1]-slices[0]-0.05).abs()<0.005,"predicted velocity affects actual released prop: {slices:?}");
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_dig_freeze_binding_leaves_live_motion6_and_other_processes_alone() -> Result<()> {
        use crate::collision::{Object,Triangle}; use glam::{Mat4,Vec3};
        let data=installed_archive("dig-freeze21","dc1.psarc")?;
        let mut stage=Stage::default();let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let m=rt.dc.load(sid("ss-dig"),&read_all(data.open("ss-dig.bin")?.as_ref(),PACKAGE_LIMIT)?)?.base;
        let name=sid("dig-freeze-fixture"); let owner=rt.spawn(name,0x2952e867,Some(name))?;
        stage.visible.insert(name);stage.entities.insert(name,vec![17]);
        let other=sid("other-prop");stage.visible.insert(other);stage.entities.insert(other,vec![18]);
        let setup=|kind,dx|Object{attachments:vec![],render_joint:None,mass_frame:None,joint:Some(0),motion_type:Some(kind),triangles:vec![Triangle{
            vertices:[Vec3::ZERO,Vec3::Z,Vec3::X].map(|p|p+Vec3::X*dx),pat:0
        }],features:Default::default()};
        stage.ground.add_art_collision(17,&[setup(0,0.),setup(6,3.)],Mat4::IDENTITY.to_cols_array(),true);
        stage.ground.add_art_collision(18,&[setup(0,6.)],Mat4::IDENTITY.to_cols_array(),true);
        rt.run_owned_lambda_for_test(&mut stage,owner,m+0x11f10)?;
        assert!(stage.frozen_nonphysical_bindings.contains(&name));
        let pose=Mat4::from_translation(Vec3::Y*2.);
        for id in [17,18] {stage.ground.pose_body(id,&[pose]);}
        let height=|s:&Stage,x|s.ground.height(x,0.1,8.);
        assert_eq!(height(&stage,0.1),Some(0.),"type zero frozen");
        assert_eq!(height(&stage,3.1),Some(2.),"resident type 6 still poses");
        assert_eq!(height(&stage,6.1),Some(2.),"separate process");
        stage.ground.enable_body(17,false);
        let move_=Mat4::from_translation(Vec3::Y);
        stage.ground.move_body(17,move_.to_cols_array());
        assert_eq!(height(&stage,3.1),None,"removed from collision world");
        stage.ground.enable_body(17,true);
        assert!((height(&stage,3.1).unwrap()-3.).abs()<1e-5);
        assert_eq!(height(&stage,0.1),Some(0.));
        rt.call_for_test(&mut stage,"freeze-binding-when-non-physical",&[name])?;
        assert!((height(&stage,0.1).unwrap()-3.).abs()<1e-5,"one arg clears process flag and resamples current pose");
        assert!(!stage.frozen_nonphysical_bindings.contains(&name));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_train_cover_camera_suppression_expires_without_removing_cover() -> Result<()> {
        let data=installed_archive("train-cover21","dc1.psarc")?;
        let read=|name:&str|read_all(data.open(&format!("{name}.bin"))?.as_ref(),PACKAGE_LIMIT);
        let settings=crate::camera_settings::CameraSettings::parse(&read("camera")?)?;
        assert_eq!(settings.cover_side,[0.6,0.8]);
        let mut stage=Stage::default();
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let m=rt.dc.load(sid("ss-train-wreck"),&read("ss-train-wreck")?)?.base;
        let owner=rt.spawn(sid("train-cover-fixture"),0x0d02b9b3,None)?;
        for (kind,value) in [(0,0.6),(1,-0.6),(2,-0.8),(3,0.8)] {
            stage.player_cover_point=Some(crate::nav::Cover{position:glam::Vec3::ZERO,direction:glam::Vec3::Z,height:1.,kind,player:true});
            assert_eq!(stage.cover_camera_offset(true,&settings),glam::Vec3::X*value);
        }
        stage.now=10.;
        rt.run_owned_lambda_for_test(&mut stage,owner,m+0x13498)?;
        assert!(stage.cover_camera_off_until.is_none(),"original process guard");
        rt.inner.procs[owner].vars.insert(0xbe6cadc3,1);
        rt.run_owned_lambda_for_test(&mut stage,owner,m+0x13498)?;
        assert_eq!(stage.cover_camera_off_until,Some(3009));
        assert_eq!(stage.cover_camera_offset(true,&settings),glam::Vec3::ZERO);
        stage.now=3009./300.;
        assert_eq!(stage.cover_camera_offset(true,&settings),glam::Vec3::ZERO);
        stage.now=3010./300.;
        assert_eq!(stage.cover_camera_offset(true,&settings),glam::Vec3::X*0.8);
        assert_eq!(stage.cover_camera_offset(false,&settings),glam::Vec3::ZERO);
        assert_eq!(stage.player_cover_point.as_ref().unwrap().kind,3);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_proto_turn_scratch_is_not_a_mouth_joint_but_real_facial_clip_is() -> Result<()> {
        let ar=installed_archive("proto-turn-joint-groups","actor27.psarc")?;
        let pak=crate::mesh::Loaded::read(ar.open("proto.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let sk=crate::skeleton::of_package(&pak)?.context("proto rig")?;
        let j=sk.names.iter().position(|n|n=="l_lip_corner").context("left lip corner")?;
        let clip=|n:&str| -> Result<_> {
            let (_,at)=crate::anim::items(&pak).find(|(s,_)| *s==n).context("original clip")?;
            crate::anim::decode(&pak,at,n,sk.animated)
        };
        assert_eq!(j,111);
        for n in ["idle^run-tense-90-l","run-tense^run-0-5-10-add"] {
            let c=clip(n)?;
            let t=&c.joints[j];
            assert!(t.scale.is_none() && t.rotation.is_none() && t.translation.is_none(),"{n}: discard slot wrote to mouth");
        }
        let c=clip("facial-run-really-stressed")?;
        let t=&c.joints[j];
        assert!(t.rotation.is_some() || t.translation.is_some(),"second group's genuine left mouth channel lost");
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_hud_ammo_resolves_weapon_art_and_magazine_layout() -> Result<()> {
        let dc=installed_archive("ammo-hud-real","dc1.psarc")?;
        let settings=read_all(dc.open("hud-settings.bin")?.as_ref(), PACKAGE_LIMIT)?;
        let panels=crate::hud::ammo_panels(&settings)?;
        let pistol=panels.get(&sid("pistol-semi-a")).context("original pistol ammo panel")?;
        let shown=pistol.quads(4,8);
        assert_eq!(shown.len(),10);
        assert_eq!((shown[0].material,shown[0].rect),("general/hud/ammo-background/default",[86,52,256,128]));
        assert_eq!((shown[1].material,shown[1].rect),("general/hud/guns/defender/default",[150,64,102,54]));
        assert_eq!((shown[2].material,shown[2].rect),("general/hud/bullets/marakov/default",[102,118,8,16]));
        assert_eq!(shown[5].rect,[120,116,14,22]);
        assert!(shown[6].color[0]<shown[5].color[0]);
        let pak=installed_archive("ammo-art-real","pak22.psarc")?;
        let file=pak.open("hud.pak")?;let directory=Directory::read(file.as_ref())?;
        let model=crate::mesh::Loaded::read(file.as_ref(),PACKAGE_LIMIT)?;
        let materials=crate::hud::materials(&model,&directory)?;
        for q in &shown[..3]{
            let (id,mask)=materials.get(q.material).context("actual HUD material")?;
            let id=mask.unwrap_or(*id);
            let desc=directory.items.iter().filter(|i|i.kind=="VRAM_DESC")
                .filter_map(|i|crate::texture::VramDesc::read(file.as_ref(),i.payload_offset).ok()).find(|d|d.id==id).context("retail HUD pixels")?;
            let src=desc.decode(file.as_ref(),directory.texture_base)?;
            assert!(src.rgba.chunks_exact(4).any(|a|a[0]!=src.rgba[0]));
            if q.material == "general/hud/guns/defender/default" {
                assert_eq!((desc.id,src.width,src.height),(0x00c1d355,128,64));
                let mut mapped=src.clone();
                crate::hud::ammo_quad_uv(&mut mapped);
                let red=|a:&crysirror_image::ImageSurface,x:usize,y:usize|a.rgba[(y*128+x)*4];
                assert_eq!((red(&src,92,15),red(&src,92,48)),(0,255));
                assert_eq!((red(&mapped,92,15),red(&mapped,92,48)),(255,0));
                assert_eq!(red(&mapped,48,51),255); // grip below slide, not above
            }
        }
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_first_snow_pickup_uses_sp_amount_not_clip() -> Result<()> {
        use crate::combat::CombatData;
        let dc=installed_archive("snow-pickup-original","dc1.psarc")?;
        let weapons=read_all(dc.open("weapons.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let settings=read_all(dc.open("player-weapon-settings.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let data=CombatData::parse(&[("weapons",&weapons),("player-weapon-settings",&settings)])?;
        let w=data.pickup_models[&sid("beretta-pistol")];
        assert_eq!(w,0xf7dbf4c5);
        assert_eq!((data.weapons[&w].clip,data.pickup_amounts[&w]),(15,[22,26]));
        assert_eq!([0.0,0.5,0.99].map(|r|CombatData::default_pickup_amount(w,[22,26],false,r)),[22,24,26]);
        assert_eq!(CombatData::default_pickup_amount(w,[22,26],true,0.5),48);
        assert_eq!(CombatData::default_pickup_amount(0x7f3fd992,[22,26],true,0.5),24);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_shambhala_hide_hud_is_a_per_frame_request() -> Result<()> {
        let data=installed_archive("hide-hud-sham-disc","dc1.psarc")?;
        let bytes=read_all(data.open("ss-sham.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let mut stage=Stage::default();
        let base=rt.dc.load(sid("ss-sham"),&bytes)?.base;
        for fun in [0x157dc,0x159bc] {
            assert!(!rt.inner.game.hud_hidden(rt.inner.frame));
            rt.run_lambda(&mut stage,base+fun,&[])?;
            assert!(rt.inner.game.hud_hidden(rt.inner.frame));
            rt.tick(&mut stage)?;
        }
        assert!(!rt.inner.game.hud_hidden(rt.inner.frame));
        let mut ammo=crate::hud::AmmoRequest::default(); assert!(!ammo.visible(0.,false,false));
        assert!(ammo.visible(0.,true,false)); assert!(!ammo.visible(0.,true,true));
        ammo.grenade_active(10.);assert!(ammo.visible(11.99,false,false));assert!(!ammo.visible(12.,false,false));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_ice_cave_draw_reticle_reads_weapon_layers() -> Result<()> {
        let data=installed_archive("ice-reticle21","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let read=|name:&str|read_all(data.open(&format!("{name}.bin"))?.as_ref(),PACKAGE_LIMIT);
        let m=rt.dc.load(sid("ss-ice-cave"),&read("ss-ice-cave")?)?.base;
        rt.inner.frame=41;
        rt.run_lambda(&mut stage,m+0x15b84,&[])?;
        assert_eq!(rt.inner.game.reticle_frame,None,"requires the original process Boolean");
        let owner=rt.spawn(sid("ice-reticle-fixture"),0x12755341,None)?;
        rt.inner.procs[owner].vars.insert(0x22447039,1);
        rt.run_owned_lambda_for_test(&mut stage,owner,m+0x15b84)?;
        assert_eq!(rt.inner.game.reticle_frame,Some(41));
        assert!(!rt.inner.game.flags.contains_key(&sid("draw-reticle")));
        let hud=crate::hud::reticles(&read("hud-settings")?)?;
        let pak=installed_archive("ice-hud-pak21","pak22.psarc")?;
        let reader=pak.open("hud.pak")?;
        let dir=Directory::read(reader.as_ref())?;
        let loaded=crate::mesh::Loaded::read(reader.as_ref(),PACKAGE_LIMIT)?;
        let materials=crate::hud::materials(&loaded,&dir)?;
        for (w,rect) in [(sid("pistol-semi-a"),[624,344,32,32]),(0x559126b0,[629,350,21,21])] {
            let p=hud.get(&w).context("original weapon reticle profile")?;
            for (i,layer) in p.layers.iter().enumerate() {
                let &(tex,mask)=materials.get(&layer.to_lowercase()).context("original HUD texture material")?;
                let desc=|id:u32|dir.items.iter().filter(|i|i.kind=="VRAM_DESC").filter_map(|i|crate::texture::VramDesc::read(reader.as_ref(),i.payload_offset).ok()).find(|d|d.id==id);
                let pixels=desc(mask.unwrap_or(tex)).context("reticle texture")?.decode(reader.as_ref(),dir.texture_base)?;
                assert!(pixels.rgba.chunks_exact(4).any(|px|px.iter().any(|v|*v>0)), "empty original layer");
                let draw=p.command(i as u32,layer.clone(),SCREEN);
                assert_eq!(draw["layer"]["rect"],json!(rect));assert_eq!(draw["layer"]["paint"]["asset"],json!(layer));
            }
        }
        rt.tick(&mut stage)?;assert_ne!(rt.inner.game.reticle_frame,Some(rt.inner.frame),"no permanent crosshair");
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_train_director_switch_changes_real_cooldown() -> Result<()> {
        use crate::grenade_director::{Director, SINGLE_PLAYER};
        let data=installed_archive("train-director21","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        for m in ["dda-settings","grenade-magnet","ss-train"] {
            rt.dc.load(sid(m), &read_all(data.open(&format!("{m}.bin"))?.as_ref(),PACKAGE_LIMIT)?)?;
        }
        let m=rt.dc.module(sid("ss-train")).unwrap().base;
        rt.run_lambda(&mut stage,m+0x1c178,&[])?;
        assert_eq!(rt.inner.game.grenade_director.name,SINGLE_PLAYER,"no player process");
        let pos=glam::Vec3::new(12.,0.,5.);
        stage.player_locator=Some((pos.to_array(),glam::Quat::IDENTITY.to_array()));
        rt.run_lambda(&mut stage,m+0x1c178,&[])?;
        let d=&mut rt.inner.game.grenade_director;
        assert_eq!(d.name,0x482710f5);
        assert_eq!(d.profile.as_ref().unwrap().interval,[10000.,10000.]);
        d.enable(0.); assert!(!d.opportunity(300,pos,true,false));
        rt.run_lambda(&mut stage,m+0x1c618,&[])?;
        let d=&mut rt.inner.game.grenade_director;
        assert_eq!(d.name,SINGLE_PLAYER);assert_eq!(d.profile.as_ref().unwrap().interval,[8.,18.]);
        assert!(!d.opportunity(10000,pos,true,false),"changing a profile must not reset pending 10,000s cooldown");
        d.enabled=false; d.enable(0.);
        assert!(!d.opportunity(300,pos,true,false));assert!(!d.opportunity(2699,pos,true,false));
        assert!(d.opportunity(2700,pos,true,false));assert_eq!(d.requests(0.5),1);
        d.accepted(2700,0.5);assert!(!d.opportunity(6599,pos,true,false));assert!(d.opportunity(6600,pos,true,false));
        assert!(!d.opportunity(6700,pos,false,false));assert!(!d.opportunity(6701,pos,true,false));
        assert!(!Director::in_range(80.99)&&Director::in_range(81.)&&Director::in_range(625.)&&!Director::in_range(625.01));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_precipitation_type_and_area_packet_are_independent() -> Result<()> {
        let source=installed_archive("precip-unit21","dc1.psarc")?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());let mut stage=Stage::default();
        for name in ["ss-train-wreck","render-settings"] {
            rt.dc.load(sid(name),&read_all(source.open(&format!("{name}.bin"))?.as_ref(),PACKAGE_LIMIT)?)?;
        }
        let base=rt.dc.module(sid("ss-train-wreck")).unwrap().base;
        rt.run_lambda(&mut stage,base+0x17748,&[])?;
        assert_eq!(rt.inner.game.precipitation.enabled,[true,false]);
        let table=crate::precipitation::materials(&read_all(source.open("rain-snow.bin")?.as_ref(),PACKAGE_LIMIT)?)?;
        let r=crate::precipitation::Profile::read(&rt.dc,sid("*war-temple-courtyard-rainy-render-settings-01*"))?.context("rainy temple")?;
        assert!(r.enabled);assert_eq!((r.cells,r.quads_per_cell,r.texture_slots),(4,11,32));assert_eq!(r.quad,[0.04,0.02]);
        assert_eq!(r.direction,glam::Vec3::new(0.3,-2.,0.5));assert_eq!(r.speed,13.0000095);
        assert_eq!(r.material_index,7);assert_eq!(table[7],sid("general/particles/rain-03/default"));
        assert_eq!(table[0],sid("general/particles/snowflake/default"));
        // Actual presented camera/area at frame 150 of sham-alley-intro.
        // The six native cull planes live in a third DMA buffer, not the
        // particle input packet or executable text.
        let p=crate::precipitation::Profile::read(&rt.dc,0x2f38d0ae)?.context("Shambhala weather area")?;
        let eye=glam::Vec3::new(99.57436,8.655443,60.61154);let forward=glam::Vec3::new(2.5922394,-1.0908537,2.844349).normalize();
        let view=glam::Mat4::look_to_rh(eye,forward,glam::Vec3::Y);
        let vp=glam::Mat4::perspective_rh(58.71551f32.to_radians(),16./9.,0.05,20000.)*view;
        let mut packet=p.packet(eye,eye,forward,forward.cross(glam::Vec3::Y).normalize(),2.384,2.368);
        crate::precipitation::Profile::camera_matrices(&mut packet,view,view);
        let root=std::path::PathBuf::from(std::env::var_os("UNCHARTED2_ROOT").context("game root")?);
        let r=crysirror_core::service::MemoryAssetReader(std::fs::read(root.join("PS3_GAME/USRDIR/EBOOT.elf"))?.into());
        let points=crate::water::RainCurve::from_elf(&r)?.job_points();
        let mut job=vec![0;0x6bf0];crysirror_resource::read_exact_at(&r,0xc5e600,&mut job)?;
        let quads=crate::precip_spu::geometry(&job,&points,&packet,vp)?;
        println!("real alley camera: {p:?}: {} visible-cell quads",quads.len());assert!(!quads.is_empty());
        let half=|b:&[u8]|{
            let h=u16::from_be_bytes([b[0],b[1]]);let sign=if h&0x8000!=0{-1.0}else{1.0};let e=(h>>10)&31;let frac=(h&1023)as f32;
            if e==0{sign*frac*2f32.powi(-24)}else if e==31{f32::NAN}else{sign*(1.+frac/1024.)*2f32.powi(i32::from(e)-15)}
        };
        let mut screen=0;let mut subpixel_area=0.;for q in &quads {
            let project=|j|{let v=&q[j..j+8];let pos=eye+glam::Vec3::new(half(&v[0..2]),half(&v[2..4]),half(&v[4..6]));let c=vp*pos.extend(1.);(c.truncate()/c.w,c.w)};
            let (a,w)=project(0);if w>0.&&a.x.abs()<1.&&a.y.abs()<1.&&a.z>0.&&a.z<1. {
                screen+=1; let(b,_)=project(8);let(c,_)=project(16);subpixel_area+=((b-a).x*(c-a).y-(b-a).y*(c-a).x).abs()*640.*360.;
            }
        }
        println!("alley actual in-frustum anchors {screen}, projected polygon area {subpixel_area:.1} pixels"); assert!(screen>0&&subpixel_area>1.);
        let archive=installed_archive("rain-live-material","pak22.psarc")?;let r=archive.open("particle.pak")?;
        let (atlas,sparkle,m)=crate::precipitation::draw::original_material(r.as_ref(),PACKAGE_LIMIT,table[p.material_index as usize])?;
        assert_eq!((atlas.width,atlas.height),(1024,128));assert!(sparkle.is_some());
        assert!(atlas.rgba.chunks_exact(4).map(|c|c[1]).min()<atlas.rgba.chunks_exact(4).map(|c|c[1]).max());
        assert!((m.alpha-0.43).abs()<1e-5&&m.exponent==7.);
        rt.run_lambda(&mut stage,base+0x176c8,&[])?;assert_eq!(rt.inner.game.precipitation.enabled,[false,false]);
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires original BCAS20097 EBOOT and dc1.psarc"]
    fn installed_tanker_snow_motion_round_trips_affine_space_not_clip_space()->Result<()>{
        use glam::{Mat4,Vec3};
        let source=installed_archive("tanker-weather-vertex","dc1.psarc")?;
        let mut dc=crate::dc::Dc::default();dc.load(sid("render-settings"),&read_all(source.open("render-settings.bin")?.as_ref(),PACKAGE_LIMIT)?)?;
        let p=crate::precipitation::Profile::read(&dc,0xf8cd5e96)?.context("tanker outdoor weather")?;
        assert_eq!((p.kind,p.quad,p.material_index),(0,[0.05;2],8));
        let eye=Vec3::new(2.444802,19.673336,-78.16961);let target=Vec3::new(1.9171356,19.82912,-79.00465);
        let f=(target-eye).normalize();let up=Vec3::new(0.08321844,0.98779106,0.13169512);let side=f.cross(up).normalize();
        let v=Mat4::look_to_rh(eye,f,up);let vp=Mat4::perspective_rh(20.861694f32.to_radians(),16./9.,0.1,20000.)*v;
        let root=std::path::PathBuf::from(std::env::var_os("UNCHARTED2_ROOT").context("game root")?);
        let src=crysirror_core::service::MemoryAssetReader(std::fs::read(root.join("PS3_GAME/USRDIR/EBOOT.elf"))?.into());
        let points=crate::water::RainCurve::from_elf(&src)?.job_points();let mut job=vec![0;0x6bf0];crysirror_resource::read_exact_at(&src,0xc5e600,&mut job)?;
        let packet=|old|{let mut pkt=p.packet(eye,eye,f,side,17.20,17.184);
            if old{for(offset,m)in [(128,v),(192,vp),(256,vp)]{for(i,x)in m.to_cols_array().into_iter().enumerate(){pkt[offset+i*4..offset+i*4+4].copy_from_slice(&x.to_be_bytes());}}}
            else{crate::precipitation::Profile::camera_matrices(&mut pkt,v,v);}
            crate::precip_spu::geometry(&job,&points,&pkt,vp)};
        let half=|p:&[u8]|{let h=u16::from_be_bytes([p[0],p[1]]);let sign=if h&0x8000!=0{-1.}else{1.};let e=(h>>10)&31;let m=(h&1023)as f32;
            if e==0{sign*m*2f32.powi(-24)}else if e==31{f32::NAN}else{sign*(1.+m/1024.)*2f32.powi(e as i32-15)}};
        let measure=|data:&[[u8;32]]|{let mut sides=Vec::new();for q in data{let ps=q.chunks_exact(8).map(|b|Vec3::new(half(b),half(&b[2..]),half(&b[4..]))).collect::<Vec<_>>();
            let l=(1..4).map(|i|ps[i].distance(ps[0])).fold(0f32,f32::max);if l.is_finite()&&l>0.{sides.push(l);}}
            sides.sort_by(f32::total_cmp);[sides[sides.len()/2],sides[sides.len()*95/100],sides[sides.len()*99/100],*sides.last().unwrap()]};
        let old=packet(true)?;let new=packet(false)?;assert_eq!(old.len(),new.len());assert!(!new.is_empty());let a=measure(&old);let b=measure(&new);
        println!("{} retail snow quads: old D50/95/99/max={a:?} m; affine={b:?} m",new.len());
        assert!(a[0]>20. && b[3]<0.12,"authored 5 cm flakes have a bounded moving diagonal, not a camera translation");Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_temple_weather_and_physical_reflection_units() -> Result<()> {
        use crate::water::ReflectionChoice;
        use glam::Vec3;
        let source=installed_archive("temple-script21","dc1.psarc")?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let mut stage=Stage::default();
        let bytes=read_all(source.open("ss-temple.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let module=rt.dc.load(sid("ss-temple"),&bytes)?.clone();
        let levels=installed_archive("temple-reflection21","pak22.psarc")?;
        let pak=crate::mesh::Loaded::read(levels.open("war-temple-1-entrance-sunny.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let units=crate::water::bodies(&pak,&pak.directory)?;
        assert_eq!(units.iter().map(|w|w.id).collect::<Vec<_>>(),[0x3b,0x3a]);
        let temple=crate::mesh::Loaded::read(levels.open("war-temple-1-entrance-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let world=crate::mesh::Loaded::read(levels.open("world-warzone-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let origin=crate::region::package_origin(&temple)?;
        let at=world.directory.items.iter().find(|i|i.kind=="REGION_TREE").context("Warzone world regions")?.payload_offset as usize;
        let vols=crate::trigger::regions(&world,at)?;
        let eye=glam::Vec3::new(-78.9539,17.4243,-29.4404);
        let r=vols.iter().find(|r|r.name=="regionshape-6539").context("temple pool volume")?;
        assert!(r.categories.contains(&sid("camera")));assert!(!r.contains_local(eye));assert!(r.contains_local(eye+origin-crate::region::package_origin(&world)?));
        let loads=crate::region::load_regions(&world,at)?;
        let lr=loads.iter().find(|r|r.name=="regionshape-6539").context("temple pool streaming entry")?;
        assert!(crate::region::levels(lr,1).0.iter().any(|x|x=="war-temple-1-entrance-sunny"));
        let receivers=crate::water::reflection_receivers(&pak,&pak.directory)?;
        assert_eq!(receivers.len(),2);
        assert_eq!(receivers.iter().map(|m|m.fragments[0].triangles.len()).collect::<Vec<_>>(),[128,128]);
        assert!(receivers.iter().all(|m|m.groups[0].material.name.ends_with("surface-puddlemtl")));
        let rainy=crate::mesh::Loaded::read(levels.open("war-temple-courtyard-rainy.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let r=crate::water::reflection_receivers(&rainy,&rainy.directory)?;
        assert!(r.iter().all(|m|m.groups[0].material.name.contains("puddle-reflect")),"adjacent nonreflective water must not receive the mirror");
        let corridor=crate::mesh::Loaded::read(levels.open("war-temple-1-hallways-entrance-water.pak")?.as_ref(),PACKAGE_LIMIT)?;
        assert!(scene::meshes_of(&corridor,&corridor.directory)?.is_empty(),"separate WATER_DATA receiver is absent from PM_COLLECTION");
        assert_eq!(crate::water::reflection_receivers(&corridor,&corridor.directory)?.len(),1);

        for path in ["war-temple-1-hallways-entrance.pak","war-temple-1-entrance-sunny.pak","museum-sewer-start.pak"]{
            let rd=levels.open(path)?;let lp=crate::mesh::Loaded::read(rd.as_ref(),PACKAGE_LIMIT)?;
            for m in crate::water::reflection_receivers(&lp,&lp.directory)?{
                let key=m.groups[0].material.name.clone();
                let doc=scene::document_lit(path,&[m],rd.as_ref(),&lp.directory,MAX_TEXTURE,None,None)?;
                assert!(!doc.meshes.is_empty(),"{path} {key} has no submitted mesh");
                doc.to_glb().with_context(||format!("{path}: {key}"))?;
            }
        }

        for (offset,id,height) in [(0x15874,0x3b,17.0535f32)] {
            rt.run_lambda(&mut stage,module.base+offset,&[])?;
            let choice=rt.inner.game.water_reflection;
            assert_eq!(choice,ReflectionChoice::Unit(id));
            let volume=choice.resolve(&units,|_| Vec3::ZERO).context("retail reflection unit")?;
            let [eye,_,up]=volume.reflected_view(Vec3::Y*(height+2.),Vec3::ZERO,Vec3::Y).unwrap();
            assert!((eye.y-(height-2.)).abs()<0.0001 && up==Vec3::NEG_Y);
            assert!(choice.resolve(&[],|_| Vec3::ZERO).is_none());
        }
        assert_eq!(rt.call_for_test(&mut stage,"lerp-reflection-plane-of-water-units",&[1,0x3b,0x3a,0.25f32.to_bits()])?,1);
        let both=rt.inner.game.water_reflection;
        let volume=both.resolve(&units,|_|Vec3::ZERO).context("interpolated volume")?;
        assert!((-volume.plane.w-(-7.946625)).abs()<0.001);
        assert_eq!(rt.call_for_test(&mut stage,"use-water-unit-for-reflection",&[0x3a,0])?,1);
        assert_eq!(rt.inner.game.water_reflection,both);
        assert_eq!(rt.call_for_test(&mut stage,"set-rain-state",&[])?,0);
        assert_eq!(rt.call_for_test(&mut stage,"set-rain-state",&[1])?,1);
        assert_eq!(rt.inner.game.precipitation.enabled,[true,false]);
        for rel in [0x1a604u32,0x1a614] { rt.run_lambda(&mut stage,module.base+rel,&[])?; }
        let rain=rt.inner.game.precipitation.override_values.context("temple rain")?;
        let wind=rt.inner.game.wind.context("temple wind")?;
        assert_eq!(rain.scalars,[0.5,4.,11.,3.,13.0000095,0.1]);
        assert!(rain.direction.is_finite() && wind.direction.is_finite());
        assert_eq!(rain.direction,Vec3::new(0.3,-2.,0.5));
        assert_eq!(wind.scalars,[0.,0.3,3.,11.,2.,0.02,6.,0.2,3.]);
        assert_eq!(wind.direction,Vec3::new(-0.7,0.1,1.));
        let root=std::path::PathBuf::from(std::env::var_os("UNCHARTED2_ROOT").unwrap());
        let file=crysirror_core::service::MemoryAssetReader(std::fs::read(root.join("PS3_GAME/USRDIR/EBOOT.elf"))?.into());
        let curve=crate::water::RainCurve::from_elf(&file)?;
        let volume=crate::sound::Tone {volume:-66,offset:0,size:0};
        let samples=[0.,10.,20.,30.].map(|t|curve.sound_register(rain,t));
        assert!(samples.iter().any(|v|*v!=samples[0]));
        for &v in &samples { assert_eq!(volume.weather_gain(3,Some(v),None), f32::from(v)/127.); }
        let wind_tone=crate::sound::Tone{volume:-65, ..volume};
        let windy=[0.,10.,20.,30.].map(|t|wind.listener_gain(Vec3::new(1.,2.,3.),t));
        assert_eq!(samples,[127,117,102,125]);assert!(windy.iter().any(|v|*v!=windy[0]));
        assert_eq!(wind_tone.weather_gain(3,Some(0),Some(windy[0])),f32::from(windy[0])/127.);
        println!("Temple rain {rain:?} wind {wind:?} Scream61={samples:?} Scream60={windy:?}");
        Ok(())
    }

    #[cfg(feature="runtime")]
    #[test]
    #[ignore="requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_museum_camera_spline_runs_the_reflection_process() -> Result<()> {
        let levels=installed_archive("museum-water21","pak22.psarc")?;
        let modules=installed_archive("museum-water21","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        game.load(&modules,&mut stage,"ss-global")?;
        let src=crate::mesh::Loaded::read(levels.open("museum-sewer-start-ingame10.pak")?.as_ref(),PACKAGE_LIMIT)?;
        let tree=src.directory.items.iter().find(|i|i.kind=="REGION_TREE").context("museum regions")?;
        let region=crate::trigger::regions(&src,tree.payload_offset as usize)?.into_iter().find(|r|r.name=="rs-302-to-303-refl-3").context("museum reflection rig")?;
        assert_eq!(region.state_script,Some(0xfb06e328));
        let id=region.id;
        stage.regions.push((region,[None;3]));
        let spline=sid("lerp-12-to-11-spline-1");
        assert_eq!(World::property(&stage,id,sid("spline-name")),Some(crate::ss::Property::Sid(spline)));
        stage.splines.extend(crate::nav::splines(&src,&src.directory)?.into_iter().map(|s|(s.id,s)));
        let len=stage.splines[&spline].length();
        NaughtyDogVm::start_region_scripts(&mut game,&stage)?;
        game.rt.tick(&mut stage)?;
        for t in [0.2,0.5,0.8]{
            let eye=stage.splines[&spline].at(t*len).0;
            stage.camera_view=Some((eye.to_array(),[0.,0.,1.],[0.,1.,0.],55.));
            game.rt.post_region_event(id,sid("inside"),sid("player"));
            game.rt.tick(&mut stage)?;
            let crate::water::ReflectionChoice::Between(a,b,actual)=game.rt.inner.game.water_reflection else{anyhow::bail!("retail process never selected the blend: {:?} errors {:?}",game.rt.inner.game.water_reflection,game.rt.inner.errors);};
            assert_eq!((a,b),(12,11));assert!((actual-t).abs()<0.035,"{actual} vs {t}");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_vox_mp_top_level_sync_rebinds_live_stage_speech() -> Result<()> {
        let source=installed_archive("vox-mp-sync","dc1.psarc")?;
        let mut rt=crate::ss::Runtime::new(crate::dc::Dc::default());
        let mut stage=Stage::default();
        let id=0x007a_0d5d;
        assert!(!World::say(&mut stage,sid("player"),id));
        let bytes=read_all(source.open("vox-mp.bin")?.as_ref(),PACKAGE_LIMIT)?;
        let module=rt.dc.load(sid("vox-mp"),&bytes)?.clone();
        let top=module.entries.iter().find(|(k,_)| *k==sid("top-level")).context("original module top-level")?.1;
        rt.run_lambda(&mut stage, top,&[])?;
        assert_eq!(stage.mp_vox.as_ref().context("voice sync")?.vox.len(),129);
        World::preroll_speech(&mut stage,sid("player"),id);
        assert!(stage.speech_prerolls.iter().any(|line|line=="coop-vil-sold-t3-001"));
        assert!(World::say(&mut stage,sid("player"),id));
        assert!(stage.speech_requests.last().unwrap().1.starts_with("coop-vil-sold"));
        let speech=installed_archive("vox-mp-sync-english","sound1/speech/english.psarc")?;
        let line=&stage.speech_requests.last().unwrap().1;
        let xvag=read_all(speech.open(&format!("{line}.xvag"))?.as_ref(), MAX_LINE)?;
        let header=crysirror_audio::xvag::Header::parse(&xvag)?;
        assert!(header.rate>0 && header.frames>0);
        let wave=crysirror_audio::xvag::to_wave(&xvag)?;
        assert!(wave.starts_with(b"RIFF") && wave.len()>44);
        // A second native sync rebinds instead of appending stale resident records.
        rt.dc.modules.clear();
        assert_eq!(rt.call_for_test(&mut stage,"sync-vox-mp-meta-data",&[])?,0);
        assert!(!World::say(&mut stage,sid("player"),id));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_recovery_fringe_and_hair_use_original_transparency_not_transparent_scalp() -> Result<()> {
        let actors = installed_archive("recovery-hair-cards","actor27.psarc")?;
        for (art,stroke,mask) in [("hero-parka","/new-hair-2/default",0xf86d3077u32),
                                    ("elena-winter-beatup-wet","/new_elena_hair/default",0xd79dd5b1u32)] {
            let src=actors.open(&format!("{art}.pak"))?;
            let dir=Directory::read(src.as_ref())?;
            let meshes=scene::package_meshes(src.as_ref(),&dir,PACKAGE_LIMIT)?;
            let groups=meshes.iter().flat_map(|m|&m.groups).filter(|g|g.material.name.ends_with(stroke)).collect::<Vec<_>>();
            assert!(!groups.is_empty());
            assert!(groups.iter().all(|g|g.material.hair_coverage==Some((mask,0.5))));
            let doc=scene::document_lit(art,&meshes,src.as_ref(),&dir,512,None,None)?;
            let mat=doc.materials.iter().find(|m|m.name.ends_with(stroke)).unwrap();
            assert_eq!(mat.alpha_mode,"BLEND");
            let draw=mat.engine.as_ref().unwrap();
            let Some(crysirror_scene::effect::ShaderEffect::HairStrands { env_scale,exponent,shift,.. })=draw.effect else {panic!("missing strand shader for {art}")};
            assert_eq!(draw.specular_factor,0.);
            assert!(draw.specular_texture.is_some(),"missing hair noise");
            assert!(draw.raster_queue.is_some_and(|q|!q.depth_write && q.order>2500),"no raster shadow submission for the masked strands");
            if art=="hero-parka" {assert_eq!(env_scale,0.);assert_eq!(exponent,[68.,146.]);assert_eq!(shift,[-0.19,-1.08]);}
            else {
                assert_eq!(env_scale,10.);assert_eq!(exponent,[29.,113.]);
                let cube=crysirror_image::decode_standard(&doc.images[draw.emissive_texture.context("local hair cubemap")?].0)?;
                assert_eq!([cube.width,cube.height],[96,64]);
                for (a,b) in draw.base_color_factor.iter().zip([0.19475798,0.1883121,0.17008445]) {assert!((*a-b).abs()<1e-4);}
            }
            draw.validate()?;
            let rgba=crysirror_image::decode_standard(&doc.images[mat.base_color_texture.unwrap()].0)?;
            if art=="elena-winter-beatup-wet" {assert_eq!([rgba.width,rgba.height],[256,512]);}
            for test in [0,1,2] {assert!(rgba.rgba.chunks_exact(4).any(|v| match test {0=>v[3]==0,1=>v[3]>0 && v[3]<250,_=>v[3]==255}));}
            if art=="hero-parka" {
                assert_eq!(doc.materials.iter().find(|m|m.name.ends_with("/new-hair-no-alpha/default")).unwrap().alpha_mode,"OPAQUE");
                assert_eq!(doc.materials.iter().find(|m|m.name.ends_with("/hero-head/default")).unwrap().alpha_mode,"OPAQUE","rear hair cannot overwrite the original head depth pass");
                let backing=doc.materials.iter().find(|m|m.name.ends_with("/shambala-creature/base/black/default")).context("head backing insert")?;
                let g=meshes.iter().flat_map(|m|&m.groups).find(|g|g.material.name==backing.name).context("original insert material")?;
                assert_eq!(g.material.parameter("g_cDiffuse"),Some([0.;4]));
                let p=backing.engine.as_ref().unwrap();
                assert_eq!(p.base_color_factor,[0.,0.,0.,1.]);assert_eq!(p.specular_factor,0.);

            }
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_recovery_cast_separates_local_green_mask_gloss_from_environment_reflections() -> Result<()> {
        use crysirror_scene::effect::ShaderEffect;
        let actors = installed_archive("recovery-cast-gloss", "actor27.psarc")?;
        for (art, surfaces) in [
            ("hero-parka", &[("/hero-head/default", 0.23, 16.), ("/hero-parka-cloth/dirty-low", 0.35, 67.)][..]),
            ("chloe-winter", &[("/jacket/default", 2., 42.)][..]),
        ] {
            let src = actors.open(&format!("{art}.pak"))?;
            let dir = Directory::read(src.as_ref())?;
            let meshes = scene::package_meshes(src.as_ref(), &dir, PACKAGE_LIMIT)?;
            let doc = scene::document_lit(art, &meshes, src.as_ref(), &dir, 512, None, None)?;
            for &(suffix, scale, power) in surfaces {
                let mat = doc.materials.iter().find(|m|m.name.ends_with(suffix)).context("retail surface")?;
                let p = mat.engine.as_ref().context("runtime surface")?;
                assert!(matches!(p.effect, Some(ShaderEffect::MaskedLocalGloss { strength, exponent, .. }) if
                    (strength - scale).abs() < 1e-4 && exponent == power), "{art} {suffix}: {:?}",p.effect);
                assert_eq!((p.specular_factor, p.metallic_factor), (0., 0.), "{suffix} must not sample generic scene reflection");
                let mask = crysirror_image::decode_standard(&doc.images[p.specular_texture.context("green spec mask")?].0)?;
                assert!(mask.rgba.chunks_exact(4).any(|px|px[1]<16));
                assert!(mask.rgba.chunks_exact(4).any(|px|px[1]>90));
                p.validate()?;
            }
            assert!(doc.materials.iter().any(|m| m.engine.as_ref().is_some_and(|e|matches!(e.effect, Some(ShaderEffect::AuthoredEyeReflection { .. })))));
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_recovery_cast_binds_authored_eye_reflection_lash_tint_and_separate_eyeballs() -> Result<()> {
        let actors = installed_archive("recovery-eye-material", "actor27.psarc")?;
        for (art, rig, scale, env, lash) in [
            ("hero-parka", "proto", 0.35, 1.65, [0.02; 3]),
            ("chloe-winter", "chloe-base", 0.3, 2.0, [0.024132326, 0.011816084, 0.0045278976]),
            ("elena-winter-beatup-wet", "elena-base", 0.3, 2.0, [0.05; 3]),
        ] {
            let bind = crate::mesh::Loaded::read(actors.open(&format!("{rig}.pak"))?.as_ref(), PACKAGE_LIMIT)?;
            let skel = crate::skeleton::of_package(&bind)?.context("missing cast skeleton")?;
            let src = actors.open(&format!("{art}.pak"))?;
            let dir = Directory::read(src.as_ref())?;
            if art == "chloe-winter" {
                let package = crate::mesh::Loaded::read(src.as_ref(), PACKAGE_LIMIT)?;
                let code = crate::rsx::shader_program(&package, 16)?;
                // The old record-end calculation dropped the last two
                // multiply-adds (lighting * local cube, then corneal gate).
                let code_at = |i: usize| code.iter().scan(0, |pc, ins| {
                    let at=*pc; *pc += 16 + usize::from(ins.constant.is_some()) * 16;
                    Some((at, ins))
                }).find_map(|(at, ins)| (at == i).then_some(ins));
                for (pc,src,dst) in [(0x810, [1,2,0],0), (0x820,[0,0,4],0)] {
                    let ins = code_at(pc).context("original eye modulation instruction")?;
                    assert_eq!((ins.op,ins.dst,ins.mask), (crate::rsx::MAD,dst,[true,true,true,false]));
                    assert!(ins.sources.iter().zip(src).all(|(s,n)|s.operand==crate::rsx::Operand::Temp{half:true,index:n}));
                }
                assert_eq!(code_at(0x890).context("original HDR output")?.op, crate::rsx::MUL);
            }
            let mut meshes = scene::package_meshes(src.as_ref(), &dir, PACKAGE_LIMIT)?;
            scene::place_art_group(&mut meshes);
            let mut joints = std::collections::BTreeSet::new();
            for mesh in &meshes {
                for g in mesh.groups.iter().filter(|g|g.material.parameter("g_fPupilSize").is_some()) {
                    for f in &mesh.fragments[g.fragments.clone()] {
                        assert_eq!(f.uvs.len(), f.positions.len());
                        for vertex in &f.skin {
                            assert_eq!(vertex.len(), 1);
                            assert!((vertex[0].1 - 1.).abs() < 1e-5);
                            joints.insert(skel.names[vertex[0].0 as usize].as_str());
                        }
                    }
                }
            }
            assert_eq!(joints.into_iter().collect::<Vec<_>>(), ["l_eyeball", "r_eyeball"]);
            let model = scene::document_lit(art, &meshes, src.as_ref(), &dir, 512, None, None)?;
            let eye = model.materials.iter().find_map(|m|m.engine.as_ref().filter(|e|matches!(e.effect, Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection { .. })))).context("authored eye material")?;
            eye.validate()?;
            assert!(matches!(eye.effect, Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection { diffuse_scale, .. }) if diffuse_scale == scale));
            assert_eq!(eye.specular_factor, 0.);
            assert!(matches!(eye.effect, Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection { env_scale, highlight_exponent: 1582., .. }) if env_scale==env));
            let iris = eye.base_color_texture.context("original eye color and height")?;
            let image = crysirror_image::decode_standard(&model.images[iris].0)?;
            assert_eq!([image.width, image.height], [256, 256], "{art} iris texture");
            let center = ((image.height / 2 * image.width + image.width / 2) * 4) as usize;
            let rgba = &image.rgba[center..center+4];
            assert!(rgba[..3].iter().all(|v| *v <= 8) && rgba[3] <= 12, "{art} center {rgba:?}");
            let at = eye.emissive_texture.context("local eye reflection")?;
            let atlas = crysirror_image::decode_standard(&model.images[at].0)?;
            assert_eq!((atlas.width, atlas.height), (192, 128));
            let lash_mat = model.materials.iter().find(|m|m.name.contains("eyelash")).context("authored lashes")?;
            assert_eq!(lash_mat.alpha_mode, "BLEND");
            assert_eq!(&lash_mat.engine.as_ref().unwrap().base_color_factor[..3], &lash);
            let mask = crysirror_image::decode_standard(&model.images[lash_mat.base_color_texture.unwrap()].0)?;
            assert!(mask.rgba.chunks_exact(4).any(|px|px[3]==0));
            assert!(mask.rgba.chunks_exact(4).any(|px|px[3]>200));
        }
        // The courtyard guardian uses the same eye program but has an
        // HDR diffuse gain; do not clamp it or put it in a glTF tint.
        let src = actors.open("sla.pak")?;
        let dir = Directory::read(src.as_ref())?;
        let meshes = scene::package_meshes(src.as_ref(), &dir, PACKAGE_LIMIT)?;
        let model = scene::document_lit("sla", &meshes, src.as_ref(), &dir, 512, None, None)?;
        let eye = model.materials.iter().filter_map(|m|m.engine.as_ref()).find(|e|
            matches!(e.effect, Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection { diffuse_scale: 1.45, .. }))
        ).context("guardian HDR eye scale")?;
        eye.validate()?;
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_opening_camera_and_input_receiver_activate_in_either_process_order() -> Result<()> {
        for task in ["train-wreck-climb","train-wreck-first/train-wreck-climb","train-wreck/train-wreck-climb"] {
            Config { task: Some(task.into()), ..Default::default() }.validate()?;
        }
        for task in ["/train-wreck-climb","train-wreck/","train-wreck/foo/other","../foo"] {
            assert!(Config { task: Some(task.into()), ..Default::default() }.validate().is_err());
        }
        let modules = installed_archive("train-opening-control", "dc1.psarc")?;
        // Gate ordinary New Game and the later return against distinct authored
        // task records *and* the cliff camera process's first story event.
        for (route, chapter, world) in [("first","train-wreck-first","world-train-wreck-first"),("revisit","train-wreck","world-train-wreck")] {
            let mut stage = Stage::default();
            let mut game = crate::game::Game::boot(&modules, &mut stage)?;
            let mut guard = crate::train_replay::Guard::new(route)?;
            if route=="first" {
                let (i,j)=game.story_task_address().context("New Game entry")?;
                let node=&game.rt.inner.tasks.nodes[i];
                let sub=&node.subnodes[j];
                guard.new_game=true;
                guard.plan(&node.name,&sub.name,&sub.level,&node.world)?;
                assert_eq!(sub.manager,crate::task::Manager::PlayMovie("intro-cliffhanger".into()));
                guard.intro_played=true; // runtime marks this only after successful open
            }
            game.load(&modules, &mut stage, "ss-train-wreck")?;
            let rt=&mut game.rt;
            let at=rt.inner.tasks.find_in_node(sid(chapter),sid("train-wreck-climb")).context("train climb")?;
            rt.select_task(at)?;
            let n=&rt.inner.tasks.nodes[at.0];
            let sub=&n.subnodes[at.1];
            assert_eq!((n.world.as_str(),sub.level.as_str()),(world,"train-wreck-climb-fg"));
            guard.plan(&n.name,&sub.name,&sub.level,&n.world)?;
            stage.levels.insert(0x13b1_70d3);
            let proc=rt.spawn(sid("ss-train-wreck-cliff-cam-1"),0x5aea_301b,None)?;
            assert_eq!(rt.inner.procs[proc].vars.get(&0x2917bfcc),Some(&1),"original first-interior shots start enabled");
            assert_eq!(rt.inner.procs[proc].vars.get(&0xc5f03b3d),Some(&0));
            assert_eq!(rt.inner.procs[proc].vars.get(&0x96d4a963),Some(&sid("chud")));

            for tick in 0..8 {
                stage.now=1.+f64::from(tick)/60.;
                rt.tick(&mut stage)?;
                guard.observe(rt.inner.procs[proc].state.map(|p|rt.dc.mem.u32(p)).transpose()?)?;
            }
            assert!(guard.verified,"unverified {route} actual original story state");
        }
        for reverse in [false, true] {
            let mut stage = Stage::default();
            let mut game = crate::game::Game::boot(&modules, &mut stage)?;
            game.load(&modules, &mut stage, "ss-train-wreck")?;
            let rt = &mut game.rt;
            let opening = rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid("train-wreck-climb")).context("first climb")?;
            rt.select_task(opening)?;
            stage.levels.insert(0x13b1_70d3);
            let camera = (sid("ss-train-wreck-cliff-cam-1"), 0x5aea_301b);
            let control = (sid("ss-train-wreck-control-disabler-1"), sid("ss-train-wreck-control-disabler-1"));
            for (name,script) in if reverse {[control,camera]} else {[camera,control]} {
                rt.spawn(name,script,None)?;
            }
            for tick in 0..8 {
                stage.now=1.+f64::from(tick)/60.;
                rt.tick(&mut stage)?;
            }
            let receiver=rt.process_by_name(control.0).context("input receiver")?;
            let state=rt.inner.procs[receiver].state.context("receiver state")?;
            assert_eq!(rt.dc.mem.u32(state)?,0xb2be_ed83, "camera-first={}",!reverse);
            assert_eq!(stage.controls,Some(true),"camera-first={}",!reverse);
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_ladder_car_shake_uses_delta_track_not_a_cinematic_exit() -> Result<()> {
        let modules=installed_archive("train-ladder-react", "dc1.psarc")?;
        let mut stage=Stage::default();
        let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        game.load(&modules,&mut stage,"ss-train-wreck")?;
        let rt=&mut game.rt;
        let task=rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid("train-wreck-treadmill")).context("first treadmill")?;
        rt.select_task(task)?;
        for car in ["train-wreck-car-a-1","train-wreck-car-b-1"] {stage.entities.insert(sid(car),Vec::new());stage.visible.insert(sid(car));}
        let name=sid("ss-train-wreck-cliff-climb-1"); let i=rt.spawn(name,0x263222bd,None)?;
        let owner=sid("train-wreck-car-a-1");rt.spawn(owner,sid("ss-ladder-grab-listener"),None)?;
        for tick in 0..20 {stage.now=1.+f64::from(tick)/60.;rt.tick(&mut stage)?;}
        let state=rt.inner.procs[i].state.context("original ladder listener")?;
        assert_eq!(rt.dc.mem.u32(state)?,0x8fdb6de2);
        assert!(rt.post_hold_acquired(owner)?);
        for tick in 20..100 {stage.now=1.+f64::from(tick)/60.;rt.tick(&mut stage)?;}
        let a=stage.animations.get_mut(&sid("player")).context("retail ladder reaction")?;
        assert_eq!(a.clip,sid("drake-ladder-react-add"));
        assert_eq!(a.options.track,1); assert_eq!(a.options.blend_in,Some(0.3));
        a.source=Some(("train-wreck-car-a".into(),"drake-ladder-react-add".into()));
        a.additive=true;
        assert!(a.additive_reaction());
        a.options.track=0; assert!(!a.additive_reaction());
        assert!(!rt.post_pullup_started(sid("unrelated"))?);
        assert!(rt.post_pullup_started(owner)?);
        for tick in 100..150 {stage.now=1.+f64::from(tick)/60.;rt.tick(&mut stage)?;}
        let clip=|actor:&str|stage.animations.get(&sid(actor)).map(|a|a.clip);
        assert_eq!(clip("player"),Some(sid("drake-climb-stumble")));
        assert_eq!(clip("train-wreck-car-a-1"),Some(sid("car-a-mid-climb-shift")));
        assert_eq!(clip("train-wreck-car-b-1"),Some(sid("car-b-mid-climb-shift")));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_shared_movement_state_handles_train_aisle_sprint() -> Result<()> {
        let modules=installed_archive("train-shared-events","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        game.load(&modules,&mut stage,"ss-train-wreck")?;
        let rt=&mut game.rt;
        let task=rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid("train-wreck-treadmill")).context("first treadmill")?;
        rt.select_task(task)?;
        let owner=sid("ss-move-type-1");
        let i=rt.spawn(owner,sid("move-type"),Some(owner))?;
        for tick in 0..4 {stage.now=1.+f64::from(tick)/60.;rt.tick(&mut stage)?;}
        assert_eq!(rt.inner.movement,[sid("walk-hurt"),sid("walk-hurt")]);
        assert_eq!(rt.dc.mem.u32(rt.inner.procs[i].state.context("walk state")?)?,0xf209c884);
        // Original rs-shift-04's own immediate lambda sends this pair.
        rt.call_in_process_for_test(&mut stage,None,"send-event",&[0x70d80c4d,owner])?;
        for tick in 4..8 {stage.now=1.+f64::from(tick)/60.;rt.tick(&mut stage)?;}
        assert_eq!(rt.dc.mem.u32(rt.inner.procs[i].state.context("sprint state")?)?,0x70d80c4d);
        assert_eq!(rt.inner.movement,[sid("walk-fast-hurt"),sid("run-fast-hurt")]);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_train_lamps_are_renderable_but_have_no_foreground_collision() -> Result<()> {
        let actors=installed_archive("train-prop-collision","actor27.psarc")?;
        for art in ["train-wreck-car-a-lamp","train-wreck-car-a-lamp-lit","train-wreck-car-a"] {
            let src=actors.open(&format!("{art}.pak"))?;
            let p=crate::mesh::Loaded::read(src.as_ref(),PACKAGE_LIMIT)?;
            let rows=crate::collision::prop_objects(&p,&|_|None)?;
            assert!(p.directory.items.iter().any(|i|i.kind=="FOREGROUND_SECTION"));
            let real=rows.iter().any(|o|!o.triangles.is_empty() || !o.features.edges.is_empty());
            assert_eq!(real,art=="train-wreck-car-a","{art}");
        }
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_passenger_car_region_uses_the_live_foreground_binding_not_the_animation_ap() -> Result<()> {
        use glam::{Mat4,Vec3};
        let actors=installed_archive("wreck-region-body","actor27.psarc")?;
        let levels=installed_archive("wreck-region-window","pak22.psarc")?;
        let get=|a:&ArchiveMount,n:&str|crate::mesh::Loaded::read(a.open(n)?.as_ref(),PACKAGE_LIMIT);
        let actor=get(&actors,"wrk-passenger-car-02.pak")?;
        let sk=crate::skeleton::of_package(&actor)?.context("original car rig")?;
        let car=crate::collision::prop_objects(&actor,&|j|sk.inverse_bind.get(j).map(|m|Mat4::from_cols_array(m).inverse()))?;
        assert_eq!(car[0].joint.map(|j|sk.names[j].as_str()),Some("car_zrot"));
        let pack=get(&levels,"train-wreck-b-ingame10.pak")?;
        let r=pack.directory.items.iter().filter(|i|i.kind=="REGION_TREE").flat_map(|i|crate::trigger::regions(&pack,i.payload_offset as usize).unwrap()).find(|r|r.name=="rs-hill_slide-1").context("explosion region")?;
        let owner=r.parent.context("mounted on live passenger car")?;
        let sp=pack.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP").flat_map(|i|scene::spawner_records(&pack,i.payload_offset as usize).unwrap()).find(|s|sid(&s.name)==owner).context("region carrier")?;
        let expected=Vec3::from_array(sp.position);let authored_rotation=glam::Quat::from_array(sp.rotation).normalize();
        let clips=get(&actors,"anim-train-wreck-b.pak")?;
        let (name,off)=crate::anim::items(&clips).find(|(n,_)|*n=="wrk-passenger-car-02-start-idle-00").context("actual pre-slide pose")?;
        let clip=crate::anim::decode(&clips,off,&name,sk.animated)?;
        assert!(clip.align[0].0.length()<0.001 && clip.ap_reference[0].0.distance(expected)<0.01);
        let mut pose=vec![Mat4::IDENTITY;sk.names.len()];
        for j in sk.order(){
            let (mut t,mut r,mut sc)=sk.rest[j];
            if let Some(v)=clip.joints.get(j){
                if let Some(v)=&v.translation{t=v[0];} if let Some(v)=&v.rotation{r=v[0];} if let Some(v)=&v.scale{sc=v[0];}
            }
            let m=Mat4::from_scale_rotation_translation(sc,r,t);pose[j]=sk.parents[j].map_or(m,|k|pose[k]*m);
        }
        let palette=pose.into_iter().zip(&sk.inverse_bind).map(|(m,b)|m*Mat4::from_cols_array(b)).collect::<Vec<_>>();
        let mut stage=Stage::default();stage.spawners.insert(owner,sp);stage.entities.insert(owner,vec![11]);stage.visible.insert(owner);
        stage.poses.insert(owner,Mat4::IDENTITY);stage.ground.add_art_collision(11,&car,Mat4::IDENTITY.to_cols_array(),true);stage.ground.pose_body(11,&palette);
        let (p,q)=stage.region_frame(&r).context("actual binding")?;
        assert!(p.distance(expected)<0.01 && q.dot(authored_rotation).abs()>0.9999);
        let local=Vec3::new(0.1,5.7,-1.5);
        assert!(stage.holds_point(&r,(expected+authored_rotation*local).to_array()));
        assert!(!stage.holds_point(&r,local.to_array()));
        // The other consumer is the post-flashback get-up anchor, a child
        // with identity local transform, not an animation AP in world zero.
        let child=pack.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP")
            .flat_map(|i|scene::spawner_records(&pack,i.payload_offset as usize).unwrap())
            .find(|s|s.name=="pos-wrk-passenger-car-01-apref-1").context("actual get-up locator")?;
        let id=sid(&child.name);assert_eq!(child.parent.as_deref().map(sid),Some(owner));stage.spawners.insert(id,child);
        let ((t,_),bound)=stage.spawner_locator(id).unwrap();assert_eq!(bound,Some(owner));assert!(Vec3::from_array(t).distance(expected)<0.01);
        let offset=Vec3::new(7.,-2.,4.);stage.ground.move_body(11,Mat4::from_translation(offset).to_cols_array());
        let ((t,_),bound)=stage.spawner_locator(id).unwrap();assert_eq!(bound,Some(owner));assert!(Vec3::from_array(t).distance(expected+offset)<0.01);
        stage.visible.remove(&owner);assert!(stage.region_frame(&r).is_none());
        assert!(stage.spawner_locator(id).unwrap().1.is_none());
        Ok(())
    }

    #[test]
    fn ground_ledge_launch_needs_a_clear_authored_edge_in_the_input_cone() {
        use glam::{Mat4,Vec3,Quat};
        use crate::collision::{Edge,Triangle};
        let mut clips=HashMap::new();
        for name in ["idle^jump-onto-1m-close","run^jump-onto-1m-close","jump-onto-1m-close",
            "idle^jump-onto-1m","run^jump-onto-1m","jump-onto-1m"]{
            clips.insert(sid(name),crate::player::ClipInfo{name:name.to_owned(),duration:1.,fps:1.,
                align:vec![(Vec3::ZERO,Quat::IDENTITY),(Vec3::new(0.,1.,1.),Quat::IDENTITY)],..Default::default()});
        }
        let edge=Edge{p0:Vec3::new(-0.1,2.3,1.3),p1:Vec3::new(0.1,2.3,1.3),
            n0:Vec3::Y,n1:Vec3::NEG_Z,flags:4,prev:None,next:None};
        let g=|e:Edge,t:&[Triangle]|{let mut g=Ground::default();g.add_body_collision(42,t,&[e],Mat4::IDENTITY.to_cols_array(),true);g};
        let query=|g:&Ground,aim:Vec3|targeted_ground_ledge(g,Vec3::ZERO,aim,true,&clips);
        let valid=g(edge,&[]);
        let a=query(&valid,Vec3::Z).expect("grounded, forward, 1.3m away and 2.3m above");
        assert_eq!((a.grip.body,a.grip.edge,a.state),(Some(42),0,"run-climb-ledge-grab-close"));
        assert!(a.root(&edge,&clips).unwrap().distance(Vec3::ZERO)<1e-5);
        let at=(GroundLedgeAction{elapsed:a.total,..a}).root(&edge,&clips).unwrap();
        assert!(at.distance(edge_frame(&edge,a.grip.s).transform_point3(-HANG_REACH))<1e-5);
        assert!(query(&valid,Vec3::NEG_Z).is_none() && query(&valid,Vec3::X).is_none());
        assert!(query(&g(Edge{flags:0,..edge},&[]),Vec3::Z).is_none());
        assert!(query(&g(Edge{n1:Vec3::Z,..edge},&[]),Vec3::Z).is_none());
        assert!(query(&g(Edge{p0:edge.p0+Vec3::Y*2.,p1:edge.p1+Vec3::Y*2.,..edge},&[]),Vec3::Z).is_none());
        let block=Triangle{vertices:[Vec3::new(-1.,0.,0.5),Vec3::new(1.,0.,0.5),Vec3::new(0.,3.,0.5)],pat:0};
        assert!(query(&g(edge,&[block]),Vec3::Z).is_none(),"solid geometry separates the two contacts");
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_bench_break_requires_targeted_launch_not_airborne_hold() -> Result<()> {
        let modules=installed_archive("original-ledge-selector","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        game.load(&modules,&mut stage,"ss-train-wreck")?;
        let rt=&mut game.rt;
        let task=rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid("train-wreck-bench-climb")).context("bench task")?;
        rt.select_task(task)?;
        let seat=sid("car-b-seat-b-1");
        stage.visible.extend([seat,sid("train-wreck-car-b-1")]);
        let proc=rt.spawn(seat,0xd851_b636,Some(seat))?;
        for t in 0..10 {stage.now=1.+f64::from(t)/60.;rt.tick(&mut stage)?;}
        assert_eq!(rt.state_name(proc),Some(0x8e93_ac28));
        assert!(!rt.post_hold_acquired(seat)?);
        assert!(!rt.post_obstacle_targeted(sid("car-b-seat-d-1"))?);
        assert!(rt.post_obstacle_targeted(seat)?);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_train_contact_starts_only_its_seat_owner_script() -> Result<()> {
        let modules=installed_archive("train-feature-owner","dc1.psarc")?;
        let mut stage=Stage::default();
        let mut game=crate::game::Game::boot(&modules,&mut stage)?;
        game.load(&modules,&mut stage,"ss-train-wreck")?;
        let rt=&mut game.rt;
        let task=rt.inner.tasks.find_in_node(sid("train-wreck-first"),sid("train-wreck-bench-climb")).context("original opening bench task")?;
        rt.select_task(task)?;
        let seat=sid("car-b-seat-c-1");
        stage.visible.extend([seat,sid("train-wreck-car-b-1")]);
        let proc=rt.spawn(seat,0x2ee5_1d42,Some(seat))?;
        assert!(!rt.post_hold_acquired(seat)?,"an uninitialized seat is not yet listening");
        for tick in 0..10 {stage.now=1.+f64::from(tick)/60.; rt.tick(&mut stage)?;}
        assert_eq!(rt.state_name(proc),Some(0xb2be_f232));
        assert!(!rt.post_hold_acquired(sid("car-b-seat-d-1"))?,"a different body must not wake this seat");
        assert!(rt.post_hold_acquired(seat)?);
        for tick in 10..18 {stage.now=1.+f64::from(tick)/60.; rt.tick(&mut stage)?;}
        assert_eq!(rt.state_name(proc),Some(0xa310_cf01));
        assert!(!rt.post_hold_acquired(seat)?,"the running one-shot does not resubscribe");
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_train_shift_delivers_both_completions_and_resolves_task_by_chapter() -> Result<()> {
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let dir = std::path::Path::new(&root).join("PS3_GAME/USRDIR/build/main");
        let writable = std::env::temp_dir().join(format!("crysirror-train-dispatch-{}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&dir, &writable)?;
        vfs.register(CLIENT, "naughty-dog", "train-test")?;
        let ctx = DecodeContext::new(CLIENT);
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let reader = vfs.storage(CLIENT)?.open_asset(&VfsPath::new(Mount::Asset, "dc1.psarc")?)?;
        let (_, archive) = registry.open(reader, Some("sony/psarc"), &ctx)?;
        let modules = ArchiveMount::new(archive, ctx)?;
        let mut stage = Stage::default();
        let mut game = crate::game::Game::boot(&modules, &mut stage)?;
        game.load(&modules, &mut stage, "ss-train-wreck")?;
        let rt = &mut game.rt;
        let climb = sid("train-wreck-climb");
        let task = rt.call_for_test(&mut stage, "task-find", &[sid("train-wreck"), climb])?;
        assert_ne!(task, 0);
        let other_chapter = rt.call_for_test(&mut stage, "task-find", &[0x658d80e9, climb])?;
        assert_ne!(other_chapter, 0);
        assert_ne!(task, other_chapter);
        // Both appear in the public checkpoint list; a display name cannot
        // carry task identity through a natural advance or a save/continue.
        let graph = &rt.inner.tasks;
        let opening = graph.find_in_node(sid("train-wreck-first"), climb).context("opening climb")?;
        let revisit = graph.find_in_node(sid("train-wreck"), climb).context("train revisit")?;
        let list = graph.ordered_subnodes();
        assert!(list.contains(&opening) && list.contains(&revisit));
        rt.select_task(opening)?;
        let mut save = crate::save::Progress::capture(rt);
        let opening_record = rt.dc.mem.u32(rt.inner.tasks.nodes[opening.0].subnodes[opening.1].address + 0x1c)?;
        let replay_record = rt.dc.mem.u32(rt.inner.tasks.nodes[revisit.0].subnodes[revisit.1].address + 0x1c)?;
        assert_ne!(opening_record, replay_record);
        rt.dc.mem.write_u32(opening_record, 0)?;
        rt.dc.mem.write_u32(replay_record, 0)?;
        save.chapter_completion.retain(|((_, s), _)| *s != climb);
        save.chapter_completion.push(((sid("train-wreck-first"), climb), 3));
        assert_eq!(save.restore(rt)?, Some(opening));
        assert_eq!(rt.dc.mem.u32(opening_record)?, 3);
        assert_eq!(rt.dc.mem.u32(replay_record)?, 0);
        // Preserve legacy v1 saves including their explicit route.
        save.version=1;
        assert_eq!(save.restore(rt)?, Some(opening));
        assert_eq!(rt.call_for_test(&mut stage, "task-find", &[sid("no-such-chapter"), climb])?, 0);
        let process = rt.spawn(sid("ss-shift-00-1"), 0x25606b89, None)?;
        let boulder = sid("shift-00-boulder-sml-2");
        let car = sid("train-wreck-car-b-1");
        stage.entities.insert(car, vec![1]);
        stage.entities.insert(boulder, vec![2]);
        rt.call_in_process_for_test(&mut stage, Some(process), "go", &[0xb5efbdc1])?;
        rt.tick(&mut stage)?;
        for object in [car, boulder] {
            let a = stage.animations.get_mut(&object).context("original wait-animate missing")?;
            a.duration = Some(6.7);
        }
        let done = |rt: &Runtime| rt.inner.native_events.iter().filter(|(to, ev, _)| *to == sid("ss-train-wreck-cliff-climb-1") && *ev == sid("done")).count();
        stage.now = 6.6;
        rt.tick(&mut stage)?;
        assert_eq!(done(rt), 0);
        stage.now = 6.8;
        rt.tick(&mut stage)?;
        assert_eq!(done(rt), 1);
        let state = rt.inner.procs[process].state.context("shift state")?;
        assert_eq!(rt.dc.mem.u32(state)?, sid("done"));
        rt.tick(&mut stage)?;
        assert_eq!(done(rt), 1);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_region_runs_inside_tag_and_original_death_state_script() -> Result<()> {
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let dir = std::path::Path::new(&root).join("PS3_GAME/USRDIR/build/main");
        let writable = std::env::temp_dir().join(format!("crysirror-region-fixture-{}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&dir, &writable)?;
        vfs.register(CLIENT, "naughty-dog", "region-test")?;
        let mut ctx = DecodeContext::new(CLIENT);
        ctx.limits.max_entry_size = PACKAGE_LIMIT;
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let mount = |name: &str| -> Result<ArchiveMount> {
            let source = vfs.storage(CLIENT)?.open_asset(&VfsPath::new(Mount::Asset, name)?)?;
            let (_, archive) = registry.open(source, Some("sony/psarc"), &ctx)?;
            Ok(ArchiveMount::new(archive, ctx.clone())?)
        };
        let modules = mount("dc1.psarc")?;
        let levels = mount("pak22.psarc")?;
        let pak = crate::mesh::Loaded::read(levels.open("train-wreck-climb-fg-ingame10.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let item = pak.directory.items.iter().find(|i| i.kind == "REGION_TREE").context("train region tree")?;
        let regions = crate::trigger::regions(&pak, item.payload_offset as usize)?;
        let mut stage = Stage::default();
        let paths = crate::nav::splines(&pak, &pak.directory)?;
        let pipes = paths.iter().filter(|path| path.fixed_pipe()).count();
        assert_eq!(pipes, 4);
        stage.splines.extend(paths.into_iter().map(|p| (p.id, p)));
        let pipe = 0xf850_ab99;
        let sample = stage.splines[&pipe].at(3.25).0;
        let (id, distance, position) = stage.nearest_pipe(sample, 0.01).context("installed pipe")?;
        assert_eq!(id, pipe);
        assert!((distance - 3.25).abs() < 0.001 && position.distance(sample) < 0.001);
        assert!(World::activate_spline(&mut stage, pipe, false));
        assert!(stage.nearest_pipe(sample, 0.01).is_none());
        assert!(World::activate_spline(&mut stage, pipe, true));
        let mut game = crate::game::Game::boot(&modules, &mut stage)?;
        game.load(&modules, &mut stage, "ss-train-wreck")?;
        let defaults = crate::camera_settings::CameraSettings::parse(&crate::game::ModuleSource::read(&modules, "camera")?)?;
        stage.now = 10.;
        game.rt.call_for_test(&mut stage, "camera-set-default-follow", &[0x5e2f_3167])?;
        assert_eq!(stage.follow_settings(defaults).distance, 2.5);
        stage.now += 38. / 300.;
        assert_eq!(stage.follow_settings(defaults).fov_h, 90.);
        assert_eq!(stage.follow_settings(defaults).distance, 2.5);
        stage.now += 2. / 300.;
        assert_eq!(stage.follow_settings(defaults), defaults);
        stage.now = 0.;
        let base = game.rt.dc.map_package(sid("regions"), &pak.data, pak.pointers())?;
        let hang = regions.iter().find(|r| r.name == "rs-force-hang-2").context("force hang region")?;
        game.rt.run_lambda(&mut stage, base + hang.inside.context("inside tag")? as u32, &[])?;
        assert_eq!(game.rt.setting(crate::ss::player_natives::SETTING_FORCE_HANG), Some(1));
        game.rt.call_for_test(&mut stage, "player-disable-jump-from-edge", &[])?;
        assert_eq!(game.rt.setting(crate::ss::player_natives::SETTING_DISABLE_EDGE_JUMP), Some(1));
        assert_eq!(game.rt.setting(crate::ss::player_natives::SETTING_DISABLE_JUMP), None);
        let flip=regions.iter().find(|r|r.name=="rs-disable-180-flip-1").context("rail reverse-grip region")?;
        game.rt.run_lambda(&mut stage,base+flip.inside.context("reverse-grip inside tag")? as u32,&[])?;
        assert_eq!(game.rt.setting(crate::ss::player_natives::SETTING_DISABLE_EDGE_180),Some(1));
        assert_eq!(game.rt.setting(crate::ss::player_natives::SETTING_DISABLE_JUMP),None);
        let death = regions.into_iter().find(|r| r.name == "rgn-fall-to-death-treadmill-1").context("death region")?;
        let id = death.id;
        let mut unresolved = death.clone();
        unresolved.id = sid("unresolved-test-region");
        unresolved.state_script = Some(0x1e38_235a);
        stage.regions.push((unresolved, [None; 3]));
        stage.regions.push((death, [None; 3]));
        NaughtyDogVm::start_region_scripts(&mut game, &stage)?;
        assert!(game.rt.inner.errors.iter().any(|e| e.contains("0x1e38235a")));
        assert!(game.rt.process_by_name(id).is_some());
        let sound_pak = crate::mesh::Loaded::read(levels.open("sham-sound-const-ingame10.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let tree = sound_pak.directory.items.iter().find(|i| i.kind == "REGION_TREE").context("Shambhala sound regions")?;
        let transition = crate::trigger::regions(&sound_pak, tree.payload_offset as usize)?.into_iter()
            .find(|r| r.name == "sham-courtyard-trans-1").context("Shambhala courtyard transition")?;
        let transition_id = transition.id;
        stage.regions.push((transition, [None; 3]));
        assert_eq!(World::property(&stage, transition_id, 0x36cc_a78a), Some(Property::Sid(0xe872_b627)));
        assert_eq!(World::property(&stage, transition_id, 0x10a2_8888), Some(Property::Sid(0x151d_9b3e)));
        let player = sid("player");
        game.rt.post_region_event(id, sid("enter"), player);
        game.rt.tick(&mut stage)?;
        assert!(stage.player_requests.is_empty());
        game.rt.call_for_test(&mut stage, "send-event", &[0x971e51ca, id])?;
        game.rt.tick(&mut stage)?;
        game.rt.post_region_event(id, sid("enter"), player);
        game.rt.tick(&mut stage)?;
        assert!(stage.player_requests.iter().any(|r| matches!(r, crate::ss::player_natives::PlayerRequest::Kill { fall: true })));
        Ok(())
    }

    #[test]
    fn jump_marker_is_resolved_along_input_and_not_behind_or_above() {
        use crate::ss::player_natives::DEFAULT_TARGET_SPAWNER_ANGLE as G;
        assert!((G.to_radians()-0.7).abs()<1e-5);
        assert_eq!(authored_jump_heading(0.,[0.;3],[0.,9.,2.],G),Some(0.));
        assert_eq!(authored_jump_heading(0.,[0.;3],[0.,9.,-2.],G),None);
        assert_eq!(authored_jump_heading(0.,[0.;3],[1.,9.,0.],G),None);
        assert!(authored_jump_heading(0.,[0.;3],[1.,9.,1.],G).is_some());
    }
    #[test]
    fn passenger_skylight_masks_only_aim_and_refreshes_independent_jump_settings() -> Result<()> {
        use crate::pad::{CROSS, L1, R1, Pad};
        use crate::ss::player_natives::{SETTING_DYNO_AIM_ANGLE, SETTING_DYNO_TRAIN_SLOPE_BYPASS};
        let mut stage = Stage::default();
        let mut rt = Runtime::new(Dc::default());
        let physical = Pad { held:L1 | R1 | CROSS, pressed:L1 | R1 | CROSS, released:L1 | R1 | CROSS,
            left:[0.5,1.],right:[-1.,0.25] };
        rt.call_for_test(&mut stage, "player-disable-controls-explicit", &[0x10])?;
        let pad = physical.filtered(stage.controls.unwrap(),stage.blocked_buttons);
        assert_eq!((pad.left,pad.right),(physical.left,physical.right));
        assert_eq!((pad.held,pad.pressed,pad.released),(R1|CROSS,R1|CROSS,R1|CROSS));
        // The two original inside lambdas of rs-dyno-jump-success-1 send
        // the float 120 and then a separate flag, not a player request.
        rt.call_for_test(&mut stage, "player-set-dyno-jump-aim-angle", &[])?;
        assert_eq!(rt.setting(SETTING_DYNO_AIM_ANGLE),None);
        rt.call_for_test(&mut stage, "player-set-dyno-jump-aim-angle", &[120f32.to_bits()])?;
        rt.call_for_test(&mut stage, "player-train-wreck-dyno-jump-hack", &[])?;
        assert_eq!(rt.setting(SETTING_DYNO_AIM_ANGLE),Some(120f32.to_bits()));
        assert_eq!(rt.setting(SETTING_DYNO_TRAIN_SLOPE_BYPASS),Some(1));
        assert!(stage.player_requests.is_empty());
        for _ in 0..10 { rt.tick(&mut stage)?; }
        assert_eq!(rt.setting(SETTING_DYNO_AIM_ANGLE),None);
        assert_eq!(rt.setting(SETTING_DYNO_TRAIN_SLOPE_BYPASS),None);
        Ok(())
    }

    #[test]
    fn disjoint_hint_cannot_cancel_another_message_on_the_same_hud_slot(){
        let mut stage=Stage::default();let element=sid("*hud-hint*");let move_hint=sid("hint-move-player-1");let climb=sid("hint-climb-1");
        stage.publish_owned_hint(element,move_hint,sid("HINT_MOVE_PLAYER"),135.1);
        stage.release_owned_hint(element,climb);
        assert_eq!(stage.hud_active.get(&element),Some(&135.1));
        stage.publish_owned_hint(element,climb,sid("HINT_X_CLIMB"),140.);
        stage.release_owned_hint(element,move_hint);
        assert_eq!(stage.hud_text.get(&element),Some(&sid("HINT_X_CLIMB")));
        stage.release_owned_hint(element,climb);
        assert!(!stage.hud_active.contains_key(&element));
    }

    #[test]
    fn rail_tutorial_filters_individual_actions_and_preserves_sticks() -> Result<()> {
        use crate::pad::{CIRCLE, CROSS, Pad};
        let mut stage = Stage::default();
        let mut rt = Runtime::new(Dc::default());
        let buttons = CIRCLE | CROSS;
        let physical = Pad { pressed: buttons, held: buttons, released: buttons, left: [-1., 0.], right: [0., 1.] };
        for (native, argument, expected) in [
            ("player-disable-controls", 0, Pad::default()),
            ("player-disable-controls-explicit", 2, Pad { pressed: CROSS, held: CROSS, released: CROSS, ..physical }),
            ("player-disable-controls-explicit", 4, Pad { pressed: CIRCLE, held: CIRCLE, released: CIRCLE, ..physical }),
            ("player-disable-controls-explicit", 6, Pad { pressed: 0, held: 0, released: 0, ..physical }),
            ("player-disable-controls", 5, physical),
        ] {
            rt.call_for_test(&mut stage, native, &[argument])?;
            assert_eq!(physical.filtered(stage.controls.unwrap(), stage.blocked_buttons), expected);
        }
        Ok(())
    }

    #[test]
    fn cinematic_exit_preserves_right_then_left_wrist_priority_and_edge_mask() {
        use crate::collision::{Edge, EDGE_CAN_HANG, EDGE_LADDER};
        use glam::Vec3;
        let rail = |x, flags, wall| Edge { p0:Vec3::new(x,-1.,0.),p1:Vec3::new(x,1.,0.),
            n0:Vec3::Y,n1:wall,prev:None,next:None,flags };
        let mut g=Ground::default();
        g.add_edges(&[rail(0.,EDGE_CAN_HANG,Vec3::NEG_Z),rail(4.,EDGE_LADDER,Vec3::NEG_Z),
                      rail(-0.125,0,Vec3::NEG_Z),rail(0.05,EDGE_CAN_HANG,Vec3::Z)]);
        let point=|x|Vec3::new(x,0.,0.);
        assert_eq!(cinematic_exit_grip(&g,[point(-0.125),point(4.)],Vec3::Z).unwrap().edge,0);
        assert_eq!(cinematic_exit_grip(&g,[point(-4.),point(4.)],Vec3::Z).unwrap().edge,1);
        assert!(cinematic_exit_grip(&g,[point(-1.6),point(6.)],Vec3::Z).is_none());
        let mut g=Ground::default();
        let tilted = Vec3::new(0.,1.,-0.02).normalize();
        g.add_edges(&[Edge { n0:Vec3::NEG_X,..rail(0.,EDGE_CAN_HANG,Vec3::NEG_Z) },
                      rail(0.05,EDGE_CAN_HANG,tilted)]);
        // Nearest has no upward supporting face. Second qualifies, even
        // though its raw 3-D wall normal points along the tilted wrist.
        assert_eq!(cinematic_exit_grip(&g,[point(0.);2],Vec3::new(0.,1.,0.1).normalize()).unwrap().edge,1);
        let mut g=Ground::default();
        g.add_feature_db(&crate::collision::FeatureDb{
            edges:vec![Edge{ n0:Vec3::NEG_X,..rail(0.,EDGE_CAN_HANG,Vec3::NEG_Z) },rail(0.05,EDGE_CAN_HANG,Vec3::NEG_Z)],
            query:vec![crate::collision::EdgeQuery::TreeLeaf,crate::collision::EdgeQuery::NotInTree],
            ..Default::default()});
        assert_eq!(cinematic_exit_grip(&g,[point(0.);2],Vec3::Z).unwrap().edge,0);
    }

    #[test]
    fn directed_jump_reaches_a_diagonal_rail_and_respects_the_intervening_wall() {
        use crate::collision::{Edge, EDGE_CAN_HANG};
        use glam::Vec3;
        let rail = |p0, p1, n1, flags| Edge { p0, p1, n0: Vec3::Y, n1, prev: None, next: None, flags };
        let mut ground = Ground::default();
        ground.add_edges(&[
            rail(Vec3::NEG_X, Vec3::ZERO, Vec3::Z, EDGE_CAN_HANG),
            rail(Vec3::new(1.8, 1.2, 0.), Vec3::new(2.3, 1.2, 0.), Vec3::NEG_X, EDGE_CAN_HANG),
            rail(Vec3::new(1., 0.6, 0.), Vec3::new(1.5, 0.6, 0.), Vec3::Z, 0),
        ]);
        let grip = Grip { body: None, edge: 0, s: 1. };
        let aim = Vec3::new(1.8, 1.2, 0.).normalize();
        assert_eq!(aimed_ledge(&ground, grip, aim, true).unwrap().edge, 1);
        assert!(aimed_ledge(&ground, grip, -aim, true).is_none());
        ground.add_body_collision(1, &[crate::collision::Triangle {
            vertices: [Vec3::new(1., -2., -2.), Vec3::new(1., 3., -2.), Vec3::new(1., 0., 3.)], pat: 0,
        }], &[], glam::Mat4::IDENTITY.to_cols_array(), true);
        assert!(aimed_ledge(&ground, grip, aim, true).is_none());
    }

    #[test]
    fn outside_corner_gap_must_fit_authored_root_travel_and_have_clear_space() {
        use crate::collision::{Edge,EDGE_CAN_HANG,Triangle};
        use glam::Vec3;
        let rail=|p0,p1,n1|Edge {p0,p1,n0:Vec3::Y,n1,prev:None,next:None,flags:EDGE_CAN_HANG};
        let mut ground=Ground::default();
        ground.add_edges(&[rail(Vec3::NEG_X,Vec3::ZERO,Vec3::NEG_Z),
            rail(Vec3::new(0.32,0.,0.13),Vec3::new(0.32,0.,0.18),Vec3::X)]);
        let from=Grip{body:None,edge:0,s:1.};
        assert!(corner_target(&ground,from,-1.,None).is_none());
        let travel=Some(Vec3::new(0.96,0.09,0.76));
        assert_eq!(corner_target(&ground,from,-1.,travel).map(|(g,_)|g.edge),Some(1));
        assert!(corner_target(&ground,from,-1.,Some(Vec3::splat(0.3))).is_none());
        ground.add_body_collision(1,&[Triangle {
            vertices:[Vec3::new(0.5,-4.,-4.),Vec3::new(0.5,4.,-4.),Vec3::new(0.5,0.,4.)],pat:0,
        }],&[],glam::Mat4::IDENTITY.to_cols_array(),true);
        assert!(corner_target(&ground,from,-1.,travel).is_none());
    }

    #[test]
    fn handoff_only_at_matching_rail_ends() {
        use crate::collision::{Edge, EDGE_CAN_HANG};
        use glam::Vec3;
        let rail = |p0, p1, n1| Edge { p0, p1, n0: Vec3::Y, n1, prev: None, next: None, flags: EDGE_CAN_HANG };
        let mut ground = Ground::default();
        ground.add_edges(&[
            rail(Vec3::X, Vec3::ZERO, Vec3::Z),
            rail(Vec3::new(-0.1, 0., -0.02), Vec3::new(-0.1, 0., -1.), Vec3::NEG_X),
        ]);
        let grip = Grip { body: None, edge: 0, s: 1. };
        let (next, request) = corner_target(&ground, grip, -1.,None).unwrap();
        assert_eq!((next.edge, request), (1, 0x4a90_1f95));
        assert!(next.s > 0. && next.s < 0.5);
        assert!(corner_target(&ground, grip, 1.,None).is_none());
        assert!(corner_target(&ground, Grip { s: 0.5, ..grip }, -1.,None).is_none());
    }

    #[test]
    fn rope_turns_once_at_the_apex_and_retains_the_tangent_on_release() {
        use glam::Vec3;
        let mut hold = WallRopeHold { top: Vec3::ZERO, length: 6., below: 4., yaw: 0.4, swing: 0., rate: 1., turned: false, left: false };
        let origin = hold.root();
        let velocity = hold.velocity();
        let mut advanced = hold;
        advanced.swing += hold.rate * 0.0001;
        assert!(((advanced.root() - origin) / 0.0001 - velocity).length() < 0.01);
        let mut turns = 0;
        for _ in 0..100 {
            hold.advance(0., 0.01);
            turns += usize::from(hold.turned);
        }
        // The first peak is around 0.9 s for a 4 m pendulum.
        assert_eq!(turns, 1);
        assert!(hold.rate < 0.);
        let still = WallRopeHold { swing: 0., rate: 0., ..hold };
        let mut in_deadzone = still;
        in_deadzone.advance(0.4, 0.05);
        assert_eq!(still.root(), in_deadzone.root());
    }

    #[test]
    fn targeted_rope_jump_hits_authored_grip_and_rejects_opposite_faces() {
        use glam::{Quat, Vec3};
        let rope = WallRopeHold { top: Vec3::Y * 6., length: 6., below: 3., yaw: 0., swing: 0., rate: 1., turned: false, left: false };
        let edge = crate::collision::Edge {
            p0: Vec3::new(-3., 3., 0.), p1: Vec3::new(-2., 3., 0.), n0: Vec3::Y, n1: -Vec3::Z,
            prev: None, next: None, flags: crate::collision::EDGE_CAN_HANG,
        };
        let name = "wall-vine-jump-right^ledge-grab";
        let clips = HashMap::from([(sid(name), crate::player::ClipInfo {
            name: name.into(), ap: Some((Vec3::new(0., 1.5, 0.4), Quat::IDENTITY)),
            align: vec![(Vec3::ZERO, Quat::IDENTITY)], ..Default::default()
        })]);
        let mut ground = Ground::default();
        ground.add_edges(&[crate::collision::Edge { n1: Vec3::Z, ..edge }]);
        assert!(wall_jump_target(&ground, &clips, rope).is_none());
        ground.add_edges(&[edge]);
        let arc = wall_jump_target(&ground, &clips, rope).unwrap();
        assert_eq!(arc.grip.edge, 1);
        assert_eq!(arc.position(), rope.root());
        assert!(WallJumpArc { elapsed: arc.seconds / 2., ..arc }.position().y > arc.start.y.max(arc.aim.y));
        assert!(WallJumpArc { elapsed: arc.seconds, ..arc }.position().distance(Vec3::new(-2.5, 1.5, -0.4)) < 0.0001);
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_temple_uses_placed_lighting_in_render_primitives() -> Result<()> {
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let assets = std::path::Path::new(&root).join("PS3_GAME/USRDIR/build/main");
        let temp = std::env::temp_dir().join(format!("crysirror-temple-light-{}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&assets, &temp)?;
        vfs.register(CLIENT, "naughty-dog", "light-test")?;
        let storage = vfs.storage(CLIENT)?;
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let mounted = |path| -> Result<ArchiveMount> {
            let mut context = DecodeContext::new(CLIENT);
            context.limits.max_entry_size = PACKAGE_LIMIT;
            let reader = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
            let (_, arc) = registry.open(reader, Some("sony/psarc"), &context)?;
            Ok(ArchiveMount::new(arc, context)?)
        };
        let bytes = crate::game::ModuleSource::read(&mounted("dc1.psarc")?, "render-settings")?;
        let mut dc = crate::dc::Dc::default();
        dc.load(sid("render-settings"), &bytes)?;
        let settings = crate::render_settings::read(&dc, sid("*menu-temple-render-settings-01*"))?.context("menu settings")?;
        assert!((settings.baked_vertex_scale - 6.99962).abs() < 1e-5);
        assert_eq!(settings.sun_colour, [1.24, 1.11, 0.92]);
        assert_eq!(settings.particle_tint, [1.; 3]);
        assert_eq!(settings.particle_layer_distances,[10.,50.]);
        assert!(settings.particle_edge_fixing_amount.is_finite());
        eprintln!("retail title particle near/far {:?} edge-fix {}",settings.particle_layer_distances,settings.particle_edge_fixing_amount);
        assert_eq!(settings.fog.colour, [2.6, 2.75, 1.5]);
        assert_eq!(settings.dof.strengths, [1.,0.55]);
        assert_eq!(settings.dof.distances[0],2.);
        assert!((settings.dof.distances[1]-4.09781).abs()<1e-5);
        assert_eq!(&settings.dof.distances[2..], &[10.,21.]);
        for (i,w) in settings.dof.kernel.iter().enumerate() { assert!((*w-(9-i) as f32/9.).abs()<1e-5); }
        assert_eq!((settings.fog.noise_strength,settings.fog.noise_near_fade),(6.,40.));
        assert_eq!(settings.fog.noise_far_range,[84.,59.,63.]);
        assert_eq!(settings.fog.noise_near_range,[18.2,18.5,18.9]);
        let courtyard=crate::render_settings::read(&dc,sid("*sham-courtyard-render-settings-01*"))?.context("original courtyard exposure")?;
        let vista=crate::render_settings::read(&dc,sid("*sham-vista-render-settings-01*"))?.context("original vista exposure")?;
        assert_eq!(vista.particle_tint, [0.46, 0.69, 0.9]);
        assert_eq!(vista.sun_colour, [1.03, 0.93, 0.7]); // independent from the particle group
        assert_eq!(vista.post_tint.affine(),Some(([0.5;3],[0.;3])));
        assert_eq!(courtyard.post_tint.affine(),Some(([1./8.,1./7.,1./7.],[0.;3])));
        let menu = crate::render_settings::read(&dc,sid("*menu-temple-render-settings-01*"))?.context("original menu post")?;
        assert_eq!(menu.post_tint.affine(),Some(([1.;3],[0.;3])));
        assert_eq!(menu.post_desaturation,0.);
        let first_train=crate::render_settings::read(&dc,0xf8cd5e96)?.context("original pre-battle train post")?;
        assert!((first_train.post_desaturation-0.2).abs()<1e-6);
        assert!((first_train.blend(&menu,0.5).post_desaturation-0.1).abs()<1e-6);
        let mixed=menu.blend(&vista,0.5).post_tint.affine().unwrap();
        assert!((mixed.0[0]-2./3.).abs()<1e-5, "blend raw range before reciprocal");
        assert_eq!(courtyard.tonemap.exposure_method,Some(0));
        assert_eq!(2f32.powf(courtyard.tonemap.manual_exposure),8.);
        assert_eq!(vista.blend(&courtyard,0.37).tonemap.exposure_method,Some(0));
        let mut auto=courtyard;
        auto.tonemap.exposure_method=Some(1);
        assert_eq!(courtyard.blend(&auto,0.).tonemap.exposure_method,Some(0));
        assert_eq!(courtyard.blend(&auto,0.5).tonemap.exposure_method,None);
        assert_eq!(courtyard.blend(&auto,1.).tonemap.exposure_method,Some(1));
        assert!((settings.sun_intensity - 6.20830).abs() < 1e-5);
        for (setting,expected) in [(&settings,[89.139,69.864,46.225]),(&courtyard,[0.68142,0.85446,1.03330])] {
            let radiance=material_key_radiance(setting.sun_colour,setting.sun_intensity);
            for (a,b) in radiance.into_iter().zip(expected) { assert!((a-b).abs()<0.002); }
        }
        assert_eq!(settings.sun_shadow_distance, 20.);
        assert_eq!(settings.sun_shadow_end, 20.);
        let temple = crate::render_settings::read(&dc, crate::dc::sid("*war-temple-1-entrance-sunny-render-settings-01*"))?.unwrap();
        assert_eq!((temple.sun_shadow_distance,temple.sun_shadow_end), (50.,54.));
        assert_eq!((temple.fog.noise_strength,vista.fog.noise_strength),(6.5,0.));
        let post=mounted("pak22.psarc")?.open("post-56.pak")?;
        let dir=Directory::read(post.as_ref())?;
        let texture=dir.items.iter().filter(|d|d.kind=="VRAM_DESC")
            .filter_map(|d|crate::texture::VramDesc::read(post.as_ref(),d.payload_offset).ok())
            .find(|d|d.name.to_ascii_lowercase().contains("/textured-fog-alpha.tga/")).context("FP136 T0")?;
        assert_eq!((texture.id,texture.width,texture.height,texture.levels),(0xf9474861,512,512,10));
        let menu = crate::game::ModuleSource::read(&mounted("dc1.psarc")?, "menu")?;
        let pages = crate::menu::pages(&menu)?;
        let root_page = pages.iter().find(|p| p.name == "PAGE_ROOT_MAIN").context("root menu page")?;
        assert_eq!(root_page.flags, 0x5001);
        let archive = mounted("pak22.psarc")?;
        let board = archive.open("menu.pak")?;
        let board_directory = Directory::read(board.as_ref())?;
        let descriptors = board_directory.items.iter().filter(|i| i.kind == "VRAM_DESC")
            .map(|i| crate::texture::VramDesc::read(board.as_ref(), i.payload_offset)).collect::<Result<Vec<_>>>()?;
        let edge = NaughtyDogVm::menu_board(board.as_ref(), board_directory.texture_base, &descriptors, "edge-shadow")?.context("edge shadow")?;
        assert_eq!((edge.width, edge.height), (256, 256));
        assert_eq!(&edge.rgba[..4], &[24, 34, 28, 186]);
        assert_eq!(edge.rgba[(128 * 256 + 128) * 4 + 3], 0);
        let package = archive.open("menu-temple.pak")?;
        let reader = crysirror_core::service::MemoryAssetReader(read_all(package.as_ref(), PACKAGE_LIMIT)?.into());
        let directory = Directory::read(&reader)?;
        let static_level = crate::mesh::Loaded::read(&reader, PACKAGE_LIMIT)?;
        let start_item = directory.items.iter().find(|i| i.kind == "CAMERA_TABLE_1").context("original title start camera")?;
        let boot = scene::start_camera(&static_level, start_item.payload_offset as usize)?.context("boot camera")?;
        let scene_path = archive.open("menu-temple-ingame10.pak")?;
        let live_level = crate::mesh::Loaded::read(scene_path.as_ref(), PACKAGE_LIMIT)?;
        let mut live = None;
        for item in live_level.directory.items.iter().filter(|i| i.kind == "SPAWNER_GROUP") {
            for cam in scene::spawner_records(&live_level, item.payload_offset as usize)? {
                if cam.name == "menu-camera-1" { live = Some(cam); }
            }
        }
        let live = live.context("authored live title camera")?;
        let command = NaughtyDogVm::menu_camera_from(Some(&boot), Some(&live));
        assert_eq!(command, NaughtyDogVm::spawner_camera(&live));
        assert!((glam::Vec3::from_array(boot.position)-glam::Vec3::from_array(live.position)).length()>0.13);
        assert!((command["camera"]["fov_y_degrees"].as_f64().unwrap()-46.69).abs()<0.1);
        let meshes = scene::package_meshes(&reader, &directory, PACKAGE_LIMIT)?;
        let fragments = &meshes[0].fragments;
        assert_eq!(fragments.len(), 37);
        assert!(fragments.iter().all(|f| f.placed_light.len() == f.positions.len()));
        assert_eq!(fragments.iter().map(|f| f.placed_light.len()).sum::<usize>(), 12383);
        let doc = scene::document_lit("test", &meshes, &reader, &directory, 32, None, None)?;
        let vines = doc.materials.iter().filter(|m|m.name.ends_with("/tmp-hanging-vine/default")).collect::<Vec<_>>();
        assert_eq!(vines.len(),1);
        assert!(matches!(vines[0].engine.as_ref().and_then(|e|e.effect.as_ref()),Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{resolved_diffuse:true,back_transmission:Some([0.75,0.75,0.75,1.]),..})));
        let mut gold = 0;
        let mut entry_statue = 0;
        for material in &doc.materials {
            let engine = material.engine.as_ref().context("imported material")?;
            if material.name.contains("tmp-face-gold/") {
                gold += 1;
                assert!(matches!(engine.effect, Some(crysirror_scene::effect::ShaderEffect::LayeredBlinn {
                    specular_scale: 1.33, specular_exponent: 194.5, softness: 0.23, mask_power: 0.9, ..
                })));
                assert!(engine.metallic_roughness_texture.is_some());
                assert_eq!(engine.metallic_roughness_texture, engine.opacity_texture);
                assert!(engine.normal_texture.is_some());
                assert_eq!(engine.normal_encoding, crysirror_scene::material::NormalEncoding::Rg);
            } else if material.name.ends_with("tmp-metal-gold-dish/war-metal-bronz") {
                assert!(matches!(engine.effect,Some(crysirror_scene::effect::ShaderEffect::PlacedCubeBlinn{
                    scale:5., exponent:161., metalness:0.9, cube_scale:1.55,..})));
                assert!(engine.emissive_texture.is_some() && engine.metallic_roughness_texture.is_some());
                assert_ne!(engine.emissive_texture,engine.base_color_texture);
            } else if material.name.ends_with("tmp-entry-statue-bag-of-kittens/01") {
                entry_statue += 1;
                assert!(matches!(engine.effect, Some(crysirror_scene::effect::ShaderEffect::LayeredBlinn {
                    specular_scale: 1.32, specular_exponent: 194.5, ..
                })));
                assert_eq!(engine.normal_encoding, crysirror_scene::material::NormalEncoding::Rg);
            } else {
                assert!(!matches!(engine.effect, Some(crysirror_scene::effect::ShaderEffect::LayeredBlinn { .. })));
            }
        }
        assert_eq!((gold, entry_statue), (6, 1));
        // Test the entire units chain, not just one half of a reciprocal.
        // Three native paint variants read resolved RGB, old host lighting
        // encodes irradiance. round-trip through the GLB actually consumed.
        let gpu = crysirror_asset::pbr::load_pbr(&doc.to_glb()?, |_|anyhow::bail!("expected embedded data"))?;
        let mut checked = 0;
        for g in &meshes[0].groups {
            for ix in g.fragments.clone() {
                let native=&fragments[ix]; let cooked=&doc.meshes[0].1[ix];
                if g.material.blinn_masks.is_some() {
                    let source=native.placed_light.iter().map(|v|v[3]).collect::<Vec<_>>();
                    assert_eq!(gpu.meshes[0][ix].baked_sun.as_ref(),Some(&source));
                    assert_eq!(cooked.aux.iter().map(|v|v[3]).collect::<Vec<_>>(),native.masks.iter().map(|v|v[0]).collect::<Vec<_>>());
                } else if g.material.baked_cube_blinn.is_some() || g.material.baked_transmission {
                    let src=native.placed_light.iter().map(|v|v[3]).collect::<Vec<_>>();
                    assert_eq!(gpu.meshes[0][ix].baked_sun.as_ref(),Some(&src));
                } else {
                    assert!(gpu.meshes[0][ix].baked_sun.is_none());
                }
                let mult=if g.material.paint_mix || g.material.baked_transmission {1.} else {std::f32::consts::PI};
                for (src,dst) in native.placed_light.iter().zip(&cooked.aux) {
                    for k in 0..3 { assert!((mult*src[k]-dst[k]).abs()<1e-6); }
                    checked+=1;
                }
            }
        }
        assert_eq!(checked,12_383);
        // Raw first vertex of the head's fragment 14: 4c c4 21 and
        // first bit of 0a = 0. Native T×N uses -1, while glTF uses N×T.
        let tangent = glam::Vec3::new(76.,196.,33.)*(2./255.)-glam::Vec3::ONE;
        let want=tangent.normalize().extend(1.).to_array();
        for k in 0..4 {assert!((gpu.meshes[0][14].vertices[0].tangent[k]-want[k]).abs()<1e-6);}
        let vertices = doc.meshes[0].1.iter().flat_map(|p| &p.aux).collect::<Vec<_>>();
        assert_eq!(vertices.len(), 12383);
        assert!(vertices.iter().any(|v| v[0] > 8.));
        assert!(vertices.iter().any(|v| v[0] < 0.1));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_wall_rope_and_hurt_jump_play_native_clips() -> Result<()> {
        use crate::player::{Controller, Frame, Mode, RopeTransfer};
        use glam::Vec3;
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let dir = std::path::Path::new(&root).join("PS3_GAME/USRDIR/build/main");
        let writable = std::env::temp_dir().join(format!("crysirror-rope-fixture-{}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&dir, &writable)?;
        vfs.register(CLIENT, "naughty-dog", "rope-test")?;
        let storage = vfs.storage(CLIENT)?;
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let mut context = DecodeContext::new(CLIENT);
        context.limits.max_entry_size = PACKAGE_LIMIT;
        let mount = |path: &str| -> Result<ArchiveMount> {
            let reader = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
            let (_, arc) = registry.open(reader, Some("sony/psarc"), &context)?;
            ArchiveMount::new(arc, context.clone())
        };
        let bytes = crate::game::ModuleSource::read(&mount("dc1.psarc")?, "anim-player")?;
        let mut graph = crate::anim_tree::Graph::new(&bytes)?;
        let table = crate::anim_state::parse_loaded(&graph.dc)?;
        let mut wanted = HashSet::new();
        let mut mirrored = HashSet::new();
        for name in crate::player::STATES.iter().filter(|s| s.contains("wall-rope") || s.contains("stiff-vine") || s.contains("overhead-swing") || matches!(**s, "fall-land-hard-run" | "run" | "ledge-grab" | "ledge-jump-begin" | "ledge-jump-mid" | "ledge-jump-end" | "jump-in-place" | "jump-in-place-land" | "idle")) {
            let state = table.get(sid(name)).context("missing native rope state")?;
            wanted.extend(graph.clips(state.tree));
            if state.mirror != 0 {
                mirrored.extend(graph.clips(state.tree));
            }
        }
        crate::player::ledge_jump_clips(&mut wanted, &mut mirrored);
        let (_, decoded) = NaughtyDogVm::player_rig(&mount("actor27.psarc")?, &wanted, &mirrored)?.context("player skeleton")?;
        let clips = clip_infos(&decoded);
        let mut control = Controller::new(&table, 0.);
        let frame = Frame { seconds: 1./60., weapon: 1, ..Frame::default() };
        let hurt = Frame { movement: graph.movement_index(sid("walk-hurt")).context("walk-hurt")?, grounded: true, ..frame.clone() };
        // At weight 1 the disc's 1-frame, 30-joint injured-arm track
        // masks only its own joints. The landing beneath it must reach the
        // original auto -> run, not inherit a zero-duration full-body clock.
        let part=&clips[&sid("idle-hurt-arm-l-part")];
        assert!(part.partial && !part.additive && part.duration==0.);
        let mut land=Controller::new(&table,0.);
        land.anim.machine.force(sid("fall-land-hard-run"),0.);
        let mut active=false;let move_hurt=Frame { heading:Some(0.), ..hurt.clone() };
        for _ in 0..240 {let step=land.step(&mut graph,&table,&clips,&move_hurt)?;
            active|=step.layers.iter().any(|l|l.clip=="idle-hurt-arm-l-part" && l.partial && !l.additive)
                && step.layers.iter().any(|l|!l.partial && !l.additive && l.weight>0. && clips[&sid(&l.clip)].duration>0.);
            if land.name(&table)=="run" {break}
        }
        assert!(active,"missing simultaneous timed landing and injured arm");
        assert_eq!(land.name(&table),"run","original hard-landing auto transition never fired");
        let swing=&clips[&sid("swing-bars-swing")];
        let release=&clips[&sid("swing-bars-jump")];
        let phase=crate::player::bar_release_phase(swing,release).context("forward swing at release")?;
        let release_at=crate::player::bar_relative_root(release,0.).unwrap();
        let at=crate::player::bar_relative_root(swing,phase).unwrap();
        assert!(at.distance(release_at)<0.27 && (0.4..0.7).contains(&phase),"{at:?} vs {release_at:?} phase {phase}");
        let next=&clips[&sid("swing-bars-jump^fall")];
        assert!(crate::player::bar_relative_root(release,release.duration).unwrap()
            .distance(crate::player::bar_relative_root(next,0.).unwrap())<0.25);

        control.anim.machine.force(sid("jump-in-place"), 0.);
        let mut states = Vec::new();
        for _ in 0..180 {
            let output = control.step(&mut graph, &table, &clips, &hurt)?;
            if let Some(state) = output.state { states.push(state); }
        }
        assert!(states.iter().any(|s| s == "jump-in-place-land"));
        assert_eq!(control.name(&table), "idle");
        let normal_hands = Controller::pipe_reference(&mut graph, &table, &clips, &frame)?.context("ordinary pipe grip")?;
        let hurt_hands = Controller::pipe_reference(&mut graph, &table, &clips, &hurt)?.context("injured pipe grip")?;
        assert!((normal_hands.y - 1.0723).abs() < 0.001);
        assert!((hurt_hands.y - 1.4066).abs() < 0.001);
        for (grab, side) in [(0x34de_7305, "lt"), (0x4b11_14e2, "rt")] {
            control.hang(0.);
            let input = Frame { pipe_request: Some(grab), ..frame.clone() };
            control.step(&mut graph, &table, &clips, &input)?;
            assert_eq!(control.name(&table), format!("ledge-grab^stiff-vine-{side}"));
            for _ in 0..150 { control.step(&mut graph, &table, &clips, &frame)?; }
            assert_eq!(control.name(&table), "stiff-vine-idle");
            let mut rise = 0.;
            for tick in 0..150 {
                let input = Frame { pipe_request: (tick == 0).then_some(0xfbc9_d5e6), ..frame.clone() };
                let output = control.step(&mut graph, &table, &clips, &input)?;
                if let Some(root) = output.root.filter(|r| r.clip == "wall-pipe-climb") {
                    rise += (root.align.0.y - root.before.0.y).max(0.);
                }
            }
            assert!(rise > 1., "installed pipe climb advances the hands: {rise}");
            for (request, state) in [(0x41c8_4248, "stiff-vine-idle"), (0x3e0d_0961, "stiff-vine-slide")] {
                control.step(&mut graph, &table, &clips, &Frame { pipe_request: Some(request), ..frame.clone() })?;
                assert_eq!(control.name(&table), state);
            }
            control.step(&mut graph, &table, &clips, &Frame { drop: true, ..frame.clone() })?;
            assert_eq!(control.name(&table), "fall");
        }
        for right in [false, true] {
            control.hang(0.);
            for (transfer, start, settle, target) in [
                (RopeTransfer::ToRope { right }, "climb-edge^wall-rope-", Mode::WallRope, "wall-rope-idle"),
                (RopeTransfer::ToEdge { right }, "climb-wall-rope^edge-", Mode::Hang, "ledge-grab"),
            ] {
                let begin = format!("{start}{}", if right { "rt" } else { "lt" });
                let mut output = control.step(&mut graph, &table, &clips, &Frame { rope_transfer: Some(transfer), ..frame.clone() })?;
                assert_eq!(control.name(&table), begin);
                let from = Vec3::new(1., 2., 3.);
                let to = Vec3::new(1.6, 2.45, 3.08);
                let mut path = Vec::new();
                let mut states = Vec::new();
                for _ in 0..180 {
                    if output.mode != Mode::RopeTransfer { break; }
                    let root = output.root.context("missing hand-over animation")?;
                    path.push(transfer_root(&clips, &root, from, to, 0.).context("missing hand-over track")?);
                    output = control.step(&mut graph, &table, &clips, &frame)?;
                    if let Some(state) = &output.state { states.push(state.clone()); }
                }
                assert_eq!(states, [format!("{begin}^idle"), target.to_string()]);
                assert_eq!(output.mode, settle);
                assert!(path.first().unwrap().distance(from) < 0.02);
                assert!(path.last().unwrap().distance(to) < 0.001);
                assert!(path.windows(2).all(|step| step[0].distance(step[1]) < 0.2));
            }
        }
        control.anim.machine.force(sid("wall-rope-swing"), 0.);
        let swinging = Frame { wall_rope_swing: 1., ..frame.clone() };
        let turn = control.step(&mut graph, &table, &clips, &Frame { wall_rope_turn: true, ..swinging.clone() })?;
        assert!(turn.root.unwrap().clip.starts_with("wall-vine-run-r-turn-180"));
        control.step(&mut graph, &table, &clips, &Frame { jump: true, ..swinging.clone() })?;
        assert_eq!(control.name(&table), "wall-rope-swing-180");
        for _ in 0..60 {
            control.step(&mut graph, &table, &clips, &swinging)?;
        }
        assert_eq!(control.name(&table), "wall-rope-swing");
        let jump = control.step(&mut graph, &table, &clips, &Frame { jump: true, wall_rope_target: true, wall_rope_left: true, ..swinging.clone() })?;
        assert_eq!(jump.root.unwrap().clip, "wall-vine-jump-right@mirror");
        let catch = control.step(&mut graph, &table, &clips, &Frame { grab: true, wall_rope_left: true, ..frame.clone() })?;
        assert_eq!(catch.root.unwrap().clip, "wall-vine-jump-right^ledge-grab@mirror");
        for _ in 0..120 {
            control.step(&mut graph, &table, &clips, &frame)?;
        }
        assert_eq!(control.name(&table), "ledge-grab");
        control.anim.machine.force(sid("wall-rope-swing"), 0.);
        let miss = control.step(&mut graph, &table, &clips, &Frame { jump: true, ..swinging })?;
        assert_eq!(control.name(&table), "wall-rope-jump-miss");
        assert!(miss.root.is_some());
        // A directed jump must play the installed take-off, airborne and
        // catch clips. Check their root motion in both handednesses.
        for (x, mirror) in [(-1.785, ""), (1.785, crate::anim::MIRROR_SUFFIX)] {
            let mut control = Controller::new(&table, 0.);
            control.anim.machine.force(sid("ledge-grab"), 0.);
            let offset = glam::Vec3::new(x, 1.667, 0.);
            let mut parts = Vec::new();
            let mut travelled = false;
            for tick in 0..180 {
                let input = Frame { jump: tick == 0, leap: tick == 0, ledge_jump_offset: Some(offset), ..frame.clone() };
                let sample = control.step(&mut graph, &table, &clips, &input)?;
                if let Some(root) = sample.root.filter(|r| r.clip.starts_with("ledge-jump-")) {
                    if parts.last() != Some(&root.clip) { parts.push(root.clip.clone()); }
                    if let Some((at, _)) = ledge_jump_pose(&clips, &root, 0., glam::Vec3::ZERO, offset) {
                        if at.x * x.signum() > 0.8 && at.y > 0.5 { travelled = true; }
                    }
                }
            }
            assert_eq!(parts, ["", "--mid", "--end"].map(|part| format!("ledge-jump-up-right-long{part}{mirror}")));
            assert!(travelled);
            assert_eq!(control.name(&table), "ledge-grab");
        }
        Ok(())
    }

    #[test]
    fn swing_requires_room_for_both_wrists_and_clearance_for_the_body() {
        use crate::collision::{Edge, EDGE_CAN_HANG};
        use glam::Vec3;
        let edge = |x: f32, width, level, prev, next| Edge {
            p0: Vec3::new(x, level, 0.), p1: Vec3::new(x + width, level, 0.), n0: Vec3::Y, n1: Vec3::Z,
            flags: EDGE_CAN_HANG, prev, next,
        };
        let grip = Grip { body: None, edge: 0, s: 0.08 };
        let mut short = Ground::default();
        short.add_edges(&[edge(0., 0.16, 0., None, None)]);
        assert!(!is_bar(&short, &grip));
        let mut rail = Ground::default();
        rail.add_edges(&[edge(0., 0.32, 0., None, Some(1)), edge(0.32, 0.4, 0., Some(0), None)]);
        assert!(is_bar(&rail, &grip));
        rail.add_edges(&[edge(0., 0.4, 0.5, None, None)]);
        assert!(!is_bar(&rail, &grip));
    }

    fn publish(stage: &mut Stage, scene: &mut Scene) {
        stage.publish_lights();
        let ops: Vec<WorldCommand> = stage.ops.drain(..)
            .map(|op| serde_json::from_value(op).unwrap())
            .collect();
        scene.apply_batch(CLIENT, &ops).unwrap();
    }

    fn locator(rt: &mut Runtime, position: [f32; 3]) -> u32 {
        let address = rt.dc.mem.alloc(32).unwrap();
        let words = position.into_iter().chain([1., 0., 0., 0., 1.]);
        for (index, value) in words.enumerate() {
            rt.dc.mem.write_u32(address + (4 * index) as u32, value.to_bits()).unwrap();
        }
        address
    }

    #[test]
    fn stored_camera_restores_pose_without_replacing_lens_and_cancel_releases_aim() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage {
            camera_view: Some(([1., 2., 3.], [0., 0., 2.], [0., 1., 0.], 45.)),
            ..Default::default()
        };
        rt.call_for_test(&mut stage, "camera-store-locator", &[])?;
        stage.camera_view = None;
        let view = json!({"eye":[9., 0., 1.], "target":[8., 0., 1.], "up":[1., 0., 0.], "fov_y_degrees":70.});
        let mut restored = view.clone();
        rt.call_for_test(&mut stage, "camera-restore-locator", &[])?;
        stage.apply_script_camera(&mut restored);
        assert_eq!(restored, json!({"eye":[1.,2.,3.],"target":[1.,2.,5.],"up":[0.,1.,0.],"fov_y_degrees":70.}));
        let point = locator(&mut rt, [4., 5., 6.]);
        assert_eq!(rt.call_for_test(&mut stage, "camera-aim-override-point", &[point])?, 1);
        let mut aimed = view.clone();
        stage.apply_script_camera(&mut aimed);
        assert_eq!(aimed["eye"], view["eye"]);
        assert_eq!(aimed["target"], json!([4.,5.,6.]));
        assert_eq!(rt.call_for_test(&mut stage, "camera-cancel-aim-override", &[])?, 1);
        let mut free = view.clone();
        stage.apply_script_camera(&mut free);
        assert_eq!(free, view);
        Ok(())
    }

    #[test]
    fn grapple_reference_has_victim_origin_and_faces_along_the_two_roots() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let attacker = sid("player");
        let victim = sid("guard");
        let mut stage = Stage {
            player_locator: Some(([2., 5., 3.], glam::Quat::IDENTITY.to_array())),
            ..Default::default()
        };
        stage.npc_spawners.insert(victim);
        stage.visible.insert(victim);
        stage.poses.insert(victim, glam::Mat4::from_translation(glam::vec3(6., 1., 3.)));
        let loc = rt.call_for_test(&mut stage, "get-grapple-ap-ref", &[attacker, victim])?;
        let values: Vec<_> = (0..8).map(|i| rt.dc.mem.f32(loc + i * 4)).collect::<Result<_>>()?;
        assert_eq!(&values[..4], &[6., 5., 3., 1.]);
        let rot = glam::Quat::from_array(values[4..].try_into().unwrap());
        assert!((rot * glam::Vec3::Z).abs_diff_eq(glam::Vec3::X, 1e-5));
        let platform = sid("lift");
        stage.entities.insert(platform, vec![17]);
        stage.visible.insert(platform);
        stage.poses.insert(platform, glam::Mat4::IDENTITY);
        stage.player_support = Some(17);
        let bound = rt.call_for_test(&mut stage, "get-grapple-ap-ref", &[attacker, victim])?;
        stage.poses.insert(platform, glam::Mat4::from_translation(glam::Vec3::X * 3.));
        let distance = |rt: &mut Runtime, stage: &mut Stage| -> Result<f32> {
            Ok(f32::from_bits(rt.call_for_test(stage, "get-locator-distance", &[loc, bound])?))
        };
        assert_eq!(distance(&mut rt, &mut stage)?, 3.);
        stage.kill(platform);
        stage.visible.insert(platform);
        stage.poses.insert(platform, glam::Mat4::from_translation(glam::Vec3::X * 20.));
        assert_eq!(distance(&mut rt, &mut stage)?, 3.);
        stage.visible.clear();
        assert_eq!(rt.call_for_test(&mut stage, "get-grapple-ap-ref", &[attacker, victim])?, 0);
        Ok(())
    }

    #[test]
    fn script_walk_waits_for_physical_arrival_and_supersedes_previous_order() -> Result<()> {
        use glam::Vec3;
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage { player_locator: Some(([0.; 3], glam::Quat::IDENTITY.to_array())), ..Default::default() };
        let record = rt.dc.mem.alloc(32)?;
        rt.dc.mem.write_u32(record, crate::dc::TYPE_STATE_SCRIPT)?;
        rt.dc.symbols.insert(sid("walk-script"), record + 4);
        let owner = rt.spawn(sid("walk-owner"), sid("walk-script"), None)?;
        let to = locator(&mut rt, [0., 0., 2.]);
        let superseded = stage.walk_player_to([5., 0., 0.]).unwrap();
        rt.call_in_process_for_test(&mut stage, Some(owner), "wait-player-move-to", &[to])?;
        let active = stage.walk_serial;
        assert!(!stage.player_walk_pending(superseded) && stage.player_walk_pending(active));
        let mut ground = Ground::default();
        let mut position = [0.; 3];
        ground.move_character(&mut position, Vec3::Z * 0.5, true, false);
        stage.finish_walk_step(position);
        assert_eq!(position, [0., 0., 0.5]);
        assert!(stage.player_walk_pending(active));
        let wall = crate::collision::Triangle { vertices: [glam::vec3(-2., 0., 1.), glam::vec3(0., 3., 1.), glam::vec3(2., 0., 1.)], pat: 0 };
        ground.add_body_collision(9, &[wall], &[], glam::Mat4::IDENTITY.to_cols_array(), true);
        let step = stage.limit_walk_step(position, Vec3::Z * 2.);
        ground.move_character(&mut position, step, true, false);
        stage.finish_walk_step(position);
        assert_eq!(position, [0., 0., 0.5]);
        assert!(stage.player_walk_pending(active));
        ground.enable_body(9, false);
        ground.move_character(&mut position, step, true, false);
        assert_eq!(position, [0., 0., 2.]);
        stage.finish_walk_step([0., 1., 2.]);
        assert!(stage.player_walk_pending(active));
        stage.finish_walk_step(position);
        assert!(!stage.player_walk_pending(active));
        Ok(())
    }

    #[test]
    fn stumble_selection_checks_forward_clearance_landing_and_surface_flags() -> Result<()> {
        use glam::{Mat4, Quat, vec3};
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage { player_locator: Some(([0.; 3], Quat::IDENTITY.to_array())), ..Default::default() };
        let mut args = [sid("player"), 0, 20, 21, 22, 23, 24, 25, 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits()];
        let floor = crate::collision::Triangle { vertices: [vec3(-8.,0.,-8.), vec3(0.,0.,8.), vec3(8.,0.,-8.)], pat: 0 };
        let identity = Mat4::IDENTITY.to_cols_array();
        stage.ground.add_body_collision(1, &[floor], &[], identity, true);
        for (dir, expected) in [(0,20), (1,21), (2,23), (3,22)] {
            args[1] = dir;
            assert_eq!(rt.call_for_test(&mut stage, "choose-stumble-anim", &args)?, expected);
        }
        args[1] = 0;
        let blocked = |rt: &mut Runtime, stage: &mut Stage| -> Result<()> {
            let choices: HashSet<_> = (0..40).map(|_| rt.call_for_test(stage, "choose-stumble-anim", &args)).collect::<Result<_>>()?;
            assert_eq!(choices, [24,25].into());
            Ok(())
        };
        // Only the sphere intersects the side wall. A centre-line ray misses it.
        let wall = crate::collision::Triangle { vertices: [vec3(0.3,0.,0.6), vec3(0.3,3.,0.6), vec3(2.,1.5,0.6)], pat: 0 };
        stage.ground.add_body_collision(2, &[wall], &[], identity, true);
        assert!(stage.ground.character_ray([0.,1.5,0.], [0.,1.5,1.]).is_none());
        blocked(&mut rt, &mut stage)?;
        stage.ground.enable_body(1,false);
        stage.ground.enable_body(2,false);
        blocked(&mut rt, &mut stage)?;
        stage.ground.add_collision(&[crate::collision::Triangle { pat: 1 << 6, ..floor }]);
        stage.ground.prepare();
        blocked(&mut rt, &mut stage)?;
        stage.player_locator = None;
        assert_eq!(rt.call_for_test(&mut stage, "choose-stumble-anim", &args)?, 0);
        Ok(())
    }

    #[test]
    fn action_reference_reanchors_the_running_root_without_restarting_its_phase() -> Result<()> {
        use glam::{Mat4, Quat, Vec3};
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage { player_locator: Some(([0.; 3], Quat::IDENTITY.to_array())), ..Default::default() };
        let player = sid("player");
        assert!(stage.animate(player, sid("clip"), &Default::default()));
        let anim = stage.animations.get_mut(&player).unwrap();
        anim.clip_reference = Mat4::from_translation(Vec3::X * 2.);
        anim.root = Some((vec![(Vec3::X, Quat::IDENTITY)], 30., Mat4::IDENTITY));
        anim.base = 0.25;
        let new_frame = locator(&mut rt, [10.,1.,3.]);
        rt.call_for_test(&mut stage, "update-ap-ref", &[player, new_frame])?;
        let anim = &stage.animations[&player];
        let (keys, _, base) = anim.root.as_ref().unwrap();
        assert!(base.transform_point3(keys[0].0).abs_diff_eq(glam::vec3(9.,1.,3.), 1e-5));
        assert_eq!(anim.elapsed(0.), 0.25);
        Ok(())
    }

    #[test]
    fn rope_mask_only_removes_character_contacts_until_restored() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let name = sid("rope");
        stage.spawners.insert(name, SpawnerRecord { name: "rope".into(), process_type: TYPE_WALL_ROPE,
            art_group: None, flags: 0, position: [0.; 3], rotation: glam::Quat::IDENTITY.to_array(),
            parent: None, properties: vec![] });
        stage.entities.insert(name, vec![9]);
        stage.visible.insert(name);
        let triangle = crate::collision::Triangle { vertices: [glam::Vec3::ZERO, glam::Vec3::Z, glam::Vec3::X], pat: 0 };
        stage.ground.add_body_collision(9, &[triangle], &[], glam::Mat4::IDENTITY.to_cols_array(), true);
        let (from, to) = ([0.2, 1., 0.2], [0.2, -1., 0.2]);
        for explicit in [true, false] {
            assert_eq!(rt.call_for_test(&mut stage, "rope-disable-character-collision", &[name])?, 1);
            stage.update_rope_collision();
            assert!(stage.ground.character_ray(from, to).is_none());
            assert!(stage.ground.contact_at(0.2, 0.2, 1.).is_none());
            assert!(stage.ground.raycast(from, to).is_some());
            if explicit {
                assert_eq!(rt.call_for_test(&mut stage, "rope-enable-character-collision", &[name])?, 1);
            } else {
                stage.now = 10.;
            }
            stage.update_rope_collision();
            assert!(stage.ground.character_ray(from, to).is_some());
            assert!(stage.ground.contact_at(0.2, 0.2, 1.).is_some());
        }
        Ok(())
    }

    #[test]
    fn script_rain_audio_override_affects_only_the_next_bank_update() -> Result<()> {
        let mut stage = Stage::default();
        let mut rt = Runtime::new(Dc::default());
        let tone = crate::sound::Tone { volume: -69, offset: 0, size: 0 };
        assert_eq!(rt.call_for_test(&mut stage, "use-audio-rain-level", &[])?, 0);
        assert_eq!(rt.call_for_test(&mut stage, "use-audio-rain-level", &[9])?, 1);
        assert_eq!(tone.gain(stage.audio_rain.next(1)), 3. / 127.);
        assert_eq!(tone.gain(stage.audio_rain.next(1)), 1. / 127.);
        rt.call_for_test(&mut stage, "use-audio-rain-level", &[2])?;
        rt.call_for_test(&mut stage, "use-audio-rain-level", &[u32::MAX])?;
        assert_eq!(tone.gain(stage.audio_rain.next(0)), 0.);
        for id in [0x4caa_7507, 0x3915_bf45, 0x50c4_a313, 0x919c_9fcd] {
            let area = crate::sound::RainRegister::area_level(Some(id));
            assert_eq!(tone.gain(stage.audio_rain.next(area)), 3. / 127.);
            stage.audio_rain.request(0);
            assert_eq!(tone.gain(stage.audio_rain.next(area)), 0.);
            assert_eq!(tone.gain(stage.audio_rain.next(area)), 3. / 127.);
        }
        assert_eq!(crate::sound::RainRegister::area_level(None), 0);
        assert_eq!(crate::sound::RainRegister::area_level(Some(sid("unrelated"))), 0);
        Ok(())
    }

    #[test]
    fn demo_reset_publishes_hard_difficulty_to_scripts_and_checkpoints() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        rt.inner.difficulty = 4;
        rt.call_for_test(&mut stage, "demo-reset-defaults", &[])?;
        assert_eq!(rt.call_for_test(&mut stage, "get-difficulty", &[])?, 2);
        assert_eq!(rt.call_for_test(&mut stage, "is-difficulty-very-easy?", &[])?, 0);
        let bytes = crate::save::Progress::capture(&rt).to_bytes()?;
        let mut restored = Runtime::new(Dc::default());
        crate::save::Progress::from_bytes(&bytes)?.restore(&mut restored)?;
        assert_eq!(restored.call_for_test(&mut stage, "get-difficulty", &[])?, 2);
        Ok(())
    }

    #[test]
    fn owned_clock_scales_script_elapsed_time_while_audio_uses_real_time() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let record = rt.dc.mem.alloc(32)?;
        rt.dc.mem.write_u32(record, crate::dc::TYPE_STATE_SCRIPT)?;
        let script = sid("clock-script");
        rt.dc.symbols.insert(script, record + 4);
        let owner = rt.spawn(sid("clock-owner"), script, None)?;
        let speaker = sid("speaker");
        stage.speaking.insert(speaker, 1.2);
        assert_eq!(rt.call_in_process_for_test(&mut stage, Some(owner), "set-clock-multiplier", &[0.5f32.to_bits()])?, 1);
        stage.advance_time(1., rt.clock_rate_at(1.));
        assert_eq!(stage.now, 0.5);
        rt.call_in_process_for_test(&mut stage, Some(owner), "slow-mo-effect", &[0f32.to_bits(), 1f32.to_bits(), 3f32.to_bits(), 0, 0])?;
        stage.advance_time(1.5, rt.clock_rate_at(1.5));
        assert_eq!(stage.now, 0.625);
        assert!(!stage.speaking(speaker));
        stage.advance_time(2., rt.clock_rate_at(2.));
        assert_eq!(rt.call_for_test(&mut stage, "current-time", &[])?, 0.625f32.to_bits());
        rt.inner.procs[owner].dead = true;
        stage.advance_time(3., rt.clock_rate_at(3.));
        assert_eq!(stage.now, 1.625);
        Ok(())
    }

    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_e3_loading_screen_selects_decodable_disc_images_and_clears() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?);
        let mut stage = Stage::default();
        let mut rt = Runtime::new(Dc::default());
        rt.call_for_test(&mut stage, "set-e3-loading-screen", &[1])?;
        let mut images = Vec::new();
        for language in [2, 3] {
            let layer = LoadingBackdrop::select(true, true, stage.e3_loading_screen, Some(language)).layer();
            let path = layer["layer"]["paint"]["asset"].as_str().context("disc image layer")?;
            let image = crysirror_image::decode_standard(&std::fs::read(root.join(path))?)?;
            assert_eq!([image.width, image.height], SCREEN);
            assert!(image.rgba.chunks_exact(4).any(|p| p[0] > 128));
            images.push(image.rgba);
        }
        assert!(images[0] != images[1]);
        rt.call_for_test(&mut stage, "set-e3-loading-screen", &[])?;
        assert!(LoadingBackdrop::select(true, true, stage.e3_loading_screen, Some(3)) == LoadingBackdrop::Black);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_courtyard_task_process_waits_for_cast_and_runs_all_three_original_tracks() -> Result<()> {
        let modules = installed_archive("sham-cast", "dc1.psarc")?;
        let mut stage = Stage::default();
        let mut game = crate::game::Game::boot(&modules, &mut stage)?;
        let at = game.select("sham-vista-building-collapse-post")?;
        game.start(&modules, &mut stage, &[])?;
        let sub = &game.rt.inner.tasks.nodes[at.0].subnodes[at.1];
        assert_eq!(sub.state_script, Some(0xcbb1_de6d));
        let owner = sub.state_script.unwrap();
        let p = game.rt.start_task_process(at)?.context("task process")?;
        assert_eq!(game.rt.start_task_process(at)?, Some(p));
        stage.levels.insert(sid("sham-courtyard"));
        stage.player_locator = Some(([0.; 3], [0., 0., 0., 1.]));
        for (i, role) in ["elena", "chloe"].into_iter().enumerate() {
            let id = sid(role);
            stage.entities.insert(id, vec![1 + i as u32]);
            if i == 0 { stage.visible.insert(id); }
        }
        game.rt.tick(&mut stage)?;
        assert!(stage.animations.is_empty());
        stage.visible.insert(sid("chloe"));
        for _ in 0..2 { game.rt.tick(&mut stage)?; }
        assert_eq!(stage.directed_camera, Some(owner));
        for (actor, clip) in [("elena","sha-building-slide-outro-elena"), ("chloe","sha-building-slide-outro-chloe"), ("player","sha-building-slide-outro")] {
            assert_eq!(stage.animations.get(&sid(actor)).context("authored actor did not animate")?.clip, sid(clip));
        }
        assert!(game.rt.inner.task_change.is_none());
        game.rt.call_in_process_for_test(&mut stage, Some(p), "camera-fade-out", &[sid("self"), 2f32.to_bits()])?;
        assert!(stage.directed_camera.is_none());
        game.rt.finish_task(&mut stage, at, true)?;
        assert!(game.rt.inner.procs[p].dead);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_courtyard_parallel_script_receives_original_region_intro_and_survives_foreground_advance() -> Result<()> {
        let modules = installed_archive("sham-ai-fork", "dc1.psarc")?;
        let mut stage = Stage::default();
        let mut g = crate::game::Game::boot(&modules, &mut stage)?;
        let find = |name: &str| g.rt.inner.tasks.find(sid(name)).unwrap();
        let (movie, pre, ai, combat, post) = (find("movie-sha-enter-courtyard"), find("sham-courtyard-pre-combat"),
            find("sham-courtyard-ai"), find("sham-courtyard-combat"), find("sham-courtyard-post-combat"));
        assert!(!g.rt.inner.tasks.parallel_scripts(movie).contains(&ai));
        assert_eq!(g.rt.inner.tasks.parallel_scripts(pre), vec![ai]);
        assert_eq!(g.rt.inner.tasks.parallel_scripts(combat), vec![ai]);
        assert!(!g.rt.inner.tasks.parallel_scripts(post).contains(&ai));
        g.rt.select_task(pre)?;
        g.start(&modules, &mut stage, &[])?;
        let addr = g.rt.inner.tasks.nodes[ai.0].subnodes[ai.1].address;
        let proc = g.rt.start_task_process(ai)?.context("missing courtyard AI")?;
        let script = 0x9d53_f754;
        assert_eq!(g.rt.process_by_name(script), Some(proc));
        assert_eq!(g.rt.call_for_test(&mut stage, "task-subnode-active?", &[addr])?, 1);
        stage.levels.insert(sid("sham-courtyard"));
        stage.player_locator = Some(([0.; 3], [0., 0., 0., 1.]));
        for _ in 0..3 { g.rt.tick(&mut stage)?; }
        assert_eq!(g.rt.state_name(proc), Some(sid("initial")));
        // On-enter code in regionshape-5483 sends this event to the
        // script StringId, not to the foreground task or AI task StringId.
        assert_eq!(g.rt.call_for_test(&mut stage, "send-event", &[sid("intro"), script])?, 1);
        for _ in 0..2 { g.rt.tick(&mut stage)?; }
        assert_eq!(g.rt.inner.task_change, Some(combat));
        g.rt.select_task(combat)?;
        assert_eq!(g.rt.start_task_process(ai)?, Some(proc));
        assert!(!g.rt.inner.procs[proc].dead);
        g.rt.inner.task_change = None;
        for _ in 0..3 { stage.now += 0.016; g.rt.tick(&mut stage)?; }
        // Two different actors can die on one combat tick (e.g. the same
        // area effect). Both original per-actor callbacks must run, in order.
        for actor in ["npc-sham-courtyard-1", "npc-sham-courtyard-3"] {
            assert!(g.rt.post_npc_death(sid(actor))? >= 1);
        }
        stage.now += 0.016;
        g.rt.tick(&mut stage)?;
        assert_eq!(g.rt.inner.procs[proc].vars.get(&0x3d75_497b), Some(&2));
        assert_eq!(g.rt.inner.task_change, None);
        assert!(g.rt.post_npc_death(sid("npc-sham-courtyard-2"))? >= 1);
        stage.now += 0.016;
        g.rt.tick(&mut stage)?;
        assert_eq!(g.rt.inner.procs[proc].vars.get(&0x3d75_497b), Some(&3));
        assert_eq!(g.rt.inner.task_change, None);
        // The retail callback only finishes after the prop's three-second cue.
        for _ in 0..185 { stage.now += 0.016; g.rt.tick(&mut stage)?; }
        assert_eq!(g.rt.inner.task_change, None);
        for _ in 0..8 { stage.now += 0.016; g.rt.tick(&mut stage)?; }
        assert_eq!(g.rt.inner.task_change, Some(post));
        g.rt.select_task(post)?;
        assert!(g.rt.inner.procs[proc].dead);
        assert_eq!(g.rt.call_for_test(&mut stage, "task-subnode-active?", &[addr])?, 0);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_upper_courtyard_region_finishes_only_the_active_post_combat_task() -> Result<()> {
        let modules = installed_archive("court-upper-task", "dc1.psarc")?;
        let levels = installed_archive("court-upper-region", "pak22.psarc")?;
        let pak = crate::mesh::Loaded::read(levels.open("sham-courtyard-ingame10.pak")?.as_ref(), PACKAGE_LIMIT)?;
        let tree = pak.directory.items.iter().find(|i| i.kind == "REGION_TREE").context("courtyard region tree")?;
        let gate = crate::trigger::regions(&pak, tree.payload_offset as usize)?.into_iter()
            .find(|r| r.name == "task-complete-19").context("upper courtyard region")?;
        assert!(gate.parent.is_none());
        assert!(!gate.contains_local(glam::vec3(38.26, -13.53, 13.87)));
        assert!(gate.contains_local(glam::vec3(47.4, -4.5, 5.6)));
        let mut stage = Stage::default();
        let mut game = crate::game::Game::boot(&modules, &mut stage)?;
        game.select("sham-courtyard-combat")?;
        game.start(&modules, &mut stage, &[])?;
        let at = game.rt.dc.map_package(sid("sham-courtyard-ingame10"), &pak.data, pak.pointers())?
            + gate.enter.context("original enter lambda")? as u32;
        // The very same original lambda must not skip combat when its named task is inactive.
        game.rt.run_lambda(&mut stage, at, &[])?;
        assert_eq!(game.rt.inner.task_change, None);
        let post = game.select("sham-courtyard-post-combat")?;
        let next = game.rt.inner.tasks.next(post).context("no following Shambhala task")?;
        assert_eq!(game.rt.inner.tasks.nodes[next.0].subnodes[next.1].name, "sham-courtyard-transition");
        game.rt.run_lambda(&mut stage, at, &[])?;
        assert_eq!(game.rt.inner.task_change, Some(next));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_courtyard_move_tracker_rearms_on_displacement_and_times_out_into_flank() -> Result<()> {
        let modules = installed_archive("sham-ai-tracker", "dc1.psarc")?;
        let mut stage = Stage::default();
        let mut g = crate::game::Game::boot(&modules, &mut stage)?;
        let combat = g.select("sham-courtyard-combat")?;
        let ai = g.rt.inner.tasks.parallel_scripts(combat)[0];
        g.start(&modules, &mut stage, &[])?;
        let proc = g.rt.start_task_process(ai)?.unwrap();
        stage.levels.insert(sid("sham-courtyard"));
        stage.player_locator=Some(([0.;3], [0.,0.,0.,1.]));
        let tick=|g:&mut crate::game::Game, stage:&mut Stage| -> Result<()> { stage.now+=0.016;g.rt.tick(stage) };
        for _ in 0..5 { tick(&mut g,&mut stage)?; }
        // Unit integration: inject only the entry alert to exercise the
        // resident decision logic, not evidence of autonomous NPC detection.
        g.rt.call_for_test(&mut stage,"send-event",&[0xa0d1_bba1,0x9d53_f754])?;
        for _ in 0..5 { tick(&mut g,&mut stage)?; }
        assert_eq!(g.rt.state_name(proc),Some(0xccd7_fa0c));
        assert!(g.rt.inner.prints.iter().any(|s|s.contains("STARTING MOVE TRACKER")));
        stage.player_locator=Some(([6.,0.,0.],[0.,0.,0.,1.]));
        for _ in 0..6 { tick(&mut g,&mut stage)?; }
        assert_eq!(g.rt.inner.prints.iter().filter(|s|s.contains("player-move-tracker-breached")).count(),1);
        assert_eq!(g.rt.inner.prints.iter().filter(|s|s.contains("STARTING MOVE TRACKER")).count(),2);
        for _ in 0..317 { tick(&mut g,&mut stage)?; }
        assert!(g.rt.inner.prints.iter().any(|s|s.contains("player-move-tracker-expired")));
        assert!(g.rt.inner.prints.iter().any(|s|s.contains("sending flanker")));
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_chapter_loadout_does_not_overwrite_current_inventory_on_level_reload() -> Result<()> {
        let modules = installed_archive("sham-inventory", "dc1.psarc")?;
        let mut stage = Stage::default();
        let mut g = crate::game::Game::boot(&modules, &mut stage)?;
        g.rt.reset_starting_weapons()?;
        let pistol = sid("pistol-semi-a");
        assert_eq!(g.rt.inner.current_weapon, Some(pistol));
        assert_eq!(g.rt.inner.weapons.get(&pistol), Some(&40));
        assert_eq!(g.rt.inner.weapons.get(&sid("hand-grenade-b")), Some(&0));
        g.rt.inner.weapons.clear();
        g.rt.inner.current_weapon = None;
        let saved = crate::save::Progress::capture(&g.rt);
        g = crate::game::Game::boot(&modules, &mut stage)?;
        saved.restore(&mut g.rt)?;
        assert!(g.rt.inner.weapons.is_empty());
        assert!(g.rt.inner.current_weapon.is_none());
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires the installed retail disc via UNCHARTED2_ROOT"]
    fn installed_kiosk_movie_exit_executes_its_original_loading_screen_callback_once() -> Result<()> {
        let modules = installed_archive("kiosk-exit", "dc1.psarc")?;
        let mut stage = Stage::default();
        let mut game = crate::game::Game::boot(&modules, &mut stage)?;
        let at = game.select("movie-kiosk-warzone-intro")?;
        assert!(game.rt.inner.tasks.nodes[at.0].subnodes[at.1].on_end.is_some());
        stage.e3_loading_screen = true;
        game.rt.finish_task(&mut stage, at, true)?;
        assert!(!stage.e3_loading_screen);
        stage.e3_loading_screen = true;
        game.rt.finish_task(&mut stage, at, false)?;
        assert!(stage.e3_loading_screen);
        Ok(())
    }

    #[test]
    fn shoulder_aim_does_not_turn_to_clear_an_obstructed_follow_orbit() {
        use glam::{vec3, Vec3};
        let mut ground=Ground::default();
        ground.add_collision(&[crate::collision::Triangle { vertices:[vec3(-0.6,0.,1.8),vec3(0.6,0.,1.8),vec3(0.,3.5,1.8)],pat:0 }]);
        ground.prepare();
        let mut p=Player { entity:None,position:[0.;3],yaw:0.,fall:0.,view_yaw:0.,view_pitch:0.,controls:true,blocked_buttons:0,anim:None,air_top:None,fall_state_seconds:0.,view_distance:4.,aiming:Some(true),aim_blend:1.,platform:None,grip:None,directed_grip_owner:None,swing_flight:None,ground_ledge:None,leap:None,pipe:None,regrab:0.,rope:None,wall_rope:None,transfer_from:None,wall_flight:None };
        let config=crate::camera_settings::CameraSettings::default();
        let op=NaughtyDogVm::follow(&mut p,&ground,&config,0.016);
        let at=|k:&str|Vec3::from_array(std::array::from_fn(|i|op["camera"][k][i].as_f64().unwrap() as f32));
        assert!((at("eye")-vec3(0.8,1.75,0.6)).length()<0.001);
        assert!((at("target")-at("eye")).normalize().dot(-Vec3::Z)>0.9999);
        assert_eq!(p.view_yaw,0.);
    }

    #[test]
    fn attach_tree_cleanup_removes_native_entities_with_or_without_script_tracks() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let script = sid("cleanup-test");
        let record = rt.dc.mem.alloc(32)?;
        rt.dc.mem.write_u32(record, crate::dc::TYPE_STATE_SCRIPT)?;
        rt.dc.symbols.insert(script, record + 4);
        for kind in ["ProcessAttachable", "EmptyMagazine", "ProcessWeapon"] {
            let entity = sid(kind);
            stage.entities.insert(entity, vec![entity]);
            stage.visible.insert(entity);
            stage.spawners.insert(entity, SpawnerRecord {
                name: kind.into(), process_type: entity, art_group: None, flags: 0,
                position: [0.; 3], rotation: glam::Quat::IDENTITY.to_array(), parent: None, properties: vec![],
            });
        }
        let attached = rt.spawn(sid("attached-script"), script, Some(sid("ProcessAttachable")))?;
        let ordinary = rt.spawn(sid("ordinary"), script, None)?;
        rt.call_for_test(&mut stage, "kill-all-attachables", &[])?;
        assert_eq!(stage.visible, [sid("ProcessWeapon")].into_iter().collect());
        assert!(rt.inner.procs[attached].dead);
        assert!(!rt.inner.procs[ordinary].dead);
        let writes = stage.ops.len();
        rt.call_for_test(&mut stage, "kill-all-attachables", &[])?;
        assert_eq!(stage.ops.len(), writes);
        Ok(())
    }

    #[test]
    fn weapon_cleanup_filters_type_state_and_current_world_position() -> Result<()> {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let script = sid("ss");
        let record = rt.dc.mem.alloc(32)?;
        rt.dc.mem.write_u32(record, crate::dc::TYPE_STATE_SCRIPT)?;
        rt.dc.symbols.insert(script, record + 4);
        for (name, kind, state, x) in [
            ("near", "ProcessWeapon", "NetDropped", 1.), ("far", "ProcessWeapon", "Dropped", 2.),
            ("held", "ProcessWeapon", "Held", 0.), ("prop", "Other", "Dropped", 0.),
        ] {
            let id = sid(name);
            stage.entities.insert(id, vec![id]);
            stage.visible.insert(id);
            stage.spawners.insert(id, SpawnerRecord {
                name: name.into(), process_type: sid(kind), art_group: None, flags: 0, position: [99.; 3],
                rotation: glam::Quat::IDENTITY.to_array(), parent: None, properties: vec![],
            });
            stage.poses.insert(id, glam::Mat4::from_translation(glam::vec3(x, 0., 0.)));
            let process = rt.spawn(id, script, Some(id))?;
            let state_record = rt.dc.mem.alloc(4)?;
            rt.dc.mem.write_u32(state_record, sid(state))?;
            rt.inner.procs[process].state = Some(state_record);
        }
        let center = locator(&mut rt, [0.; 3]);
        rt.call_for_test(&mut stage, "kill-dropped-weapons-in-sphere", &[center, 2f32.to_bits()])?;
        assert_eq!(stage.visible.len(), 3);
        assert!(!stage.visible.contains(&sid("near")));
        rt.call_for_test(&mut stage, "kill-all-dropped-weapons", &[])?;
        assert_eq!(stage.visible, [sid("held"), sid("prop")].into_iter().collect());
        assert_eq!(rt.inner.procs.iter().filter(|p| p.dead).count(), 2);
        Ok(())
    }

    #[test]
    fn spawn_script_animates_each_callers_own_entity() {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let script = sid("ss-play-anim-on-spawn");
        let record = rt.dc.mem.alloc(32).unwrap();
        rt.dc.mem.write_u32(record, crate::dc::TYPE_STATE_SCRIPT).unwrap();
        rt.dc.symbols.insert(script, record + 4);
        let a = sid("pigeon-1");
        let b = sid("pigeon-2");
        stage.entities.insert(a, vec![11]);
        stage.entities.insert(b, vec![12]);
        let pa = rt.spawn(sid("first-process"), script, Some(a)).unwrap();
        let pb = rt.spawn(sid("second-process"), script, Some(b)).unwrap();
        for (process, clip) in [(pa, sid("menu-page")), (pb, sid("menu-page-a"))] {
            assert_eq!(rt.call_in_process_for_test(&mut stage, Some(process), "animate", &[sid("self"), clip]).unwrap(), 1);
        }
        assert_eq!(stage.animations[&a].clip, sid("menu-page"));
        assert_eq!(stage.animations[&b].clip, sid("menu-page-a"));
        assert_eq!(rt.call_for_test(&mut stage, "animate", &[sid("self"), sid("idle")]).unwrap(), 0);
        assert_eq!(rt.call_in_process_for_test(&mut stage, Some(pa), "animate", &[sid("second-process"), sid("idle")]).unwrap(), 1);
        assert_eq!(stage.animations[&b].clip, sid("idle"));
        assert_eq!(stage.animations[&a].clip, sid("menu-page"));
        for (object, looping) in [(a, true), (b, false)] {
            let animation = stage.animations.get_mut(&object).unwrap();
            animation.duration = Some(2.);
            animation.looping = looping;
        }
        stage.now = 0.5;
        assert!(!stage.animation_wait_complete(a));
        stage.now = 4.5;
        assert!(stage.animation_wait_complete(a));
        assert_eq!(stage.animation_phase(a), Some(0.25));
        assert_eq!(stage.animation_phase(b), None);
        let old=stage.animation_token(a);
        assert!(stage.animate(a,sid("menu-page"),&Default::default()));
        assert_ne!(stage.animation_token(a),old);
        assert!(stage.animation_request_finished(a,old));
        assert!(!stage.animation_request_finished(a,stage.animation_token(a)));
    }

    #[test]
    fn dynamic_light_natives_change_the_existing_scene_light() {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let mut scene = Scene::default();
        let pos = locator(&mut rt, [1., 2., 3.]);
        let new_pos = locator(&mut rt, [4., 5., 6.]);
        let (name, other_name) = (0xabcd_0012, 0x1234_0012);
        let radius = 8f32.to_bits();
        let angle = 60f32.to_bits();
        rt.call_for_test(&mut stage, "update-dynamic-light", &[name, pos, radius, angle]).unwrap();
        rt.call_for_test(&mut stage, "add-dynamic-light", &[name, pos, radius, angle, 0]).unwrap();
        rt.call_for_test(&mut stage, "add-dynamic-light", &[other_name, pos, radius]).unwrap();
        publish(&mut stage, &mut scene);
        assert_eq!(scene.len(), 2);
        let spot = scene.handle(CLIENT, stage.lights[&name].id).unwrap();
        let point = scene.handle(CLIENT, stage.lights[&other_name].id).unwrap();
        let light = scene.entity(spot).unwrap().light.as_ref().unwrap();
        assert!(!light.enabled);
        assert_eq!(light.shape, LightShape::Spot { inner_degrees: 27., outer_degrees: 30. });
        assert_eq!(scene.entity(point).unwrap().light.as_ref().unwrap().shape, LightShape::Point);

        rt.call_for_test(&mut stage, "add-dynamic-light", &[name, pos, radius, angle, 1]).unwrap();
        let color = [0.25f32, 0.5, 0.75].map(f32::to_bits);
        let value = rt.call_for_test(&mut stage, "set-dynamic-light-color", &[name, color[0], color[1], color[2], 2f32.to_bits()]).unwrap();
        assert_eq!(value, 1);
        publish(&mut stage, &mut scene);
        let light = scene.entity(spot).unwrap().light.as_ref().unwrap();
        assert!(light.enabled);
        assert_eq!(light.color, [0.25, 0.5, 0.75]);
        assert_eq!(light.intensity, 2.);

        rt.call_for_test(&mut stage, "update-dynamic-light", &[name, new_pos, radius, angle]).unwrap();
        publish(&mut stage, &mut scene);
        let entity = scene.entity(spot).unwrap();
        assert_eq!(entity.transform.translation, [4., 5., 6.]);
        assert_eq!(entity.light.as_ref().unwrap().color, [1.; 3]);
        assert_eq!(entity.light.as_ref().unwrap().intensity, 2.);

        rt.call_for_test(&mut stage, "remove-dynamic-light", &[name]).unwrap();
        publish(&mut stage, &mut scene);
        assert!(scene.entity(spot).is_err());
        assert!(scene.entity(point).is_ok());
    }

    #[test]
    fn joint_light_moves_and_is_released_when_the_joint_is_gone() {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let mut scene = Scene::default();
        let (name, object, joint) = (7, 8, 9);
        stage.poses.insert(object, glam::Mat4::IDENTITY);
        stage.joints.insert(object, Arc::new(HashMap::from([(joint, glam::Mat4::from_translation(glam::Vec3::Y))])));
        rt.call_for_test(&mut stage, "add-dynamic-light-joint", &[name, object, joint, 8f32.to_bits()]).unwrap();
        publish(&mut stage, &mut scene);
        let handle = scene.handle(CLIENT, stage.lights[&name].id).unwrap();
        assert_eq!(scene.entity(handle).unwrap().transform.translation, [0., 1., 0.]);
        stage.poses.insert(object, glam::Mat4::from_translation(glam::Vec3::X));
        publish(&mut stage, &mut scene);
        assert_eq!(scene.entity(handle).unwrap().transform.translation, [1., 1., 0.]);
        stage.joints.remove(&object);
        publish(&mut stage, &mut scene);
        assert!(scene.is_empty() && stage.lights.is_empty());
    }

    #[test]
    fn full_light_pool_reuses_a_light_behind_the_camera() {
        let mut stage = Stage {
            camera_view: Some(([0.; 3], [0., 0., 1.], [0., 1., 0.], 60.)),
            ..Default::default()
        };
        let mut scene = Scene::default();
        for name in 0..32 {
            let z = if name == 0 { -1. } else { name as f32 };
            let frame = LightLocator::Frame([0., 0., z], glam::Quat::IDENTITY.to_array());
            stage.add_dynamic_light(name, frame, 10., 0., true);
        }
        publish(&mut stage, &mut scene);
        let id = stage.lights[&0].id;
        let evicted = scene.handle(CLIENT, id).unwrap();
        let frame = LightLocator::Frame([0.; 3], glam::Quat::IDENTITY.to_array());
        stage.add_dynamic_light(32, frame, 10., 0., true);
        publish(&mut stage, &mut scene);
        assert_eq!(scene.len(), 32);
        assert!(!stage.lights.contains_key(&0));
        assert_eq!(stage.lights[&32].id, id);
        assert!(scene.entity(evicted).is_err());
    }

    #[test]
    fn shader_instance_natives_share_the_native_component_layout() {
        let mut rt = Runtime::new(Dc::default());
        let mut stage = Stage::default();
        let object = 1;
        stage.entities.insert(object, vec![2]);
        let values = [1f32, 2., 3., 4.].map(f32::to_bits);
        let result = rt.call_for_test(&mut stage, "set-shader-instance-param", &[
            object, 0x8478_45fe, values[0], values[1], values[2], values[3],
        ]).unwrap();
        assert_eq!(result, 1);
        rt.call_for_test(&mut stage, "set-single-shader-instance-param", &[object, 0xc4e9_088d, 5f32.to_bits()]).unwrap();
        rt.call_for_test(&mut stage, "set-single-shader-instance-param", &[object, 0xcbc3_dbdd, 6f32.to_bits()]).unwrap();
        assert_eq!(stage.instance_params[&object][1], [1., 2., 5., 4.]);
        assert_eq!(stage.instance_params[&object][2], [0., 6., 0., 0.]);
    }
}
