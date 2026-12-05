// SPDX-License-Identifier: MPL-2.0
//! A running Mono player: engine construction, the startup sequence
//! (RuntimeInitializeOnLoad callbacks around the first scene) and frames.
use super::{
    Clock, Engine, R, Shared, assets::Files, bind, host, lifecycle,
    world::World,
};
use crate::{
    Reader, SerializedFile, TreeRegistry, class_id,
    player_init::Callback,
};
use anyhow::{Context, Result};
use crysirror_core::service::ClientStorage;
use crysirror_dotnet::clr::{MethodHandle, Runtime, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(crate) struct Setup {
    pub storage: Arc<dyn ClientStorage>,
    pub data_dir: String,
    pub registry: TreeRegistry,
    pub build_scenes: Vec<String>,
    pub unity_version: String,
    pub identity: Vec<String>,
    pub canvas: [u32; 2],
    pub log: Vec<String>,
}

/// `TagManager` (class 78): the custom tag names, the layer names and the
/// sorting layers (name, unique id). Sorting layer entries end with a
/// `locked` flag in the players that serialize one; the layout that
/// consumes the object exactly is used, and none when neither does.
fn tag_manager(managers: &SerializedFile) -> (Vec<String>, Vec<String>, Vec<(String, u32)>) {
    let Some(info) = managers.objects.iter().find(|o| o.class_id == 78) else { return Default::default() };
    let Ok(bytes) = managers.bytes(info) else { return Default::default() };
    let mut r = Reader::new(&bytes);
    let read = |r: &mut Reader| -> Option<Vec<String>> {
        let n = r.count(4).ok()?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(r.string().ok()?);
        }
        Some(v)
    };
    let tags = read(&mut r).unwrap_or_default();
    let layers = read(&mut r).unwrap_or_default();
    let tail = &bytes[r.position().min(bytes.len())..];
    let sorting = [true, false].into_iter().find_map(|locked| {
        let mut r = Reader::new(tail);
        let n = r.count(4).ok()?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.string().ok()?;
            let id = r.u32().ok()?;
            if locked {
                r.u8().ok()?;
                r.align().ok()?;
            }
            v.push((name, id));
        }
        (r.remaining() == 0).then_some(v)
    }).unwrap_or_default();
    (tags, layers, sorting)
}

pub(crate) struct Session {
    pub engine: Shared,
    started: u64,
    previous: u64,
    /// Layer ids submitted by the previous presentation.
    presented: Vec<u32>,
    static_world: super::render::static_world::Presentation,
    pub(crate) sound: bind::audio::output::Output,
}

fn initialize(vm: &mut Runtime, c: &Callback) -> Result<()> {
    let name = c.assembly.strip_suffix(".dll").unwrap_or(&c.assembly);
    let ty_name = if c.namespace.is_empty() { c.class.clone() } else { format!("{}.{}", c.namespace, c.class) };
    let id = vm
        .assemblies()
        .find(|(_, a)| a.name == name)
        .map(|(id, _)| id)
        .with_context(|| format!("no such assembly {name}"))?;
    let ty = vm.find_type(id, &ty_name)?;
    let assembly = vm.assembly(id)?;
    let method = assembly
        .type_def(ty.token)?
        .methods
        .iter()
        .map(|&t| assembly.method(t))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|m| m.name == c.method && !m.signature.has_this && m.signature.params.is_empty())
        .map(|m| m.token)
        .context("initializer must be static void with zero arguments")?;
    vm.invoke(MethodHandle::new(id, method), &[])?;
    Ok(())
}

impl Session {
    pub fn start(vm: &mut Runtime, setup: Setup, callbacks: &[Callback], now: u64) -> Result<Self> {
        let mut files = Files::new(setup.storage.clone(), &setup.data_dir, setup.registry);
        let managers_index = files.player_file("globalgamemanagers")?;
        let (tags, layers, sorting_layers) = tag_manager(&files.files[managers_index].file);
        let resources = {
            let f = &files.files[managers_index].file;
            match f.objects.iter().find(|o| o.class_id == class_id::RESOURCE_MANAGER) {
                Some(info) => crate::classes::resource_container_64(&f.bytes(info)?)?
                    .into_iter()
                    .map(|(n, p)| (n.to_ascii_lowercase(), p))
                    .collect(),
                None => Vec::new(),
            }
        };
        let clock = Clock::from_player(&files, managers_index)?;
        let quality = bind::quality::Quality::from_player(&files, managers_index)?;
        let nav_settings = bind::nav_settings::Settings::load(&files, managers_index)?;
        let input = bind::runtime::InputState::load(&files, managers_index)?;
        let engine = Arc::new(Engine {
            world: Mutex::new(World::new()),
            files: Mutex::new(files),
            layouts: Default::default(),
            loaded: Mutex::new(HashMap::new()),
            lifecycle: Mutex::new(lifecycle::Schedule::default()),
            clock: Mutex::new(clock),
            types: Mutex::new(HashMap::new()),
            messages: Mutex::new(Default::default()),
            log: Mutex::new(setup.log),
            tags,
            layers,
            sorting_layers,
            build_scenes: setup.build_scenes,
            data_dir: setup.data_dir,
            unity_version: setup.unity_version,
            natives: Mutex::new((HashMap::new(), 0)),
            screen: Mutex::new(setup.canvas),
            settings: Mutex::new(bind::runtime::Settings { quality, ..Default::default() }),
            input: Mutex::new(input),
            identity: setup.identity,
            ops: Mutex::new((HashMap::new(), 0)),
            collection_memory: Default::default(),
            transform_arrays: Default::default(),
            scene_requests: Mutex::new(Vec::new()),
            bundles: Mutex::new(bind::assets::Bundles {
                resources,
                resource_file: Some(managers_index),
                ..Default::default()
            }),
            storage: setup.storage,
            temp: Mutex::new((0, Vec::new())),
            gfx: Mutex::new(Default::default()),
            msgpack: Default::default(),
            bags: Default::default(),
            fonts: Default::default(),
            player_loop: Default::default(),
            auto: Default::default(),
            command_buffers: Default::default(),
            animators: Default::default(),
            nav_settings: Mutex::new(nav_settings),
            captures: Mutex::default(),
            probes: Default::default(),
            dynamics: Default::default(),
            physics_meshes: Default::default(),
            broadcast_cache: Default::default(),
            web: Default::default(),
            particles: Default::default(),
            attachments: Default::default(),
            audio: Mutex::new(bind::audio::Audio::new()),
        });
        bind::install(vm, &engine);
        if let Some(path) = std::env::var_os("CRYSIRROR_UNITY_ICALL_REPORT") {
            icall_report(vm, std::path::Path::new(&path));
        }
        let e = &*engine;
        let first = e.build_scenes.first().cloned().context("empty build scene list")?;
        let name = first.rsplit('/').next().unwrap_or(&first).trim_end_matches(".unity").to_owned();
        let handle = e.world().map_err(anyhow::Error::from)?.new_scene(&name, &first, 0);
        e.world().map_err(anyhow::Error::from)?.active_scene = handle;
        for c in callbacks.iter().filter(|c| c.phase != 0) {
            initialize(vm, c).with_context(|| format!("Unity startup phase {} {}!{}.{}::{}", c.phase, c.assembly, c.namespace, c.class, c.method))?;
        }
        bind::scenes::load_into(e, vm, 0, handle).context("load the first build scene")?;
        for c in callbacks.iter().filter(|c| c.phase == 0) {
            initialize(vm, c).with_context(|| format!("Unity startup {}!{}.{}::{}", c.assembly, c.namespace, c.class, c.method))?;
        }
        Ok(Self { engine, started: now, previous: now, presented: Vec::new(), static_world: Default::default(), sound: Default::default() })
    }

    pub fn update(&mut self, vm: &mut Runtime, now: u64) -> R<()> {
        let e = &*self.engine;
        {
            let mut c = e.clock.lock().map_err(|_| host("clock"))?;
            c.advance_frame(now.saturating_sub(self.previous), now.saturating_sub(self.started));
        }
        if e.clock()?.frame > 1 {
            bind::collections::expire_temp(e, vm)?;
        }
        e.input()?.update_axes(e.clock()?.unscaled_delta);
        self.previous = now;
        bind::scenes::process_requests(e, vm)?;
        e.complete_deferred(vm)?;
        lifecycle::frame(e, vm)?;
        if let Some(path) = std::env::var_os("CRYSIRROR_CLR_HEAP_REPORT") {
            if e.clock()?.frame % 100 == 0 {
                heap_report(vm, std::path::Path::new(&path));
            }
        }
        bind::jobs::flush(e, vm)?;
        let mut input = e.input()?;
        input.pressed = [false; 3];
        input.released = [false; 3];
        input.keys_down.clear();
        input.keys_up.clear();
        input.scroll = Default::default();
        input.text.clear();
        Ok(())
    }

    /// The frame as an engine layer batch, uploading texture revisions that
    /// changed since they were last presented.
    pub fn present(&mut self, vm: &mut Runtime, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId) -> Result<Option<Vec<u8>>> {
        let e = &*self.engine;
        bind::rendertexture::prune(e, vm)?;
        let frame = super::render::frame(e, vm)?;
        let mut ops = Vec::new();
        let mut ids = Vec::new();
        for (i, (order, rect, color)) in frame.clears.iter().enumerate() {
            let id = 1 + i as u32;
            ids.push(id);
            ops.push(serde_json::json!({"op":"put","layer":{"id":id,"order":[-10000,2 * order],"rect":rect,"paint":{"kind":"solid","color":color}}}));
        }
        let mut report = String::new();
        if super::render::draw_report().is_some() {
            for sky in &frame.skyboxes {
                report.push_str(&format!(
                    "Skybox pending camera={} material={} triangles={} gamma={} sky_textures={:?} cirrus_texture={:?}\n",
                    sky.camera, sky.material, sky.geometry.len(), sky.gamma, sky.sky_textures, sky.cirrus_texture,
                ));
            }
        }
        bind::probes::present(e, host, client)?;
        bind::capture::present(e, vm, host, client)?;
        if let Some(view) = self.static_world.sync(e, vm, host, client, frame.size)? {
            const WORLD_VIEW: u32 = 0x7100_0000;
            ids.push(WORLD_VIEW);
            ops.push(serde_json::json!({"op":"put","layer":{"id":WORLD_VIEW,
                "order":[-10000,2 * view.order + 1],"rect":view.rect,"paint":{"kind":"world_view"}}}));
            if super::render::draw_report().is_some() {
                report.push_str(&format!("WorldView camera={} static_mesh_renderers={} skinned_mesh_renderers={}\n", view.camera, view.renderers-view.skins, view.skins));
            }
        }
        // VideoPlayer camera planes: a far plane draws after the camera's
        // clear (same order, higher id), a near plane after its world view.
        let cameras = bind::camera::cameras(e)?;
        for (i, plane) in bind::video::camera_planes(e, vm)?.into_iter().enumerate() {
            let Some(order) = cameras.iter().position(|&c| c == plane.camera) else { continue };
            let [x, y, width, height] = bind::camera::view(e, plane.camera)?.pixel;
            if !(width > 0. && height > 0.) {
                continue;
            }
            let Some(asset) = texture_path(e, host, client, plane.texture)? else { continue };
            let rect = bind::video::fit([x, frame.size.y - y - height, width, height], plane.size, plane.aspect);
            let id = 0x7200_0000 + i as u32;
            ids.push(id);
            let order = 2 * order as i32 + i32::from(plane.near);
            let alpha = (plane.alpha * 255.).round() as u8;
            ops.push(serde_json::json!({"op":"put","layer":{"id":id,"order":[-10000,order],"rect":rect,"paint":{"kind":"image","asset":asset,"tint":[255,255,255,alpha]}}}));
        }
        for (i, group) in frame.groups.into_iter().enumerate() {
            let mut parts = Vec::with_capacity(group.parts.len());
            for mut dp in group.parts {
                if let Some(l) = &dp.label {
                    report.push_str(&format!("{:?} {l}\n", group.key));
                }
                if let Some(tex) = dp.texture {
                    dp.part.texture = self.texture_path(vm, host, client, tex)?;
                }
                parts.push(dp.part);
            }
            let id = 1000 + i as u32;
            ids.push(id);
            ops.push(serde_json::json!({"op":"put","layer":{
                "id": id, "order": [0, id], "rect": [0.0, 0.0, frame.size.x, frame.size.y],
                "paint": {"kind":"projected_mesh","frame":{"size":[frame.size.x, frame.size.y],"parts":parts}}}}));
        }
        if let Some(path) = super::render::draw_report() {
            let _ = std::fs::write(path, &report);
        }
        for old in std::mem::take(&mut self.presented) {
            if !ids.contains(&old) {
                ops.push(serde_json::json!({"op":"remove","id":old}));
            }
        }
        self.presented = ids;
        let mut retire = std::mem::take(&mut self.engine.gfx()?.retired_uploads).into_iter();
        while let Some(path) = retire.next() {
            if let Err(error) = host.release_image_resource(client, &path) {
                self.engine.gfx()?.retired_uploads.extend(std::iter::once(path).chain(retire));
                return Err(error.into());
            }
        }
        if ops.is_empty() {
            return Ok(None);
        }
        Ok(Some(serde_json::to_vec(&serde_json::json!({"layers": ops}))?))
    }

    fn texture_path(&self, vm: &mut Runtime, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId, id: i32) -> Result<Option<String>> {
        let _ = vm;
        texture_path(&self.engine, host, client, id)
    }

    pub fn take_log(&self) -> Vec<String> {
        let lines = self.engine.log.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default();
        for l in &lines {
            log::warn!("unity: {l}");
        }
        lines
    }
}

/// Memory diagnostic: live managed objects by representation and type.
fn heap_report(vm: &Runtime, path: &std::path::Path) {
    let rows = vm.heap.census();
    let total: usize = rows.iter().map(|r| r.3).sum();
    let mut out = format!("live {} objects, {} payload bytes, Value {} bytes\n", rows.iter().map(|r| r.2).sum::<usize>(), total, std::mem::size_of::<Value>());
    for (kind, ty, n, bytes) in rows.iter().take(60) {
        let name = vm.type_name(ty).unwrap_or_else(|_| format!("{ty:?}"));
        out += &format!("{bytes:>14} {n:>9} {kind} {name}\n");
    }
    let _ = std::fs::write(path, out);
}

/// Coverage diagnostic: every internal call of the loaded UnityEngine
/// modules without a binding, as `Type::name/arity`.
fn icall_report(vm: &Runtime, path: &std::path::Path) {
    let mut lines = Vec::new();
    for (id, asm) in vm.assemblies() {
        if !asm.name.starts_with("UnityEngine") {
            continue;
        }
        for (index, def) in asm.types.iter().enumerate() {
            let token = 0x0200_0001 + index as u32;
            let Ok(type_name) = asm.type_name(token) else { continue };
            let _ = def;
            let Ok(t) = asm.type_def(token) else { continue };
            for &m in &t.methods {
                let Ok(method) = asm.method(m) else { continue };
                // Internal calls: no body, not abstract, not delegate runtime methods.
                if method.body.is_some() || method.flags & 0x0400 != 0 || method.impl_flags & 0x0003 == 0x0003 {
                    continue;
                }
                if method.impl_flags & 0x1000 == 0 {
                    continue;
                }
                let arity = method.signature.params.len();
                if !vm.has_any_binding(&type_name.replace('/', "+"), &method.name, arity, !method.signature.has_this) {
                    lines.push(format!("{type_name}::{}/{arity}", method.name));
                }
            }
        }
        let _ = id;
    }
    lines.sort();
    lines.dedup();
    let _ = std::fs::write(path, lines.join("\n"));
}

/// The uploaded image path of texture `id`, uploading its current pixels
/// when they changed (retired paths are released with the next layers).
pub(crate) fn texture_path(e: &Engine, host: &mut dyn crysirror_core::service::HostServices, client: crysirror_core::state::ClientId, id: i32) -> Result<Option<String>> {
    {
        let gfx = e.gfx()?;
        if let (Some(pixels), Some((rev, path))) = (gfx.textures.get(&id), gfx.uploads.get(&id))
            && pixels.revision == *rev
        {
            return Ok(Some(path.clone()));
        }
    }
    // A zero-size texture has no image to draw.
    let Some(pixels) = bind::material::pixels(e, id)?.filter(|p| p.width > 0 && p.height > 0) else { return Ok(None) };
    let slot = 0x5500_0000u32 ^ (id as u32 & 0x00ff_ffff);
    let path = host.upload_rgba(client, slot, pixels.width, pixels.height, &pixels.rgba)?.relative().to_owned();
    let mut g = e.gfx()?;
    if let Some((_, old)) = g.uploads.insert(id, (pixels.revision, path.clone()))
        && old != path
    {
        g.retired_uploads.insert(old);
    }
    g.retired_uploads.remove(&path);
    Ok(Some(path))
}
