// SPDX-License-Identifier: MPL-2.0
mod win32;

use super::{
    Assets, Event,
    display::{Draw, Frame},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    image_processing::{GlyphImageSpec, ImageProcessState, RgbaImage},
    path::{Mount, VfsPath},
    service::{
        AudioParameters, FontLibrary, Glyph, ImageMetadata, InputFrame, PcmBus, TextMeasurement,
        buttons,
    },
    state::ClientId,
};
use crysirror_image::{
    ImageSurface,
    bitmap::{BitmapRect, BlitOptions, PixelMath, Sampling, StretchOptions},
};
use crysirror_ruby::{Value, Vm, VmError};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SyncSender},
    },
};

struct Bitmap {
    surface: ImageSurface,
    revision: u64,
    frozen: Option<Arc<RgbaImage>>,
}
impl Bitmap {
    fn edit(&mut self) -> &mut ImageSurface {
        self.revision += 1;
        self.frozen = None;
        &mut self.surface
    }
    fn freeze(&mut self, client: ClientId) -> Result<Arc<RgbaImage>> {
        if let Some(image) = &self.frozen {
            return Ok(image.clone());
        }
        let s = &self.surface;
        let image = Arc::new(RgbaImage::new(
            client,
            [s.width, s.height],
            Arc::from(s.rgba.as_slice()),
        )?);
        self.frozen = Some(image.clone());
        Ok(image)
    }
}
pub(super) struct Bridge {
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    pub(super) assets: Assets,
    client: ClientId,
    input: InputFrame,
    rx: Mutex<Receiver<InputFrame>>,
    tx: SyncSender<Event>,
    released: Arc<Mutex<Vec<u32>>>,
    bitmaps: HashMap<u32, Bitmap>,
    next_bitmap: u32,
    pixel_bytes: usize,
    registry: crysirror_win32::registry::Registry,
    win32_events: crysirror_win32::events::Events,
    win32_files: crysirror_win32::files::Files,
    crt_environment: crysirror_win32::environment::NarrowCrt,
    environment: crysirror_win32::environment::Environment<win32::EnvironmentSource>,
    win32_global: crysirror_win32::global_memory::GlobalMemory,
    win32_heaps: crysirror_win32::heap::Heaps,
    win32_memory: crysirror_win32::virtual_memory::AddressSpace,
    win32_clock: crysirror_win32::time::Clock,
    tls: crysirror_win32::kernel::ThreadLocalStorage,
    wininet: crysirror_win32::wininet::Internet,
    kernel: win32::KernelState,
    win32_ui: win32::UiState,
    win32_winmm: crysirror_win32::winmm::Winmm,
    win32_crt: win32::CrtState,
    guest: win32::GuestState,
    win32_dx: win32::DirectX,
    win32_screen: win32::Screen,
    midi_bank: Option<Arc<dyn crysirror_core::service::MidiBankPreparation>>,
    draws: Vec<Draw>,
    has_wave: bool,
    keys: Option<Arc<Mutex<super::keys::Keys>>>,
    /// Buttons of the frame the last Input.update consumed (what GetKeyState reports).
    key_frame: u64,
    meta: Option<Arc<dyn ImageMetadata>>,
    measure: Option<Arc<dyn TextMeasurement>>,
    fonts: Option<Arc<dyn FontLibrary>>,
}
impl Bridge {
    pub(super) fn new(
        client: ClientId,
        assets: Assets,
        input: InputFrame,
        rx: Receiver<InputFrame>,
        tx: SyncSender<Event>,
        meta: Option<Arc<dyn ImageMetadata>>,
        measure: Option<Arc<dyn TextMeasurement>>,
        fonts: Option<Arc<dyn FontLibrary>>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            cancelled,
            client,
            assets,
            input,
            rx: Mutex::new(rx),
            tx,
            released: Default::default(),
            bitmaps: HashMap::new(),
            next_bitmap: 1,
            pixel_bytes: 0,
            registry: Default::default(),
            win32_memory: Default::default(),
            win32_heaps: Default::default(),
            win32_global: Default::default(),
            win32_events: Default::default(),
            win32_files: Default::default(),
            crt_environment: Default::default(),
            environment: win32::initial_environment(),
            win32_clock: Default::default(),
            tls: Default::default(),
            wininet: Default::default(),
            kernel: Default::default(),
            win32_ui: Default::default(),
            win32_winmm: Default::default(),
            win32_crt: Default::default(),
            guest: Default::default(),
            win32_dx: Default::default(),
            win32_screen: Default::default(),
            midi_bank: None,
            draws: Vec::new(),
            has_wave: false,
            keys: None,
            key_frame: 0,
            meta,
            measure,
            fonts,
        }
    }
    fn ensure_local_app_data(&self)->Result<()> {
        let path=VfsPath::new(Mount::Save,"LocalAppData")?;
        let storage=&self.assets.storage;
        match storage.metadata(Mount::Save,path.relative())? {
            Some(info)=>ensure!(info.is_directory,"RGSS LocalAppData is a file"),
            None=>storage.create_directory(&path)?,
        }
        Ok(())
    }
    pub(super) fn check_open(&self) -> Result<()> {
        ensure!(
            !self.cancelled.load(std::sync::atomic::Ordering::Acquire),
            "RGSS session closed"
        );
        Ok(())
    }
    pub(super) fn exchange(&mut self, event: Event) -> Result<()> {
        self.check_open()?;
        self.tx
            .send(event)
            .map_err(|_| anyhow::anyhow!("RGSS session closed"))?;
        let edges = self.input.buttons_pressed;
        self.input = self
            .rx
            .get_mut()
            .map_err(|_| anyhow::anyhow!("RGSS input channel"))?
            .recv()?;
        self.input.buttons_pressed |= edges;
        Ok(())
    }
    fn dispose(&mut self, id: u32) {
        if let Some(b) = self.bitmaps.remove(&id) {
            self.pixel_bytes -= b.surface.rgba.len();
        }
    }
    fn collect(&mut self) -> Result<()> {
        let ids = std::mem::take(
            &mut *self
                .released
                .lock()
                .map_err(|_| anyhow::anyhow!("bitmap finalizer lock"))?,
        );
        for id in ids {
            self.dispose(id);
        }
        Ok(())
    }
    fn bitmap(&mut self, id: u32) -> Result<&mut Bitmap> {
        self.bitmaps.get_mut(&id).context("disposed RGSS bitmap")
    }
    fn insert(&mut self, s: ImageSurface) -> Result<u32> {
        ensure!(
            self.bitmaps.len() < 4096 && self.pixel_bytes + s.rgba.len() <= 128 << 20,
            "RGSS live bitmap budget"
        );
        let id = self.next_bitmap;
        self.next_bitmap = id.checked_add(1).context("bitmap handle exhausted")?;
        self.pixel_bytes += s.rgba.len();
        self.bitmaps.insert(
            id,
            Bitmap {
                surface: s,
                revision: 1,
                frozen: None,
            },
        );
        Ok(id)
    }
    fn draw(&mut self, a: &[Value]) -> Result<()> {
        ensure!(self.draws.len() < 4096, "RGSS sprite limit");
        let id = u32::try_from(int(a, 0)?)?;
        let bitmap = u32::try_from(int(a, 1)?)?;
        let [x, y, sx, sy, sw, sh, cx, cy, cw, ch] = numbers::<10>(a, 2)?.map(i64::from);
        let order = numbers::<2>(a, 12)?;
        let opacity = int(a, 14)?.clamp(0, 255) as u8;
        let b = self.bitmap(bitmap)?;
        let w = i64::from(b.surface.width);
        let h = i64::from(b.surface.height);
        let mut left = 0.max(-sx);
        let mut top = 0.max(-sy);
        let mut right = sw.min(w - sx);
        let mut bottom = sh.min(h - sy);
        let mut style = None;
        // Optional trailing groups after the base style (30 values): six wave
        // fields, then four viewport-tone fields.
        let extra = a.len().saturating_sub(30);
        let wave_fields = matches!(extra, 6 | 10);
        let viewport_tone = matches!(extra, 4 | 10).then_some(a.len() - 4);
        if a.len() > 15 {
            let mut fields = paint_style(a, 21, viewport_tone)?;
            let scale_x = float(a, 17)?;
            let scale_y = float(a, 18)?;
            let angle = -float(a, 19)?.to_radians();
            let mirror = int(a, 20)? != 0;
            if scale_x == 0. || scale_y == 0. {
                return Ok(());
            }
            fields["viewport_clip"] = serde_json::json!([cx, cy, cw, ch]);
            fields["transform"] = serde_json::json!({"pivot_x":i64::from(int(a,15)?)-left,"pivot_y":i64::from(int(a,16)?)-top,"scale_x":if mirror{-scale_x}else{scale_x},"scale_y":scale_y,"rotate":angle});
            style = Some(fields);
        } else {
            left = left.max(cx - x);
            top = top.max(cy - y);
            right = right.min(cx + cw - x);
            bottom = bottom.min(cy + ch - y);
        }
        if right <= left || bottom <= top || opacity == 0 {
            return Ok(());
        }
        let rect = [
            (x + left) as i32,
            (y + top) as i32,
            (right - left) as i32,
            (bottom - top) as i32,
        ];
        let uv = [
            (sx + left) as f32 / w as f32,
            (sy + top) as f32 / h as f32,
            (sx + right) as f32 / w as f32,
            (sy + bottom) as f32 / h as f32,
        ];
        let client = self.client;
        let b = self.bitmap(bitmap)?;
        let version = b.revision;
        let pixels = b.freeze(client)?;
        let draw = Draw { extra: Vec::new(),
            id,
            bitmap,
            version,
            pixels,
            rect,
            uv,
            order,
            opacity,
            style,
        };
        if wave_fields {
            let full_height = int(a, 34)?;
            let part_y = int(a, 35)?;
            let pivot = [int(a, 15)?, int(a, 16)?.saturating_add(part_y)];
            let anchor = [
                (x + i64::from(pivot[0])) as i32,
                (y + i64::from(pivot[1]) - i64::from(part_y)) as i32,
            ];
            let wave = super::wave::Wave {
                amplitude: int(a, 30)?,
                wavelength: int(a, 31)?,
                phase: f64::from(float(a, 32)?),
                canvas_height: int(a, 33)?,
                full_height,
                part_y: part_y.saturating_add(top as i32),
                source_width: sw as i32,
                anchor,
                pivot,
                scale: [
                    f64::from(float(a, 17)?) * if int(a, 20)? != 0 { -1. } else { 1. },
                    f64::from(float(a, 18)?),
                ],
                degrees: f64::from(float(a, 19)?),
                clip: [cx as i32, cy as i32, cw as i32, ch as i32],
            };
            self.has_wave = true;
            wave.emit(draw, &mut self.draws)?;
        } else {
            self.draws.push(draw);
        }
        Ok(())
    }
}
pub(super) fn state(vm: &mut Vm) -> Result<&mut Bridge> {
    vm.host_state_mut::<Bridge>().context("missing RGSS host")
}
fn int(a: &[Value], i: usize) -> Result<i32> {
    match a.get(i) {
        Some(Value::Int(v)) => Ok(i32::try_from(*v)?),
        Some(Value::Float(v))
            if v.is_finite() && *v >= f64::from(i32::MIN) && *v <= f64::from(i32::MAX) =>
        {
            Ok(*v as i32)
        }
        _ => bail!("RGSS integer argument {i}"),
    }
}
fn float(a: &[Value], i: usize) -> Result<f32> {
    let n = match a.get(i) {
        Some(Value::Float(f)) => *f,
        Some(Value::Int(n)) => *n as f64,
        _ => bail!("expected real RGSS argument {i}"),
    };
    ensure!(n.is_finite() && n.abs() <= 1e9, "RGSS number out of range");
    Ok(n as f32)
}
/// Sprite blend and filter. RGSS applies tone (gray, then add) and then the
/// color mix, and a viewport's tone after both; `viewport_tone` is the index of
/// that second tone. Each stage is p -> alpha*p + beta*luma(p) + d, so the
/// stages compose into the shared filter's one stage (mono, color rate, add),
/// without the 8-bit clamp RGSS applies between the sprite and its viewport.
fn paint_style(a: &[Value], i: usize, viewport_tone: Option<usize>) -> Result<serde_json::Value> {
    let blend = match int(a, i)? {
        0 => "normal",
        1 => "add",
        2 => "subtract",
        v => bail!("invalid sprite blend mode {v}"),
    };
    let mut style = serde_json::json!({"blend":blend});
    let t = numbers::<4>(a, i + 1)?.map(|v| v as f32 / 255.0);
    let c = numbers::<4>(a, i + 5)?.map(|v| v as f32 / 255.0);
    let v = match viewport_tone {
        Some(at) => numbers::<4>(a, at)?.map(|v| v as f32 / 255.0),
        None => [0.; 4],
    };
    if t == [0.; 4] && c[3] == 0. && v == [0.; 4] {
        return Ok(style);
    }
    const W: [f32; 3] = [0.299, 0.587, 0.114];
    // stage: (alpha, beta, d) with p -> alpha p + beta L p + d
    let stage = |m: f32, add: [f32; 3], rate: f32, color: [f32; 3]| {
        let keep = 1. - rate;
        (keep * (1. - m), keep * m, std::array::from_fn::<f32, 3, _>(|k| keep * add[k] + rate * color[k]))
    };
    let (a1, b1, d1) = stage(t[3], [t[0], t[1], t[2]], c[3], [c[0], c[1], c[2]]);
    let (a2, b2, d2) = stage(v[3], [v[0], v[1], v[2]], 0., [0.; 3]);
    let luma_d1: f32 = (0..3).map(|k| W[k] * d1[k]).sum();
    let (alpha, beta) = (a2 * a1, a2 * b1 + b2 * (a1 + b1));
    let d: [f32; 3] = std::array::from_fn(|k| a2 * d1[k] + b2 * luma_d1 + d2[k]);
    // as mono -> color rate -> add: (1 - rate) = alpha + beta, mono = beta / (alpha + beta);
    // the positive part of d goes into the color target where it fits.
    let keep = (alpha + beta).clamp(0., 1.);
    let rate = 1. - keep;
    let mono = if keep > 0. { (beta / keep).clamp(0., 1.) } else { 0. };
    let color: [f32; 3] = std::array::from_fn(|k| if rate > 0. { (d[k] / rate).clamp(0., 1.) } else { 0. });
    let add: [f32; 3] = std::array::from_fn(|k| (d[k] - rate * color[k]).clamp(-1., 1.));
    style["filter"] = serde_json::json!({"mono":mono,"add":add,"luma_weights":W,"color":color,"color_rate":rate});
    Ok(style)
}
fn numbers<const N: usize>(a: &[Value], start: usize) -> Result<[i32; N]> {
    let mut result = [0; N];
    for (i, n) in result.iter_mut().enumerate() {
        *n = int(a, start + i)?;
    }
    Ok(result)
}
fn string(vm: &Vm, a: &[Value], i: usize) -> Result<String> {
    let b = vm
        .str_bytes(*a.get(i).context("string argument")?)
        .context("expected RGSS string")?;
    if let Ok(s) = std::str::from_utf8(b) {
        Ok(s.to_owned())
    } else {
        let (s, invalid) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(b);
        ensure!(!invalid, "invalid RGSS text encoding");
        Ok(s.into_owned())
    }
}
fn ints(vm: &mut Vm, values: &[i32]) -> Value {
    vm.ary_new(values.iter().map(|&i| Value::Int(i.into())).collect())
}
fn rect(a: &[Value], i: usize) -> Result<BitmapRect> {
    let [x, y, w, h] = numbers(a, i)?;
    Ok(BitmapRect::new(x, y, w.max(0) as u32, h.max(0) as u32))
}
fn color(a: &[Value], i: usize) -> Result<[u8; 4]> {
    Ok(numbers(a, i)?.map(|v| v.clamp(0, 255) as u8))
}
fn dispatch(vm: &mut Vm, op: &str, a: &[Value]) -> Result<Value> {
    let id = || -> Result<u32> { Ok(int(a, 0)?.try_into()?) };
    state(vm)?.collect()?;
    match op {
        "win32_directories" | "win32_profile" | "win32_events" | "win32_files" | "win32_environment" | "win32_heap" | "win32_memory" | "win32_registry" | "win32_system" | "win32_call" | "win32_resolve" | "win32_internet" => win32::invoke(vm, op, a),
        "class_name" => {
            let name = vm.class_name(vm.real_class_of(*a.first().context("class receiver")?));
            Ok(vm.str_new(name.as_bytes()))
        }
        "plane" => {
            let id = id()?;
            let bitmap = u32::try_from(int(a, 1)?)?;
            let rect = numbers::<4>(a, 2)?;
            let order = numbers::<2>(a, 10)?;
            let opacity = int(a, 12)?.clamp(0, 255) as u8;
            let mut style = paint_style(a, 13, (a.len() >= 26).then_some(22))?;
            style["sampling"] = serde_json::json!({"address_u":"repeat","address_v":"repeat"});
            let b = state(vm)?;
            ensure!(b.draws.len() < 4096, "RGSS plane limit");
            let client = b.client;
            let image = b.bitmap(bitmap)?;
            let width = image.surface.width as f32 * float(a, 8)?;
            let height = image.surface.height as f32 * float(a, 9)?;
            ensure!(width > 0. && height > 0., "invalid plane scale");
            let u = float(a, 6)?.rem_euclid(width) / width;
            let v = float(a, 7)?.rem_euclid(height) / height;
            let uv = [
                u,
                v,
                u + rect[2] as f32 / width,
                v + rect[3] as f32 / height,
            ];
            let version = image.revision;
            let pixels = image.freeze(client)?;
            b.draws.push(Draw { extra: Vec::new(),
                id,
                bitmap,
                version,
                pixels,
                rect,
                uv,
                order,
                opacity,
                style: Some(style),
            });
            Ok(Value::Nil)
        }
        "clock_reset" => {
            state(vm)?.exchange(Event::ResetFrameClock)?;
            Ok(Value::Nil)
        }
        "resize" => {
            let [w, h] = numbers(a, 0)?;
            ensure!(
                (1..=640).contains(&w) && (1..=480).contains(&h),
                "RGSS screen bounds"
            );
            state(vm)?.exchange(Event::Resize([w as u32, h as u32]))?;
            Ok(Value::Nil)
        }
        "fullscreen" => {
            state(vm)?.exchange(Event::ToggleFullscreen)?;
            Ok(Value::Nil)
        }
        "entries" => {
            let requested = string(vm, a, 0)?;
            let dir = state(vm)?.win32_files.relative_directory(if requested.is_empty() { "." } else { &requested })
                .map_err(|code| anyhow::anyhow!("directory path error {code}"))?;
            let storage = state(vm)?.assets.storage.clone();
            let mut names = std::collections::BTreeSet::new();
            for mount in [Mount::Asset, Mount::Save] {
                names.extend(storage.list(mount, &dir)?);
            }
            let list = names
                .into_iter()
                .map(|n| vm.str_new(n.as_bytes()))
                .collect();
            Ok(vm.ary_new(list))
        }
        "new_bitmap" => {
            let [w, h] = numbers(a, 0)?;
            let bytes = crysirror_image::rgba_len(w.try_into()?, h.try_into()?)?;
            ensure!(
                state(vm)?.pixel_bytes + bytes <= 128 << 20,
                "RGSS bitmap budget"
            );
            let b = ImageSurface::filled(w as u32, h as u32, [0; 4])?;
            Ok(Value::Int(state(vm)?.insert(b)?.into()))
        }
        "load_bitmap" => {
            let name = string(vm, a, 0)?;
            let assets = &state(vm)?.assets;
            let saved = VfsPath::new(Mount::Save, &name.replace('\\', "/"))?;
            let path = if assets.storage.exists(&saved) {
                saved
            } else {
                assets.resolve(&name, &[".png", ".jpg", ".jpeg", ".bmp"])?
            };
            let data = assets.read(&path, 64 << 20)?;
            if let Some([w, h]) = crysirror_image::encoded_dimensions_hint(&data) {
                let len = crysirror_image::rgba_len(w, h)?;
                ensure!(
                    state(vm)?.pixel_bytes + len <= 128 << 20,
                    "RGSS decoded bitmap budget"
                );
            }
            let image = crysirror_image::decode_standard(&data)?;
            let [w, h] = [image.width as i32, image.height as i32];
            let id = state(vm)?.insert(image)?;
            Ok(ints(vm, &[id as i32, w, h]))
        }
        "screenshot" => {
            let [x, y, w, h] = numbers::<4>(a, 1)?;
            let target = VfsPath::new(Mount::Save, &string(vm, a, 5)?.replace('\\', "/"))?;
            let format = int(a, 6)?;
            let bridge = state(vm)?;
            let src = &bridge.bitmap(id()?)?.surface;
            ensure!(
                x >= 0
                    && y >= 0
                    && w > 0
                    && h > 0
                    && i64::from(x) + i64::from(w) <= i64::from(src.width)
                    && i64::from(y) + i64::from(h) <= i64::from(src.height),
                "screenshot rectangle outside game window"
            );
            let mut dst = ImageSurface::filled(w as u32, h as u32, [0; 4])?;
            for row in 0..h as usize {
                let offset = ((y as usize + row) * src.width as usize + x as usize) * 4;
                let bytes = w as usize * 4;
                dst.rgba[row * bytes..(row + 1) * bytes]
                    .copy_from_slice(&src.rgba[offset..offset + bytes]);
            }
            let data = match format {
                0 => crysirror_image::bmp_encode::encode_bmp(
                    dst.width,
                    dst.height,
                    &dst.rgba,
                    crysirror_image::bmp_encode::BmpDepth::Bgr24,
                )?,
                1 => crysirror_image::encode_jpeg(&dst, 90)?,
                2 => crysirror_image::encode_png(&dst)?,
                _ => bail!("unknown RGSS screenshot format {format}"),
            };
            bridge.assets.storage.write_atomic(&target, &data)?;
            Ok(Value::Nil)
        }
        "local_app_data" => {
            state(vm)?.ensure_local_app_data()?;
            Ok(vm.str_new(b"LocalAppData"))
        }
        "rename" | "mkdir" | "unlink" => {
            let name = string(vm, a, 0)?;
            let path = state(vm)?.win32_files.disk_name(&name).map_err(|code| anyhow::anyhow!("file path error {code}"))?;
            let dest = if op == "rename" {
                let dest = string(vm, a, 1)?;
                Some(state(vm)?.win32_files.disk_name(&dest).map_err(|code| anyhow::anyhow!("destination path error {code}"))?)
            } else {
                None
            };
            let storage = &state(vm)?.assets.storage;
            if let Some(dest) = dest {
                storage.rename_replace(&path, &dest)?
            } else if op == "mkdir" {
                storage.create_directory(&path)?
            } else {
                storage.remove(&path)?
            }
            Ok(Value::Nil)
        }
        "invert_rule" => {
            let surface = state(vm)?.bitmap(id()?)?.edit();
            for px in surface.rgba.chunks_exact_mut(4) {
                px[0] = 255 - px[0];
                px[3] = 255;
            }
            Ok(Value::Nil)
        }
        "gradient" => {
            use crysirror_image::linear_gradient::{LinearGradientByte, LinearGradientSample};
            let r = rect(a, 1)?;
            if r.width == 0 || r.height == 0 {
                return Ok(Value::Nil);
            }
            let spec = LinearGradientByte {
                vertical: int(a, 13)? != 0,
                start: color(a, 5)?,
                end: color(a, 9)?,
                write_mask: [true; 4],
                sample: LinearGradientSample::CenterRound,
            };
            let b = state(vm)?;
            let bytes = crysirror_image::rgba_len(r.width, r.height)?;
            ensure!(
                b.pixel_bytes + bytes * 2 <= 128 << 20,
                "RGSS gradient bitmap budget"
            );
            let src = spec.apply(
                &ImageSurface::filled(r.width, r.height, [0; 4])?,
                &|| Ok(()),
            )?;
            b.bitmap(id()?)?.edit().blit(
                &src,
                BlitOptions {
                    source_rect: BitmapRect::new(0, 0, r.width, r.height),
                    destination: [r.x, r.y],
                    mode: PixelMath::Copy,
                    opacity: 255,
                    color_key: None,
                },
            )?;
            Ok(Value::Nil)
        }
        "vk" => {
            let vk = u32::try_from(int(a, 0)?)?;
            ensure!(vk <= 255, "virtual-key code");
            let asynchronous = int(a, 1)? != 0;
            let b = state(vm)?;
            let frame = b.key_frame;
            if b.keys.is_none() {
                let (reply, result) = std::sync::mpsc::sync_channel(1);
                b.exchange(Event::WatchKeys(reply))?;
                b.keys = Some(result.recv()?);
            }
            let mut keys = b
                .keys
                .as_ref()
                .context("RGSS keyboard observation")?
                .lock()
                .map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?;
            keys.sync(frame);
            let state = keys.read(vk, asynchronous);
            Ok(Value::Int(state))
        }
        "setup_midi" => {
            let b = state(vm)?;
            if b.midi_bank.is_none() {
                let (reply, result) = std::sync::mpsc::sync_channel(1);
                b.exchange(Event::MidiBank(reply))?;
                let bank = result.recv()?;
                bank.prepare()?;
                b.midi_bank = Some(bank);
            }
            Ok(Value::Nil)
        }
        "movie" => {
            let name = string(vm, a, 0)?;
            let canvas = [u32::try_from(int(a, 1)?)?, u32::try_from(int(a, 2)?)?];
            let b = state(vm)?;
            let path = b.assets.resolve(&name, &[".ogv"])?;
            b.exchange(Event::Movie(path, canvas))?;
            Ok(Value::Nil)
        }
        "audio_position" => {
            let (reply, result) = std::sync::mpsc::sync_channel(1);
            state(vm)?.exchange(Event::AudioPosition(id()?, reply))?;
            Ok(Value::Int(result.recv()?))
        }
        "directory" => {
            let name = string(vm, a, 0)?;
            let b = state(vm)?;
            Ok(Value::bool(b.win32_files.is_directory(b.assets.storage.as_ref(), &name)))
        }
        "mtime" => {
            let name = string(vm, a, 0)?;
            let b = state(vm)?;
            let relative = b.win32_files.relative_directory(&name)
                .map_err(|code| anyhow::anyhow!("file path error {code}"))?;
            for mount in [Mount::Save, Mount::Asset] {
                if let Some(info) = b.assets.storage.metadata(mount, &relative)? {
                    return Ok(Value::Int(info.modified_ms.context("no RGSS file modification time")?));
                }
            }
            bail!("no RGSS file modification time")
        }
        "radial_blur" => {
            let angle = int(a, 1)?.clamp(0, 360) as u16;
            let samples = int(a, 2)?.clamp(2, 100) as u8;
            let b = state(vm)?;
            let cancelled = b.cancelled.clone();
            let bitmap = b.bitmap(id()?)?;
            let result =
                crysirror_image::rotational_blur::apply(&bitmap.surface, angle, samples, &|| {
                    ensure!(
                        !cancelled.load(std::sync::atomic::Ordering::Acquire),
                        "RGSS session closed"
                    );
                    Ok(())
                })?;
            *bitmap.edit() = result;
            Ok(Value::Nil)
        }
        "blur" => {
            use crysirror_image::box_blur_span::BoxBlurSpan;
            let bitmap = state(vm)?.bitmap(id()?)?;
            let pass = BoxBlurSpan {
                vertical: false,
                before: 1,
                after: 2,
            };
            let horizontal = pass.apply(&bitmap.surface, &|| Ok(()))?;
            *bitmap.edit() = BoxBlurSpan {
                vertical: true,
                ..pass
            }
            .apply(&horizontal, &|| Ok(()))?;
            Ok(Value::Nil)
        }
        "dispose" => {
            state(vm)?.dispose(id()?);
            Ok(Value::Nil)
        }
        "bitmap_guard" => {
            let handle = id()?;
            state(vm)?.bitmap(handle)?;
            Ok(vm.data_new(vm.core.object, 1, handle.into()))
        }
        "copy_bitmap" => {
            let b = state(vm)?;
            let used = b.pixel_bytes;
            let source = &b.bitmap(id()?)?.surface;
            ensure!(
                used + source.rgba.len() <= 128 << 20,
                "RGSS bitmap copy budget"
            );
            let copy = source.clone();
            Ok(Value::Int(b.insert(copy)?.into()))
        }
        "fill" => {
            let r = rect(a, 1)?;
            let c = color(a, 5)?;
            state(vm)?.bitmap(id()?)?.edit().fill_rect(r, c)?;
            Ok(Value::Nil)
        }
        "pixel" => {
            let [x, y] = numbers(a, 1)?;
            let s = &state(vm)?.bitmap(id()?)?.surface;
            let c = if x >= 0 && y >= 0 && (x as u32) < s.width && (y as u32) < s.height {
                let i = (y as usize * s.width as usize + x as usize) * 4;
                std::array::from_fn(|n| i32::from(s.rgba[i + n]))
            } else {
                [0; 4]
            };
            Ok(ints(vm, &c))
        }
        "blt" => {
            let dst = id()?;
            let src = int(a, 3)? as u32;
            let pos = numbers(a, 1)?;
            let r = rect(a, 4)?;
            let options = BlitOptions {
                source_rect: r,
                destination: pos,
                opacity: int(a, 8)?.clamp(0, 255) as u8,
                mode: PixelMath::SourceOver,
                color_key: None,
            };
            let b = state(vm)?;
            if dst == src {
                let bmp = b.bitmap(dst)?;
                let copy = bmp.surface.clone();
                bmp.edit().blit(&copy, options)?;
            } else {
                let [Some(to), Some(from)] = b.bitmaps.get_disjoint_mut([&dst, &src]) else {
                    bail!("disposed RGSS blit source or destination")
                };
                to.edit().blit(&from.surface, options)?;
            }
            Ok(Value::Nil)
        }
        "stretch" => {
            let dst = id()?;
            let src = u32::try_from(int(a, 5)?)?;
            let options = StretchOptions {
                destination: rect(a, 1)?,
                source_rect: rect(a, 6)?,
                opacity: int(a, 10)?.clamp(0, 255) as u8,
                mode: PixelMath::SourceOver,
                color_key: None,
                sampling: Sampling::Nearest,
            };
            let b = state(vm)?;
            if dst == src {
                let bmp = b.bitmap(dst)?;
                let copy = bmp.surface.clone();
                bmp.edit().stretch_blit(&copy, options)?
            } else {
                let [Some(to), Some(from)] = b.bitmaps.get_disjoint_mut([&dst, &src]) else {
                    bail!("disposed RGSS bitmap")
                };
                to.edit().stretch_blit(&from.surface, options)?
            }
            Ok(Value::Nil)
        }
        "window_tone" => {
            let [r, g, b, gray] = numbers::<4>(a, 1)?;
            let mut matrix = [[0.; 5]; 4];
            let fraction = gray as f32 / 255.;
            for (row, offset) in [r, g, b].into_iter().enumerate() {
                for (col, weight) in [0.299, 0.587, 0.114].into_iter().enumerate() {
                    matrix[row][col] = fraction * weight;
                }
                matrix[row][row] += 1. - fraction;
                matrix[row][4] = offset as f32 / 255.;
            }
            matrix[3][3] = 1.;
            let image = state(vm)?.bitmap(id()?)?.edit();
            let (w, h) = (image.width as usize, image.height as usize);
            let copy = image.rgba.clone();
            use crysirror_image::fixed_raster::{Px, PxMut, color_matrix};
            color_matrix(
                &Px { data: &copy, w, h },
                &mut PxMut {
                    data: &mut image.rgba,
                    w,
                    h,
                },
                &matrix,
            )?;
            Ok(Value::Nil)
        }
        "hue" => {
            let hue = int(a, 1)?;
            let bitmap = state(vm)?.bitmap(id()?)?;
            if hue % 360 != 0 {
                crysirror_image::integer_color::rotate_hue_degrees(bitmap.edit(), hue);
            }
            Ok(Value::Nil)
        }
        "revision" => Ok(Value::Int(state(vm)?.bitmap(id()?)?.revision as i64)),
        "draw" => {
            state(vm)?.draw(a)?;
            Ok(Value::Nil)
        }
        "frame" | "freeze" | "snapshot" => {
            let rate = int(a, 0)?;
            ensure!((1..=240).contains(&rate), "RGSS frame rate");
            let mut scene = vm.global_get("$scene");
            if scene.is_nil() {
                let name = vm.intern("SceneManager");
                if let Some(manager) = vm.const_get(vm.core.object, name).and_then(|v| v.obj()) {
                    scene = vm.ivar_get(manager, "@scene");
                }
            }
            let battle_phase = scene.obj().and_then(|o| match vm.ivar_get(o, "@phase") {
                Value::Int(n) => Some(n),
                _ => None,
            });
            let scene = scene.obj().map(|_| vm.class_name(vm.class_of(scene)));
            let guest_int = |global: &str, field: &str| match vm
                .global_get(global)
                .obj()
                .map(|v| vm.ivar_get(v, field))
            {
                Some(Value::Int(n)) => Some(n),
                _ => None,
            };
            let location = super::Location {
                battle_phase,
                party_gold: guest_int("$game_party", "@gold"),
                scene,
                map: guest_int("$game_map", "@map_id"),
                x: guest_int("$game_player", "@x"),
                y: guest_int("$game_player", "@y"),
            };
            let b = state(vm)?;
            let rule = if a.len() > 5 {
                let id = u32::try_from(int(a, 5)?)?;
                let client = b.client;
                Some(super::display::RuleFrame {
                    id,
                    pixels: b.bitmap(id)?.freeze(client)?,
                    progress: float(a, 6)?,
                    vague: u16::try_from(int(a, 7)?)?,
                })
            } else {
                None
            };
            if std::mem::take(&mut b.has_wave) {
                // A single transformed sprite can now occupy several clipped
                // layers. Preserve creation order at equal z for *all* draws.
                for (index, draw) in b.draws.iter_mut().enumerate() {
                    draw.id = 1 + u32::try_from(index)?;
                }
            }
            let mut f = Frame {
                rule,
                size: [u32::try_from(int(a, 1)?)?, u32::try_from(int(a, 2)?)?],
                freeze: op == "freeze",
                frozen_alpha: u8::try_from(int(a, 3)?)?,
                brightness: u8::try_from(int(a, 4)?)?,
                rate: rate as u32,
                draws: std::mem::take(&mut b.draws),
            };
            b.win32_ui.canvas = f.size;
            if op == "snapshot" {
                let [w, h] = f.size;
                let len = crysirror_image::rgba_len(w, h)?;
                ensure!(
                    b.bitmaps.len() < 4096 && len + b.pixel_bytes <= 128 << 20,
                    "RGSS snapshot bitmap budget"
                );
                let (reply, result) = std::sync::mpsc::sync_channel(1);
                b.exchange(Event::Snapshot(f, reply))?;
                let image = result.recv()?;
                ensure!(
                    image.client() == b.client && image.size() == [w, h],
                    "invalid RGSS snapshot"
                );
                let id = b.insert(ImageSurface {
                    width: w,
                    height: h,
                    rgba: image.rgba().to_vec(),
                })?;
                return Ok(ints(vm, &[id as i32, w as i32, h as i32]));
            }
            if op != "freeze" {
                win32::screen_frame(b, &mut f, &location)?;
            }
            b.exchange(Event::Frame(f, location))?;
            if op != "freeze" {
                win32::screen_sync(vm)?;
            }
            // Guest threads run between presented frames.
            win32::run_guest_threads(vm)?;
            run_ruby_threads(vm)?;
            Ok(Value::Nil)
        }
        "input" => {
            let input = &mut state(vm)?.input;
            let mapping = [
                (2, buttons::DOWN),
                (4, buttons::LEFT),
                (6, buttons::RIGHT),
                (8, buttons::UP),
                (11, buttons::SHIFT),
                (12, buttons::ESCAPE),
                (13, buttons::ENTER | buttons::SPACE | buttons::KEY_Z),
                (14, buttons::KEY_A),
                (15, buttons::KEY_S),
                (16, buttons::KEY_D),
                (17, buttons::KEY_Q | buttons::PAGE_UP),
                (18, buttons::KEY_W | buttons::PAGE_DOWN),
                (21, buttons::SHIFT),
                (22, buttons::CTRL),
                (23, buttons::ALT),
                (25, buttons::F5),
                (26, buttons::F6),
                (27, buttons::F7),
                (28, buttons::F8),
                (29, buttons::F9),
            ];
            let mask = |raw: u64| {
                mapping.iter().fold(
                    0i32,
                    |v, (code, keys)| if raw & keys != 0 { v | 1 << code } else { v },
                )
            };
            let raw_down = input.buttons_down;
            let down = mask(raw_down);
            let edges = mask(std::mem::take(&mut input.buttons_pressed));
            state(vm)?.key_frame = raw_down;
            Ok(ints(vm, &[down, edges]))
        }
        "read" | "exists" | "write" => {
            let name = string(vm, a, 0)?.replace('\\', "/");
            let b = state(vm)?;
            let path = match b.win32_files.disk_name(&name) {
                Ok(path) => path,
                Err(_) if op == "exists" => {
                    return Ok(Value::bool(b.win32_files.is_directory(b.assets.storage.as_ref(), &name)));
                }
                Err(code) => bail!("file path error {code}"),
            };
            let assets = &b.assets;
            let is_save = assets.storage.exists(&path);
            if op == "exists" {
                return Ok(Value::bool(is_save || assets.resolve(path.relative(), &[]).is_ok()
                    || b.win32_files.is_directory(assets.storage.as_ref(), &name)));
            }
            if op == "write" {
                let storage = assets.storage.clone();
                let bytes = vm
                    .str_bytes(*a.get(1).context("save bytes")?)
                    .context("expected byte string")?;
                ensure!(bytes.len() <= 32 << 20, "RGSS save limit");
                storage.write_atomic(&path, bytes)?;
                return Ok(Value::Nil);
            }
            let path = if is_save {
                path
            } else {
                assets.resolve(path.relative(), &[])?
            };
            let data = assets.read(&path, 32 << 20)?;
            let s = vm.str_new(&data);
            vm.str_set_binary(s, true);
            Ok(s)
        }
        "ascii" | "valid" => {
            let s = vm
                .str_bytes(*a.first().context("string")?)
                .context("expected string")?;
            let valid = if op == "ascii" {
                s.is_ascii()
            } else {
                match string(vm, a, 1)?.as_str() {
                    "ASCII-8BIT" => true,
                    "US-ASCII" => s.is_ascii(),
                    "UTF-8" => std::str::from_utf8(s).is_ok(),
                    _ => bail!("unsupported RGSS encoding"),
                }
            };
            Ok(Value::bool(valid))
        }
        "us_ascii" => {
            let obj = a.first().and_then(|v| v.obj()).context("expected string")?;
            if let Some(flag) = a.get(1) {
                vm.ivar_set(obj, "__rgss_us_ascii", *flag);
            }
            Ok(Value::bool(vm.ivar_get(obj, "__rgss_us_ascii").truthy()))
        }
        "binary" => {
            let v = *a.first().context("string")?;
            if let Some(flag) = a.get(1) {
                vm.str_set_binary(v, flag.truthy());
            }
            Ok(Value::bool(vm.str_binary(v)))
        }
        "audio" => {
            let channel = id()?;
            let name = string(vm, a, 1)?;
            let gain = int(a, 2)?.clamp(0, 100) as f32 / 100.;
            let rate = int(a, 3)?.clamp(50, 150) as f32 / 100.;
            let start_ms = u64::try_from(int(a, 4)?)?;
            let b = state(vm)?;
            let path = b
                .assets
                .resolve(&name, &[".ogg", ".wav", ".mp3", ".mid", ".wma"])?;
            b.exchange(Event::Sound(super::sound::Action::Play {
                channel,
                path,
                params: AudioParameters {
                    gain,
                    rate,
                    start_ms,
                    looping: channel < 2,
                    bus: if channel == 0 {
                        PcmBus::Music
                    } else {
                        PcmBus::Sfx
                    },
                    ..Default::default()
                },
            }))?;
            Ok(Value::Nil)
        }
        "stop" => {
            let channel = id()?;
            let fade_ms = int(a, 1)?.max(0) as f32;
            state(vm)?.exchange(Event::Sound(super::sound::Action::Stop {
                channel,
                fade_ms,
            }))?;
            Ok(Value::Nil)
        }
        "font_exists" => {
            let name = string(vm, a, 0)?;
            let exists = !name.is_empty()
                && state(vm)?
                    .fonts
                    .as_ref()
                    .context("host font library")?
                    .resolve_alias(&name)?
                    .is_some();
            Ok(Value::bool(exists))
        }
        "text" | "measure" => text(vm, op, a),
        _ => bail!("unknown RGSS host operation {op}"),
    }
}
fn text(vm: &mut Vm, op: &str, a: &[Value]) -> Result<Value> {
    let text = string(vm, a, 0)?;
    let candidates = vm
        .ary_vals(a[1])
        .context("expected RGSS font family list")?;
    let names: Vec<_> = (0..candidates.len())
        .map(|i| string(vm, &candidates, i))
        .collect::<Result<_>>()?;
    let style_at = if op == "measure" { 3 } else { 13 };
    let mut bold = int(a, style_at)? != 0;
    let mut italic = int(a, style_at + 1)? != 0;
    let size = u16::try_from(int(a, 2)?)?;
    ensure!(
        (1..=256).contains(&size) && text.len() <= 65536,
        "RGSS text size"
    );
    let b = state(vm)?;
    let fonts = b.fonts.as_ref().context("host font library")?;
    let mut alias = "default".to_owned();
    for name in names.iter().filter(|s| !s.is_empty()) {
        if let Some(regular) = fonts.resolve_alias(name)? {
            alias = regular;
            let suffix = match (bold, italic) {
                (true, true) => " Bold Italic",
                (true, false) => " Bold",
                (false, true) => " Italic",
                _ => "",
            };
            if !suffix.is_empty()
                && let Some(face) = fonts.resolve_alias(&format!("{name}{suffix}"))?
            {
                alias = face;
            }
            break;
        }
    }
    if let Some(face) = fonts.face_style(&alias)? {
        bold &= face.weight < 700;
        italic &= !face.italic;
    }
    let measure = b.measure.as_ref().context("host text measurement")?;
    let extent = measure.measure_simple(&alias, size as f32, &text)?;
    if op == "measure" {
        return Ok(ints(
            vm,
            &[
                extent.advance.ceil() as i32,
                if text.is_empty() {
                    0
                } else {
                    extent.line_height.ceil() as i32
                },
            ],
        ));
    }
    let id = int(a, 3)? as u32;
    let r = rect(a, 4)?;
    let align = int(a, 8)?;
    let c = color(a, 9)?;
    if r.width == 0 || r.height == 0 || text.is_empty() {
        return Ok(Value::Nil);
    }
    crysirror_image::rgba_len(r.width, r.height)?;
    // RGSS squeezes from the left edge down to half width. Anything
    // beyond twice the destination width gets clipped even for right align.
    let layout_width = r
        .width
        .max((extent.advance.ceil() as u32).min(r.width.saturating_mul(2)));
    crysirror_image::rgba_len(layout_width, r.height)?;
    let gap = (r.width as f32 - extent.advance).max(0.);
    let x = match align {
        0 => 0.,
        1 => gap * 0.5,
        2 => gap,
        _ => bail!("text alignment"),
    };
    let y = ((r.height as f32 - extent.line_height) * 0.5).max(0.);
    let mut glyphs = Vec::new();
    for p in measure.position_simple(&alias, size, &text)? {
        glyphs.push(Glyph {
            glyph_id: fonts.glyph_id(&alias, p.character)?,
            x_26_6: ((x + p.baseline[0]) * 64.).round() as i32,
            y_26_6: ((y + p.baseline[1]) * 64.).round() as i32,
            advance_26_6: 0,
        });
    }
    if bold {
        let originals = glyphs.len();
        for i in 0..originals {
            let mut thick = glyphs[i].clone();
            thick.x_26_6 += 64;
            glyphs.push(thick);
        }
    }
    let mut job = b
        .meta
        .as_ref()
        .context("host glyph rasterizer")?
        .begin_glyph_image(GlyphImageSpec {
            font: alias,
            size,
            canvas: [layout_width, r.height],
            glyphs,
        })?;
    let image = loop {
        b.check_open()?;
        match job.poll()? {
            ImageProcessState::Ready(i) => break i,
            ImageProcessState::Failed(e) => bail!("{e}"),
            ImageProcessState::Pending => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    };
    let mut pixels = image.rgba().to_vec();
    if italic {
        // RGSS synthetic italic slants the top of the glyph right around its baseline.
        let stride = layout_width as usize * 4;
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            let dx = ((r.height as usize - 1 - y) / 4).min(layout_width as usize) * 4;
            row.copy_within(..stride - dx, dx);
            row[..dx].fill(0);
        }
    }
    if layout_width != r.width {
        let source = ImageSurface {
            width: layout_width,
            height: r.height,
            rgba: pixels,
        };
        pixels = crysirror_image::overlap_resample::overlap_resample(
            &source,
            [r.width, r.height],
            None,
        )?
        .rgba;
    }
    if a.len() > 15 && int(a, 15)? != 0 {
        let mut shadow = ImageSurface {
            width: r.width,
            height: r.height,
            rgba: pixels.clone(),
        };
        for px in shadow.rgba.chunks_exact_mut(4) {
            px[..3].fill(0);
            px[3] = ((u16::from(px[3]) * u16::from(c[3])) / 510) as u8;
        }
        b.bitmap(id)?.edit().blit(
            &shadow,
            BlitOptions {
                source_rect: BitmapRect::new(
                    0,
                    0,
                    r.width.saturating_sub(1),
                    r.height.saturating_sub(1),
                ),
                destination: [r.x.saturating_add(1), r.y.saturating_add(1)],
                mode: PixelMath::SourceOver,
                color_key: None,
                opacity: 255,
            },
        )?;
    }
    if a.len() == 20 {
        let ink = color(a, 16)?;
        let alpha = pixels.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>();
        let mask = crysirror_text::glyph_coverage::disk_outline(
            &alpha,
            r.width as usize,
            r.height as usize,
            1,
        )?;
        let mut outline = ImageSurface::filled(r.width, r.height, ink)?;
        for (y, row) in outline
            .rgba
            .chunks_exact_mut(r.width as usize * 4)
            .enumerate()
        {
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let coverage = mask.pixels[(y + 1) * mask.size[0] + x + 1];
                px[3] = ((u16::from(ink[3]) * u16::from(coverage) + 127) / 255) as u8;
            }
        }
        b.bitmap(id)?.edit().blit(
            &outline,
            BlitOptions {
                source_rect: BitmapRect::new(0, 0, r.width, r.height),
                destination: [r.x, r.y],
                opacity: 255,
                mode: PixelMath::SourceOver,
                color_key: None,
            },
        )?;
    }
    for p in pixels.chunks_exact_mut(4) {
        p[..3].copy_from_slice(&c[..3]);
        p[3] = ((u16::from(p[3]) * u16::from(c[3]) + 127) / 255) as u8;
    }
    let source = ImageSurface {
        width: r.width,
        height: r.height,
        rgba: pixels,
    };
    b.bitmap(id)?.edit().blit(
        &source,
        BlitOptions {
            source_rect: BitmapRect::new(0, 0, r.width, r.height),
            destination: [r.x, r.y],
            opacity: 255,
            mode: PixelMath::SourceOver,
            color_key: None,
        },
    )?;
    Ok(Value::Nil)
}
fn invoke(vm: &mut Vm, _: Value, a: &[Value], _: Value) -> Result<Value, VmError> {
    let Some((Value::Sym(op), args)) = a.split_first() else {
        return Err(VmError::Internal("RGSS host opcode".into()));
    };
    let name = vm.sym_name(*op);
    dispatch(vm, &name, args)
        .map_err(|e| vm.raise(vm.core.runtime_error, &format!("{name}: {e:#}")))
}
pub(super) fn install(vm: &mut Vm, b: Bridge) -> Result<()> {
    let released = b.released.clone();
    vm.set_on_free(Box::new(move |tag, id| {
        if tag == 1
            && let Ok(mut ids) = released.lock()
        {
            ids.push(id as u32)
        }
    }));
    vm.set_host_state(b);
    let module = vm.define_module("RGSSHost");
    vm.define_module_function(module, "call", invoke)?;
    Ok(())
}

/// Ruby threads (mruby tasks) keep real time and get a turn every frame, as MRI's
/// threads run beside the game loop.
fn run_ruby_threads(vm: &mut Vm) -> Result<()> {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let ms = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let target = (ms / u64::from(vm.task_tick_unit_ms())) as u32;
    let behind = target.wrapping_sub(vm.task.tick);
    if (behind as i32) > 0 {
        vm.task_advance_ticks(behind);
    }
    if vm.task_pending() {
        vm.task_run_budget(2_000_000).map_err(|e| anyhow::anyhow!("Ruby thread: {}", vm.describe_error(&e)))?;
    }
    Ok(())
}
