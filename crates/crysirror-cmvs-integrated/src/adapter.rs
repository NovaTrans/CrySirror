// SPDX-License-Identifier: MPL-2.0
//! CrySirror [`VmAdapter`] and dedicated session worker for the integrated
//! CMVS/CVNS runtime.
use crate::{
    Config,
    input::apply_input_frame,
    storage::{ClientStorageHostFs, VIRTUAL_GAME_ROOT, VIRTUAL_SAVE_ROOT},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use crysirror_cmvs_native::{
    TextEncoding,
    cmvs_audio::{HostAudioControl, NativeAudio, PcmOutput},
    cmvs_font::{MAX_FONT_BYTES, font::FontRenderer, text_codec},
    cmvs_host::{
        EncodingPolicy, GameBootstrap, HostBackend, HostSession, KeyBindingPolicy, SessionConfig,
    },
    format::system_save::ProfileSystemSave,
    host::{
        filesystem::HostFs,
        platform::{
            FontDialogResult, MessageDialogRequest, MessageDialogResult, PlatformBackend,
            PlatformRequest, TextDialogRequest, TextDialogResult, supported_render_mode,
        },
    },
    render::raster::RgbaImage,
    runtime::{FrameBudget, FrameOutcome, RuntimeEvent, SaveStorage},
};
#[cfg(all(feature = "wgpu-renderer", not(target_arch = "wasm32")))]
use crysirror_cmvs_native::{cmvs_host::GpuTarget, cmvs_wgpu};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices, InputFrame},
    state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    sync::{Arc, mpsc},
};

const FRAME: u32 = 0x5300_0000;
const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Bounded per-tick VM step limit so heavy init frames finish cleanly while
/// pathological loops still yield back to the host.
const TICK_STEP_BUDGET: usize = 250_000;
const MAX_PENDING_UI_OPS: usize = 256;

/// Platform backend wrapping [`HostBackend`] to capture window title, window
/// state, and cursor requests into CrySirror UI operations.
struct CrySirrorPlatformBackend {
    inner: HostBackend,
    pending_ui: Vec<Value>,
    defined_cursors: BTreeMap<u32, usize>,
    active_cursor: Option<u32>,
}

impl CrySirrorPlatformBackend {
    fn new(size: [u32; 2], encoding: TextEncoding) -> Self {
        let mut inner = HostBackend::new(size);
        inner.encoding = encoding;
        Self {
            inner,
            pending_ui: Vec::new(),
            defined_cursors: BTreeMap::new(),
            active_cursor: None,
        }
    }

    fn push_ui(&mut self, op: Value) {
        if self.pending_ui.len() < MAX_PENDING_UI_OPS {
            self.pending_ui.push(op);
        }
    }

    fn take_ui(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.pending_ui)
    }
}

impl PlatformBackend for CrySirrorPlatformBackend {
    fn select_fullscreen_monitor(
        &mut self,
        mode: u32,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.select_fullscreen_monitor(mode)
    }
    fn display_count(&self) -> Result<u32, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.display_count()
    }
    fn logical_size(&self) -> [u32; 2] {
        self.inner.logical_size()
    }
    fn read_device_frame(&mut self) -> Result<RgbaImage, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.read_device_frame()
    }
    fn window_size(&self) -> Result<[u32; 2], Box<dyn std::error::Error + Send + Sync>> {
        self.inner.window_size()
    }
    fn windowed_size(&self) -> Result<[u32; 2], Box<dyn std::error::Error + Send + Sync>> {
        self.inner.windowed_size()
    }
    fn fullscreen(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.fullscreen()
    }
    fn pixel_shader_major(&self) -> Result<u8, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.pixel_shader_major()
    }
    fn render_mode(&self) -> Result<u32, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.render_mode()
    }
    fn resizable(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.resizable()
    }
    fn stretch_filter_supported(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.stretch_filter_supported()
    }
    fn linear_stretch_supported(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.linear_stretch_supported()
    }
    fn aspect_mode(&self) -> Result<u32, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.aspect_mode()
    }
    fn aspect_scaling(&self) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.aspect_scaling()
    }
    fn poll_font_dialog(
        &mut self,
        current: &[u8],
    ) -> Result<FontDialogResult, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.poll_font_dialog(current)
    }
    fn poll_text_dialog(
        &mut self,
        request: &TextDialogRequest,
    ) -> Result<TextDialogResult, Box<dyn std::error::Error + Send + Sync>> {
        // Comment dialogs without an interactive desktop IME modal cleanly cancel
        // rather than stalling indefinitely on headless or desktop hosts.
        let _ = request;
        Ok(TextDialogResult::Cancelled)
    }
    fn cancel_text_dialog(&mut self) {
        self.inner.cancel_text_dialog();
    }
    fn poll_message_dialog(
        &mut self,
        request: &MessageDialogRequest,
    ) -> Result<MessageDialogResult, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.poll_message_dialog(request)
    }
    fn apply(
        &mut self,
        request: &PlatformRequest,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        match request {
            PlatformRequest::Fullscreen(enabled) => {
                self.inner.apply(request)?;
                self.push_ui(json!({"op": "set_fullscreen", "enabled": *enabled}));
                Ok(())
            }
            PlatformRequest::WindowSize([w, h]) => {
                self.inner.apply(request)?;
                if *w > 0 && *h > 0 && *w <= 8192 && *h <= 8192 {
                    self.push_ui(json!({"op": "set_window_size", "size": [*w, *h]}));
                }
                Ok(())
            }
            PlatformRequest::Title(bytes) => {
                let text = text_codec::decode(self.inner.encoding, bytes)
                    .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned());
                self.push_ui(json!({"op": "set_title", "text": text}));
                Ok(())
            }
            PlatformRequest::Cursor { id, bitmap } => {
                if let Some(cursor) = bitmap
                    && cursor.width() > 0
                    && cursor.height() > 0
                    && let Ok(rgba) = cursor.rgba()
                {
                    let slot = id.saturating_add(1);
                    let ptr = Arc::as_ptr(cursor) as usize;
                    let (hx, hy) = cursor.hotspot();
                    if self.defined_cursors.get(&slot).copied() != Some(ptr) {
                        self.defined_cursors.insert(slot, ptr);
                        self.push_ui(json!({
                            "op": "define_cursor",
                            "id": slot,
                            "cursor": {
                                "frames": [{
                                    "width": cursor.width(),
                                    "height": cursor.height(),
                                    "hotspot": [hx, hy],
                                    "rgba": rgba,
                                }],
                                "steps": [[0, 1000]],
                            }
                        }));
                    }
                    if self.active_cursor != Some(slot) {
                        self.active_cursor = Some(slot);
                        self.push_ui(json!({
                            "op": "set_cursor",
                            "cursor": {"kind": "custom", "id": slot}
                        }));
                    }
                } else if self.active_cursor.is_some() {
                    self.active_cursor = None;
                    self.push_ui(json!({
                        "op": "set_cursor",
                        "cursor": {"kind": "standard", "shape": "default"}
                    }));
                }
                Ok(())
            }
            other => self.inner.apply(other),
        }
    }
}

enum Control {
    Tick {
        now: u64,
        inputs: Vec<InputFrame>,
        focused: bool,
    },
    Stop,
}

struct Product {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    ui: Vec<Value>,
    halted: bool,
    frames: u64,
    diagnostic: Value,
}

enum Output {
    Ready {
        size: [u32; 2],
        diagnostic: Value,
        pcm_output: PcmOutput,
        audio_control: HostAudioControl,
    },
    Frame(Product),
    Failed(String),
}

struct Worker {
    storage: Option<mpsc::SyncSender<Arc<dyn ClientStorage>>>,
    tx: Option<mpsc::SyncSender<Control>>,
    rx: Option<mpsc::Receiver<Output>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.storage.take();
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(Control::Stop);
        }
        self.rx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct SessionState {
    session: HostSession,
    backend: CrySirrorPlatformBackend,
    audio_control: HostAudioControl,
    #[cfg(all(feature = "wgpu-renderer", not(target_arch = "wasm32")))]
    gpu: Option<cmvs_wgpu::Renderer>,
    profile_id: String,
    renderer_kind: &'static str,
    frames: u64,
    focused: bool,
}

impl SessionState {
    fn open(config: &Config, storage: Arc<dyn ClientStorage>) -> Result<(Self, PcmOutput)> {
        let fs: Arc<dyn HostFs> = Arc::new(ClientStorageHostFs::new(
            Arc::clone(&storage),
            config.root.clone(),
        ));
        let encoding_policy = parse_encoding_policy(config.encoding.as_deref())?;
        let bootstrap = GameBootstrap::load(
            Arc::clone(&fs),
            Path::new(VIRTUAL_GAME_ROOT),
            config.profile.as_deref(),
            encoding_policy,
        )
        .map_err(|e| anyhow!("CMVS bootstrap failed: {e}"))?;
        let profile_id = bootstrap.game.selection.profile.id.to_owned();

        let font_bytes = load_font_bytes(config, &*storage)?;
        let font = FontRenderer::from_bytes(font_bytes, config.font_face_index)
            .map_err(|e| anyhow!("CMVS font load failed: {e}"))?;

        let profile = ProfileSystemSave::open_with_fs(
            Path::new(VIRTUAL_SAVE_ROOT),
            Path::new(VIRTUAL_GAME_ROOT),
            Arc::clone(&fs),
        )
        .context("CMVS profile save directory")?;

        let mut session = bootstrap
            .into_session(
                font,
                SessionConfig {
                    saves: SaveStorage::Profile(profile),
                    user_font_dir: None,
                    key_bindings: KeyBindingPolicy::Optional,
                    ..SessionConfig::default()
                },
            )
            .map_err(|e| anyhow!("CMVS session open failed: {e}"))?;

        let (audio, pcm_output) = NativeAudio::pull_with_fs(
            Path::new(VIRTUAL_GAME_ROOT),
            Arc::clone(&fs),
            AUDIO_SAMPLE_RATE,
            2,
        )
        .map_err(|e| anyhow!("CMVS audio mixer initialization failed: {e}"))?;
        let audio_control = audio.host_control();
        session
            .runtime
            .set_audio_backend(Box::new(audio))
            .map_err(|e| anyhow!("CMVS audio backend install failed: {e}"))?;

        let size = session.runtime.screen_size();
        let encoding = session.runtime.machine().text_encoding();
        let mut backend = CrySirrorPlatformBackend::new(size, encoding);
        let preferences = session.runtime.display_preferences();
        backend.inner.fullscreen = preferences.fullscreen;
        backend.inner.aspect = preferences.aspect_mode;
        backend.inner.scaling = preferences.aspect_scaling;
        backend.inner.render = supported_render_mode(&backend.inner, preferences.render_mode)
            .map_err(|e| anyhow!("CMVS render mode: {e}"))?;

        #[cfg(all(feature = "wgpu-renderer", not(target_arch = "wasm32")))]
        let (gpu, renderer_kind) = {
            let instance = wgpu::Instance::default();
            match cmvs_wgpu::Renderer::new(&instance, None) {
                Ok((renderer, _adapter)) => (Some(renderer), "wgpu-offscreen"),
                Err(_) => (None, "cpu"),
            }
        };
        #[cfg(not(all(feature = "wgpu-renderer", not(target_arch = "wasm32"))))]
        let renderer_kind = "cpu";

        Ok((
            Self {
                session,
                backend,
                audio_control,
                #[cfg(all(feature = "wgpu-renderer", not(target_arch = "wasm32")))]
                gpu,
                profile_id,
                renderer_kind,
                frames: 0,
                focused: true,
            },
            pcm_output,
        ))
    }

    fn diagnostic(&self) -> Value {
        json!({
            "profile": self.profile_id,
            "renderer": self.renderer_kind,
            "screen": self.session.runtime.screen_size(),
            "frames": self.frames,
            "steps": self.session.runtime.steps(),
        })
    }

    fn compose_frame(&mut self) -> Result<RgbaImage> {
        let linear = self.backend.inner.render == 1;
        #[cfg(all(feature = "wgpu-renderer", not(target_arch = "wasm32")))]
        if let Some(gpu) = self.gpu.as_mut() {
            let gpu_frame = self
                .session
                .with_gpu_target(linear, |target| match target {
                    GpuTarget::Scene(render_frame) => gpu.render(&render_frame),
                    GpuTarget::Movie {
                        image,
                        size,
                        render_mode,
                    } => gpu.render_image(image, size, render_mode),
                })
                .map_err(|e| anyhow!("CMVS wgpu compose failed: {e}"))?;
            let image = gpu_frame
                .read()
                .map_err(|e| anyhow!("CMVS wgpu frame readback failed: {e}"))?;
            if self.session.runtime.capture_due() {
                self.session
                    .runtime
                    .supply_capture(image.clone())
                    .map_err(|e| anyhow!("CMVS capture supply failed: {e}"))?;
            }
            return Ok(image);
        }

        self.session
            .compose_cpu_frame(linear, true)
            .map_err(|e| anyhow!("CMVS CPU compose failed: {e}"))
    }

    fn flush_preferences(&mut self) {
        let display = self.backend.inner.preferences();
        let _ = self.session.runtime.save_preferences(display);
    }

    fn tick(
        &mut self,
        elapsed_ms: u32,
        inputs: &[InputFrame],
        focused: bool,
    ) -> Result<Product> {
        if focused != self.focused {
            self.focused = focused;
            self.audio_control.set_active(focused);
            if !focused {
                self.session.driver.suspend();
                self.session.input.clear(self.session.runtime.input_mut());
            }
        }
        if !focused {
            return Ok(Product {
                width: self.backend.inner.size[0],
                height: self.backend.inner.size[1],
                rgba: Vec::new(),
                ui: Vec::new(),
                halted: false,
                frames: self.frames,
                diagnostic: self.diagnostic(),
            });
        }

        for frame in inputs {
            apply_input_frame(&mut self.session.input, frame);
        }
        self.session
            .runtime
            .poll_audio_output()
            .map_err(|e| anyhow!("CMVS audio update failed: {e}"))?;

        self.session.driver.latch_delta(elapsed_ms.min(250));
        let bindings = &self.session.bindings;
        let input_state = &mut self.session.input;
        self.session
            .driver
            .sample_input(self.session.runtime.input_mut(), |action_input| {
                input_state.sample(bindings, action_input);
            });

        let outcome = self
            .session
            .driver
            .run_slice_backend(
                &mut self.session.runtime,
                &mut FrameBudget::steps(TICK_STEP_BUDGET),
                &mut self.backend,
            )
            .map_err(|e| anyhow!("CMVS execution failed: {e}"))?;

        let mut ui = self.backend.take_ui();
        if let Some([x, y]) = self.session.runtime.input_mut().take_warp() {
            self.session.input.set_pointer(x, y);
            ui.push(json!({"op": "warp_pointer", "position": [x, y]}));
        }

        match outcome {
            FrameOutcome::Yield => {
                self.session
                    .driver
                    .finish_frame(&mut self.session.runtime, 0)
                    .map_err(|e| anyhow!("CMVS finish frame failed: {e}"))?;
                let image = self.compose_frame()?;
                let width = image.width();
                let height = image.height();
                let rgba = image.pixels().to_vec();
                self.backend.inner.frame = Some(image);
                self.frames += 1;
                Ok(Product {
                    width,
                    height,
                    rgba,
                    ui,
                    halted: false,
                    frames: self.frames,
                    diagnostic: self.diagnostic(),
                })
            }
            FrameOutcome::BudgetExhausted | FrameOutcome::Inactive => Ok(Product {
                width: self.backend.inner.size[0],
                height: self.backend.inner.size[1],
                rgba: Vec::new(),
                ui,
                halted: false,
                frames: self.frames,
                diagnostic: self.diagnostic(),
            }),
            FrameOutcome::Stopped(RuntimeEvent::Quit) => {
                self.flush_preferences();
                Ok(Product {
                    width: self.backend.inner.size[0],
                    height: self.backend.inner.size[1],
                    rgba: Vec::new(),
                    ui,
                    halted: true,
                    frames: self.frames,
                    diagnostic: self.diagnostic(),
                })
            }
            FrameOutcome::Stopped(event) => {
                self.flush_preferences();
                bail!("CMVS runtime stopped visibly: {event:?}");
            }
        }
    }
}

impl Worker {
    fn new(config: Config) -> Result<Self> {
        let (storage, srx) = mpsc::sync_channel::<Arc<dyn ClientStorage>>(1);
        let (tx, commands) = mpsc::sync_channel(1);
        let (products, rx) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("crysirror-cmvs-session".into())
            .spawn(move || {
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                    let storage = srx
                        .recv()
                        .context("CMVS resource capability disconnected")?;
                    let (mut state, pcm_output) = SessionState::open(&config, storage)?;
                    let size = state.session.runtime.screen_size();
                    products
                        .send(Output::Ready {
                            size,
                            diagnostic: state.diagnostic(),
                            pcm_output,
                            audio_control: state.audio_control.clone(),
                        })
                        .ok();
                    let mut last_now: Option<u64> = None;
                    while let Ok(command) = commands.recv() {
                        match command {
                            Control::Stop => {
                                state.flush_preferences();
                                break;
                            }
                            Control::Tick {
                                now,
                                inputs,
                                focused,
                            } => {
                                let elapsed = last_now
                                    .replace(now)
                                    .map_or(16, |prev| now.saturating_sub(prev).min(100))
                                    as u32;
                                let product = state.tick(elapsed, &inputs, focused)?;
                                let halted = product.halted;
                                if products.send(Output::Frame(product)).is_err() || halted {
                                    break;
                                }
                            }
                        }
                    }
                    state.flush_preferences();
                    Ok(())
                }));
                let error = match run {
                    Ok(Ok(())) => None,
                    Ok(Err(err)) => Some(format!("{err:#}")),
                    Err(_) => Some("CMVS session worker panicked".into()),
                };
                if let Some(error) = error {
                    let _ = products.send(Output::Failed(error));
                }
            })?;
        Ok(Self {
            storage: Some(storage),
            tx: Some(tx),
            rx: Some(rx),
            handle: Some(handle),
        })
    }
}

fn parse_encoding_policy(value: Option<&str>) -> Result<EncodingPolicy> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("auto") => Ok(EncodingPolicy::AutoDefaultShiftJis),
        Some("shift-jis") | Some("shift_jis") | Some("sjis") => {
            Ok(EncodingPolicy::Explicit(TextEncoding::ShiftJis))
        }
        Some("gbk") => Ok(EncodingPolicy::Explicit(TextEncoding::Gbk)),
        Some("utf-8") | Some("utf8") => Ok(EncodingPolicy::Explicit(TextEncoding::Utf8)),
        Some(other) => bail!("unsupported CMVS text encoding: {other:?}"),
    }
}

fn load_font_bytes(config: &Config, storage: &dyn ClientStorage) -> Result<Vec<u8>> {
    if let Some(rel) = config.default_font.as_deref() {
        let vfs = VfsPath::new(Mount::Asset, rel).context("CMVS default_font path")?;
        let reader = storage
            .open_asset(&vfs)
            .map_err(|e| anyhow!("open CMVS default_font {rel}: {e}"))?;
        let len = reader
            .len()
            .map_err(|e| anyhow!("stat CMVS default_font {rel}: {e}"))?;
        ensure!(
            len > 0 && len <= MAX_FONT_BYTES as u64,
            "CMVS default_font exceeds font byte budget"
        );
        let mut bytes = vec![0u8; len as usize];
        let mut offset = 0usize;
        while offset < bytes.len() {
            let n = reader
                .read_at(offset as u64, &mut bytes[offset..])
                .map_err(|e| anyhow!("read CMVS default_font {rel}: {e}"))?;
            ensure!(n > 0, "unexpected EOF reading CMVS default_font");
            offset += n;
        }
        return Ok(bytes);
    }
    if let Some(path) = config.font_file.as_deref() {
        ensure!(
            path.is_absolute(),
            "CMVS host font_file must be an absolute path"
        );
        let meta = std::fs::metadata(path)
            .with_context(|| format!("CMVS font_file metadata {}", path.display()))?;
        ensure!(
            meta.is_file(),
            "CMVS font_file is not a regular file: {}",
            path.display()
        );
        ensure!(
            meta.len() > 0 && meta.len() <= MAX_FONT_BYTES as u64,
            "CMVS font_file exceeds font byte budget"
        );
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        std::fs::File::open(path)
            .with_context(|| format!("open CMVS font_file {}", path.display()))?
            .take(MAX_FONT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_FONT_BYTES,
            "CMVS font_file exceeds font byte budget"
        );
        return Ok(bytes);
    }
    bail!("CMVS integrated runtime requires a font (--font or host system Japanese font)")
}

pub struct IntegratedVm {
    client: ClientId,
    worker: Worker,
    ready: bool,
    pending: bool,
    halted: bool,
    size: [u32; 2],
    inputs: Vec<InputFrame>,
    last_sample: Option<(u64, InputFrame)>,
    pcm_output: Option<PcmOutput>,
    audio_control: Option<HostAudioControl>,
    last_pcm_now: Option<u64>,
    pcm_remainder: u64,
    pcm_buf: Vec<[f32; 2]>,
    frames: u64,
    diagnostic: Value,
}

impl IntegratedVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        let initial_size = config.screen.unwrap_or([1280, 720]);
        Ok(Self {
            client,
            worker: Worker::new(config)?,
            ready: false,
            pending: false,
            halted: false,
            size: initial_size,
            inputs: Vec::new(),
            last_sample: None,
            pcm_output: None,
            audio_control: None,
            last_pcm_now: None,
            pcm_remainder: 0,
            pcm_buf: Vec::new(),
            frames: 0,
            diagnostic: json!({}),
        })
    }

    fn emit_ui(&self, host: &mut dyn HostServices, ops: Vec<Value>) -> Result<()> {
        if !ops.is_empty() {
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"ui": ops}))?,
            )?;
        }
        Ok(())
    }

    fn pump_pcm(&mut self, host: &mut dyn HostServices, focused: bool) -> Result<()> {
        if let Some(ctrl) = self.audio_control.as_ref() {
            ctrl.set_active(focused);
        }
        let Some(pcm_output) = self.pcm_output.as_mut() else {
            return Ok(());
        };
        let now = host.now_ms();
        let elapsed_ms = self
            .last_pcm_now
            .replace(now)
            .map_or(0, |prev| now.saturating_sub(prev).min(2000));
        if elapsed_ms == 0 || !focused {
            return Ok(());
        }
        let numerator = elapsed_ms
            .saturating_mul(u64::from(AUDIO_SAMPLE_RATE))
            .saturating_add(self.pcm_remainder);
        let frames = (numerator / 1000) as usize;
        self.pcm_remainder = numerator % 1000;
        if frames == 0 {
            return Ok(());
        }
        self.pcm_buf.resize(frames, [0.0; 2]);
        pcm_output.fill_f32(&mut self.pcm_buf);
        host.submit_pcm(self.client, AUDIO_SAMPLE_RATE, &self.pcm_buf)?;
        Ok(())
    }

    fn poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        loop {
            let Some(rx) = self.worker.rx.as_ref() else {
                break;
            };
            match rx.try_recv() {
                Ok(Output::Ready {
                    size,
                    diagnostic,
                    pcm_output,
                    audio_control,
                }) => {
                    self.ready = true;
                    self.size = size;
                    self.diagnostic = diagnostic;
                    self.pcm_output = Some(pcm_output);
                    self.audio_control = Some(audio_control);
                    self.last_pcm_now = Some(host.now_ms());
                    self.pcm_remainder = 0;
                }
                Ok(Output::Failed(message)) => bail!("{message}"),
                Ok(Output::Frame(product)) => {
                    self.pending = false;
                    self.halted = product.halted;
                    self.frames = product.frames;
                    self.diagnostic = product.diagnostic;
                    self.emit_ui(host, product.ui)?;
                    if !product.rgba.is_empty() {
                        if self.size != [product.width, product.height] {
                            host.request_canvas_size(self.client, [product.width, product.height])?;
                            self.size = [product.width, product.height];
                        }
                        let asset = host.present_surface(
                            self.client,
                            FRAME,
                            product.width,
                            product.height,
                            &product.rgba,
                        )?;
                        host.submit(
                            self.client,
                            &[Command::PutVisual {
                                id: FRAME,
                                node: VisualNode {
                                    z: 0,
                                    visual: Visual::Sprite(Sprite {
                                        asset,
                                        bounds: Rect {
                                            x: 0,
                                            y: 0,
                                            width: product.width,
                                            height: product.height,
                                        },
                                        tint: Color([255; 4]),
                                    }),
                                },
                            }],
                        )?;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) if self.halted => break,
                Err(_) => bail!("CMVS integrated session worker disconnected"),
            }
        }
        Ok(())
    }
}

impl VmAdapter for IntegratedVm {
    fn engine_id(&self) -> &'static str {
        "cmvs"
    }

    fn snapshot_schema(&self) -> u32 {
        1
    }

    fn preparation_pending(&self) -> bool {
        !self.ready
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        let mut run = || -> Result<VmYield> {
            if let Some(sender) = self.worker.storage.take() {
                sender
                    .try_send(host.storage(self.client)?)
                    .map_err(|_| anyhow!("CMVS resource capability delivery failed"))?;
            }
            let was_ready = self.ready;
            self.poll(host)?;
            if self.halted {
                return Ok(VmYield::Halted);
            }
            let focused = host.window_focused(self.client)?.unwrap_or(true);
            // Pull 48 kHz stereo PCM on every host tick in lockstep with
            // CrySirror's audio mixer clock, independent of worker GPU/VM
            // latency, so slow frames never inject silence gaps or bursts.
            self.pump_pcm(host, focused)?;
            let sample = (host.now_ms(), input);
            if self.last_sample != Some(sample) {
                self.last_sample = Some(sample);
                if input.buttons_pressed != 0 || self.inputs.last().is_none_or(|p| *p != input) {
                    ensure!(self.inputs.len() < 4096, "CMVS pending input budget");
                    self.inputs.push(input);
                }
            }
            if self.ready && was_ready && !self.pending {
                let inputs = std::mem::take(&mut self.inputs);
                self.worker
                    .tx
                    .as_ref()
                    .context("CMVS command channel closed")?
                    .try_send(Control::Tick {
                        now: host.now_ms(),
                        inputs,
                        focused,
                    })
                    .context("CMVS frame admission")?;
                self.pending = true;
            }
            Ok(VmYield::WaitUntil(host.now_ms().saturating_add(1)))
        };
        run().map_err(|e| Error::Io(format!("CMVS integrated: {e:#}")))
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "CMVS integrated snapshots; use native saves",
        ))
    }

    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "CMVS integrated snapshots; use native saves",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "runtime": "cmvs-integrated",
            "ready": self.ready,
            "worker_pending": self.pending,
            "halted": self.halted,
            "size": self.size,
            "frames": self.frames,
            "native": self.diagnostic,
        }))
        .unwrap_or_default()
    }
}
