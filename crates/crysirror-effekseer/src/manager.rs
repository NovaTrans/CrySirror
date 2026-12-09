// SPDX-License-Identifier: MPL-2.0
//! Effect playback (Effekseer.Manager.cpp, Effekseer.Instance.cpp,
//! Effekseer.InstanceGroup.cpp, Effekseer.InstanceContainer.cpp,
//! Effekseer.InstanceChunk.cpp). Instances live in an arena and are updated
//! in the original's per-generation chunk order, so random draws happen in
//! the same sequence. Effects use the right-handed coordinate system.
use crate::effect::Effect;
use crate::math::Mat43;
use crate::model::Model;
use crate::node::{Kind, Node, RingLocation, RingScalar};
use crate::nurbs::Curve;
use crate::coordinate::CoordinateSystem;
use crate::material::MaterialFile;
use crate::params::{ColorState, CustomState, CutoffState, cutoff_calc, cutoff_init, fade_alpha};
use crate::render_common::{Rect, UvState};
use crate::script::{Phase, Script};
use crate::transform::{Curves, Equations, RotationState, ScalingState, Translation, TranslationState, apply_f, apply_rf, apply_ri};
use crate::value::{Color, Rand};
use crate::{curve::InstanceEasing, forcefield::ForceFieldState};
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeMap;
use std::sync::Arc;

#[path = "manager_v152.rs"]
mod v152;
use v152::V152State;

pub type Handle = i32;
const CHUNK: usize = 16;
const GENERATIONS_MAX: usize = 20;

/// An effect with its external resources resolved by the host. Missing
/// models or curves render nothing for the nodes that use them, as the
/// original does with unloaded resources.
#[derive(Debug)]
pub struct LoadedEffect {
    pub effect: Effect,
    pub models: Vec<Option<Arc<Model>>>,
    pub procedural_models: Vec<Option<Arc<Model>>>,
    pub curves: Vec<Option<Curve>>,
    /// Material files by `paths.materials` index.
    pub materials: Vec<Option<Arc<MaterialFile>>>,
    /// The system the parameters were converted to; it must match the
    /// manager's (`Manager::set_coordinate_system`).
    pub coordinate_system: CoordinateSystem,
}
impl LoadedEffect {
    pub fn new(effect: Effect) -> Self {
        let models = vec![None; effect.paths.models.len()];
        // The original generates them while loading the effect.
        let procedural_models = effect.procedural_models.iter().map(|p| Some(Arc::new(crate::procedural::generate(p)))).collect();
        let curves = vec![None; effect.paths.curves.len()];
        let materials = vec![None; effect.paths.materials.len()];
        Self { effect, models, procedural_models, curves, materials, coordinate_system: CoordinateSystem::Rh }
    }
    /// Loads for a manager in `system`: left-handed effects have their
    /// parameters converted as the original converts them while loading.
    pub fn with_coordinate_system(mut effect: Effect, system: CoordinateSystem) -> Self {
        if system == CoordinateSystem::Lh {
            effect.make_left_handed();
        }
        Self { coordinate_system: system, ..Self::new(effect) }
    }
    pub fn material(&self, index: i32) -> Option<&Arc<MaterialFile>> {
        usize::try_from(index).ok().and_then(|i| self.materials.get(i)).and_then(Option::as_ref)
    }
    pub fn model(&self, procedural: bool, index: i32) -> Option<Arc<Model>> {
        let list = if procedural { &self.procedural_models } else { &self.models };
        usize::try_from(index).ok().and_then(|i| list.get(i)).cloned().flatten()
    }
}
impl Curves for LoadedEffect {
    fn curve(&self, index: i32) -> Option<&Curve> {
        usize::try_from(index).ok().and_then(|i| self.curves.get(i)).and_then(Option::as_ref)
    }
    fn left_handed(&self) -> bool {
        self.coordinate_system == CoordinateSystem::Lh
    }
}

/// Dynamic equations seen from one instance (`ApplyEq`).
pub(crate) struct EqCtx<'a> {
    pub scripts: &'a [Script],
    pub results: &'a [[f32; 4]],
    pub inputs: [f32; 4],
    pub time: f32,
    pub parent_living: f32,
}
impl Equations for EqCtx<'_> {
    fn eval(&self, index: i32, original: [f32; 4], count: usize, rand: &mut Rand) -> Option<[f32; 4]> {
        let i = usize::try_from(index).ok()?;
        let script = self.scripts.get(i)?;
        if script.phase == Phase::Local {
            let mut locals = [0.; 5];
            locals[..count].copy_from_slice(&original[..count]);
            locals[4] = self.parent_living;
            Some(script.execute(self.inputs, [self.time], locals, rand))
        } else {
            self.results.get(i).copied()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum State {
    Active,
    Removing,
    Removed,
    Disposing,
}

/// `TimeSeriesMatrix`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TimeSeries {
    pub previous: Mat43,
    pub current: Mat43,
    previous_time: f32,
    current_time: f32,
    specified: bool,
}
impl TimeSeries {
    fn reset(&mut self, m: Mat43) {
        *self = TimeSeries { previous: m, current: m, previous_time: 0., current_time: 0., specified: true };
    }
    fn step(&mut self, m: Mat43, time: f32) {
        self.previous = if self.specified { self.current } else { m };
        self.current = m;
        self.previous_time = self.current_time;
        self.current_time = time;
        self.specified = true;
    }
    fn get(&self, time: f32) -> Mat43 {
        if time >= self.current_time {
            return self.current;
        }
        if time <= self.previous_time {
            return self.previous;
        }
        let (sp, rp, tp) = self.previous.srt();
        let (sc, rc, tc) = self.current.srt();
        let alpha = (time - self.previous_time) / (self.current_time - self.previous_time);
        let t = tc * alpha + tp * (1. - alpha);
        let s = sc * alpha + sp * (1. - alpha);
        let q = Mat43::slerp(rp.quaternion(), rc.quaternion(), alpha);
        Mat43::from_srt(s, &Mat43::from_quaternion(q), t)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RingSingle {
    pub current: f32,
    pub easing: InstanceEasing<f32>,
}
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RingLoc {
    pub current: Vec2,
    pub start: Vec2,
    pub velocity: Vec2,
    pub acceleration: Vec2,
    pub end: Vec2,
}
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RingValues {
    pub start_angle: RingSingle,
    pub end_angle: RingSingle,
    pub outer: RingLoc,
    pub inner: RingLoc,
    pub center_ratio: RingSingle,
}

#[derive(Clone, Debug)]
pub(crate) struct Instance {
    pub state: State,
    pub node: usize,
    pub container: usize,
    pub group: usize,
    pub global: usize,
    pub parent: Option<usize>,
    pub children_groups: Vec<usize>,
    pub living: f32,
    pub lived: f32,
    pub removing_time: f32,
    spawn_delta: f32,
    number: i32,
    pub first: bool,
    pub rand: Rand,
    parent_matrix: Mat43,
    generation_location: Mat43,
    pub global_matrix: TimeSeries,
    pub rendered: Mat43,
    global_calculated: bool,
    parent_calculated: bool,
    pub(crate) sequence: u32,
    prev_position: Vec3,
    prev_global_position: Vec3,
    parent_position: Vec3,
    steering: Vec3,
    follow: (f32, f32),
    pub translation: TranslationState,
    rotation: RotationState,
    scaling: ScalingState,
    force: ForceFieldState,
    pub uv: [UvState; 6],
    cutoff: CutoffState,
    pub alpha_threshold: f32,
    pub custom: [CustomState; 2],
    sound_delay: i32,
    pub color_parent: Color,
    pub color_inheritance: Color,
    /// Colour states: sprite/ribbon/model use 0; ring outer, centre, inner.
    pub colors: [ColorState; 3],
    pub original: [Color; 3],
    pub ring: RingValues,
    time_step_allowed: bool,
    v152: V152State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GenerationState {
    BeforeStart,
    Generating,
    Ended,
}
#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub node: usize,
    pub container: usize,
    pub global: usize,
    pub instances: Vec<usize>,
    parent_matrix: Mat43,
    parent_translation: Vec3,
    parent_rotation: Mat43,
    parent_scale: Vec3,
    generated: i32,
    max_generation: i32,
    offset_time: f32,
    next_time: f32,
    generation: GenerationState,
    pub referenced: bool,
    pub time: f32,
    /// Track colours (left, centre, right, then the middle ones) and the
    /// fixed sizes (front, middle, back).
    pub track_colors: [ColorState; 6],
    pub track_sizes: [f32; 3],
}
#[derive(Clone, Debug)]
pub(crate) struct Container {
    pub node: usize,
    pub global: usize,
    pub children: Vec<usize>,
    pub groups: Vec<usize>,
}
#[derive(Clone, Debug)]
pub(crate) struct Global {
    pub rand: Rand,
    pub updated_frame: f32,
    next_delta: f32,
    instance_count: i32,
    pub inputs: [f32; 4],
    pub eq_results: Vec<[f32; 4]>,
    triggers: [u8; 4],
    pub target: Vec3,
    pub root_container: Option<usize>,
    pub global_color: Option<Color>,
    pub spawn_disabled: bool,
    pub lod: i32,
    effect_matrix: Mat43,
    inverted: Mat4,
    pub rendered_containers: Vec<Option<usize>>,
}

#[derive(Clone, Debug)]
pub(crate) struct DrawSet {
    pub effect: Arc<LoadedEffect>,
    pub container: Option<usize>,
    pub global: usize,
    seed: i32,
    pub paused: bool,
    pub shown: bool,
    pub removing: bool,
    parameter_changed: bool,
    pub base: Option<Mat43>,
    going_to_stop: bool,
    going_to_stop_root: bool,
    children_generated: bool,
    rotation: Mat43,
    scaling: Vec3,
    pub speed: f32,
    preupdated: bool,
    start_frame: i32,
    next_update_frame: f32,
    pub time_scale: f32,
    update_count_after_removing: i32,
    pub matrix: Mat43,
}

#[derive(Clone, Copy, Debug, Default)]
struct Chunk {
    slots: [Option<usize>; CHUNK],
    alive: usize,
}

/// A sound a node asked to play (`RequestToPlaySound`).
#[derive(Clone, Debug)]
pub struct SoundRequest {
    pub handle: Handle,
    /// Index into the effect's sound paths.
    pub wave: i32,
    pub volume: f32,
    pub pitch: f32,
    pub pan: f32,
    pub mode_3d: bool,
    pub position: Vec3,
    pub distance: f32,
}

pub(crate) struct Slab<T> {
    items: Vec<Option<T>>,
    free: Vec<usize>,
}
impl<T> Default for Slab<T> {
    fn default() -> Self {
        Self { items: Vec::new(), free: Vec::new() }
    }
}
impl<T> Slab<T> {
    fn insert(&mut self, v: T) -> usize {
        if let Some(i) = self.free.pop() {
            self.items[i] = Some(v);
            i
        } else {
            self.items.push(Some(v));
            self.items.len() - 1
        }
    }
    fn remove(&mut self, i: usize) -> Option<T> {
        let v = self.items.get_mut(i)?.take();
        if v.is_some() {
            self.free.push(i);
        }
        v
    }
    pub(crate) fn get(&self, i: usize) -> &T {
        self.items[i].as_ref().expect("live arena entry")
    }
    pub(crate) fn get_mut(&mut self, i: usize) -> &mut T {
        self.items[i].as_mut().expect("live arena entry")
    }
    fn live(&self) -> usize {
        self.items.len() - self.free.len()
    }
}

/// Camera-side state the original keeps in the renderer and layer
/// parameters.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Row-vector view matrix (`SetCameraMatrix`).
    pub view: Mat4,
    /// Row-vector projection matrix (`SetProjectionMatrix`).
    pub projection: Mat4,
}
impl Default for Camera {
    fn default() -> Self {
        Self { view: Mat4::IDENTITY, projection: Mat4::IDENTITY }
    }
}

/// The Effekseer core generation whose runtime semantics the manager follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Runtime {
    /// 1.52 (the 15x branch without the 1.6 build option, as in RPG Maker
    /// MZ's effekseer.wasm): instances draw from their effect's random
    /// object instead of a per-instance one seeded from it.
    V152,
    /// 1.70e, the ported release.
    V170,
}

/// The C library `rand()` behind `GetRandFunc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedSource {
    /// A fixed 15-bit LCG (`seed·1103515245 + 12345`, bits 16..31).
    Lcg,
    /// musl's `rand()` (Emscripten builds such as effekseer.wasm): a 64-bit
    /// LCG returning the top 31 bits; state 0 at start.
    Musl,
}

pub struct Manager {
    instance_max: usize,
    next_handle: Handle,
    pub(crate) draw_sets: BTreeMap<Handle, DrawSet>,
    removing: [BTreeMap<Handle, DrawSet>; 2],
    pub(crate) rendering: BTreeMap<Handle, bool>,
    pub(crate) instances: Slab<Instance>,
    pub(crate) groups: Slab<Group>,
    pub(crate) containers: Slab<Container>,
    pub(crate) globals: Slab<Global>,
    /// Effect of each global (to find nodes from an instance).
    pub(crate) global_effects: Vec<Option<Arc<LoadedEffect>>>,
    global_handles: Vec<Handle>,
    chunks: [Vec<Chunk>; GENERATIONS_MAX],
    creatable: [usize; GENERATIONS_MAX],
    pub(crate) sequence: u32,
    /// Viewer position for LODs and rotate-to-viewpoint.
    pub viewer_position: Vec3,
    pub camera: Camera,
    seed: u64,
    seed_source: SeedSource,
    seed_override: Option<i32>,
    sounds: Vec<SoundRequest>,
    /// Handles whose sounds the host stops (`SoundPlayer::StopTag`).
    sound_stops: Vec<Handle>,
    /// Handles with a sound still playing (`SoundPlayer::CheckPlayingTag`),
    /// reported by the host; they are not stopped for lack of instances.
    sound_playing: std::collections::HashSet<Handle>,
    pub(crate) runtime: Runtime,
    /// `Setting::SetCoordinateSystem`; effects are loaded for it
    /// (`LoadedEffect::with_coordinate_system`).
    pub(crate) coordinate_system: crate::coordinate::CoordinateSystem,
    /// 1.52 tracks: the colour state of the group each track node drew last
    /// (`EffectNodeTrack::m_currentGroupValues`, zero before the first
    /// draw), by effect and node; instances read it when initialised.
    pub(crate) track_current: std::collections::HashMap<(usize, usize), ColorState>,
}

impl Manager {
    /// `Manager::Create(instance_max)`.
    pub fn new(instance_max: usize) -> Self {
        Self {
            instance_max,
            next_handle: 0,
            draw_sets: BTreeMap::new(),
            removing: [BTreeMap::new(), BTreeMap::new()],
            rendering: BTreeMap::new(),
            instances: Slab::default(),
            groups: Slab::default(),
            containers: Slab::default(),
            globals: Slab::default(),
            global_effects: Vec::new(),
            global_handles: Vec::new(),
            chunks: Default::default(),
            creatable: [0; GENERATIONS_MAX],
            sequence: 0,
            viewer_position: Vec3::ZERO,
            camera: Camera::default(),
            seed: 1,
            seed_source: SeedSource::Lcg,
            seed_override: None,
            sounds: Vec::new(),
            sound_stops: Vec::new(),
            sound_playing: std::collections::HashSet::new(),
            runtime: Runtime::V170,
            coordinate_system: crate::coordinate::CoordinateSystem::Rh,
            track_current: std::collections::HashMap::new(),
        }
    }
    pub(crate) fn node<'a>(&'a self, global: usize) -> &'a LoadedEffect {
        self.global_effects[global].as_deref().expect("global effect")
    }
    fn chunk_count(&self) -> usize {
        self.chunks.iter().map(Vec::len).sum()
    }
    fn chunk_max(&self) -> usize {
        self.instance_max.div_ceil(CHUNK)
    }
    /// The manager's random function for effects without a default seed
    /// (`GetRandFunc`, the C library's `rand()` by default).
    fn rand_func(&mut self) -> i32 {
        match self.seed_source {
            SeedSource::Lcg => {
                self.seed = (self.seed as u32).wrapping_mul(1_103_515_245).wrapping_add(12345) as u64;
                ((self.seed >> 16) & 0x7fff) as i32
            }
            SeedSource::Musl => {
                self.seed = 6_364_136_223_846_793_005u64.wrapping_mul(self.seed).wrapping_add(1);
                (self.seed >> 33) as i32
            }
        }
    }
    /// Diagnostics: the seed of every following play.
    pub fn set_seed_override(&mut self, seed: Option<i32>) {
        self.seed_override = seed;
    }
    /// Selects the core generation to follow; set before playing.
    pub fn set_runtime(&mut self, runtime: Runtime) {
        self.runtime = runtime;
    }
    pub fn set_coordinate_system(&mut self, system: crate::coordinate::CoordinateSystem) {
        self.coordinate_system = system;
    }
    /// The random object an instance draws from.
    fn load_rand(&self, id: usize) -> Rand {
        let i = self.instances.get(id);
        if self.runtime == Runtime::V152 { self.globals.get(i.global).rand } else { i.rand }
    }
    fn store_rand(&mut self, id: usize, rand: Rand) {
        if self.runtime == Runtime::V152 {
            let g = self.instances.get(id).global;
            self.globals.get_mut(g).rand = rand;
        } else {
            self.instances.get_mut(id).rand = rand;
        }
    }
    /// Selects the seed function and restarts it (`srand`).
    pub fn set_seed_source(&mut self, source: SeedSource, seed: u64) {
        self.seed_source = source;
        self.seed = seed;
    }

    // ---- draw sets -------------------------------------------------------

    pub fn play(&mut self, effect: Arc<LoadedEffect>, position: Vec3, start_frame: i32) -> Handle {
        let e = &effect.effect;
        let seed = if e.default_random_seed >= 0 { e.default_random_seed } else if let Some(s) = self.seed_override { s } else { self.rand_func() };
        let global = Global {
            rand: Rand::new(seed),
            updated_frame: 0.,
            next_delta: 0.,
            instance_count: 0,
            inputs: e.default_dynamic_inputs,
            eq_results: vec![[0.; 4]; e.equations.len()],
            triggers: [0; 4],
            target: Vec3::ZERO,
            root_container: None,
            global_color: None,
            spawn_disabled: false,
            lod: 0,
            effect_matrix: Mat43::IDENTITY,
            inverted: Mat4::IDENTITY,
            rendered_containers: vec![None; e.rendering_nodes_count.max(0) as usize],
        };
        let g = self.globals.insert(global);
        if self.global_effects.len() <= g {
            self.global_effects.resize(g + 1, None);
            self.global_handles.resize(g + 1, -1);
        }
        self.global_effects[g] = Some(effect.clone());
        let handle = self.next_handle;
        if self.next_handle > i32::MAX - 1 {
            self.next_handle = 0;
        }
        self.next_handle += 1;
        self.global_handles[g] = handle;
        let ds = DrawSet {
            effect,
            container: None,
            global: g,
            seed,
            paused: false,
            shown: true,
            removing: false,
            parameter_changed: false,
            base: None,
            going_to_stop: false,
            going_to_stop_root: false,
            children_generated: false,
            rotation: Mat43::IDENTITY,
            scaling: Vec3::ONE,
            speed: 1.,
            preupdated: false,
            start_frame,
            next_update_frame: 0.,
            time_scale: 1.,
            update_count_after_removing: 0,
            matrix: Mat43::IDENTITY,
        };
        self.draw_sets.insert(handle, ds);
        self.set_global_matrix(handle, Mat43::translation(position));
        handle
    }
    fn set_global_matrix(&mut self, handle: Handle, m: Mat43) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        ds.matrix = m;
        ds.parameter_changed = true;
        if !ds.preupdated {
            return;
        }
        let Some(c) = ds.container else { return };
        let Some(&g) = self.containers.get(c).groups.first() else { return };
        let Some(&i) = self.groups.get(g).instances.first() else { return };
        self.update_instance_global_matrix(i, m);
    }
    pub fn exists(&self, handle: Handle) -> bool {
        match self.draw_sets.get(&handle) {
            Some(ds) => !ds.preupdated || !ds.removing,
            None => false,
        }
    }
    pub fn stop(&mut self, handle: Handle) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.going_to_stop = true;
            ds.removing = true;
        }
    }
    pub fn stop_all(&mut self) {
        for ds in self.draw_sets.values_mut() {
            ds.going_to_stop = true;
            ds.removing = true;
        }
    }
    pub fn stop_root(&mut self, handle: Handle) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.going_to_stop_root = true;
        }
    }
    pub fn matrix(&self, handle: Handle) -> Option<Mat43> {
        self.draw_sets.get(&handle).map(|d| d.matrix)
    }
    pub fn set_matrix(&mut self, handle: Handle, m: Mat43) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        let (s, r, _) = m.srt();
        ds.scaling = s;
        ds.rotation = r;
        self.set_global_matrix(handle, m);
    }
    pub fn set_location(&mut self, handle: Handle, p: Vec3) {
        let Some(ds) = self.draw_sets.get(&handle) else { return };
        let mut m = ds.matrix;
        m.m[3] = p.to_array();
        self.set_global_matrix(handle, m);
    }
    pub fn add_location(&mut self, handle: Handle, p: Vec3) {
        let Some(ds) = self.draw_sets.get(&handle) else { return };
        let mut m = ds.matrix;
        m.m[3] = (m.row(3) + p).to_array();
        self.set_global_matrix(handle, m);
    }
    pub fn set_rotation(&mut self, handle: Handle, x: f32, y: f32, z: f32) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        let t = ds.matrix.row(3);
        ds.rotation = Mat43::rotation_zxy(z, x, y);
        let m = Mat43::from_srt(ds.scaling, &ds.rotation, t);
        self.set_global_matrix(handle, m);
    }
    pub fn set_rotation_axis(&mut self, handle: Handle, axis: Vec3, angle: f32) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        let t = ds.matrix.row(3);
        ds.rotation = Mat43::rotation_axis(axis, angle);
        let m = Mat43::from_srt(ds.scaling, &ds.rotation, t);
        self.set_global_matrix(handle, m);
    }
    pub fn set_scale(&mut self, handle: Handle, s: Vec3) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        let t = ds.matrix.row(3);
        ds.scaling = s;
        let m = Mat43::from_srt(ds.scaling, &ds.rotation, t);
        self.set_global_matrix(handle, m);
    }
    pub fn set_all_color(&mut self, handle: Handle, c: [u8; 4]) {
        if let Some(ds) = self.draw_sets.get(&handle) {
            self.globals.get_mut(ds.global).global_color = Some(Color(c));
        }
    }
    pub fn set_target_location(&mut self, handle: Handle, p: Vec3) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.parameter_changed = true;
            self.globals.get_mut(ds.global).target = p;
        }
    }
    pub fn dynamic_input(&self, handle: Handle, index: i32) -> f32 {
        let Some(ds) = self.draw_sets.get(&handle) else { return 0. };
        usize::try_from(index).ok().and_then(|i| self.globals.get(ds.global).inputs.get(i).copied()).unwrap_or(0.)
    }
    pub fn set_dynamic_input(&mut self, handle: Handle, index: i32, value: f32) {
        let Some(ds) = self.draw_sets.get_mut(&handle) else { return };
        let Ok(i) = usize::try_from(index) else { return };
        if i < 4 {
            self.globals.get_mut(ds.global).inputs[i] = value;
            ds.parameter_changed = true;
        }
    }
    pub fn send_trigger(&mut self, handle: Handle, index: i32) {
        let Some(ds) = self.draw_sets.get(&handle) else { return };
        if let Ok(i) = usize::try_from(index)
            && i < 4
        {
            let t = &mut self.globals.get_mut(ds.global).triggers[i];
            *t = t.saturating_add(1);
        }
    }
    pub fn set_base_matrix(&mut self, handle: Handle, m: Mat43) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.base = Some(m);
            ds.parameter_changed = true;
        }
    }
    pub fn set_shown(&mut self, handle: Handle, shown: bool) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.shown = shown;
        }
    }
    pub fn set_paused(&mut self, handle: Handle, paused: bool) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.paused = paused;
        }
    }
    pub fn set_paused_all(&mut self, paused: bool) {
        for ds in self.draw_sets.values_mut() {
            ds.paused = paused;
        }
    }
    pub fn set_speed(&mut self, handle: Handle, speed: f32) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.speed = speed;
            ds.parameter_changed = true;
        }
    }
    pub fn set_spawn_disabled(&mut self, handle: Handle, disabled: bool) {
        if let Some(ds) = self.draw_sets.get(&handle) {
            self.globals.get_mut(ds.global).spawn_disabled = disabled;
        }
    }
    pub fn set_random_seed(&mut self, handle: Handle, seed: i32) {
        if let Some(ds) = self.draw_sets.get_mut(&handle) {
            ds.seed = seed;
            self.globals.get_mut(ds.global).rand = Rand::new(seed);
        }
    }
    pub fn instance_count(&self, handle: Handle) -> i32 {
        self.draw_sets.get(&handle).map_or(0, |d| self.globals.get(d.global).instance_count)
    }
    pub fn total_instance_count(&self) -> usize {
        self.instances.live()
    }
    /// Sounds requested since the last call.
    pub fn take_sounds(&mut self) -> Vec<SoundRequest> {
        std::mem::take(&mut self.sounds)
    }
    /// Handles whose sounds are to stop, since the last call.
    pub fn take_sound_stops(&mut self) -> Vec<Handle> {
        std::mem::take(&mut self.sound_stops)
    }
    /// Whether a sound of `handle` is still playing on the host.
    pub fn set_sound_playing(&mut self, handle: Handle, playing: bool) {
        if playing {
            self.sound_playing.insert(handle);
        } else {
            self.sound_playing.remove(&handle);
        }
    }
    /// Handles `Draw` renders this frame, in drawing order.
    pub fn handles(&self) -> Vec<Handle> {
        self.rendering.keys().copied().collect()
    }
    /// `GetRestInstancesCount`.
    pub fn rest_instance_count(&self) -> i32 {
        self.instance_max as i32 - self.instances.live() as i32
    }
    /// `BeginUpdate`: flips the draw sets and advances the sequence, for
    /// updates made of [`Manager::update_handle`] calls.
    pub fn begin_update(&mut self) {
        self.flip();
        self.sequence = self.sequence.wrapping_add(1);
    }
    /// `EndUpdate`.
    pub fn finish_update(&mut self) {
        self.end_update();
    }
    /// `UpdateHandle(handle, deltaFrame)`: one handle, between
    /// [`Manager::begin_update`] and [`Manager::finish_update`].
    pub fn update_handle(&mut self, handle: Handle, delta: f32) {
        let Some(ds) = self.draw_sets.get(&handle) else { return };
        let df = if ds.paused { 0. } else { delta * ds.speed };
        let g = ds.global;
        self.globals.get_mut(g).next_delta = df;
        self.update_by_global(g);
        self.update_handle_internal(handle, false);
    }

    // ---- update ----------------------------------------------------------

    /// `Update(deltaFrame)` with an update interval of 0.
    pub fn update(&mut self, delta: f32) {
        for map in &mut self.removing {
            for ds in map.values_mut() {
                ds.update_count_after_removing += 1;
            }
        }
        for ds in self.draw_sets.values_mut() {
            let df = if ds.paused { 0. } else { delta * ds.speed * ds.time_scale };
            ds.next_update_frame += df;
        }
        self.flip();
        self.sequence = self.sequence.wrapping_add(1);
        let handles: Vec<Handle> = self.draw_sets.keys().copied().collect();
        for h in &handles {
            let ds = self.draw_sets.get_mut(h).unwrap();
            let idf = ds.next_update_frame;
            ds.next_update_frame -= idf;
            let g = ds.global;
            self.globals.get_mut(g).next_delta = idf;
        }
        for generation in 0..GENERATIONS_MAX {
            self.update_chunks(generation, None);
            // 1.52 generates children inside their parent's update.
            if self.runtime != Runtime::V152 {
                self.generate_children_chunks(generation, None);
            }
        }
        for h in &handles {
            self.update_handle_internal(*h, false);
        }
        for ds in self.draw_sets.values_mut() {
            ds.children_generated = true;
        }
        self.end_update();
    }
    fn end_update(&mut self) {
        for chunks in &mut self.chunks {
            let mut first = 0;
            let mut last = chunks.len();
            while first != last {
                match chunks[first..last].iter().position(|c| c.alive == 0) {
                    Some(p) => {
                        let it = first + p;
                        if it != last - 1 {
                            chunks[it] = chunks[last - 1];
                        }
                        last -= 1;
                        first = it;
                    }
                    None => first = last,
                }
            }
            chunks.truncate(last);
        }
        self.creatable = [0; GENERATIONS_MAX];
    }
    fn flip(&mut self) {
        let handles: Vec<Handle> = self.draw_sets.keys().copied().collect();
        for h in &handles {
            self.preupdate(*h, true);
        }
        self.stop_stopping_effects();
        self.execute_events();
        self.gc_draw_sets();
        self.rendering.clear();
        let handles: Vec<Handle> = self.draw_sets.keys().copied().collect();
        for h in handles {
            let ds = self.draw_sets.get_mut(&h).unwrap();
            if ds.container.is_none() {
                continue;
            }
            if ds.parameter_changed {
                let mut m = ds.matrix;
                if let Some(b) = ds.base {
                    m = m.mul(&b);
                }
                let inv = ds.matrix.to_mat4().inverse();
                let g = self.globals.get_mut(ds.global);
                g.effect_matrix = m;
                g.inverted = inv;
                ds.parameter_changed = false;
            }
            self.rendering.insert(h, ds.shown);
        }
    }
    fn stop_stopping_effects(&mut self) {
        let handles: Vec<Handle> = self.draw_sets.keys().copied().collect();
        for h in handles {
            let ds = &self.draw_sets[&h];
            if ds.removing || ds.going_to_stop {
                continue;
            }
            let count = self.globals.get(ds.global).instance_count;
            let mut removing = count == 0;
            if self.runtime == Runtime::V152 {
                if self.finished_v152(ds) && (count == 0 || !self.sound_playing.contains(&h)) {
                    self.stop(h);
                }
                continue;
            }
            if !removing && count == 1 {
                let root = ds.container.and_then(|c| self.containers.get(c).groups.first().copied()).and_then(|g| self.groups.get(g).instances.first().copied());
                if let Some(r) = root {
                    let i = self.instances.get(r);
                    if i.state <= State::Removing && !i.first && !self.children_active(r) && !self.sound_playing.contains(&h) {
                        removing = true;
                    }
                }
            }
            if removing {
                self.stop(h);
            }
        }
    }
    fn execute_events(&mut self) {
        let handles: Vec<Handle> = self.draw_sets.keys().copied().collect();
        for h in handles {
            let ds = &self.draw_sets[&h];
            let container = ds.container;
            if ds.going_to_stop {
                if let Some(c) = container {
                    self.kill_all_container(c, true);
                }
                self.draw_sets.get_mut(&h).unwrap().removing = true;
                self.sound_stops.push(h);
            }
            let ds = &self.draw_sets[&h];
            // 1.52 stops the root without waiting for the first generation.
            if ds.going_to_stop_root
                && (ds.children_generated || self.runtime == Runtime::V152)
                && let Some(c) = container
            {
                self.kill_all_container(c, false);
            }
        }
    }
    fn gc_draw_sets(&mut self) {
        let old: Vec<(Handle, DrawSet)> = std::mem::take(&mut self.removing[1]).into_iter().collect();
        for (h, mut ds) in old {
            if ds.update_count_after_removing < 2 {
                self.draw_sets.insert(h, ds.clone());
                self.update_by_global(ds.global);
                self.update_handle_internal(h, true);
                ds = self.draw_sets.remove(&h).unwrap();
                ds.update_count_after_removing += 1;
            }
            if let Some(c) = ds.container {
                self.remove_container_forcibly(c, true);
                self.release_container(c);
            }
            self.globals.remove(ds.global);
            self.global_effects[ds.global] = None;
        }
        let pending: Vec<(Handle, DrawSet)> = std::mem::take(&mut self.removing[0]).into_iter().collect();
        for (h, mut ds) in pending {
            if ds.update_count_after_removing < 1 {
                self.draw_sets.insert(h, ds.clone());
                self.update_by_global(ds.global);
                self.update_handle_internal(h, true);
                ds = self.draw_sets.remove(&h).unwrap();
                ds.update_count_after_removing += 1;
            }
            self.removing[1].insert(h, ds);
        }
        let removing: Vec<Handle> = self.draw_sets.iter().filter(|(_, d)| d.removing).map(|(h, _)| *h).collect();
        for h in removing {
            let ds = self.draw_sets.remove(&h).unwrap();
            self.removing[0].insert(h, ds);
        }
    }
    /// `UpdateInstancesByInstanceGlobal`.
    fn update_by_global(&mut self, global: usize) {
        for generation in 0..GENERATIONS_MAX {
            self.update_chunks(generation, Some(global));
        }
        for generation in 0..GENERATIONS_MAX {
            if self.runtime != Runtime::V152 {
                self.generate_children_chunks(generation, Some(global));
            }
        }
    }
    fn update_chunks(&mut self, generation: usize, only: Option<usize>) {
        let mut ci = 0;
        while ci < self.chunks[generation].len() {
            for slot in 0..CHUNK {
                let Some(id) = self.chunks[generation][ci].slots[slot] else { continue };
                let (state, global) = {
                    let i = self.instances.get(id);
                    (i.state, i.global)
                };
                if only.is_some_and(|g| g != global) {
                    continue;
                }
                match state {
                    State::Active | State::Removing => {
                        let delta = self.globals.get(global).next_delta;
                        if self.runtime == Runtime::V152 {
                            self.update_instance_v152(id, delta);
                        } else {
                            self.update_instance(id, delta);
                        }
                    }
                    State::Removed => self.instances.get_mut(id).state = State::Disposing,
                    State::Disposing => {
                        self.instances.remove(id);
                        let c = &mut self.chunks[generation][ci];
                        c.slots[slot] = None;
                        c.alive -= 1;
                    }
                }
            }
            ci += 1;
        }
    }
    fn generate_children_chunks(&mut self, generation: usize, only: Option<usize>) {
        let mut ci = 0;
        while ci < self.chunks[generation].len() {
            for slot in 0..CHUNK {
                let Some(id) = self.chunks[generation][ci].slots[slot] else { continue };
                if only.is_some_and(|g| g != self.instances.get(id).global) {
                    continue;
                }
                self.generate_children(id);
            }
            ci += 1;
        }
    }
    fn update_handle_internal(&mut self, h: Handle, removing_hack: bool) {
        let _ = removing_hack;
        let Some(ds) = self.draw_sets.get(&h) else { return };
        let (g, effect, matrix, base) = (ds.global, ds.effect.clone(), ds.matrix, ds.base);
        // Level of details.
        let e = &effect.effect;
        let distance = (self.viewer_position - matrix.row(3)).length();
        let [d1, d2, d3] = e.lod_distances;
        let lod = if d3 > 0. && distance > d3 {
            1 << 3
        } else if d2 > 0. && distance > d2 {
            1 << 2
        } else if d1 > 0. && distance > d1 {
            1 << 1
        } else {
            1
        };
        {
            let gl = self.globals.get_mut(g);
            gl.lod = lod;
            let time = gl.updated_frame / 60.;
            let inputs = gl.inputs;
            let mut rand = gl.rand;
            for (i, s) in e.equations.iter().enumerate() {
                if s.phase == Phase::Global {
                    gl.eq_results[i] = s.execute(inputs, [time], [0.; 5], &mut rand);
                }
            }
            gl.rand = rand;
        }
        self.preupdate(h, false);
        if let Some(c) = self.draw_sets.get(&h).and_then(|d| d.container) {
            self.update_container(c, true);
            if let Some(b) = base {
                self.apply_base_matrix(c, &b);
            }
        }
        let gl = self.globals.get_mut(g);
        gl.updated_frame += gl.next_delta;
        gl.next_delta = 0.;
        gl.triggers = [0; 4];
    }
    fn preupdate(&mut self, h: Handle, _from_flip: bool) {
        let Some(ds) = self.draw_sets.get(&h) else { return };
        if ds.preupdated {
            return;
        }
        let (g, matrix, start) = (ds.global, ds.matrix, ds.start_frame);
        let c = self.create_container(0, g, true, matrix);
        let ds = self.draw_sets.get_mut(&h).unwrap();
        ds.container = c;
        ds.preupdated = true;
        let Some(c) = c else {
            ds.removing = true;
            return;
        };
        let root = self.groups.get(self.containers.get(c).groups[0]).instances[0];
        if self.runtime != Runtime::V152 {
            self.first_update(root);
        }
        for _ in 0..start {
            self.globals.get_mut(g).next_delta = 1.;
            self.update_by_global(g);
            self.update_handle_internal(h, false);
        }
    }

    // ---- containers and groups ---------------------------------------------

    fn create_container(&mut self, node: usize, global: usize, root: bool, matrix: Mat43) -> Option<usize> {
        if self.containers.live() >= self.instance_max {
            return None;
        }
        let c = self.containers.insert(Container { node, global, children: Vec::new(), groups: Vec::new() });
        let effect = self.global_effects[global].clone().unwrap();
        let priority = effect.effect.nodes[node].rendering_priority;
        if priority >= 0
            && let Some(slot) = self.globals.get_mut(global).rendered_containers.get_mut(priority as usize)
        {
            *slot = Some(c);
        }
        for &child in &effect.effect.children[node] {
            match self.create_container(child, global, false, Mat43::IDENTITY) {
                Some(cc) => self.containers.get_mut(c).children.push(cc),
                None => {
                    self.release_container(c);
                    return None;
                }
            }
        }
        if root {
            let Some(group) = self.create_group(c) else {
                self.release_container(c);
                return None;
            };
            let Some(inst) = self.create_instance(node, c, group) else {
                self.groups.get_mut(group).referenced = false;
                self.remove_invalid_groups(c);
                self.release_container(c);
                return None;
            };
            self.groups.get_mut(group).instances.push(inst);
            self.globals.get_mut(global).instance_count += 1;
            self.globals.get_mut(global).root_container = Some(c);
            if self.runtime == Runtime::V152 {
                self.initialize_v152(inst, None, 0, 0, matrix);
            } else {
                self.initialize_instance(inst, None, 1., 0);
                self.reset_instance_global_matrix(inst, matrix);
            }
            self.groups.get_mut(group).referenced = false;
        }
        Some(c)
    }
    fn release_container(&mut self, c: usize) {
        self.remove_container_forcibly(c, false);
        let children = std::mem::take(&mut self.containers.get_mut(c).children);
        for child in children {
            self.release_container(child);
        }
        self.containers.remove(c);
    }
    fn create_group(&mut self, c: usize) -> Option<usize> {
        if self.groups.live() >= self.instance_max {
            return None;
        }
        let (node, global) = {
            let ct = self.containers.get(c);
            (ct.node, ct.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let mut group = Group {
            node,
            container: c,
            global,
            instances: Vec::new(),
            parent_matrix: Mat43::IDENTITY,
            parent_translation: Vec3::ZERO,
            parent_rotation: Mat43::IDENTITY,
            parent_scale: Vec3::ONE,
            generated: 0,
            max_generation: 0,
            offset_time: 0.,
            next_time: 0.,
            generation: GenerationState::BeforeStart,
            referenced: true,
            time: 0.,
            track_colors: [ColorState::default(); 6],
            track_sizes: [0.; 3],
        };
        // InitializeRenderedInstanceGroup.
        if let Kind::Track { sizes, colors, .. } = &n.kind {
            let gl = self.globals.get_mut(global);
            for (state, color) in group.track_colors.iter_mut().zip(colors.iter()) {
                color.init(state, &mut gl.rand);
            }
            group.track_sizes = *sizes;
        }
        let id = self.groups.insert(group);
        self.containers.get_mut(c).groups.push(id);
        Some(id)
    }
    fn remove_invalid_groups(&mut self, c: usize) {
        let groups = std::mem::take(&mut self.containers.get_mut(c).groups);
        let mut kept = Vec::with_capacity(groups.len());
        for g in groups {
            let gr = self.groups.get(g);
            if !gr.referenced && gr.instances.is_empty() {
                self.kill_group(g);
                self.groups.remove(g);
            } else {
                kept.push(g);
            }
        }
        self.containers.get_mut(c).groups = kept;
    }
    fn kill_group(&mut self, g: usize) {
        let instances = std::mem::take(&mut self.groups.get_mut(g).instances);
        let global = self.groups.get(g).global;
        for i in instances {
            if let Some(gl) = self.globals.items.get_mut(global).and_then(Option::as_mut) {
                gl.instance_count -= 1;
            }
            if self.instances.get(i).state <= State::Removing {
                self.kill_instance(i);
            }
        }
    }
    fn update_group(&mut self, g: usize) {
        let global = self.groups.get(g).global;
        let instances = std::mem::take(&mut self.groups.get_mut(g).instances);
        let mut kept = Vec::with_capacity(instances.len());
        for i in instances {
            if self.instances.get(i).state <= State::Removing {
                kept.push(i);
            } else {
                self.globals.get_mut(global).instance_count -= 1;
            }
        }
        let delta = self.globals.get(global).next_delta;
        let gr = self.groups.get_mut(g);
        gr.instances = kept;
        gr.time += delta;
    }
    fn update_container(&mut self, c: usize, recursive: bool) {
        let groups = self.containers.get(c).groups.clone();
        for g in groups {
            self.update_group(g);
        }
        self.remove_invalid_groups(c);
        if recursive {
            for child in self.containers.get(c).children.clone() {
                self.update_container(child, true);
            }
        }
    }
    fn apply_base_matrix(&mut self, c: usize, base: &Mat43) {
        let (node, global) = {
            let ct = self.containers.get(c);
            (ct.node, ct.global)
        };
        if node != 0 {
            for g in self.containers.get(c).groups.clone() {
                for i in self.groups.get(g).instances.clone() {
                    let inst = self.instances.get_mut(i);
                    if inst.state <= State::Removing {
                        inst.rendered = inst.global_matrix.current.mul(base);
                    }
                }
            }
        }
        let _ = global;
        for child in self.containers.get(c).children.clone() {
            self.apply_base_matrix(child, base);
        }
    }
    fn remove_container_forcibly(&mut self, c: usize, recursive: bool) {
        self.kill_all_container(c, false);
        for g in self.containers.get(c).groups.clone() {
            self.kill_group(g);
        }
        self.remove_invalid_groups(c);
        if recursive {
            for child in self.containers.get(c).children.clone() {
                self.remove_container_forcibly(child, true);
            }
        }
    }
    fn kill_all_container(&mut self, c: usize, recursive: bool) {
        for g in self.containers.get(c).groups.clone() {
            self.kill_group(g);
        }
        if recursive {
            for child in self.containers.get(c).children.clone() {
                self.kill_all_container(child, true);
            }
        }
    }
    fn set_group_parent_matrix(&mut self, g: usize, m: &Mat43) {
        let (node, global) = {
            let gr = self.groups.get(g);
            (gr.node, gr.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let cv = &effect.effect.nodes[node].common;
        let (t, r, s) = (cv.translation_bind, cv.rotation_bind, cv.scaling_bind);
        let root_group = self.globals.get(global).root_container.and_then(|c| self.containers.get(c).groups.first().copied());
        let root = root_group.map(|rg| {
            let r = self.groups.get(rg);
            (r.parent_matrix, r.parent_translation, r.parent_rotation, r.parent_scale)
        });
        let gr = self.groups.get_mut(g);
        if t == 2 && r == 2 && s == 2 {
            gr.parent_matrix = *m;
        } else if t == 3 && r == 3 && s == 3 {
            if let Some(root) = root {
                gr.parent_matrix = root.0;
            }
        } else if (t == 1 || t == 5) && r == 1 && s == 1 {
        } else {
            let (ms, mr, mt) = m.srt();
            match t {
                2 => gr.parent_translation = mt,
                3 => gr.parent_translation = root.map_or(Vec3::ZERO, |r| r.1),
                0 | 4 => gr.parent_translation = Vec3::ZERO,
                _ => {}
            }
            match r {
                2 => gr.parent_rotation = mr,
                3 => gr.parent_rotation = root.map_or(Mat43::IDENTITY, |r| r.2),
                0 => gr.parent_rotation = Mat43::IDENTITY,
                _ => {}
            }
            match s {
                2 => gr.parent_scale = ms,
                3 => gr.parent_scale = root.map_or(Vec3::ONE, |r| r.3),
                0 => gr.parent_scale = Vec3::ONE,
                _ => {}
            }
        }
    }
    fn group_is_active(&self, g: usize) -> bool {
        let gr = self.groups.get(g);
        !gr.instances.is_empty() || (gr.generation != GenerationState::Ended && gr.generated < gr.max_generation)
    }
    fn children_active(&self, i: usize) -> bool {
        self.instances.get(i).children_groups.iter().any(|&g| self.group_is_active(g))
    }

    // ---- instances ---------------------------------------------------------

    fn create_instance(&mut self, node: usize, container: usize, group: usize) -> Option<usize> {
        let global = self.containers.get(container).global;
        let effect = self.global_effects[global].clone().unwrap();
        let generation = effect.effect.nodes[node].generation as usize;
        if generation >= GENERATIONS_MAX {
            return None;
        }
        let offset = self.creatable[generation];
        let found = self.chunks[generation][offset..].iter().position(|c| c.alive < CHUNK).map(|p| p + offset);
        self.creatable[generation] = found.unwrap_or(self.chunks[generation].len());
        let ci = match found {
            Some(ci) => ci,
            None => {
                if self.chunk_count() >= self.chunk_max() {
                    return None;
                }
                self.chunks[generation].push(Chunk::default());
                self.chunks[generation].len() - 1
            }
        };
        let id = self.instances.insert(Instance {
            state: State::Active,
            node,
            container,
            group,
            global,
            parent: None,
            children_groups: Vec::new(),
            living: 0.,
            lived: f32::MAX,
            removing_time: 0.,
            spawn_delta: 0.,
            number: 0,
            first: true,
            rand: Rand::new(0),
            parent_matrix: Mat43::IDENTITY,
            generation_location: Mat43::IDENTITY,
            global_matrix: TimeSeries::default(),
            rendered: Mat43::IDENTITY,
            global_calculated: false,
            parent_calculated: false,
            sequence: 0,
            prev_position: Vec3::ZERO,
            prev_global_position: Vec3::ZERO,
            parent_position: Vec3::ZERO,
            steering: Vec3::ZERO,
            follow: (0., 0.),
            translation: TranslationState::default(),
            rotation: RotationState::default(),
            scaling: ScalingState::default(),
            force: ForceFieldState::default(),
            uv: [UvState::default(); 6],
            cutoff: CutoffState::default(),
            alpha_threshold: 0.,
            custom: [CustomState::default(); 2],
            sound_delay: 0,
            color_parent: Color([255; 4]),
            color_inheritance: Color([255; 4]),
            colors: [ColorState::default(); 3],
            original: [Color([255; 4]); 3],
            ring: RingValues::default(),
            time_step_allowed: false,
            v152: V152State::default(),
        });
        let chunk = &mut self.chunks[generation][ci];
        let slot = chunk.slots.iter().position(Option::is_none).expect("chunk has a free slot");
        chunk.slots[slot] = Some(id);
        chunk.alive += 1;
        // Instance constructor: a group in each child container.
        for child in self.containers.get(container).children.clone() {
            match self.create_group(child) {
                Some(g) => self.instances.get_mut(id).children_groups.push(g),
                None => break,
            }
        }
        Some(id)
    }
    fn initialize_instance(&mut self, id: usize, parent: Option<usize>, spawn_delta: f32, number: i32) {
        let global = self.instances.get(id).global;
        let seed = if self.runtime == Runtime::V152 { 0 } else { self.globals.get_mut(global).rand.int() };
        let i = self.instances.get_mut(id);
        i.state = State::Active;
        i.parent = parent;
        i.parent_matrix = Mat43::IDENTITY;
        i.living = 0.;
        i.lived = f32::MAX;
        i.removing_time = 0.;
        i.spawn_delta = spawn_delta;
        i.number = number;
        i.first = true;
        i.rand = Rand::new(seed);
        i.prev_position = Vec3::ZERO;
    }
    fn eq_ctx<'a>(&self, effect: &'a LoadedEffect, global: usize, results: &'a [[f32; 4]], parent: Option<usize>) -> EqCtx<'a> {
        let gl = self.globals.get(global);
        EqCtx {
            scripts: &effect.effect.equations,
            results,
            inputs: gl.inputs,
            time: gl.updated_frame / 60.,
            parent_living: parent.map_or(0., |p| self.instances.get(p).living / 60.),
        }
    }
    fn reset_instance_global_matrix(&mut self, id: usize, m: Mat43) {
        if self.instances.get(id).global_matrix.current == m && self.instances.get(id).global_matrix.specified {
            return;
        }
        let seq = self.sequence;
        let i = self.instances.get_mut(id);
        i.sequence = seq;
        i.global_matrix.reset(m);
        i.global_calculated = true;
        self.update_children_group_matrix(id);
    }
    fn update_instance_global_matrix(&mut self, id: usize, m: Mat43) {
        if self.instances.get(id).global_matrix.current == m {
            return;
        }
        let seq = self.sequence;
        let i = self.instances.get_mut(id);
        i.sequence = seq;
        let living = i.living;
        i.global_matrix.step(m, living);
        i.global_calculated = true;
        self.update_children_group_matrix(id);
    }
    fn update_children_group_matrix(&mut self, id: usize) {
        let i = self.instances.get(id);
        let m = i.global_matrix.current;
        for g in i.children_groups.clone() {
            self.set_group_parent_matrix(g, &m);
        }
    }
    fn generate_children(&mut self, id: usize) {
        let (state, living) = {
            let i = self.instances.get(id);
            (i.state, i.living)
        };
        if state == State::Disposing {
            return;
        }
        for g in self.instances.get(id).children_groups.clone() {
            self.generate_group(g, living, id);
        }
    }
    fn generate_group(&mut self, g: usize, local_time: f32, parent: usize) {
        let (node, container, global) = {
            let gr = self.groups.get(g);
            (gr.node, gr.container, gr.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let triggers = self.globals.get(global).triggers;
        let trigger = |t: Option<(u8, u8)>| t.is_some_and(|(kind, index)| kind != 0 && triggers.get(index as usize).is_some_and(|&c| c > 0));
        {
            let gr = self.groups.get_mut(g);
            if gr.generation == GenerationState::BeforeStart && n.triggers[0].is_some_and(|t| t.0 != 0) && trigger(n.triggers[0]) {
                gr.generation = GenerationState::Generating;
                gr.next_time = gr.offset_time + local_time;
            }
            if gr.generation == GenerationState::Generating && n.triggers[1].is_some_and(|t| t.0 != 0) && trigger(n.triggers[1]) {
                gr.generation = GenerationState::Ended;
            }
        }
        let gl = self.globals.get(global);
        let lod_hidden = (gl.lod & n.lods.0) == 0 && matches!(n.lods.1, 1 | 2);
        let can_spawn = !gl.spawn_disabled && !lod_hidden;
        loop {
            let gr = self.groups.get(g);
            if !(gr.generation == GenerationState::Generating && gr.max_generation > gr.generated && local_time >= gr.next_time) {
                break;
            }
            let (next_time, generated) = (gr.next_time, gr.generated);
            if can_spawn {
                if let Some(inst) = self.create_instance(node, container, g) {
                    self.groups.get_mut(g).instances.push(inst);
                    self.globals.get_mut(global).instance_count += 1;
                    self.initialize_instance(inst, Some(parent), next_time, generated);
                }
                self.groups.get_mut(g).generated += 1;
            }
            let results = self.globals.get(global).eq_results.clone();
            let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
            let mut rand = self.load_rand(parent);
            let gt = apply_rf(&ctx, n.common.ref_generation_time, n.common.generation_time, &mut rand).value(&mut rand);
            self.store_rand(parent, rand);
            self.groups.get_mut(g).next_time += gt.max(0.);
        }
    }
    /// `InstanceGroup::Initialize`.
    fn initialize_group(&mut self, g: usize, rand: &mut Rand, parent: usize) {
        let (node, global) = {
            let gr = self.groups.get(g);
            (gr.node, gr.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let results = self.globals.get(global).eq_results.clone();
        let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
        let offset = apply_rf(&ctx, n.common.ref_generation_time_offset, n.common.generation_time_offset, rand).value(rand);
        let max = if n.common.ref_max_generation >= 0 {
            apply_f(&ctx, n.common.ref_max_generation, n.common.max_generation as f32, rand) as i32
        } else {
            n.common.max_generation
        };
        let gr = self.groups.get_mut(g);
        gr.generated = 0;
        gr.offset_time = offset;
        gr.next_time = offset;
        gr.max_generation = max;
        if n.triggers[0].is_none_or(|t| t.0 == 0) {
            gr.generation = GenerationState::Generating;
        }
    }
    fn first_update(&mut self, id: usize) {
        self.instances.get_mut(id).first = false;
        let (node, global, parent) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.parent)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let mut rand = self.load_rand(id);
        for g in self.instances.get(id).children_groups.clone() {
            self.initialize_group(g, &mut rand, id);
        }
        let Some(parent) = parent else {
            self.store_rand(id, rand);
            let i = self.instances.get_mut(id);
            i.generation_location = Mat43::IDENTITY;
            i.parent_matrix = Mat43::IDENTITY;
            return;
        };
        let parent_time = self.instances.get(parent).living.max(0.) as i32;
        let results = self.globals.get(global).eq_results.clone();
        let magnification = effect.effect.magnification;
        {
            let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
            let life = apply_ri(&ctx, n.common.ref_life, n.common.life, &mut rand).value(&mut rand);
            self.instances.get_mut(id).lived = life;
        }
        // The parent's transform may draw from a shared random object.
        self.store_rand(id, rand);
        self.update_transform(parent, 0.);
        let mut rand = self.load_rand(id);
        let cv = &n.common;
        let (t, r, s) = (cv.translation_bind, cv.rotation_bind, cv.scaling_bind);
        let all_always = t == 2 && r == 2 && s == 2;
        let mut parent_matrix = Mat43::IDENTITY;
        if t == 1 || t == 5 || r == 1 || s == 1 || all_always {
            let p = self.instances.get(parent);
            let decimal = effect.effect.version >= crate::version::VERSION_17_ALPHA6;
            let spawn_delta = self.instances.get(id).spawn_delta;
            parent_matrix = if all_always || !decimal { p.global_matrix.current } else { p.global_matrix.get(spawn_delta) };
        }
        let parent_color = self.instances.get(parent).color_inheritance;
        let rc = &n.renderer;
        let living = 0.;
        let lived = self.instances.get(id).lived;
        let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
        let mut st = self.instances.get(id).translation;
        let mut follow = (0., 0.);
        if matches!(t, 4 | 5)
            && let Some((max_speed, steering)) = &n.steering
        {
            follow = (max_speed.value(&mut rand), steering.value(&mut rand) / 100.);
        }
        let (position, steering) = n.translation.init(&mut st, &ctx, &*effect, magnification, living, lived, &n.dynamic, &mut rand);
        let mut rot = RotationState::default();
        n.rotation.init(&mut rot, &ctx, &n.dynamic, &mut rand);
        let mut sc = ScalingState::default();
        n.scaling.init(&mut sc, &ctx, &n.dynamic, &mut rand);
        let number = self.instances.get(id).number;
        let model = |procedural: bool, index: i32| effect.model(procedural, index);
        let generation_location = n.spawn.matrix(number, parent_time, magnification, self.coordinate_system == crate::coordinate::CoordinateSystem::Lh, &model, &mut rand);
        let sound_delay = n.sound.as_ref().map_or(0, |s| s.delay.value(&mut rand) as i32);
        let mut uv = [UvState::default(); 6];
        for (k, u) in rc.uvs.iter().enumerate() {
            u.init(&mut uv[k], &mut rand);
        }
        let mut cutoff = CutoffState::default();
        let alpha_threshold = match &rc.cutoff {
            Some(c) => cutoff_init(&c.kind, &mut cutoff, &ctx, &mut rand),
            None => 0.,
        };
        let mut custom = [CustomState::default(); 2];
        rc.custom1.init(&mut custom[0], &mut rand);
        rc.custom2.init(&mut custom[1], &mut rand);
        drop(ctx);
        let i = self.instances.get_mut(id);
        i.force = ForceFieldState::default();
        i.parent_matrix = parent_matrix;
        if rc.color_bind == 2 || rc.color_bind == 1 {
            i.color_parent = parent_color;
        }
        i.steering = steering;
        i.follow = follow;
        i.translation = st;
        i.prev_position = position;
        i.rotation = rot;
        i.scaling = sc;
        i.generation_location = generation_location;
        i.sound_delay = sound_delay;
        i.uv = uv;
        i.cutoff = cutoff;
        i.alpha_threshold = alpha_threshold;
        i.custom = custom;
        if n.spawn.rotate {
            i.prev_position = generation_location.transform_point(i.prev_position);
        } else {
            i.prev_position += generation_location.row(3);
        }
        i.prev_global_position = parent_matrix.transform_point(i.prev_position);
        self.store_rand(id, rand);
        self.initialize_rendered(id, n);
    }
    fn initialize_rendered(&mut self, id: usize, n: &Node) {
        let mut rand = self.load_rand(id);
        let track_v152 = (self.runtime == Runtime::V152 && matches!(n.kind, Kind::Track { .. })).then(|| self.track_color_v152(id, n));
        let i = self.instances.items[id].as_mut().unwrap();
        let bound = matches!(n.renderer.color_bind, 1 | 2);
        let (living, lived) = (i.living, i.lived);
        let bind = |c: Color, p: Color| if bound { Color::mul(c, p) } else { c };
        match &n.kind {
            Kind::Sprite { color, .. } | Kind::Ribbon { color, .. } | Kind::Model { color, .. } => {
                color.init(&mut i.colors[0], &mut rand);
                i.original[0] = color.calculate(&i.colors[0], living, lived);
                i.color_inheritance = bind(i.original[0], i.color_parent);
            }
            Kind::Ring { angles, outer, inner, center_ratio, colors, .. } => {
                init_ring_single(&angles.0, &mut i.ring.start_angle, &mut rand);
                init_ring_single(&angles.1, &mut i.ring.end_angle, &mut rand);
                init_ring_location(outer, &mut i.ring.outer, &mut rand);
                init_ring_location(inner, &mut i.ring.inner, &mut rand);
                init_ring_single(center_ratio, &mut i.ring.center_ratio, &mut rand);
                for k in 0..3 {
                    colors[k].init(&mut i.colors[k], &mut rand);
                }
                for k in 0..3 {
                    i.original[k] = colors[k].calculate(&i.colors[k], living, lived);
                }
                i.color_inheritance = bind(i.original[1], i.color_parent);
            }
            Kind::Track { .. } if let Some(c) = track_v152 => {
                // 1.52 `InitializeRenderedInstance` binds the parent colour
                // again after `SetValues`.
                i.color_inheritance = if bound { Color::mul(c, i.color_parent) } else { c };
            }
            Kind::Track { colors, .. } => {
                let gr = self.groups.items[i.group].as_ref().unwrap();
                let c = colors[4].calculate(&gr.track_colors[4], living as i32 as f32, lived as i32 as f32);
                let mut c = if bound { Color::mul(c, i.color_parent) } else { c };
                let fade = fade_alpha(&n.renderer, living, lived, i.removing_time, i.state <= State::Removing);
                if fade != 1. {
                    c.0[3] = (c.0[3] as f32 * fade) as u8;
                }
                if let Some(gc) = self.globals.items[i.global].as_ref().unwrap().global_color {
                    c = Color::mul(c, gc);
                }
                i.color_inheritance = c;
            }
            Kind::Root | Kind::None => {}
        }
        self.store_rand(id, rand);
    }
    fn update_rendered(&mut self, id: usize, n: &Node) {
        let track_v152 = (self.runtime == Runtime::V152 && matches!(n.kind, Kind::Track { .. })).then(|| self.track_color_v152(id, n));
        let global_color = self.globals.get(self.instances.get(id).global).global_color;
        let track_state = match &n.kind {
            Kind::Track { .. } => Some(self.groups.get(self.instances.get(id).group).track_colors[4]),
            _ => None,
        };
        let i = self.instances.get_mut(id);
        let (living, lived) = (i.living, i.lived);
        let bound = matches!(n.renderer.color_bind, 1 | 2);
        let fade = fade_alpha(&n.renderer, living, lived, i.removing_time, i.state <= State::Removing);
        let apply_fade = |c: &mut Color| {
            if fade != 1. {
                c.0[3] = (c.0[3] as f32 * fade) as u8;
            }
        };
        match &n.kind {
            Kind::Sprite { color, .. } | Kind::Ribbon { color, .. } | Kind::Model { color, .. } => {
                i.original[0] = color.calculate(&i.colors[0], living, lived);
                apply_fade(&mut i.original[0]);
                i.color_inheritance = if bound { Color::mul(i.original[0], i.color_parent) } else { i.original[0] };
            }
            Kind::Ring { angles, outer, inner, center_ratio, colors, .. } => {
                let t = (living / lived).clamp(0., 1.);
                update_ring_single(&angles.0, &mut i.ring.start_angle, t);
                update_ring_single(&angles.1, &mut i.ring.end_angle, t);
                update_ring_location(outer, &mut i.ring.outer, living, t);
                update_ring_location(inner, &mut i.ring.inner, living, t);
                update_ring_single(center_ratio, &mut i.ring.center_ratio, t);
                for k in 0..3 {
                    i.original[k] = colors[k].calculate(&i.colors[k], living, lived);
                    apply_fade(&mut i.original[k]);
                }
                i.color_inheritance = if bound { Color::mul(i.original[1], i.color_parent) } else { i.original[1] };
            }
            Kind::Track { .. } if let Some(c) = track_v152 => i.color_inheritance = c,
            Kind::Track { colors, .. } => {
                let st = track_state.unwrap();
                let c = colors[4].calculate(&st, living as i32 as f32, lived as i32 as f32);
                let mut c = if bound { Color::mul(c, i.color_parent) } else { c };
                apply_fade(&mut c);
                if let Some(gc) = global_color {
                    c = Color::mul(c, gc);
                }
                i.color_inheritance = c;
            }
            Kind::Root | Kind::None => {}
        }
    }
    fn kill_instance(&mut self, id: usize) {
        let i = self.instances.get_mut(id);
        if i.state <= State::Removing {
            i.state = State::Removed;
            for g in i.children_groups.clone() {
                self.groups.get_mut(g).referenced = false;
            }
        }
    }
    fn update_instance(&mut self, id: usize, delta: f32) {
        if self.instances.get(id).first {
            self.first_update(id);
        }
        let (node, global, parent) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.parent)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let parent_removing = parent.is_some_and(|p| self.instances.get(p).state > State::Removing);
        let parent_sequence_changed = parent.is_some_and(|p| self.instances.get(p).sequence >= self.instances.get(id).sequence);
        let update_required = delta != 0. || matches!(n.rotation, crate::transform::Rotation::ToViewpoint);
        {
            let i = self.instances.get(id);
            if i.global_calculated && (i.parent_calculated || parent.is_none()) && !update_required && !parent_removing && !parent_sequence_changed {
                return;
            }
        }
        {
            let i = self.instances.get_mut(id);
            i.global_calculated = false;
            i.parent_calculated = false;
        }
        let is_root = matches!(n.kind, Kind::Root);
        if self.instances.get(id).time_step_allowed && !is_root && delta > 0.
            && let Some(sound) = &n.sound
        {
            let i = self.instances.get(id);
            let (lt, ltp) = (i.living, i.living + delta);
            let d = i.sound_delay as f32;
            if lt <= d && d < ltp && sound.wave >= 0 {
                let mut rand = self.load_rand(id);
                let req = SoundRequest {
                    handle: self.global_handles[global],
                    wave: sound.wave,
                    volume: sound.volume.value(&mut rand),
                    pitch: sound.pitch.value(&mut rand),
                    pan: sound.pan.value(&mut rand),
                    mode_3d: sound.pan_type == 1,
                    position: i.global_matrix.current.row(3),
                    distance: sound.distance,
                };
                self.store_rand(id, rand);
                self.sounds.push(req);
            }
        }
        if self.instances.get(id).time_step_allowed {
            self.instances.get_mut(id).living += delta;
        }
        self.update_transform(id, delta);
        if let Some(p) = parent
            && n.renderer.color_bind == 2
        {
            let c = self.instances.get(p).color_inheritance;
            self.instances.get_mut(id).color_parent = c;
        }
        if parent_removing {
            self.update_parent_matrix(id, delta);
            self.instances.get_mut(id).parent = None;
        }
        self.update_children_group_matrix(id);
        let parent = self.instances.get(id).parent;
        if effect.effect.version >= 1600 {
            let results = self.globals.get(global).eq_results.clone();
            let ctx = self.eq_ctx(&effect, global, &results, parent);
            let mut rand = self.load_rand(id);
            let i = self.instances.get(id);
            let threshold = match &n.renderer.cutoff {
                Some(c) => cutoff_calc(&c.kind, &i.cutoff, &ctx, &mut rand, i.living, i.lived),
                None => 0.,
            };
            self.store_rand(id, rand);
            self.instances.get_mut(id).alpha_threshold = threshold;
        }
        let state = self.instances.get(id).state;
        if state == State::Active {
            let mut removed = false;
            if !is_root {
                let i = self.instances.get(id);
                if n.common.remove_when_life_is_extinct && i.living > i.lived {
                    removed = true;
                }
                if !removed && n.common.remove_when_parent_is_removed && parent.is_none_or(|p| self.instances.get(p).state != State::Active) {
                    self.instances.get_mut(id).parent = None;
                    removed = true;
                }
                if !removed && n.common.remove_when_children_is_extinct {
                    removed = !self.children_active(id);
                }
                if !removed
                    && let Some((kind, index)) = n.triggers[2]
                    && kind != 0
                    && self.globals.get(global).triggers.get(index as usize).is_some_and(|&c| c > 0)
                {
                    removed = true;
                }
                if !removed {
                    removed = self.killed_by_rule(id, n);
                }
            }
            if removed {
                if !effect.effect.children[node].is_empty()
                    && let Some(p) = self.instances.get(id).parent
                    && n.renderer.color_bind == 2
                {
                    let c = self.instances.get(p).color_inheritance;
                    self.instances.get_mut(id).color_parent = c;
                }
                if matches!(n.renderer.fade_out, Some((2, _))) {
                    self.instances.get_mut(id).state = State::Removing;
                } else {
                    self.kill_instance(id);
                    return;
                }
            }
        } else if state == State::Removing {
            let frames = n.renderer.fade_out.map_or(0., |f| f.1.frames);
            let i = self.instances.get_mut(id);
            i.removing_time += delta;
            if i.removing_time > frames {
                self.kill_instance(id);
                return;
            }
        }
        self.instances.get_mut(id).time_step_allowed = true;
    }
    fn killed_by_rule(&self, id: usize, n: &Node) -> bool {
        use crate::node::Kill;
        let i = self.instances.get(id);
        let gl = self.globals.get(i.global);
        let local = match n.kill {
            Kill::None => return false,
            _ if n.kill_scale_rotation => gl.inverted.transform_point3(i.prev_global_position),
            _ => i.prev_global_position - gl.effect_matrix.row(3),
        };
        match n.kill {
            Kill::None => false,
            Kill::Box { center, size, inside } => {
                let d = (local - center).abs();
                let within = d.x <= size.x && d.y <= size.y && d.z <= size.z;
                within == inside
            }
            Kill::Plane { axis, offset } => {
                let plane_position = axis * offset;
                let w = -plane_position.dot(axis);
                local.dot(axis) + w > 0.
            }
            Kill::Sphere { center, radius, inside } => {
                let within = (local - center).length_squared() <= radius * radius;
                within == inside
            }
        }
    }
    pub(crate) fn update_transform(&mut self, id: usize, delta: f32) {
        if self.runtime == Runtime::V152 {
            return self.calculate_matrix_v152(id, delta);
        }
        if self.instances.get(id).global_calculated {
            return;
        }
        let (node, global, parent) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.parent)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        if !matches!(n.kind, Kind::Root) {
            self.instances.get_mut(id).sequence = self.sequence;
            if parent.is_some() {
                self.update_parent_matrix(id, delta);
            }
            let magnification = effect.effect.magnification;
            let results = self.globals.get(global).eq_results.clone();
            let ctx = self.eq_ctx(&effect, global, &results, parent);
            let viewer = self.viewer_position;
            let parent_global = parent.map(|p| self.instances.get(p).global_matrix.current);
            let target = self.globals.get(global).target;
            let mut rand = self.load_rand(id);
            let i = self.instances.items[id].as_mut().unwrap();
            let mut local_position = i.prev_position;
            let t = n.common.translation_bind;
            let local_velocity = if matches!(t, 4 | 5) {
                let world = i.parent_matrix.transform_point(local_position);
                let mut to_target = i.parent_position - world;
                if to_target.length() > i.follow.0 {
                    to_target = to_target.normalize() * i.follow.0;
                }
                let steering = (to_target - i.steering) * i.follow.1;
                i.steering += steering * delta;
                if i.steering.length() > i.follow.0 {
                    i.steering = i.steering.normalize() * i.follow.0;
                }
                i.steering * delta * magnification
            } else {
                let v = n.translation.update(&mut i.translation, &ctx, &*effect, magnification, i.living, i.lived, &n.dynamic, &mut rand);
                if n.spawn.rotate { i.generation_location.linear().transform_point(v) } else { v }
            };
            local_position += local_velocity;
            let to_viewpoint = || {
                let (_, r, tr) = parent_global.unwrap_or(Mat43::IDENTITY).srt();
                look_at_rotation(viewer, tr, &r)
            };
            let mut rotation = n.rotation.matrix(&mut i.rotation, &ctx, i.living, i.lived, &n.dynamic, &mut rand, &to_viewpoint);
            let scaling = n.scaling.value(&mut i.scaling, &ctx, i.living, i.lived, &n.dynamic, &mut rand);
            if n.force_fields.has_value() {
                i.force.external_velocity = local_velocity;
                local_position += i.force.update(&n.force_fields, local_position, magnification, delta, effect.left_handed());
            }
            i.prev_position = local_position;
            drop(ctx);
            self.store_rand(id, rand);
            self.update_rendered(id, n);
            let i = self.instances.items[id].as_mut().unwrap();
            if n.spawn.rotate {
                rotation = rotation.mul(&i.generation_location.linear());
            }
            let mut m = Mat43::from_srt(scaling, &rotation, local_position);
            if !matches!(n.translation, Translation::ViewOffset { .. }) {
                m = m.mul(&i.parent_matrix);
            }
            if n.force_fields.global_enabled() {
                let prev_global = i.prev_global_position;
                i.force.update_global(&n.force_fields, prev_global, magnification, target, delta, effect.left_handed());
                m = m.mul(&Mat43::translation(i.force.global_modify_location));
            }
            let living = i.living;
            i.global_matrix.step(m, living);
            i.prev_global_position = i.global_matrix.current.row(3);
            i.rendered = m;
        }
        self.instances.get_mut(id).global_calculated = true;
    }
    fn update_parent_matrix(&mut self, id: usize, delta: f32) {
        if self.instances.get(id).parent_calculated {
            return;
        }
        let Some(parent) = self.instances.get(id).parent else {
            self.instances.get_mut(id).parent_calculated = true;
            return;
        };
        self.update_transform(parent, delta);
        let parent_position = self.instances.get(parent).global_matrix.current.row(3);
        let (node, global, group) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.group)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let (gm, gt, gr, gs) = {
            let g = self.groups.get(group);
            (g.parent_matrix, g.parent_translation, g.parent_rotation, g.parent_scale)
        };
        let i = self.instances.get_mut(id);
        i.parent_position = parent_position;
        if !matches!(n.kind, Kind::Root) {
            let cv = &n.common;
            let (t, r, s) = (cv.translation_bind, cv.rotation_bind, cv.scaling_bind);
            if (t == 1 || t == 5) && r == 1 && s == 1 {
            } else if t == 2 && r == 2 && s == 2 {
                i.parent_matrix = gm;
            } else {
                let (ps, pr, pt) = i.parent_matrix.srt();
                let tt = if t == 1 || t == 5 { pt } else { gt };
                let rr = if r == 1 { pr } else { gr };
                let ss = if s == 1 { ps } else { gs };
                i.parent_matrix = Mat43::from_srt(ss, &rr, tt);
            }
        }
        i.parent_calculated = true;
    }
}

/// The rotate-to-viewpoint matrix (`RotationFunctions::CalculateRotation`):
/// the transposed parent rotation times the transposed right-handed look-at
/// rotation.
fn look_at_rotation(eye: Vec3, at: Vec3, parent_rotation: &Mat43) -> Mat43 {
    let f = (eye - at).normalize_or_zero();
    let r = Vec3::Y.cross(f).normalize_or_zero();
    let u = f.cross(r).normalize_or_zero();
    // LookAtRH rows: Values[i] = (R_i, U_i, F_i).
    let look = Mat43 { m: [[r.x, u.x, f.x], [r.y, u.y, f.y], [r.z, u.z, f.z], [0., 0., 0.]] };
    parent_rotation.transpose3().mul(&look.transpose3())
}

fn init_ring_single(p: &RingScalar, v: &mut RingSingle, rand: &mut Rand) {
    match p {
        RingScalar::Fixed(f) => v.current = *f,
        RingScalar::Random(r) => v.current = r.value(rand),
        RingScalar::Easing(e) => {
            v.easing.start = e.start.value(rand);
            v.easing.end = e.end.value(rand);
            v.current = v.easing.start;
        }
    }
}
fn update_ring_single(p: &RingScalar, v: &mut RingSingle, t: f32) {
    if let RingScalar::Easing(e) = p {
        v.current = e.value(&v.easing, t);
    }
}
fn init_ring_location(p: &RingLocation, v: &mut RingLoc, rand: &mut Rand) {
    match p {
        RingLocation::Fixed(f) => v.current = *f,
        RingLocation::Pva { p, v: vel, a } => {
            v.start = p.value(rand);
            v.velocity = vel.value(rand);
            v.acceleration = a.value(rand);
            v.current = v.start;
        }
        RingLocation::Easing(e) => {
            v.start = e.start.value(rand);
            v.end = e.end.value(rand);
            v.current = v.start;
        }
    }
}
fn update_ring_location(p: &RingLocation, v: &mut RingLoc, living: f32, t: f32) {
    match p {
        RingLocation::Pva { .. } => v.current = v.start + v.velocity * living + v.acceleration * living * living * 0.5,
        RingLocation::Easing(e) => v.current = e.value(v.start, v.end, t),
        RingLocation::Fixed(_) => {}
    }
}

impl Manager {
    /// The UV rectangle of slot `k` (`Instance::GetUV`).
    pub(crate) fn uv(&self, id: usize, k: usize, living: f32, lived: f32) -> Rect {
        let i = self.instances.get(id);
        let n = &self.node(i.global).effect.nodes[i.node];
        n.renderer.uvs[k].rect(&i.uv[k], living, lived)
    }
    /// `GetFlipbookIndexAndNextRate`.
    pub(crate) fn flipbook(&self, id: usize) -> f32 {
        let i = self.instances.get(id);
        let n = &self.node(i.global).effect.nodes[i.node];
        let crate::render_common::Uv::Animation { frame_length, count_x, count_y, loop_type, .. } = &n.renderer.uvs[0] else { return 0. };
        let mut time = i.living + i.uv[0].time_offset as f32;
        if matches!(n.kind, Kind::Ribbon { .. } | Kind::Track { .. }) {
            let c = self.containers.get(i.container);
            if let Some(&g) = c.groups.first()
                && let Some(&b) = self.groups.get(g).instances.first()
            {
                let bi = self.instances.get(b);
                time = bi.living + bi.uv[0].time_offset as f32;
            }
        }
        let f = time / *frame_length as f32;
        let mut frame = f as i32;
        let count = count_x * count_y;
        match loop_type {
            0 => frame = frame.min(count - 1),
            1 => frame %= count.max(1),
            2 => {
                let rev = (frame / count.max(1)) % 2 == 1;
                frame %= count.max(1);
                if rev {
                    frame = count - 1 - frame;
                }
            }
            _ => {}
        }
        frame as f32 + (f - frame as f32)
    }
}

impl Manager {
    /// Every live instance's rendered matrix is finite (diagnostics/tests).
    pub fn check_finite(&self) -> Result<(), String> {
        for (id, i) in self.instances.items.iter().enumerate() {
            if let Some(i) = i
                && i.state <= State::Removing
                && !i.rendered.is_valid()
            {
                return Err(format!("instance {id} (node {}) has a non-finite matrix {:?}", i.node, i.rendered));
            }
        }
        Ok(())
    }
}
