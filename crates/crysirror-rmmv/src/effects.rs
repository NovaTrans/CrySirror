// SPDX-License-Identifier: MPL-2.0
//! The native side of RPG Maker MZ's Effekseer context (effekseer.min.js):
//! effect loading over the game's resources, playback in the shared
//! `crysirror-effekseer` manager and projection of each handle's batches into
//! projected meshes for the frame. Each part draws with the 1.52 GL fragment
//! stage (`crysirror_effekseer::shaders`) as a mesh program; shading MZ's
//! runtime has but the port lacks is reported once per effect and feature.
use anyhow::{Context as _, Result, bail};
use crysirror_effekseer::manager::{Handle, LoadedEffect, Manager, Runtime};
use crysirror_effekseer::render::{Batch, Cull};
use crysirror_effekseer::render_common::AlphaBlend;
use crysirror_effekseer::{Effect, material::MaterialFile, model::Model, nurbs::Curve};
use crysirror_scene::layer::Blend;
use crysirror_scene::projected_mesh::{MeshFrame, MeshImage, MeshProgram, Part, Vertex};
use glam::{Mat4, Vec3, Vec4};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The newest body version MZ's runtime reads (effekseer.wasm is a 1.52
/// core built with the 1.6 option): later `BIN_` chunks of an `.efkefc`
/// serve when the first is newer, but a first body of 1.7 or later makes
/// the wasm trap while loading.
const BODY_VERSION_MAX: i32 = 1600;
/// EffekseerSoundAL `Sound::Create(16)`.
const VOICES: usize = 16;
/// Host audio channels of the voices, after the Web Audio shim's 100..164.
const VOICE_CHANNEL: u32 = 200;
/// Contexts with reserved voice channels.
const CONTEXT_MAX: u32 = 8;

/// An image a part program samples.
#[derive(Clone)]
pub enum ImageRef {
    /// A texture URL; the proxy texel when it cannot be decoded.
    Url(String, [u8; 4]),
    /// A 1×1 proxy texture.
    Proxy([u8; 4]),
}
/// Program image placeholder of a part's k-th image, which the frame
/// builder replaces by the published image.
pub fn image_placeholder(k: usize) -> String {
    format!("$img{k}")
}

/// One part of a drawn handle: the images its program samples, in order,
/// and its projected triangles.
pub struct MeshPart {
    pub images: Vec<ImageRef>,
    pub frame: MeshFrame,
}

/// How `loadEffect` ends in effekseer.js.
pub enum LoadOutcome {
    /// `onload`: the effect id.
    Loaded(u32),
    /// `onerror('not found', url)`: the effect or a resource it lists
    /// could not be fetched.
    NotFound(String),
    /// `Effect::Create` returned null: neither callback runs.
    Never(String),
    /// The wasm traps while parsing (an exception from the XHR callback).
    Trap(String),
}

/// An OpenAL source of EffekseerSoundAL (`SoundVoice`).
#[derive(Clone, Copy)]
struct Voice {
    channel: u32,
    tag: Option<Handle>,
    /// Context time (seconds) the buffer ends at its playback rate.
    until: f64,
}

/// One `EffekseerContext` (`EfkWebViewer::Context`): its manager, camera,
/// clock and sound voices.
struct Context {
    manager: Manager,
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    handle_effects: HashMap<Handle, (String, Arc<LoadedEffect>)>,
    /// `EffekseerUpdate`'s fractional frame carried to the next call.
    rest_delta: f32,
    /// `Context::time_` in seconds (`Renderer::SetTime`).
    time: f32,
    first_update: bool,
    /// Voices in least-recently-used order (`SoundVoiceContainer`).
    voices: Vec<Voice>,
}
impl Context {
    fn new(index: u32, instance_max: usize) -> Self {
        let id = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1. } else { 0. }));
        let mut manager = Manager::new(instance_max);
        // effekseer.wasm runs the 1.52 runtime.
        manager.set_runtime(Runtime::V152);
        let base = VOICE_CHANNEL + index * VOICES as u32;
        Self {
            manager,
            view: id,
            projection: id,
            handle_effects: HashMap::new(),
            rest_delta: 0.,
            time: 0.,
            first_update: false,
            voices: (0..VOICES as u32).map(|k| Voice { channel: base + k, tag: None, until: 0. }).collect(),
        }
    }
}

pub struct Effects {
    contexts: HashMap<u32, Context>,
    next_context: u32,
    effects: HashMap<u32, (Arc<LoadedEffect>, String)>,
    next: u32,
    /// musl's `rand()` state, shared by every context of the wasm (state 0
    /// at start; nothing calls srand).
    rand: u64,
    /// Parts drawn this frame by mesh id; cleared when the frame is built.
    pub meshes: HashMap<u32, Vec<MeshPart>>,
    /// Decoded effect textures by URL (None: not decodable, drawn white as
    /// the original's proxy texture).
    pub textures: HashMap<String, Option<u32>>,
    reported: HashSet<(String, &'static str)>,
    /// Part programs checked once (`translate_mesh`): usable or not.
    programs: HashMap<String, bool>,
    /// Images of effects whose materials offset vertex positions, decoded
    /// for the CPU vertex stage, by URL.
    cpu_textures: HashMap<String, Option<Arc<crysirror_image::ImageSurface>>>,
    /// 16-bit PCM WAV files by URL as SoundLoader converts them (None: not
    /// a PCM WAV it accepts) and their length in seconds.
    sounds: HashMap<String, Option<(Arc<[u8]>, u16, f64)>>,
    /// Audio actions for the host, taken after each update.
    pub audio: Vec<crysirror_webhost::audio::Action>,
}
impl Default for Effects {
    fn default() -> Self {
        Self {
            contexts: HashMap::new(),
            next_context: 0,
            effects: HashMap::new(),
            next: 0,
            rand: 0,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            reported: HashSet::new(),
            programs: HashMap::new(),
            cpu_textures: HashMap::new(),
            sounds: HashMap::new(),
            audio: Vec::new(),
        }
    }
}

/// Joins an effect-relative path to the effect's directory, resolving `..`.
pub fn join(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}
fn dir_of(url: &str) -> String {
    url.rsplit_once('/').map_or(String::new(), |(d, _)| d.to_owned())
}

/// EffekseerSoundAL `SoundLoader::Load`: RIFF WAVE with PCM (format 1),
/// one or two channels and 8, 16 or 24 bits, converted to 16-bit PCM (8-bit
/// samples recentred and shifted up, 24-bit ones truncated to their top 16
/// bits). Returns the 16-bit WAV, its channel count and length in seconds.
pub fn sound_al_wav(b: &[u8]) -> Option<(Vec<u8>, u16, f64)> {
    let u16_at = |p: usize| b.get(p..p + 2).map(|r| u16::from_le_bytes([r[0], r[1]]));
    let u32_at = |p: usize| b.get(p..p + 4).map(|r| u32::from_le_bytes([r[0], r[1], r[2], r[3]]));
    if b.get(0..4)? != b"RIFF" || b.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut p = 12;
    let (mut tag, mut channels, mut rate, mut bits) = (0, 0, 0, 0);
    let data = loop {
        let id = b.get(p..p + 4)?;
        let size = u32_at(p + 4)? as usize;
        let body = p + 8;
        if id == b"fmt " {
            // The loader reads up to 18 bytes of the format chunk.
            tag = u16_at(body).filter(|_| size >= 2).unwrap_or(0);
            channels = u16_at(body + 2).filter(|_| size >= 4).unwrap_or(0);
            rate = u32_at(body + 4).filter(|_| size >= 8).unwrap_or(0);
            bits = u16_at(body + 14).filter(|_| size >= 16).unwrap_or(0);
        } else if id == b"data" {
            break b.get(body..body + size).unwrap_or(&b[body.min(b.len())..]);
        }
        p = body.checked_add(size)?;
    };
    if tag != 1 || channels > 2 || channels == 0 || rate == 0 {
        return None;
    }
    let pcm: Vec<u8> = match bits {
        8 => data.iter().flat_map(|&s| (((i32::from(s) - 128) << 8) as i16).to_le_bytes()).collect(),
        16 => data[..data.len() & !1].to_vec(),
        24 => data.chunks_exact(3).flat_map(|s| [s[1], s[2]]).collect(),
        _ => return None,
    };
    let block = u32::from(channels) * 2;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block).to_le_bytes());
    out.extend_from_slice(&(block as u16).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    let seconds = pcm.len() as f64 / f64::from(block) / f64::from(rate);
    out.extend_from_slice(&pcm);
    Some((out, channels, seconds))
}

/// Web Audio's equal-power panner position for a source relative to the
/// default listener (origin, facing -Z, up +Y): the azimuth folded into
/// [-90°, 90°] as -1 (left) ..= 1 (right).
fn azimuth_pan(v: Vec3) -> f32 {
    let Some(d) = v.try_normalize() else { return 0. };
    let (front, up, right) = (Vec3::NEG_Z, Vec3::Y, Vec3::X);
    let Some(projected) = (d - up * d.dot(up)).try_normalize() else { return 0. };
    let mut azimuth = projected.dot(right).clamp(-1., 1.).acos().to_degrees();
    if projected.dot(front) < 0. {
        azimuth = 360. - azimuth;
    }
    azimuth = if (0. ..=270.).contains(&azimuth) { 90. - azimuth } else { 450. - azimuth };
    if azimuth < -90. {
        azimuth = -180. - azimuth;
    } else if azimuth > 90. {
        azimuth = 180. - azimuth;
    }
    azimuth / 90.
}

impl Effects {
    /// `loadEffect(url, scale)`: the effect, then every resource it lists
    /// (`ReloadResources` requests them all as required files).
    pub fn load(&mut self, url: &str, scale: f32, read: &dyn Fn(&str) -> Result<Vec<u8>>) -> LoadOutcome {
        let Ok(data) = read(url) else { return LoadOutcome::NotFound(url.to_owned()) };
        let first = crysirror_effekseer::effect::runtime_bodies(&data).ok().and_then(|b| b.first().and_then(|b| b.get(4..8)).map(|v| i32::from_le_bytes([v[0], v[1], v[2], v[3]])));
        if first.is_some_and(|v| v >= 1700) {
            return LoadOutcome::Trap(format!("effect {url}: its first body has version {}, which RPG Maker MZ's Effekseer runtime traps on", first.unwrap_or(0)));
        }
        let effect = match Effect::load_up_to(&data, scale, BODY_VERSION_MAX) {
            Ok(e) => e,
            Err(e) => return LoadOutcome::Never(format!("effect {url}: {e:#}")),
        };
        let dir = dir_of(url);
        let p = &effect.paths;
        let required = p.images.iter().chain(&p.normal_images).chain(&p.distortion_images).chain(&p.models).chain(&p.sounds).chain(&p.materials);
        let mut files = HashMap::new();
        for rel in required {
            let path = join(&dir, rel);
            match read(&path) {
                Ok(b) => {
                    files.insert(path, b);
                }
                Err(_) => return LoadOutcome::NotFound(path),
            }
        }
        let mut loaded = LoadedEffect::new(effect);
        for (i, p) in loaded.effect.paths.models.clone().iter().enumerate() {
            let path = join(&dir, p);
            match Model::load(&files[&path]) {
                Ok(m) => loaded.models[i] = Some(Arc::new(m)),
                Err(e) => log::warn!("effect {url}: model {path}: {e:#}"),
            }
        }
        for (i, p) in loaded.effect.paths.materials.clone().iter().enumerate() {
            let path = join(&dir, p);
            match MaterialFile::load(&files[&path]) {
                Ok(m) => loaded.materials[i] = Some(Arc::new(m)),
                Err(e) => log::warn!("effect {url}: material {path}: {e:#}"),
            }
        }
        for (i, p) in loaded.effect.paths.curves.clone().iter().enumerate() {
            let path = join(&dir, p);
            match read(&path).and_then(|b| Curve::load(&b)) {
                Ok(c) => loaded.curves[i] = Some(c),
                Err(e) => log::warn!("effect {url}: curve {path}: {e:#}"),
            }
        }
        if !loaded.effect.procedural_models.is_empty() {
            log::warn!("effect {url}: {} procedural models are not generated; their nodes draw nothing", loaded.effect.procedural_models.len());
        }
        for p in loaded.effect.paths.sounds.clone() {
            let path = join(&dir, &p);
            let sound = sound_al_wav(&files[&path]).map(|(w, c, s)| (Arc::from(w), c, s));
            if sound.is_none() {
                log::warn!("effect {url}: sound {path} is not a PCM WAV EffekseerSoundAL loads; it is not played");
            }
            self.sounds.insert(path, sound);
        }
        if loaded.materials.iter().flatten().any(|m| m.offsets_positions()) {
            let p = &loaded.effect.paths;
            for rel in p.images.iter().chain(&p.normal_images) {
                let path = join(&dir, rel);
                let surface = crysirror_image::decode_standard(&files[&path]).ok().map(Arc::new);
                self.cpu_textures.insert(path, surface);
            }
        }
        self.next += 1;
        self.effects.insert(self.next, (Arc::new(loaded), dir));
        LoadOutcome::Loaded(self.next)
    }
    pub fn release(&mut self, id: u32) {
        self.effects.remove(&id);
    }
    /// `EffectGetColorImagePath`: the colour image paths as stored.
    pub fn color_images(&self, id: u32) -> Vec<String> {
        self.effects.get(&id).map(|(e, _)| e.effect.paths.images.clone()).unwrap_or_default()
    }
    /// `EffekseerInit(instanceMaxCount, squareMaxCount)`: a context id.
    /// Contexts beyond the voice channels reserved for them fail.
    pub fn create_context(&mut self, instance_max: usize) -> Result<u32> {
        if self.next_context >= CONTEXT_MAX {
            bail!("more than {CONTEXT_MAX} Effekseer contexts");
        }
        let id = self.next_context;
        self.next_context += 1;
        self.contexts.insert(id, Context::new(id, instance_max.max(1)));
        Ok(id)
    }
    /// `EffekseerTerminate`: its voices stop.
    pub fn release_context(&mut self, id: u32) {
        if let Some(c) = self.contexts.remove(&id) {
            for v in c.voices {
                self.audio.push(crysirror_webhost::audio::Action::Stop { channel: v.channel });
            }
        }
    }
    fn ctx(&mut self, id: u32) -> Result<&mut Context> {
        self.contexts.get_mut(&id).with_context(|| format!("Effekseer context {id} is not initialised"))
    }
    /// `PlayEffect`: the handle, or -1 for an unknown effect.
    pub fn play(&mut self, cid: u32, id: u32, p: Vec3) -> Result<Handle> {
        let Some((e, dir)) = self.effects.get(&id).cloned() else { return Ok(-1) };
        // ManagerImplemented::Rand is the C library's rand() for effects
        // without a default seed.
        let seed = (e.effect.default_random_seed < 0).then(|| {
            self.rand = 6_364_136_223_846_793_005u64.wrapping_mul(self.rand).wrapping_add(1);
            (self.rand >> 33) as i32
        });
        let c = self.ctx(cid)?;
        c.manager.set_seed_override(seed);
        let h = c.manager.play(e.clone(), p, 0);
        c.handle_effects.insert(h, (dir, e));
        Ok(h)
    }
    pub fn manager(&mut self, cid: u32) -> Result<&mut Manager> {
        Ok(&mut self.ctx(cid)?.manager)
    }
    /// `EffekseerUpdate`: whole frames of `Update(1)`, the fraction carried.
    pub fn update(&mut self, cid: u32, delta: f32) -> Result<()> {
        let c = self.ctx(cid)?;
        let delta = delta + c.rest_delta;
        c.rest_delta = delta - delta.trunc();
        for _ in 0..(delta as i32).max(0) {
            self.ctx(cid)?.manager.update(1.);
            self.after_update(cid)?;
        }
        self.ctx(cid)?.time += delta / 60.;
        Ok(())
    }
    /// `EffekseerBeginUpdate`.
    pub fn begin_update(&mut self, cid: u32) -> Result<()> {
        let c = self.ctx(cid)?;
        c.manager.begin_update();
        c.first_update = true;
        Ok(())
    }
    /// `EffekseerEndUpdate`.
    pub fn end_update(&mut self, cid: u32) -> Result<()> {
        self.ctx(cid)?.manager.finish_update();
        Ok(())
    }
    /// `EffekseerUpdateHandle`: the context time advances with the first
    /// handle after `beginUpdate`.
    pub fn update_handle(&mut self, cid: u32, handle: Handle, delta: f32) -> Result<()> {
        self.ctx(cid)?.manager.update_handle(handle, delta);
        self.after_update(cid)?;
        let c = self.ctx(cid)?;
        if c.first_update {
            c.time += delta / 60.;
            c.first_update = false;
        }
        Ok(())
    }
    /// Sounds requested and stopped by the update, and the playing state
    /// the manager's stop test reads.
    fn after_update(&mut self, cid: u32) -> Result<()> {
        let c = self.contexts.get_mut(&cid).with_context(|| format!("Effekseer context {cid} is not initialised"))?;
        let now = f64::from(c.time);
        for h in c.manager.take_sound_stops() {
            for v in &mut c.voices {
                if v.tag == Some(h) && v.until > now {
                    v.until = 0.;
                    self.audio.push(crysirror_webhost::audio::Action::Stop { channel: v.channel });
                }
            }
        }
        for s in c.manager.take_sounds() {
            if let Some(a) = play_sound(c, &self.sounds, &s) {
                self.audio.push(a);
            }
        }
        let live: HashSet<Handle> = c.handle_effects.keys().copied().filter(|h| c.manager.exists(*h)).collect();
        for &h in &live {
            let playing = c.voices.iter().any(|v| v.tag == Some(h) && v.until > now);
            c.manager.set_sound_playing(h, playing);
        }
        c.handle_effects.retain(|h, _| live.contains(h));
        Ok(())
    }
    /// `setProjectionMatrix` (0) / `setCameraMatrix` (1): 16 values,
    /// `Values[i][j] = array[i * 4 + j]` (row-vector matrices).
    pub fn set_matrix(&mut self, cid: u32, which: u32, m: [f32; 16]) -> Result<()> {
        let c = self.ctx(cid)?;
        let rows = std::array::from_fn(|r| std::array::from_fn(|k| m[r * 4 + k]));
        if which == 0 {
            c.projection = rows;
        } else {
            c.view = rows;
        }
        c.manager.set_camera(c.view, c.projection);
        Ok(())
    }
    /// `setProjectionPerspective(fov°, aspect, near, far)`
    /// (`Matrix44::PerspectiveFovRH_OpenGL`).
    pub fn set_perspective(&mut self, cid: u32, fov: f32, aspect: f32, near: f32, far: f32) -> Result<()> {
        let y = 1. / (fov * 3.1415926 / 180. / 2.).tan();
        let x = y / aspect;
        let dz = far - near;
        self.set_matrix(cid, 0, [x, 0., 0., 0., 0., y, 0., 0., 0., 0., -(far + near) / dz, -1., 0., 0., -2. * near * far / dz, 0.])
    }
    /// `setProjectionOrthographic(width, height, near, far)`
    /// (`Matrix44::OrthographicRH`).
    pub fn set_orthographic(&mut self, cid: u32, w: f32, h: f32, near: f32, far: f32) -> Result<()> {
        self.set_matrix(cid, 0, [2. / w, 0., 0., 0., 0., 2. / h, 0., 0., 0., 0., 1. / (near - far), 0., 0., 0., near / (near - far), 1.])
    }
    /// `setCameraLookAt` (`Matrix44::LookAtRH`).
    pub fn set_look_at(&mut self, cid: u32, eye: Vec3, at: Vec3, up: Vec3) -> Result<()> {
        let f = (eye - at).normalize_or_zero();
        let r = up.cross(f).normalize_or_zero();
        let u = f.cross(r).normalize_or_zero();
        self.set_matrix(cid, 1, [r.x, u.x, f.x, 0., r.y, u.y, f.y, 0., r.z, u.z, f.z, 0., -r.dot(eye), -u.dot(eye), -f.dot(eye), 1.])
    }
    /// `drawHandle` into a viewport of `size` pixels: the mesh id and its
    /// part count, or None when nothing is drawn.
    pub fn draw(&mut self, cid: u32, handle: Handle, size: [f32; 2]) -> Result<Option<(u32, usize)>> {
        let c = self.ctx(cid)?;
        let batches = c.manager.render(handle);
        let shading = c.manager.shading_frame(c.time);
        let dir = c.handle_effects.get(&handle).map(|(d, _)| d.clone()).unwrap_or_default();
        let (view, projection) = (c.view, c.projection);
        // Row-vector clip = v·View·Projection; GL clip depth -w..w becomes
        // 0..w and NDC y is flipped: MZ draws into a target whose rows
        // run top-down.
        let remap = Mat4::from_cols(Vec4::new(1., 0., 0., 0.), Vec4::new(0., -1., 0., 0.), Vec4::new(0., 0., 0.5, 0.), Vec4::new(0., 0., 0.5, 1.));
        let clip = remap * Mat4::from_cols_array_2d(&mat_mul(&view, &projection)).transpose();
        let mut parts = Vec::new();
        for b in batches {
            self.report(&dir, &b);
            if b.unsupported.distortion || b.indices.is_empty() {
                continue;
            }
            let mut b = b;
            if let Some(m) = &b.material
                && m.file.offsets_positions()
            {
                let images: Vec<(Option<Arc<crysirror_image::ImageSurface>>, bool)> =
                    m.textures.iter().map(|(t, repeat)| (t.as_ref().and_then(|t| self.cpu_textures.get(&join(&dir, t)).cloned().flatten()), *repeat)).collect();
                let sample = |k: usize, uv: glam::Vec2| match images.get(k) {
                    Some((Some(s), repeat)) => bilinear(s, uv, *repeat),
                    // A null texture in WebGL.
                    _ => [0., 0., 0., 1.],
                };
                if let Err(e) = crysirror_effekseer::shaders::apply_world_position_offset(&mut b, &shading, &sample) {
                    let what = "material world position offset (not evaluated)";
                    if self.reported.insert((dir.clone(), what)) {
                        log::warn!("Effekseer effect in {dir}: {what}: {e:#}");
                    }
                }
            }
            let mut p = part(&b, &shading);
            if !self.program_usable(&dir, p.program.as_ref().unwrap()) {
                if b.material.is_none() {
                    continue;
                }
                // The original's shader compile fails: its material is null
                // and the node draws unlit over the white proxy texture.
                b.material = None;
                b.texture = None;
                p = part(&b, &shading);
            }
            let images = images_of(&b, &dir);
            let frame = MeshFrame { size, parts: vec![p] };
            let mut projected = frame.project_homogeneous(clip, false)?;
            // Local coordinates equal GL window coordinates (the target's
            // rows run top-down), where the default front face is
            // counter-clockwise: positive signed area.
            match b.cull {
                Cull::Double => {}
                Cull::Front => cull(&mut projected, |area| area > 0.),
                Cull::Back => cull(&mut projected, |area| area < 0.),
            }
            for p in projected.parts {
                parts.push(MeshPart { images: images.clone(), frame: MeshFrame { size, parts: vec![p] } });
            }
        }
        if parts.is_empty() {
            return Ok(None);
        }
        self.next += 1;
        let n = parts.len();
        self.meshes.insert(self.next, parts);
        Ok(Some((self.next, n)))
    }
    /// Whether a part program translates with the parameter layout `part`
    /// writes (consecutive vec4/mat4 uniforms); a failure is reported once
    /// and its batches are not drawn.
    fn program_usable(&mut self, dir: &str, p: &MeshProgram) -> bool {
        if let Some(ok) = self.programs.get(&p.glsl) {
            return *ok;
        }
        let checked = crysirror_shaders::glsl_filter::translate_mesh(&p.glsl, &p.varyings, false).and_then(|t| {
            let mut offset = 0;
            for u in &t.uniforms {
                anyhow::ensure!(u.offset == offset && u.count == 1 && matches!(u.components, 4 | 16), "uniform {} layout", u.name);
                offset += 4 * u.components;
            }
            anyhow::ensure!(offset as usize == 4 * p.params.len(), "parameter block of {offset} bytes, {} words written", p.params.len());
            anyhow::ensure!(t.samplers.len() == p.images.len(), "{} samplers, {} images", t.samplers.len(), p.images.len());
            Ok(())
        });
        if let Err(e) = &checked {
            log::warn!("Effekseer effect in {dir}: a part program does not translate: {e:#}");
        }
        self.programs.insert(p.glsl.clone(), checked.is_ok());
        checked.is_ok()
    }
    fn report(&mut self, dir: &str, b: &Batch) {
        let u = b.unsupported;
        // Distortion is absent here as in MZ: its context never sets a
        // background, so the original's distortion batches draw nothing.
        let gaps: [(bool, &'static str); 2] = [
            (u.material_file, "a material file that did not load (drawn unlit and untextured, as the original)"),
            (u.procedural_model, "procedural models (not drawn)"),
        ];
        // Inputs of later cores that MZ's 1.52 shaders do not read either.
        let unread: [(bool, &'static str); 5] = [
            (u.advanced_textures, "alpha/blend/UV-distortion textures"),
            (u.flipbook_interpolation, "flipbook interpolation"),
            (u.alpha_cutoff, "alpha cutoff"),
            (u.falloff, "falloff colouring"),
            (u.soft_particle, "soft particles"),
        ];
        for (used, what) in gaps {
            if used && self.reported.insert((dir.to_owned(), what)) {
                log::warn!("Effekseer effect in {dir}: {what}");
            }
        }
        for (used, what) in unread {
            if used && self.reported.insert((dir.to_owned(), what)) {
                log::debug!("Effekseer effect in {dir}: {what} unused, as by MZ's runtime");
            }
        }
    }
}
/// `SoundPlayer::Play` → `SoundVoice::Play` on the context's voices.
fn play_sound(c: &mut Context, sounds: &HashMap<String, Option<(Arc<[u8]>, u16, f64)>>, s: &crysirror_effekseer::manager::SoundRequest) -> Option<crysirror_webhost::audio::Action> {
    let (dir, effect) = c.handle_effects.get(&s.handle)?;
    let rel = usize::try_from(s.wave).ok().and_then(|i| effect.effect.paths.sounds.get(i))?;
    let (bytes, channels, seconds) = sounds.get(&join(dir, rel)).cloned().flatten()?;
    let now = f64::from(c.time);
    // A stopped voice, else the least recently started one; the voice moves
    // to the back of the list.
    let k = c.voices.iter().position(|v| v.until <= now).unwrap_or(0);
    let mut voice = c.voices.remove(k);
    let rate = 2f32.powf(s.pitch);
    let mut gain = s.volume;
    let mut pan = 0.;
    // Mono sources go through a PannerNode: equal-power panning and the
    // inverse distance model (reference 1, roll-off 1, clamped to the
    // maximum distance). 2D sources sit at (pan, 0, 0) beside the listener
    // with a maximum distance of 1.
    if channels == 1 {
        let (position, max) = if s.mode_3d { (s.position, s.distance) } else { (Vec3::new(s.pan, 0., 0.), 1.) };
        gain /= position.length().min(max).max(1.);
        pan = azimuth_pan(position);
    }
    voice.tag = Some(s.handle);
    voice.until = now + seconds / f64::from(rate.max(1e-3));
    let channel = voice.channel;
    c.voices.push(voice);
    Some(crysirror_webhost::audio::Action::Play { channel, bytes, looping: false, loop_start: 0., loop_end: 0., rate, gain, pan, offset: 0., bus: 1 })
}
fn mat_mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}
/// Removes projected triangles whose signed area `drop` matches.
fn cull(frame: &mut MeshFrame, drop: impl Fn(f32) -> bool) {
    for part in &mut frame.parts {
        let v = &part.vertices;
        let kept: Vec<u32> = part
            .indices
            .chunks_exact(3)
            .filter(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| v[i as usize].position);
                !drop((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
            })
            .flatten()
            .copied()
            .collect();
        part.indices = kept;
    }
    frame.parts.retain(|p| !p.indices.is_empty());
}
/// A GL `LINEAR` lookup at level 0 of straight RGBA8 texels, wrapping or
/// clamping both axes.
fn bilinear(s: &crysirror_image::ImageSurface, uv: glam::Vec2, repeat: bool) -> [f32; 4] {
    let (w, h) = (s.width.max(1) as i32, s.height.max(1) as i32);
    let axis = |i: i32, n: i32| if repeat { i.rem_euclid(n) } else { i.clamp(0, n - 1) };
    let texel = |x: i32, y: i32| {
        let o = ((axis(y, h) * w + axis(x, w)) * 4) as usize;
        std::array::from_fn::<f32, 4, _>(|c| s.rgba.get(o + c).map_or(0., |&b| f32::from(b) / 255.))
    };
    let (x, y) = (uv.x * w as f32 - 0.5, uv.y * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    let [a, b, c, d] = [texel(x0, y0), texel(x0 + 1, y0), texel(x0, y0 + 1), texel(x0 + 1, y0 + 1)];
    std::array::from_fn(|k| (a[k] * (1. - fx) + b[k] * fx) * (1. - fy) + (c[k] * (1. - fx) + d[k] * fx) * fy)
}

/// The images a batch's program samples, in sampler order.
fn images_of(b: &Batch, dir: &str) -> Vec<ImageRef> {
    use crysirror_effekseer::shaders::{NORMAL_PROXY, NULL_TEXTURE};
    let url = |t: &Option<String>, proxy: [u8; 4]| match t {
        Some(t) => ImageRef::Url(join(dir, t), proxy),
        None => ImageRef::Proxy(proxy),
    };
    match &b.material {
        Some(m) => m.textures.iter().map(|(t, _)| url(t, NULL_TEXTURE)).chain([ImageRef::Proxy(NULL_TEXTURE)]).collect(),
        None if b.lighting => vec![url(&b.texture, [255; 4]), url(&b.normal_texture, NORMAL_PROXY)],
        None => vec![url(&b.texture, [255; 4])],
    }
}
fn part(b: &Batch, f: &crysirror_effekseer::shaders::Frame) -> Part {
    let (glsl, names, params) = crysirror_effekseer::shaders::program(b, f);
    let vertices = b
        .vertices
        .iter()
        .map(|v| Vertex {
            position: [v.position.x, v.position.y, v.position.z, 1.],
            uv: v.uv,
            color: [1.; 4],
            varyings: crysirror_effekseer::shaders::varyings(b, v, f),
        })
        .collect();
    // Sampler states: material textures filter linearly with their unit's
    // wrap, `background` clamps.
    let states: Vec<(bool, bool)> = match &b.material {
        Some(m) => m.textures.iter().map(|&(_, repeat)| (true, repeat)).chain([(true, false)]).collect(),
        None if b.lighting => vec![(b.linear, !b.clamp), (b.normal_linear, !b.normal_clamp)],
        None => vec![(b.linear, !b.clamp)],
    };
    let images = states.iter().enumerate().map(|(k, &(linear, repeat))| MeshImage { asset: Some(image_placeholder(k)), linear, repeat }).collect();
    let program = MeshProgram { glsl, varyings: names.iter().map(|n| (*n).into()).collect(), params, images };
    let blend = match b.blend {
        AlphaBlend::Add => Blend::Add,
        AlphaBlend::Sub => Blend::Subtract,
        AlphaBlend::Mul => Blend::Modulate,
        AlphaBlend::Blend => Blend::Normal,
        AlphaBlend::Opacity => Blend::Opaque,
    };
    // The original's depth state: GL writes depth only while testing.
    Part {
        program: Some(program),
        vertices,
        indices: b.indices.clone(),
        texture: None,
        blend: Some(blend),
        add: [0.; 3],
        linear: b.linear,
        depth_test: b.z_test,
        depth_write: b.z_test && b.z_write,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_programs_translate() {
        for (glsl, names) in [
            (crysirror_effekseer::shaders::UNLIT, &crysirror_effekseer::shaders::UNLIT_VARYINGS[..]),
            (crysirror_effekseer::shaders::LIT, &crysirror_effekseer::shaders::LIT_VARYINGS[..]),
        ] {
            let names: Vec<String> = names.iter().map(|n| (*n).into()).collect();
            crysirror_shaders::glsl_filter::translate_mesh(glsl, &names, false).unwrap();
        }
    }

    /// The materials of the local Effekseer TestData checkout (reference
    /// only, skipped without it) generate translatable programs, except
    /// those whose code names inputs the 1.52 generator does not define
    /// (a GL compile failure in the original too). `Materials_17` holds the
    /// later file format.
    #[test]
    fn reference_materials_translate() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/reference/effekseer-testdata/Effects");
        let Ok(dirs) = std::fs::read_dir(&root) else { return };
        let names: Vec<String> = crysirror_effekseer::shaders::MATERIAL_VARYINGS.iter().map(|n| (*n).into()).collect();
        let mut count = 0;
        let mut failed = Vec::new();
        for dir in dirs.flatten().filter(|d| d.file_name() != "Materials_17") {
            for f in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                if f.path().extension().is_none_or(|e| e != "efkmat") {
                    continue;
                }
                let m = match MaterialFile::load(&std::fs::read(f.path()).unwrap()) {
                    Ok(m) => m,
                    Err(e) => {
                        failed.push(format!("{}: {e:#}", f.path().display()));
                        continue;
                    }
                };
                let glsl = crysirror_effekseer::shaders::material_fragment(&m);
                let undefined = ["screenUV", "$EFFECTSCALE$"].iter().any(|n| m.code.contains(n));
                if let Err(e) = crysirror_shaders::glsl_filter::translate_mesh(&glsl, &names, false)
                    && !undefined
                {
                    failed.push(format!("{}: {}", f.path().display(), format!("{e:#}").lines().next().unwrap_or_default()));
                }
                count += 1;
            }
        }
        assert!(count > 0);
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }
}
