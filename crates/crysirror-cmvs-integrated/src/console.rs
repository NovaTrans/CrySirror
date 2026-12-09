// SPDX-License-Identifier: MPL-2.0
//! Console sessions for CrySirror's integrated CMVS/CVNS runtime on Nintendo
//! Switch (deko3d) and PlayStation Vita (GXM).
//!
//! The CrySirror console host owns the process, input sampling, and audio
//! hardware (`audren` on Switch, `sceAudioOut` on Vita). This module owns the
//! complete CMVS/CVNS runtime, native GPU compositor (`deko3d` / `GXM`), and
//! pull-mode 48 kHz stereo PCM mixer.
use anyhow::{Context, Result, anyhow, bail, ensure};
use crysirror_cmvs_native::{
    cmvs_audio::{NativeAudio, PcmOutput},
    cmvs_console::{
        ButtonMap, Compositor, ConsoleFs, GpuDevice, GpuError, GpuTexture, PadInput, Touch,
        backend::{ConsoleBackend, ConsoleFrame, ConsoleGpu},
        controls::{self, Controls},
    },
    cmvs_font::font::FontRenderer,
    cmvs_host::{
        EncodingPolicy, GameBootstrap, GpuTarget, HostSession, KeyBindingPolicy, MovieConfig,
        SessionConfig,
    },
    format::system_save::ProfileSystemSave,
    host::{
        filesystem::HostFs,
        image::DecodeThreads,
        platform::supported_render_mode,
        settings::DisplayPreferences,
    },
    profile::Registry,
    render::{
        raster::RgbaImage,
        scene_render::{Layer, RenderFrame},
        viewport::Viewport,
    },
    runtime::{FrameBudget, FrameOutcome, RuntimeEvent, SaveStorage},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const AUDIO_SAMPLE_RATE: u32 = 48_000;
const TICK_STEP_BUDGET: usize = 250_000;

/// Thread-safe pull-mode PCM source shared with the Vita audio thread and
/// Switch `pump_audio`. Cleared before the owning `Session` drops.
static CONSOLE_PCM: Mutex<Option<PcmOutput>> = Mutex::new(None);

/// Host audio thread / pump entrypoint: fills interleaved stereo `i16` samples.
pub fn pull_pcm(out: &mut [i16]) {
    let Ok(mut guard) = CONSOLE_PCM.lock() else {
        out.fill(0);
        return;
    };
    if let Some(pcm) = guard.as_mut() {
        pcm.fill_i16(out);
    } else {
        out.fill(0);
    }
}

/// Returns `true` when `dir` holds a recognized CMVS or CVNS installation.
pub fn is_game(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let has_cfg = entries.filter_map(|e| e.ok()).any(|e| {
        let name = e.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        name.eq_ignore_ascii_case("cmvs.cfg") || name.eq_ignore_ascii_case("cvns.cfg")
    });
    if !has_cfg {
        return false;
    }
    Registry::builtin()
        .identify_game_with_fs(&ConsoleFs, dir, None)
        .is_ok()
}

/// Shared CrySirror console button indices (libnx bit order) mapped into CMVS
/// controller policy.
fn console_button_map() -> ButtonMap {
    // CrySirror console button indices (see platform/psv/player/src/main.rs and
    // platform/switch/runtime/source/main.c):
    // 0: A / Cross, 1: B / Circle, 2: X / Square, 3: Y / Triangle,
    // 6: L, 7: R, 8: ZL, 9: ZR, 10: Plus / Start, 11: Minus / Select,
    // 12: Left, 13: Up, 14: Right, 15: Down.
    const A: u32 = 1 << 0;
    const B: u32 = 1 << 1;
    const X: u32 = 1 << 2;
    const Y: u32 = 1 << 3;
    const L: u32 = 1 << 6;
    const R: u32 = 1 << 7;
    const ZL: u32 = 1 << 8;
    const ZR: u32 = 1 << 9;
    const PLUS: u32 = 1 << 10;
    const MINUS: u32 = 1 << 11;
    const LEFT: u32 = 1 << 12;
    const UP: u32 = 1 << 13;
    const RIGHT: u32 = 1 << 14;
    const DOWN: u32 = 1 << 15;
    ButtonMap {
        confirm: A,
        exit: PLUS,
        up: UP,
        down: DOWN,
        page_up: L,
        page_down: R,
        codes: vec![
            (A, controls::MOUSE_LEFT),
            (B, controls::MOUSE_RIGHT),
            (X, controls::ESCAPE),
            (Y, controls::ENTER),
            (ZL, controls::SHIFT),
            (ZR, controls::CTRL),
            (MINUS, controls::CTRL),
            (UP, controls::ARROW_UP),
            (DOWN, controls::ARROW_DOWN),
            (LEFT, controls::ARROW_LEFT),
            (RIGHT, controls::ARROW_RIGHT),
        ],
        wheel_up: L,
        wheel_down: R,
    }
}

fn no_text_dialog(
    _: &str,
    _: &str,
    _: &str,
    _: u32,
    _: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<Option<String>, &'static str> {
    Ok(None)
}

#[cfg(feature = "switch-deko3d")]
mod switch_gpu {
    #![allow(unsafe_code)]
    use super::*;
    use crysirror_cmvs_native::render::scene_render::{
        Blend,
        shader::{BASE_FLOATS, shader_draw},
    };
    use std::{
        marker::PhantomData,
        rc::Rc,
        sync::atomic::{AtomicBool, Ordering},
    };

    const OK: i32 = 0;
    const NO_MEMORY: i32 = -2;
    const DRAW_FLOATS: [usize; 2] = [24, 280];
    const CACHE_LIMIT: usize = 128 * 1024 * 1024;
    static OWNED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" {
        fn cmvs_gpu_open() -> i32;
        fn cmvs_gpu_error(out: *mut u8, capacity: u32) -> u32;
        fn cmvs_gpu_begin_frame() -> i32;
        fn cmvs_gpu_create_texture(width: u32, height: u32, rgba: *const u8, out: *mut u32) -> i32;
        fn cmvs_gpu_release_texture(id: u32);
        fn cmvs_gpu_begin_canvas(width: u32, height: u32, clear: *const u8) -> i32;
        fn cmvs_gpu_draw(blend: u32, params: *const f32, count: u32, ids: *const u32) -> i32;
        fn cmvs_gpu_scale(id: u32, view: *const f32) -> i32;
        fn cmvs_gpu_present(view: *const f32, overlays: *const f32, count: u32) -> i32;
        fn cmvs_gpu_read(out: *mut u8, width: u32, height: u32) -> i32;
        fn cmvs_gpu_close();
    }

    pub struct SwitchGpu(PhantomData<Rc<()>>);

    impl SwitchGpu {
        fn open() -> Result<Self> {
            if OWNED
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                bail!("CMVS Switch GPU already open");
            }
            if unsafe { cmvs_gpu_open() } != OK {
                let message = last_error();
                OWNED.store(false, Ordering::Release);
                bail!("CMVS deko3d initialization failed: {message}");
            }
            Ok(Self(PhantomData))
        }

        fn scale(&mut self, texture: GpuTexture, view: [f32; 8]) -> Result<(), GpuError> {
            check(unsafe { cmvs_gpu_scale(texture.raw(), view.as_ptr()) })
        }

        fn present(
            &mut self,
            view: [f32; 8],
            overlays: &[[f32; BASE_FLOATS]],
        ) -> Result<(), GpuError> {
            let ptr = if overlays.is_empty() {
                std::ptr::null()
            } else {
                overlays.as_ptr().cast()
            };
            check(unsafe { cmvs_gpu_present(view.as_ptr(), ptr, overlays.len() as u32) })
        }

        fn read(&mut self, size: [u32; 2], out: &mut [u8]) -> Result<(), GpuError> {
            if out.len() as u64 != u64::from(size[0]) * u64::from(size[1]) * 4 {
                return Err(GpuError::Device("invalid GPU readback buffer".into()));
            }
            check(unsafe { cmvs_gpu_read(out.as_mut_ptr(), size[0], size[1]) })
        }
    }

    impl GpuDevice for SwitchGpu {
        fn begin_frame(&mut self) -> Result<(), GpuError> {
            check(unsafe { cmvs_gpu_begin_frame() })
        }

        fn create_texture(
            &mut self,
            width: u32,
            height: u32,
            rgba: &[u8],
        ) -> Result<GpuTexture, GpuError> {
            if width == 0
                || height == 0
                || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4
            {
                return Err(GpuError::Device("invalid GPU texture pixels".into()));
            }
            let mut id = 0;
            check(unsafe { cmvs_gpu_create_texture(width, height, rgba.as_ptr(), &mut id) })?;
            Ok(GpuTexture::from_raw(id))
        }

        fn release_texture(&mut self, texture: GpuTexture) {
            unsafe { cmvs_gpu_release_texture(texture.raw()) };
        }

        fn begin_canvas(&mut self, size: [u32; 2], clear: [u8; 4]) -> Result<(), GpuError> {
            check(unsafe { cmvs_gpu_begin_canvas(size[0], size[1], clear.as_ptr()) })
        }

        fn draw(
            &mut self,
            blend: u32,
            params: &[f32],
            textures: [GpuTexture; 3],
        ) -> Result<(), GpuError> {
            if !DRAW_FLOATS.contains(&params.len()) {
                return Err(GpuError::Device("invalid GPU draw parameters".into()));
            }
            let ids = textures.map(GpuTexture::raw);
            check(unsafe {
                cmvs_gpu_draw(blend, params.as_ptr(), params.len() as u32, ids.as_ptr())
            })
        }
    }

    impl Drop for SwitchGpu {
        fn drop(&mut self) {
            unsafe { cmvs_gpu_close() };
            OWNED.store(false, Ordering::Release);
        }
    }

    fn check(code: i32) -> Result<(), GpuError> {
        match code {
            OK => Ok(()),
            NO_MEMORY => Err(GpuError::OutOfMemory),
            _ => Err(GpuError::Device(last_error())),
        }
    }

    fn last_error() -> String {
        let mut buffer = [0u8; 192];
        let length = unsafe { cmvs_gpu_error(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        let text = String::from_utf8_lossy(&buffer[..length.min(buffer.len())]).into_owned();
        if text.is_empty() {
            "unknown Switch GPU error".into()
        } else {
            text
        }
    }

    pub struct NativeRenderer {
        compositor: Compositor<SwitchGpu>,
        display: [u32; 2],
    }

    impl NativeRenderer {
        pub fn open(display: [u32; 2]) -> Result<Self> {
            let gpu = SwitchGpu::open()?;
            let compositor = Compositor::new(gpu, CACHE_LIMIT)
                .map_err(|e| anyhow!("CMVS Switch compositor: {e}"))?;
            Ok(Self {
                compositor,
                display,
            })
        }

        pub fn present_scene(
            &mut self,
            frame: &RenderFrame<'_>,
            mode: u32,
            linear: bool,
            cursor: Option<[f64; 2]>,
        ) -> Result<()> {
            if frame.cvns_source_exceeds(16384) {
                let pre = RenderFrame::from_precomposited(
                    frame
                        .render_cpu()
                        .map_err(|e| anyhow!("CMVS CPU precompose: {e}"))?,
                );
                self.compositor
                    .render(&pre)
                    .map_err(|e| anyhow!("CMVS Switch render: {e}"))?;
            } else {
                self.compositor
                    .render(frame)
                    .map_err(|e| anyhow!("CMVS Switch render: {e}"))?;
            }
            self.finish_present(mode, linear, cursor)
        }

        pub fn present_movie(
            &mut self,
            image: &RgbaImage,
            logical: [u32; 2],
            mode: u32,
            linear: bool,
            cursor: Option<[f64; 2]>,
        ) -> Result<()> {
            self.compositor
                .begin_frame()
                .map_err(|e| anyhow!("CMVS Switch begin frame: {e}"))?;
            let source = [image.width(), image.height()];
            let view = Viewport::new(source, logical, 1)
                .map_err(|e| anyhow!("CMVS movie viewport: {e}"))?;
            let (texture, transient) = match image.frame_id() {
                Some(id) => (
                    self.compositor
                        .frame_texture(id, image)
                        .map_err(|e| anyhow!("CMVS movie frame upload: {e}"))?,
                    false,
                ),
                None => (
                    self.compositor
                        .upload(image)
                        .map_err(|e| anyhow!("CMVS movie upload: {e}"))?,
                    true,
                ),
            };
            let scaled = self
                .compositor
                .begin_canvas(logical, [0, 0, 0, 255])
                .and_then(|()| {
                    Ok(self
                        .compositor
                        .device()
                        .scale(texture, view_params(view, source, linear))?)
                });
            if transient {
                self.compositor.device().release_texture(texture);
            }
            scaled.map_err(|e| anyhow!("CMVS movie scale: {e}"))?;
            self.finish_present(mode, linear, cursor)
        }

        fn finish_present(
            &mut self,
            mode: u32,
            linear: bool,
            cursor: Option<[f64; 2]>,
        ) -> Result<()> {
            let size = self
                .compositor
                .canvas()
                .ok_or_else(|| anyhow!("no Switch GPU canvas to present"))?;
            let view = Viewport::new(size, self.display, mode)
                .map_err(|e| anyhow!("CMVS Switch viewport: {e}"))?;
            let overlays = cursor
                .map(|at| cursor_overlays(at, self.display))
                .unwrap_or_default();
            self.compositor
                .device()
                .present(view_params(view, size, linear), &overlays)
                .map_err(|e| anyhow!("CMVS Switch present: {e}"))?;
            self.compositor.mark_presented();
            Ok(())
        }

        pub fn read(&mut self) -> Option<Result<RgbaImage, Box<dyn std::error::Error + Send + Sync>>> {
            let size = self.compositor.presented()?;
            let mut pixels = vec![0; size[0] as usize * size[1] as usize * 4];
            Some(
                self.compositor
                    .device()
                    .read(size, &mut pixels)
                    .map_err(Into::into)
                    .and_then(|()| Ok(RgbaImage::new(size[0], size[1], pixels)?)),
            )
        }
    }

    impl ConsoleGpu for NativeRenderer {
        fn read_presented(
            &mut self,
        ) -> Option<Result<RgbaImage, Box<dyn std::error::Error + Send + Sync>>> {
            self.read()
        }
    }

    fn view_params(view: Viewport, source: [u32; 2], linear: bool) -> [f32; 8] {
        [
            view.left as f32,
            view.top as f32,
            view.width as f32,
            view.height as f32,
            source[0] as f32,
            source[1] as f32,
            f32::from(u8::from(linear)),
            0.0,
        ]
    }

    fn cursor_overlays(at: [f64; 2], screen: [u32; 2]) -> Vec<[f32; BASE_FLOATS]> {
        let [x, y] = at.map(|v| v as i64);
        [[x - 5, y, 11, 1], [x, y - 5, 1, 11]]
            .map(|rect| {
                let draw = shader_draw(
                    &Layer::Solid {
                        rect,
                        color: [255; 3],
                        alpha: 255,
                        screen_mask: None,
                        blend: Blend::Replace,
                    },
                    screen,
                );
                let mut params = [0.0; BASE_FLOATS];
                params.copy_from_slice(&draw.params[..BASE_FLOATS]);
                params
            })
            .to_vec()
    }
}

#[cfg(all(feature = "vita-gxm", not(feature = "switch-deko3d")))]
mod vita_gpu {
    #![allow(unsafe_code)]
    use super::*;
    use std::{
        marker::PhantomData,
        rc::Rc,
        sync::atomic::{AtomicBool, Ordering},
    };

    const OK: i32 = 0;
    const NO_MEMORY: i32 = -2;
    const DRAW_FLOATS: [usize; 2] = [24, 280];
    const CACHE_LIMIT: usize = 64 * 1024 * 1024;
    static OWNED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" {
        fn cmvs_vita_gpu_open() -> i32;
        fn cmvs_vita_gpu_error(out: *mut u8, capacity: u32) -> u32;
        fn cmvs_vita_gpu_begin_frame() -> i32;
        fn cmvs_vita_gpu_create_texture(
            width: u32,
            height: u32,
            rgba: *const u8,
            out: *mut u32,
        ) -> i32;
        fn cmvs_vita_gpu_release_texture(id: u32);
        fn cmvs_vita_gpu_begin_canvas(width: u32, height: u32, clear: *const u8) -> i32;
        fn cmvs_vita_gpu_draw(blend: u32, params: *const f32, count: u32, ids: *const u32) -> i32;
        fn cmvs_vita_gpu_present(view: *const f32, linear: i32, cursor: *const f32) -> i32;
        fn cmvs_vita_gpu_present_rgba(
            rgba: *const u8,
            width: u32,
            height: u32,
            view: *const f32,
            linear: i32,
            cursor: *const f32,
        ) -> i32;
        fn cmvs_vita_gpu_read(out: *mut u8, width: u32, height: u32) -> i32;
        fn cmvs_vita_gpu_close();
    }

    pub struct VitaGpu(PhantomData<Rc<()>>);

    impl VitaGpu {
        fn open() -> Result<Self> {
            if OWNED
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                bail!("CMVS Vita GPU already open");
            }
            if unsafe { cmvs_vita_gpu_open() } != OK {
                let message = last_error();
                OWNED.store(false, Ordering::Release);
                bail!("CMVS Vita GXM initialization failed: {message}");
            }
            Ok(Self(PhantomData))
        }

        fn present(
            &mut self,
            view: [f32; 4],
            linear: bool,
            cursor: Option<[f32; 2]>,
        ) -> Result<(), GpuError> {
            let cursor_ptr = cursor.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            check(unsafe {
                cmvs_vita_gpu_present(view.as_ptr(), i32::from(linear), cursor_ptr)
            })
        }

        fn present_rgba(
            &mut self,
            image: &RgbaImage,
            view: [f32; 4],
            linear: bool,
            cursor: Option<[f32; 2]>,
        ) -> Result<(), GpuError> {
            let cursor_ptr = cursor.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            check(unsafe {
                cmvs_vita_gpu_present_rgba(
                    image.pixels().as_ptr(),
                    image.width(),
                    image.height(),
                    view.as_ptr(),
                    i32::from(linear),
                    cursor_ptr,
                )
            })
        }

        fn read(&mut self, size: [u32; 2], out: &mut [u8]) -> Result<(), GpuError> {
            if out.len() as u64 != u64::from(size[0]) * u64::from(size[1]) * 4 {
                return Err(GpuError::Device("invalid GPU readback buffer".into()));
            }
            check(unsafe { cmvs_vita_gpu_read(out.as_mut_ptr(), size[0], size[1]) })
        }
    }

    impl GpuDevice for VitaGpu {
        fn begin_frame(&mut self) -> Result<(), GpuError> {
            check(unsafe { cmvs_vita_gpu_begin_frame() })
        }

        fn create_texture(
            &mut self,
            width: u32,
            height: u32,
            rgba: &[u8],
        ) -> Result<GpuTexture, GpuError> {
            if width == 0
                || height == 0
                || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4
            {
                return Err(GpuError::Device("invalid GPU texture pixels".into()));
            }
            let mut id = 0;
            check(unsafe { cmvs_vita_gpu_create_texture(width, height, rgba.as_ptr(), &mut id) })?;
            Ok(GpuTexture::from_raw(id))
        }

        fn release_texture(&mut self, texture: GpuTexture) {
            unsafe { cmvs_vita_gpu_release_texture(texture.raw()) };
        }

        fn begin_canvas(&mut self, size: [u32; 2], clear: [u8; 4]) -> Result<(), GpuError> {
            check(unsafe { cmvs_vita_gpu_begin_canvas(size[0], size[1], clear.as_ptr()) })
        }

        fn draw(
            &mut self,
            blend: u32,
            params: &[f32],
            textures: [GpuTexture; 3],
        ) -> Result<(), GpuError> {
            if !DRAW_FLOATS.contains(&params.len()) {
                return Err(GpuError::Device("invalid GPU draw parameters".into()));
            }
            let ids = textures.map(GpuTexture::raw);
            check(unsafe {
                cmvs_vita_gpu_draw(blend, params.as_ptr(), params.len() as u32, ids.as_ptr())
            })
        }
    }

    impl Drop for VitaGpu {
        fn drop(&mut self) {
            unsafe { cmvs_vita_gpu_close() };
            OWNED.store(false, Ordering::Release);
        }
    }

    fn check(code: i32) -> Result<(), GpuError> {
        match code {
            OK => Ok(()),
            NO_MEMORY => Err(GpuError::OutOfMemory),
            _ => Err(GpuError::Device(last_error())),
        }
    }

    fn last_error() -> String {
        let mut buffer = [0u8; 192];
        let length =
            unsafe { cmvs_vita_gpu_error(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        let text = String::from_utf8_lossy(&buffer[..length.min(buffer.len())]).into_owned();
        if text.is_empty() {
            "unknown Vita GXM error".into()
        } else {
            text
        }
    }

    pub struct NativeRenderer {
        compositor: Compositor<VitaGpu>,
        display: [u32; 2],
    }

    impl NativeRenderer {
        pub fn open(display: [u32; 2]) -> Result<Self> {
            let gpu = VitaGpu::open()?;
            let compositor = Compositor::new(gpu, CACHE_LIMIT)
                .map_err(|e| anyhow!("CMVS Vita compositor: {e}"))?;
            Ok(Self {
                compositor,
                display,
            })
        }

        pub fn present_scene(
            &mut self,
            frame: &RenderFrame<'_>,
            mode: u32,
            linear: bool,
            cursor: Option<[f64; 2]>,
        ) -> Result<()> {
            if matches!(frame.commands().first(), Some(Layer::Cvns(_))) {
                let pre = RenderFrame::from_precomposited(
                    frame
                        .render_cpu()
                        .map_err(|e| anyhow!("CMVS CVNS CPU precompose: {e}"))?,
                );
                self.compositor
                    .render(&pre)
                    .map_err(|e| anyhow!("CMVS Vita GXM render: {e}"))?;
            } else {
                self.compositor
                    .render(frame)
                    .map_err(|e| anyhow!("CMVS Vita GXM render: {e}"))?;
            }
            let size = self
                .compositor
                .canvas()
                .ok_or_else(|| anyhow!("no Vita GPU canvas to present"))?;
            let view = Viewport::new(size, self.display, mode)
                .map_err(|e| anyhow!("CMVS Vita viewport: {e}"))?;
            let rect = [
                view.left as f32,
                view.top as f32,
                view.width as f32,
                view.height as f32,
            ];
            let cursor = cursor.map(|[x, y]| [x as f32, y as f32]);
            self.compositor
                .device()
                .present(rect, linear, cursor)
                .map_err(|e| anyhow!("CMVS Vita GXM present: {e}"))?;
            self.compositor.mark_presented();
            Ok(())
        }

        pub fn present_movie(
            &mut self,
            image: &RgbaImage,
            _logical: [u32; 2],
            mode: u32,
            linear: bool,
            cursor: Option<[f64; 2]>,
        ) -> Result<()> {
            self.compositor.forget_presented();
            let source = [image.width(), image.height()];
            let view = Viewport::new(source, self.display, mode)
                .map_err(|e| anyhow!("CMVS Vita movie viewport: {e}"))?;
            let rect = [
                view.left as f32,
                view.top as f32,
                view.width as f32,
                view.height as f32,
            ];
            let cursor = cursor.map(|[x, y]| [x as f32, y as f32]);
            self.compositor
                .device()
                .present_rgba(image, rect, linear, cursor)
                .map_err(|e| anyhow!("CMVS Vita GXM movie present: {e}"))?;
            Ok(())
        }

        pub fn read(&mut self) -> Option<Result<RgbaImage, Box<dyn std::error::Error + Send + Sync>>> {
            let size = self.compositor.presented()?;
            let mut pixels = vec![0; size[0] as usize * size[1] as usize * 4];
            Some(
                self.compositor
                    .device()
                    .read(size, &mut pixels)
                    .map_err(Into::into)
                    .and_then(|()| Ok(RgbaImage::new(size[0], size[1], pixels)?)),
            )
        }
    }

    impl ConsoleGpu for NativeRenderer {
        fn read_presented(
            &mut self,
        ) -> Option<Result<RgbaImage, Box<dyn std::error::Error + Send + Sync>>> {
            self.read()
        }
    }
}

#[cfg(feature = "switch-deko3d")]
use switch_gpu as platform_gpu;
#[cfg(all(feature = "vita-gxm", not(feature = "switch-deko3d")))]
use vita_gpu as platform_gpu;

pub struct Session {
    session: HostSession,
    display_prefs: DisplayPreferences,
    retained_frame: Option<ConsoleFrame>,
    renderer: platform_gpu::NativeRenderer,
    controls: Controls,
    held_buttons: u32,
    active_touch: Option<(u32, [u32; 2])>,
    next_touch_id: u32,
    display: [u32; 2],
    profile_id: String,
    frames: u64,
    dump: Option<PathBuf>,
    closed: bool,
}

impl Session {
    pub fn open(
        resource_root: PathBuf,
        user_root: PathBuf,
        font: Option<PathBuf>,
        system_font: Option<&'static [u8]>,
        display: (u32, u32),
    ) -> Result<Self> {
        ensure!(display.0 > 0 && display.1 > 0, "console display size");
        let display_size = [display.0, display.1];
        let fs: Arc<dyn HostFs> = Arc::new(ConsoleFs);

        std::fs::create_dir_all(&user_root)
            .with_context(|| format!("create {}", user_root.display()))?;

        let bootstrap = GameBootstrap::load(
            Arc::clone(&fs),
            &resource_root,
            None,
            EncodingPolicy::AutoDefaultShiftJis,
        )
        .map_err(|e| anyhow!("CMVS console bootstrap failed: {e}"))?;
        let profile_id = bootstrap.game.selection.profile.id.to_owned();

        let font_renderer = match (font, system_font) {
            (Some(path), _) => FontRenderer::read(&path, 0)
                .map_err(|e| anyhow!("CMVS console font {}: {e}", path.display()))?,
            (None, Some(bytes)) => FontRenderer::from_bytes(bytes.to_vec(), 0)
                .map_err(|e| anyhow!("CMVS console system font: {e}"))?,
            (None, None) => bail!(
                "CMVS needs a font: place one at <CrySirror>/fonts/default.ttf"
            ),
        };

        let profile = ProfileSystemSave::open_with_fs(&user_root, &resource_root, Arc::clone(&fs))
            .with_context(|| format!("CMVS save directory {}", user_root.display()))?;

        let mut cfg = SessionConfig {
            saves: SaveStorage::Profile(profile),
            user_font_dir: Some(user_root),
            key_bindings: KeyBindingPolicy::Optional,
            ..SessionConfig::default()
        };
        #[cfg(all(feature = "vita-gxm", not(feature = "switch-deko3d")))]
        {
            // Keep Vita CPU memory well within the 300 MiB newlib heap budget.
            cfg.movie = MovieConfig::Prefetch {
                budget_bytes: 8 << 20,
                max_frames: 6,
                on_thread_start: || {},
            };
            cfg.image_decode_threads = Some(DecodeThreads {
                extra: 2,
                on_start: None,
            });
            cfg.decoded_image_cache = Some(32 << 20);
        }
        #[cfg(feature = "switch-deko3d")]
        {
            cfg.movie = MovieConfig::Prefetch {
                budget_bytes: 24 << 20,
                max_frames: 16,
                on_thread_start: || {},
            };
            cfg.image_decode_threads = Some(DecodeThreads {
                extra: 2,
                on_start: None,
            });
            cfg.decoded_image_cache = Some(96 << 20);
        }

        let mut session = bootstrap
            .into_session(font_renderer, cfg)
            .map_err(|e| anyhow!("CMVS console session open failed: {e}"))?;

        let (audio, pcm) = NativeAudio::pull_with_fs(
            &resource_root,
            Arc::clone(&fs),
            AUDIO_SAMPLE_RATE,
            2,
        )
        .map_err(|e| anyhow!("CMVS console audio mixer failed: {e}"))?;
        session
            .runtime
            .set_audio_backend(Box::new(audio))
            .map_err(|e| anyhow!("CMVS console audio backend failed: {e}"))?;
        if let Ok(mut guard) = CONSOLE_PCM.lock() {
            *guard = Some(pcm);
        }

        let renderer = match platform_gpu::NativeRenderer::open(display_size) {
            Ok(renderer) => renderer,
            Err(err) => {
                if let Ok(mut guard) = CONSOLE_PCM.lock() {
                    *guard = None;
                }
                return Err(err);
            }
        };

        let logical = session.runtime.screen_size();
        let mut display_prefs = session.runtime.display_preferences();
        display_prefs.render_mode = display_prefs.render_mode.min(1);
        let controls = Controls::new(logical, console_button_map());

        Ok(Self {
            session,
            display_prefs,
            retained_frame: None,
            renderer,
            controls,
            held_buttons: 0,
            active_touch: None,
            next_touch_id: 1,
            display: display_size,
            profile_id,
            frames: 0,
            dump: None,
            closed: false,
        })
    }

    fn viewport(&self) -> Viewport {
        let logical = self.session.runtime.screen_size();
        Viewport::new(logical, self.display, self.display_prefs.aspect_mode)
            .or_else(|_| Viewport::new(logical, self.display, 1))
            .expect("valid console viewport")
    }

    pub fn step(&mut self, dt_ms: u32) -> Result<bool> {
        if self.closed {
            return Ok(true);
        }
        let dt_ms = dt_ms.min(250);
        let viewport = self.viewport();
        let stick_axis = |neg_bit: u8, pos_bit: u8| -> i32 {
            let neg = (self.held_buttons & (1u32 << neg_bit)) != 0;
            let pos = (self.held_buttons & (1u32 << pos_bit)) != 0;
            match (neg, pos) {
                (true, false) => -32767,
                (false, true) => 32767,
                _ => 0,
            }
        };
        let pad = PadInput {
            exit: false,
            focused: true,
            buttons: self.held_buttons,
            // libnx HidNpadButton stick bits: 16..19 L-stick L/U/R/D, 20..23 R-stick L/U/R/D.
            sticks: [
                [stick_axis(16, 18), stick_axis(19, 17)],
                [stick_axis(20, 22), stick_axis(23, 21)],
            ],
            touches: self
                .active_touch
                .map(|(id, position)| vec![Touch { id, position }])
                .unwrap_or_default(),
        };
        self.controls.poll(&pad, viewport, dt_ms);
        if self.controls.quit_requested() {
            self.closed = true;
            return Ok(true);
        }

        self.session
            .runtime
            .poll_audio_output()
            .map_err(|e| anyhow!("CMVS console audio poll: {e}"))?;
        self.session.driver.latch_delta(dt_ms);
        let bindings = &self.session.bindings;
        let controls = &mut self.controls;
        self.session
            .driver
            .sample_input(self.session.runtime.input_mut(), |input| {
                controls.frame(bindings, input);
            });

        let logical = self.session.runtime.screen_size();
        let encoding = self.session.encoding;
        let mut backend = ConsoleBackend {
            display: self.display_prefs,
            size: logical,
            frame: self.retained_frame.take(),
            gpu: Some(&mut self.renderer),
            modal_shown: false,
            encoding,
            platform_name: if cfg!(target_os = "vita") {
                "Vita"
            } else {
                "Switch"
            },
            text_dialog: no_text_dialog,
        };
        backend.display.render_mode =
            supported_render_mode(&backend, backend.display.render_mode)
                .map_err(|e| anyhow!("CMVS console render mode: {e}"))?;

        let outcome = self
            .session
            .driver
            .run_slice_backend(
                &mut self.session.runtime,
                &mut FrameBudget::steps(TICK_STEP_BUDGET),
                &mut backend,
            )
            .map_err(|e| anyhow!("CMVS console execution: {e}"))?;
        self.display_prefs = backend.display;
        self.retained_frame = backend.frame;

        if let Some(point) = self.session.runtime.input_mut().take_warp() {
            self.controls.warp(point);
        }

        match outcome {
            FrameOutcome::Yield => {
                self.session
                    .driver
                    .finish_frame(&mut self.session.runtime, 0)
                    .map_err(|e| anyhow!("CMVS console finish frame: {e}"))?;
                let linear = self.display_prefs.render_mode == 1;
                let mode = self.display_prefs.aspect_mode;
                let viewport = self.viewport();
                let cursor = self
                    .controls
                    .cursor_visible()
                    .then(|| viewport.to_target(self.controls.pointer()));

                let mut movie_retained: Option<ConsoleFrame> = None;
                self.session
                    .with_gpu_target(linear, |target| -> Result<()> {
                        match target {
                            GpuTarget::Scene(ref render_frame) => {
                                self.renderer
                                    .present_scene(render_frame, mode, linear, cursor)?;
                            }
                            GpuTarget::Movie {
                                image,
                                size,
                                render_mode,
                            } => {
                                let lin = matches!(
                                    render_mode,
                                    crysirror_cmvs_native::host::platform::RenderMode::Linear
                                );
                                self.renderer
                                    .present_movie(image, size, mode, lin, cursor)?;
                                movie_retained = Some(ConsoleFrame::Movie {
                                    image: image.clone(),
                                    linear: lin,
                                });
                            }
                        }
                        Ok(())
                    })?;
                if let Some(movie_frame) = movie_retained {
                    self.retained_frame = Some(movie_frame);
                }

                if self.session.runtime.capture_due() {
                    let captured = if let Some(res) = self.renderer.read() {
                        res.map_err(|e| anyhow!("CMVS console capture readback: {e}"))?
                    } else if let Some(frame) = &self.retained_frame {
                        frame
                            .readback(logical)
                            .map_err(|e| anyhow!("CMVS console movie readback: {e}"))?
                    } else {
                        bail!("CMVS console capture requested without presented frame");
                    };
                    self.session
                        .runtime
                        .supply_capture(captured)
                        .map_err(|e| anyhow!("CMVS console supply capture: {e}"))?;
                }

                if let Some(path) = self.dump.take() {
                    let image = if let Some(res) = self.renderer.read() {
                        res.map_err(|e| anyhow!("CMVS console frame dump readback: {e}"))?
                    } else if let Some(frame) = &self.retained_frame {
                        frame
                            .readback(logical)
                            .map_err(|e| anyhow!("CMVS console movie dump readback: {e}"))?
                    } else {
                        bail!("CMVS console frame dump has no presented frame");
                    };
                    image::save_buffer(
                        &path,
                        image.pixels(),
                        image.width(),
                        image.height(),
                        image::ColorType::Rgba8,
                    )
                    .with_context(|| format!("save {}", path.display()))?;
                }
                self.frames += 1;
                Ok(false)
            }
            FrameOutcome::BudgetExhausted | FrameOutcome::Inactive => Ok(false),
            FrameOutcome::Stopped(RuntimeEvent::Quit) => {
                self.closed = true;
                Ok(true)
            }
            FrameOutcome::Stopped(event) => {
                bail!("CMVS console runtime stopped visibly: {event:?}");
            }
        }
    }

    pub fn button(&mut self, button: u8, down: bool) {
        if button < 32 {
            let bit = 1u32 << button;
            if down {
                self.held_buttons |= bit;
            } else {
                self.held_buttons &= !bit;
            }
        }
    }

    pub fn touch(&mut self, phase: i32, x: f64, y: f64) {
        match phase {
            0 => {
                let px = x.clamp(0.0, f64::from(self.display[0].saturating_sub(1))) as u32;
                let py = y.clamp(0.0, f64::from(self.display[1].saturating_sub(1))) as u32;
                let id = self.next_touch_id;
                self.next_touch_id = self.next_touch_id.wrapping_add(1).max(1);
                self.active_touch = Some((id, [px, py]));
            }
            1 => {
                let px = x.clamp(0.0, f64::from(self.display[0].saturating_sub(1))) as u32;
                let py = y.clamp(0.0, f64::from(self.display[1].saturating_sub(1))) as u32;
                let id = self
                    .active_touch
                    .map(|(id, _)| id)
                    .unwrap_or_else(|| {
                        let id = self.next_touch_id;
                        self.next_touch_id = self.next_touch_id.wrapping_add(1).max(1);
                        id
                    });
                self.active_touch = Some((id, [px, py]));
            }
            _ => {
                self.active_touch = None;
            }
        }
    }

    pub fn render_pcm(&mut self, out: &mut [i16]) {
        pull_pcm(out);
    }

    pub fn dump_next_frame(&mut self, path: PathBuf) {
        self.dump = Some(path);
    }

    pub fn diagnostics(&self) -> String {
        format!(
            "cmvs({}) {}x{} frames={}",
            self.profile_id,
            self.session.runtime.screen_size()[0],
            self.session.runtime.screen_size()[1],
            self.frames
        )
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.session.runtime.save_preferences(self.display_prefs);
        if let Ok(mut guard) = CONSOLE_PCM.lock() {
            *guard = None;
        }
    }
}
