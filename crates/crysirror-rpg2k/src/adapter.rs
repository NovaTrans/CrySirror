// SPDX-License-Identifier: MPL-2.0
//! Session adapter: loads the project, drives the scene stack once per frame
//! at 60 Hz and presents draws, transitions, music and sounds through the
//! host services.
use crate::app::{Act, Scene, Sys, Title};
use crate::assets::{Assets, Ini, encoding_for, guess_encoding};
use crate::audio::Audio;
use crate::game::Game;
use crate::gfx::{Frame, Glyphs};
use crate::lcf;
use crate::ui::Ctx;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::layer_presenter::{Frame as PFrame, Presenter, RuleFrame};
use serde::Deserialize;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// 2000 or 2003, from the database `ldb_id` at detection time.
    pub edition: u16,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub font: Option<String>,
    /// `FullPackageFlag=1`: the game ships every resource and needs no RTP.
    #[serde(default)]
    pub full_package: bool,
}

struct Running {
    assets: Assets,
    game: Game,
    scenes: Vec<Box<dyn Scene>>,
    glyphs: Glyphs,
    meta: Option<Arc<dyn crysirror_core::service::ImageMetadata>>,
    fonts: Option<Arc<dyn crysirror_core::service::FontLibrary>>,
    audio: Audio,
    presenter: Presenter,
    rule_id: u32,
    rule_kind: Option<(i32, bool)>,
    rule: Option<Arc<RgbaImage>>,
    erased: bool,
    next_time: u64,
}

pub struct Adapter {
    client: ClientId,
    config: Config,
    run: Option<Running>,
    ended: bool,
    frames: u64,
    location: serde_json::Value,
}

fn pick_font(fonts: Option<&Arc<dyn crysirror_core::service::FontLibrary>>, wanted: Option<&str>) -> String {
    let Some(f) = fonts else { return "default".into() };
    for name in wanted.into_iter().chain(["RPG2000", "RM2000", "MS Gothic", "ＭＳ ゴシック", "MS PGothic", "Osaka", "Hiragino Sans", "Noto Sans CJK JP"]) {
        if let Ok(Some(alias)) = f.resolve_alias(name) {
            return alias;
        }
    }
    "default".into()
}

impl Adapter {
    fn start(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client)?;
        let probe = Assets::new(self.client, storage.clone(), encoding_rs::SHIFT_JIS);
        let ldb = probe.read_file("RPG_RT.ldb").context("RPG_RT.ldb")?;
        let lmt = probe.read_file("RPG_RT.lmt").context("RPG_RT.lmt")?;
        let db = lcf::Database::load(&ldb)?;
        let tree = lcf::TreeMap::load(&lmt)?;
        let ini_bytes = probe.read_file("RPG_RT.ini").ok();
        let mut enc = self.config.encoding.as_deref().and_then(encoding_for);
        let ini = ini_bytes.as_ref().map(|b| Ini::parse(b, encoding_rs::SHIFT_JIS));
        if enc.is_none() {
            enc = ini.as_ref().and_then(|i| i.encoding.as_deref()).and_then(encoding_for);
        }
        let enc = enc.unwrap_or_else(|| {
            let samples: Vec<&[u8]> = db.actors.iter().map(|a| a.name.0.as_slice()).chain(db.items.iter().map(|i| i.name.0.as_slice())).chain(std::iter::once(db.terms.new_game.0.as_slice())).collect();
            guess_encoding(&samples)
        });
        log::info!("RPG Maker {} project, code page {}", if db.is2k3() { 2003 } else { 2000 }, enc.name());
        let assets = Assets::new(self.client, storage, enc);
        let seed = h.now_ms() ^ 0x9e37_79b9_7f4a_7c15;
        let mut game = Game::new(Rc::new(db), Rc::new(tree), enc, seed);
        game.has_savegame = (1..=15).any(|i| assets.read_save(i).is_some());
        let meta = h.image_metadata(self.client).ok();
        let fonts = h.font_library(self.client).ok();
        let font = pick_font(fonts.as_ref(), self.config.font.as_deref());
        log::info!("RPG Maker 2000/2003 font {font}");
        h.request_canvas_size(self.client, [320, 240])?;
        let mut scenes: Vec<Box<dyn Scene>> = Vec::new();
        let skip_title = game.is2k3 && !game.db.system.show_title || std::env::var_os("CRYSIRROR_RPG2K_NEW_GAME").is_some();
        if skip_title {
            let mut sys = Sys { assets: &assets };
            scenes.push(Box::new(crate::app::new_game(&mut game, &mut sys)?));
        } else {
            scenes.push(Box::new(Title::new(&game, &assets)));
        }
        self.run = Some(Running { assets, game, scenes, glyphs: Glyphs::new(font), meta, fonts, audio: Audio::default(), presenter: Presenter::default(), rule_id: 1, rule_kind: None, rule: None, erased: false, next_time: 0 });
        Ok(())
    }

    fn tick(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.ended {
            return Ok(VmYield::Halted);
        }
        if self.run.is_none() {
            self.start(h)?;
        }
        let client = self.client;
        let r = self.run.as_mut().unwrap();
        r.audio.poll(client, h)?;
        if !r.presenter.finish_freeze(client, h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        r.glyphs.poll();
        r.game.input.update(input.buttons_down, input.buttons_pressed);
        r.game.midi_ticks = r.audio.music_ticks(client, h);
        // Scene update.
        let act = {
            let top = r.scenes.last_mut().context("scene stack empty")?;
            let mut sys = Sys { assets: &r.assets };
            top.update(&mut r.game, &mut sys)
        };
        match act {
            Act::None => {}
            Act::Push(s) => r.scenes.push(s),
            Act::Pop => {
                r.scenes.pop();
                if let Some(s) = r.scenes.last_mut() {
                    s.resumed(&mut r.game);
                }
            }
            Act::ToMap => {
                while r.scenes.len() > 1 && !r.scenes.last().is_some_and(|s| s.is_map()) {
                    r.scenes.pop();
                }
                if let Some(s) = r.scenes.last_mut() {
                    s.resumed(&mut r.game);
                }
            }
            Act::Replace(s) => {
                r.scenes.pop();
                r.scenes.push(s);
            }
            Act::ToTitle => {
                r.scenes.clear();
                r.game.battle = None;
                r.game.map = None;
                r.game.pending_message = None;
                r.game.message_active = false;
                r.game.has_savegame = (1..=15).any(|i| r.assets.read_save(i).is_some());
                r.scenes.push(Box::new(Title::new(&r.game, &r.assets)));
            }
            Act::Exit => {
                self.ended = true;
                return Ok(VmYield::Halted);
            }
        }
        if r.scenes.is_empty() {
            self.ended = true;
            return Ok(VmYield::Halted);
        }
        // Audio.
        let enc = r.game.enc;
        let decode = |b: &lcf::Bytes| enc.decode_without_bom_handling(&b.0).0.into_owned();
        for m in std::mem::take(&mut r.game.music) {
            r.audio.music(client, h, &r.assets, m, decode)?;
        }
        for s in std::mem::take(&mut r.game.sounds) {
            let name = decode(&s.name);
            r.audio.sound(client, h, &r.assets, &s, &name)?;
        }
        if std::mem::take(&mut r.game.fullscreen_toggles) > 0 {
            let enabled = !h.window_fullscreen(client)?.unwrap_or(false);
            h.submit_engine(client, 1, &serde_json::to_vec(&serde_json::json!({"ui":[{"op":"set_fullscreen","enabled":enabled}]}))?)?;
        }
        // Draw.
        let mut frame = Frame::new(client);
        let system = r.assets.try_image("System", &r.game.system_graphic());
        let stretch = r.game.s.system.message_stretch == 0;
        let transition = r.scenes.last_mut().and_then(|s| s.as_map()).and_then(|m| m.transition.clone());
        let map_erased = r.scenes.last_mut().and_then(|s| s.as_map()).is_some_and(|m| m.erased && m.transition.is_none());
        {
            let mut ctx = Ctx { assets: &r.assets, glyphs: &mut r.glyphs, meta: r.meta.as_ref(), fonts: r.fonts.as_ref(), system, stretch, frame: &mut frame };
            let draw_scene = !(map_erased || transition.as_ref().is_some_and(|t| t.erase && t.started && t.kind != 20));
            if draw_scene {
                let top = r.scenes.last_mut().unwrap();
                top.draw(&mut ctx, &r.game);
            } else if let Some(m) = r.scenes.last_mut().and_then(|s| s.as_map()) {
                // While erased only the message box remains visible.
                m.message.draw(&mut ctx, &r.game);
            }
        }
        // Transition mapping onto the presenter.
        let mut pf = PFrame { rule: None, size: [320, 240], freeze: false, frozen_alpha: 0, brightness: 255, rate: 60, draws: frame.draws };
        if let Some(t) = transition {
            if !t.started {
                if let Some(m) = r.scenes.last_mut().and_then(|s| s.as_map())
                    && let Some(tt) = &mut m.transition
                {
                    tt.started = true;
                }
                if t.kind != 20 && !(t.erase && r.erased) {
                    // Capture what is on screen now, then cover with it.
                    pf.freeze = true;
                    pf.draws = Vec::new();
                    r.presenter.present(client, h, pf)?;
                    return Ok(VmYield::BudgetExhausted);
                }
            } else if t.kind != 20 && t.kind != 19 {
                let p = t.progress();
                pf.frozen_alpha = 255;
                if t.kind == 0 || t.kind == 18 {
                    pf.frozen_alpha = ((1. - p) * 255.) as u8;
                } else {
                    if r.rule_kind != Some((t.kind, t.erase)) {
                        r.rule = Some(Arc::new(rule_mask(client, t.kind, t.erase, &mut r.game.rng)?));
                        r.rule_kind = Some((t.kind, t.erase));
                        r.rule_id += 1;
                    }
                    pf.rule = Some(RuleFrame { id: r.rule_id, pixels: r.rule.clone().unwrap(), progress: p, vague: 2 });
                }
            }
            r.erased = t.erase && t.kind != 20;
        } else {
            r.erased = map_erased;
        }
        r.presenter.present(client, h, pf)?;
        self.frames += 1;
        if self.frames % 30 == 0 {
            let g = &r.game;
            let loc = serde_json::json!({
                "scene": r.scenes.last().map(|s| s.name()),
                "map": g.map.as_ref().map(|m| m.id),
                "x": g.has_map().then(|| g.player_pos().0),
                "y": g.has_map().then(|| g.player_pos().1),
                "gold": g.s.inventory.gold,
                "party": g.party(),
                "battle": g.battle.as_ref().map(|b| b.troop.id),
            });
            if loc != self.location {
                log::info!("RPG Maker 2000/2003 frame {} {}", self.frames, loc);
                self.location = loc;
            }
        }
        // 60 Hz frame clock.
        let now = h.now_ms();
        if r.next_time == 0 || now.saturating_sub(r.next_time) > 100 {
            r.next_time = now;
        }
        r.next_time += if self.frames % 3 == 0 { 16 } else { 17 };
        Ok(VmYield::WaitUntil(r.next_time))
    }
}

/// Rule mask for transition `kind`: the red channel orders the pixels; low
/// values leave the old image first.
fn rule_mask(client: ClientId, kind: i32, erase: bool, rng: &mut crate::game::Rng) -> Result<RgbaImage> {
    let (w, h) = (320usize, 240usize);
    let mut px = vec![0u8; w * h * 4];
    let mut random_blocks = |n: usize, bias: i32| -> Vec<f32> {
        let cols = w.div_ceil(n);
        let rows = h.div_ceil(n);
        let mut v = vec![0f32; cols * rows];
        for (i, x) in v.iter_mut().enumerate() {
            let r = rng.range(0, 1000) as f32 / 1000.;
            let y = (i / cols) as f32 / rows as f32;
            *x = match bias {
                1 => y * 0.6 + r * 0.4,
                -1 => (1. - y) * 0.6 + r * 0.4,
                _ => r,
            };
        }
        v
    };
    let blocks = match kind {
        1 => Some((random_blocks(8, 0), 8)),
        2 => Some((random_blocks(8, 1), 8)),
        3 => Some((random_blocks(8, -1), 8)),
        17 => Some((random_blocks(4, 0), 4)),
        _ => None,
    };
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / (w - 1) as f32, y as f32 / (h - 1) as f32);
            let dx = ((x as f32 - 160.) / 160.).abs();
            let dy = ((y as f32 - 120.) / 120.).abs();
            let v = if let Some((b, n)) = &blocks {
                b[(y / n) * w.div_ceil(*n) + x / n]
            } else {
                match kind {
                    4 => (y % 8) as f32 / 8.,
                    5 => {
                        if (x / 4) % 2 == 0 {
                            fy
                        } else {
                            1. - fy
                        }
                    }
                    6 => {
                        if (y / 4) % 2 == 0 {
                            fx
                        } else {
                            1. - fx
                        }
                    }
                    7 => 1. - dx.max(dy),
                    8 | 16 => dx.max(dy),
                    9 => 1. - fy,
                    10 => fy,
                    11 => 1. - fx,
                    12 => fx,
                    13 => {
                        if erase {
                            dx
                        } else {
                            1. - dx
                        }
                    }
                    14 => {
                        if erase {
                            dy
                        } else {
                            1. - dy
                        }
                    }
                    15 => {
                        if erase {
                            dx.min(dy)
                        } else {
                            1. - dx.min(dy)
                        }
                    }
                    _ => fx,
                }
            };
            let red = (v.clamp(0., 1.) * 254.) as u8;
            let i = (y * w + x) * 4;
            px[i..i + 4].copy_from_slice(&[red, red, red, 255]);
        }
    }
    Ok(RgbaImage::new(client, [w as u32, h as u32], px.into())?)
}

impl VmAdapter for Adapter {
    fn preparation_pending(&self) -> bool {
        false
    }
    fn engine_id(&self) -> &'static str {
        "rpg2k"
    }
    fn snapshot_schema(&self) -> u32 {
        0
    }
    fn diagnostics(&self) -> Vec<u8> {
        let missing = self.run.as_ref().map(|r| r.audio.missing.clone()).unwrap_or_default();
        serde_json::to_vec(&serde_json::json!({"edition": self.config.edition, "frames": self.frames, "location": self.location, "missing_audio": missing})).unwrap_or_default()
    }
    fn step(&mut self, h: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        self.tick(h, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("RPG Maker 2000/2003 VM snapshot; the game's own save slots are supported"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("RPG Maker 2000/2003 VM snapshot"))
    }
}

struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone()).context("RPG Maker 2000/2003 configuration")?;
        ensure!(config.edition == 2000 || config.edition == 2003, "unsupported RPG Maker edition {}", config.edition);
        VfsPath::new(Mount::Asset, "RPG_RT.ldb")?;
        Ok(Box::new(Adapter { client, config, run: None, ended: false, frames: 0, location: serde_json::Value::Null }))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("rpg2k", Arc::new(Factory))
}
