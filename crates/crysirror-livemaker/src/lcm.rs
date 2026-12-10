// SPDX-License-Identifier: MPL-2.0
//! LiveCinema timelines (`*.lcm`, `TLiveBaseCinema`).
//!
//! Layout from the 102 Processing runtime (static analysis): header reader
//! 0x154CB4, track factory 0x154BDC (0 Image, 1 Label, 2 Box, 3 Wipe,
//! 4 Sound, 5 Tile, 6 Particle, 7 Fire), base track reader 0x14CD0C, image
//! track readers 0x150010/0x150874, label 0x1538FC, box 0x1527DC, sound
//! track reader 0x154534 (wipe 0x153C64, tile 0x151764, particle 0x1562C4
//! and fire 0x1575C8 are known but unused by the validated titles and fail
//! by name). Times are
//! 1/60 s frames (the staff roll's sound track spans 4505 frames for a
//! 75.1 s OGG; versions ≤ 106 store half values and are doubled on load).
//! Each "start" value of a track is taken from its parent track's end value
//! when the track is chained (getters 0x14F4C4/0x14F654/0x14F478).
use crate::lsb::{Reader, cp932};
use crate::value::Value;
use anyhow::{Result, bail, ensure};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImageTrack {
    pub source: String,
    pub start_pos: [i32; 2],
    pub end_pos: [i32; 2],
    /// Unnamed point read first (+56).
    pub origin: [i32; 2],
    pub zoom: [f64; 2],
    pub zoom_y: [f64; 2],
    /// Per-axis key interpolation selectors at +80/+81 and +136/+137.
    #[serde(default)]
    pub position_ease: [u8; 2],
    #[serde(default)]
    pub zoom_ease: [u8; 2],
    /// Native clip alpha at the start and end key.

    pub alpha_pair: [i32; 2],
    /// FLOATANGLE in degrees at the start (+88, chained) and end (+96) key,
    /// eased by +148; applied as `deg·π/180` (constant π at 0x14FDFC).
    #[serde(default)]
    pub angle: [f64; 2],
    #[serde(default)]
    pub angle_ease: u8,
    #[serde(default)]
    pub clip: Clip,
    /// BLURSPAN start/end (+188 chained/+192) and BLURDELAY (+196/+200).
    #[serde(default)]
    pub blur: [i32; 4],
}

/// Clip rectangle keys (image +152..+185, box +92..+125): origin and size,
/// each start (chained from the parent's end) → end, eased per axis. A
/// non-positive interpolated size means no clip (0x14F80C / 0x151F44).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Clip {
    pub origin: [[i32; 2]; 2],
    pub size: [[i32; 2]; 2],
    pub ease: [u8; 2],
}
impl Clip {
    fn read(r: &mut Reader) -> Result<Self> {
        let (o0, s0, o1, s1) = (point(r)?, point(r)?, point(r)?, point(r)?);
        Ok(Self { origin: [o0, o1], size: [s0, s1], ease: [r.u8()?, r.u8()?] })
    }
    /// [x, y, w, h] at a frame, None when there is no clip.
    pub fn at(&self, first: &Clip, frame: i32, span: i32) -> Option<[i32; 4]> {
        let w = position_at(first.size[1][0], self.size[1][0], frame, span, self.ease[0]);
        let h = position_at(first.size[1][1], self.size[1][1], frame, span, self.ease[1]);
        if w <= 0 || h <= 0 {
            return None;
        }
        let x = position_at(first.origin[1][0], self.origin[1][0], frame, span, self.ease[0]);
        let y = position_at(first.origin[1][1], self.origin[1][1], frame, span, self.ease[1]);
        Some([x, y, w, h])
    }
    /// The start keys of a clip with no parent are its own start values.
    pub fn as_first(&self) -> Clip {
        Clip { origin: [self.origin[0]; 2], size: [self.size[0]; 2], ease: self.ease }
    }
}

/// TLabelFrame (reader 0x1538FC): image-base keys plus caption fields.
/// Size: widest line × (FONTHEIGHT·lines + LINESPACE·(lines−1)) (0x1534EC).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LabelTrack {
    pub image: ImageTrack,
    pub text: String,
    /// +220 (ANTIALIAS; 1 in 364 of 379 corpus labels).
    pub antialias: bool,
    pub font: String,
    /// +228 FONTHEIGHT (constructor default 12).
    pub height: i32,
    /// +232 LINESPACE (≥ 103).
    pub space: i32,
    /// +236 FONTSTYLE (Delphi font style set: 1 bold, 2 italic) and +252
    /// HALIGN, from the caption setters the label draw calls (0x153130).
    pub b236: u8,
    /// +240 FONTCOLOR (constructor default 0xFFFFFF).
    pub color: i32,
    pub b252: u8,
}

/// TBoxFrame (reader 0x1527DC, apply 0x151F44). Each pair is start (chained
/// from the parent's end) → end.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BoxTrack {
    /// +64 start, +56 end position; +72/+73 eases.
    pub pos: [[i32; 2]; 2],
    pub ease: [u8; 2],
    /// +76/+80 start size, +84/+88 end size.
    pub size: [[i32; 2]; 2],
    /// +136/+140 ALPHA (0 reads as 255).
    pub alpha: [i32; 2],
    /// +144/+148 COLOR, interpolated per channel.
    pub color: [i32; 2],
    /// +152/+156 BORDERWIDTH, +160/+164 BORDERCOLOR.
    pub border_width: [i32; 2],
    pub border_color: [i32; 2],
    pub clip: Clip,
    /// +168..+180 (≥ 109): BLURSPAN/BLURDELAY pairs, as for images.
    pub blur: [i32; 4],
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SoundTrack {
    pub source: String,
    pub volume: [i32; 2],
    pub looping: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TrackKind {
    Image(ImageTrack),
    Label(LabelTrack),
    Box(BoxTrack),
    Tile(TileTrack),
    Wipe(WipeTrack),
    Particle(Box<ParticleTrack>),
    Fire(FireTrack),
    Sound(SoundTrack),
}

/// TTileFrame (reader 0x151764, apply 0x150B34): an image track whose
/// picture tiles a rectangle. Pairs are start (chained from the parent's
/// end) → end: size (+232/+236 → +240/+244), scroll (+248/+252 →
/// +256/+260, eases +264/+265) and the static distance (+268/+272); scroll
/// and distance feed TLiveTile's SCROLLX/Y and DISTANCEX/Y (names inferred
/// from the target component).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TileTrack {
    pub image: ImageTrack,
    pub size: [[i32; 2]; 2],
    pub scroll: [[i32; 2]; 2],
    pub scroll_ease: [u8; 2],
    pub distance: [i32; 2],
}

/// TParticleFrame (reader 0x1562C4, apply 0x155AB8): a ParticleNew driven
/// by the timeline. Everything after the source is stored only when the
/// source is non-empty. Pairs are start (chained) → end.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParticleTrack {
    pub source: String,
    /// +152 PARTMOTION, +148 INDEX (pre-roll ms), +256 LiveMotion source.
    pub motion: u8,
    pub preroll: i32,
    pub motion_source: bool,
    /// Emitter record (0x1334C4 with a record): interval base (+156→+160)
    /// and random range (+164→+168); appear x (+172→+180, ease +204) and
    /// y (+176→+184, ease +205); random x range (+188→+196) and y
    /// (+192→+200).
    pub interval: [[i32; 2]; 2],
    pub appear: [[i32; 2]; 2],
    pub appear_ease: [u8; 2],
    pub spread: [[i32; 2]; 2],
    /// PARAM/PARAM2/PARAM3 start (+208/+224/+240) → end (+216/+232/+248).
    pub params: [[f64; 2]; 3],
    /// Emitter box: position (+64→+56, eases +72/+73), size (+76/+80 →
    /// +84/+88), clip, alpha (+136→+140).
    pub pos: [[i32; 2]; 2],
    pub ease: [u8; 2],
    pub size: [[i32; 2]; 2],
    pub clip: Clip,
    pub alpha: [i32; 2],
}

/// TFireFrame (reader 0x1575C8, apply 0x156D84): a FireNew driven by the
/// timeline: box position and size (the buffer size), clip, zoom x
/// (+136→+152) and y (+144→+160) with eases +168/+169, POWER +172.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FireTrack {
    pub pos: [[i32; 2]; 2],
    pub ease: [u8; 2],
    pub size: [[i32; 2]; 2],
    pub clip: Clip,
    pub zoom: [[f64; 2]; 2],
    pub zoom_ease: [u8; 2],
    pub power: i32,
}

/// TWipeFrame (reader 0x153C64): a screen wipe of a whole-screen cinema
/// (started through 0x1785A4 only when the cinema is not embedded in a
/// component, so it has no effect on Cinema objects and LiveMotion images).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WipeTrack {
    pub wipe: u8,
    pub mask: String,
    pub params: [i32; 2],
    pub reverse: bool,
    pub b101: u8,
}
impl TrackKind {
    /// The image-base keys of image and label tracks.
    pub fn image(&self) -> Option<&ImageTrack> {
        match self {
            TrackKind::Image(i) => Some(i),
            TrackKind::Label(l) => Some(&l.image),
            TrackKind::Tile(t) => Some(&t.image),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub parent: i32,
    #[serde(default)]
    pub has_successor: bool,
    pub start: i32,
    pub duration: i32,
    pub lane: i32,
    /// Base field +28; used as the drawing order (inferred: background,
    /// sparkle and staff tracks of the staff roll are 1, 2, 3).
    pub order: i32,
    pub name: String,
    /// Base +32/+33: horizontal/vertical flip passed to the drawn picture
    /// (0x150500 → 0x12CB84); +40: drawn on the other screen of a
    /// whole-screen cinema (0x14F80C/0x155AB8 select screen ^ 1).
    #[serde(default)]
    pub flip: [bool; 2],
    #[serde(default)]
    pub back: bool,
    pub kind: TrackKind,
}

/// Typed clip fields behind the live102 COP getter/setter vtables.
enum Field<'a> {
    Int(&'a mut i32),
    Float(&'a mut f64),
    Text(&'a mut String),
}

fn image_field(i: &mut ImageTrack, id: i32) -> Result<Field<'_>> {
    Ok(match id {
        0 | 1 => Field::Int(&mut i.origin[id as usize]),
        12 | 13 => Field::Int(&mut i.start_pos[(id - 12) as usize]),
        19 | 20 => Field::Int(&mut i.end_pos[(id - 19) as usize]),
        18 => Field::Int(&mut i.alpha_pair[0]),
        29 => Field::Int(&mut i.alpha_pair[1]),
        14 => Field::Float(&mut i.zoom[0]),
        23 => Field::Float(&mut i.zoom[1]),
        68 => Field::Float(&mut i.zoom_y[0]),
        24 | 69 => Field::Float(&mut i.zoom_y[1]),
        65 => Field::Text(&mut i.source),
        _ => bail!("unimplemented LiveCinema image clip property {id}"),
    })
}

impl Track {
    fn field(&mut self, id: i32) -> Result<Field<'_>> {
        if id == 100 { return Ok(Field::Text(&mut self.name)); }
        if id == 3 { return Ok(Field::Int(&mut self.order)); }
        Ok(match &mut self.kind {
            TrackKind::Image(i) => image_field(i, id)?,
            // Label-only keys have no recovered COP ids; image keys share
            // the image table.
            TrackKind::Label(l) if id != 65 => image_field(&mut l.image, id)?,
            TrackKind::Tile(t) => image_field(&mut t.image, id)?,
            TrackKind::Sound(s) => match id {
                37 | 38 => Field::Int(&mut s.volume[(id - 37) as usize]),
                65 => Field::Text(&mut s.source),
                _ => bail!("unimplemented LiveCinema sound clip property {id}"),
            },
            _ => bail!("unimplemented LiveCinema clip property {id}"),
        })
    }

    pub(crate) fn get(&mut self, id: i32) -> Result<Value> {
        Ok(match self.field(id)? {
            Field::Int(n) => Value::Int(*n),
            Field::Float(n) => Value::Float(*n),
            Field::Text(s) => Value::Str(s.clone()),
        })
    }

    pub(crate) fn set(&mut self, id: i32, value: &Value) -> Result<()> {
        match self.field(id)? {
            Field::Int(n) => *n = value.as_int(),
            Field::Float(n) => *n = value.as_float(),
            Field::Text(s) => *s = value.as_str(),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cinema {
    pub version: u32,
    pub size: [i32; 2],
    /// Header +24: background colour, −1 transparent.
    #[serde(default = "transparent")]
    pub color: i32,
    pub tracks: Vec<Track>,
}
fn transparent() -> i32 {
    -1
}
impl Cinema {
    pub(crate) fn image_parent(&self, track: &Track) -> Option<&ImageTrack> {
        self.tracks.get(usize::try_from(track.parent).ok()?)?.kind.image()
    }
    pub(crate) fn tile_parent(&self, track: &Track) -> Option<&TileTrack> {
        match &self.tracks.get(usize::try_from(track.parent).ok()?)?.kind {
            TrackKind::Tile(t) => Some(t),
            _ => None,
        }
    }
    pub(crate) fn box_parent(&self, track: &Track) -> Option<&BoxTrack> {
        match &self.tracks.get(usize::try_from(track.parent).ok()?)?.kind {
            TrackKind::Box(b) => Some(b),
            _ => None,
        }
    }

    pub(crate) fn get(&mut self, index: usize, id: i32) -> Result<Value> {
        let t = &self.tracks[index];
        if let Some(parent) = self.image_parent(t) {
            let inherited = match id {
                12 | 13 => Some(Value::Int(parent.end_pos[(id - 12) as usize])),
                14 => Some(Value::Float(parent.zoom[1])),
                68 => Some(Value::Float(parent.zoom_y[1])),
                18 => Some(Value::Int(parent.alpha_pair[1])),
                _ => None,
            };
            if let Some(value) = inherited { return Ok(value); }
        }
        self.tracks[index].get(id)
    }
    /// Played on the screens rather than inside its component (TLiveCinema
    /// SOURCE 0x13B210): an opaque background, a Wipe track or a back-screen
    /// track (0x15505C).
    pub fn whole_screen(&self) -> bool {
        self.color >= 0 || self.tracks.iter().any(|t| t.back || matches!(t.kind, TrackKind::Wipe(_)))
    }
    /// Screen parity at a frame: one toggle per finished Wipe track (0x154B78).
    pub fn screen_at(&self, frame: i32) -> bool {
        self.tracks.iter().filter(|t| matches!(t.kind, TrackKind::Wipe(_)) && t.start + t.duration - 1 <= frame).count() % 2 == 1
    }
    /// Whether a track draws on `screen`: its back flag (+40) selects the
    /// other screen than the parity at its own start frame (0x1558xx calls
    /// 0x154B78 with the track start).
    pub fn on_screen(&self, track: &Track, screen: bool) -> bool {
        (track.back ^ self.screen_at(track.start)) == screen
    }
    /// The Wipe track running at a frame.
    pub fn wipe_at(&self, frame: i32) -> Option<&Track> {
        self.tracks.iter().find(|t| matches!(t.kind, TrackKind::Wipe(_)) && t.start <= frame && frame < t.start + t.duration - 1)
    }
    /// Timeline length in frames.
    pub fn length(&self) -> i32 {
        self.tracks.iter().map(|t| t.start.saturating_add(t.duration)).max().unwrap_or(0)
    }
}

// Linear integer and real interpolation use different denominators in
// 0x14c8a4 / 0x14c980. The last independent frame lands on the end value.
pub(crate) fn int_at(a: i32, b: i32, frame: i32, span: i32) -> i32 {
    if frame <= 0 || span <= 1 { return a; }
    if frame >= span - 1 { return b; }
    (i64::from(a) + (i64::from(b) - i64::from(a)) * i64::from(frame) / i64::from(span - 1)) as i32
}

pub(crate) fn float_at(a: f64, b: f64, frame: i32, span: i32) -> f64 {
    if frame <= 0 || span <= 1 { return a; }
    if frame >= span - 1 { return b; }
    a + (b - a) * f64::from(frame) / f64::from(span)
}

// 0x14c8a4/0x14c980. The 80-bit constant at 0x14c974 is pi/2.
// The native integer helper rounds the sine term before adding the base.
pub(crate) fn position_at(a:i32,b:i32,frame:i32,span:i32,mode:u8)->i32{
    if mode==0 || frame<=0 || frame>=span-1 {return int_at(a,b,frame,span)}
    let factor = ease_sine(mode,frame,span);
    let delta = ((f64::from(b)-f64::from(a))*factor).round_ties_even() as i64;
    if mode==1 {(i64::from(b)-delta) as i32} else {(i64::from(a)+delta) as i32}
}

pub(crate) fn zoom_at(a:f64,b:f64,frame:i32,span:i32,mode:u8)->f64{
    if mode==0 || frame<=0 || frame>=span-1 {return float_at(a,b,frame,span)}
    let delta=(b-a)*ease_sine(mode,frame,span);
    if mode==1 {b-delta} else {a+delta}
}

fn ease_sine(mode:u8,frame:i32,span:i32)->f64{
    let t=if mode==1 {span-frame-1} else {frame};
    (f64::from(t)*std::f64::consts::FRAC_PI_2/f64::from(span)).sin()
}

pub(crate) fn clip_alpha(a: i32, b: i32, frame: i32, span: i32) -> u8 {
    let endpoint = |v| if v == 0 { 255 } else { v };
    int_at(endpoint(a),endpoint(b),frame,span).clamp(0,255) as u8
}

pub(crate) fn join(dir: &str, path: &str) -> String {
    if path.is_empty() { return String::new(); }
    // `..\` segments climb from the LCM's folder.
    let mut parts: Vec<&str> = dir.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    let mut rest = path;
    loop {
        if let Some(r) = rest.strip_prefix("..\\").or_else(|| rest.strip_prefix("../")) {
            parts.pop();
            rest = r;
        } else if let Some(r) = rest.strip_prefix(".\\") {
            rest = r;
        } else {
            break;
        }
    }
    let mut out = parts.join("\\");
    if !out.is_empty() {
        out.push('\\');
    }
    out + rest
}

/// Image-base keys (0x150010); the source string follows for images.
fn image_base(r: &mut Reader, version: u32) -> Result<ImageTrack> {
    let origin = point(r)?;
    let start_pos = point(r)?;
    let end_pos = point(r)?;
    let position_ease = [r.u8()?, r.u8()?];
    let angle = if version >= 110 { [f64le(r)?, f64le(r)?] } else { [f64::from(r.i32()?), f64::from(r.i32()?)] };
    let zoom = [f64le(r)?, f64le(r)?];
    let horizontal = r.u8()?;
    let alpha_start = r.i32()?;
    let alpha_end = r.i32()?;
    let angle_ease = r.u8()?;
    let clip = if version >= 101 { Clip::read(r)? } else { Clip::default() };
    let (zoom_y, vertical) = if version >= 105 { ([f64le(r)?, f64le(r)?], r.u8()?) } else { (zoom, horizontal) };
    // File order +188, +196, +192, +200.
    let blur = if version >= 109 { let v = [r.i32()?, r.i32()?, r.i32()?, r.i32()?]; [v[0], v[2], v[1], v[3]] } else { [0; 4] };
    Ok(ImageTrack {
        source: String::new(),
        start_pos,
        end_pos,
        origin,
        zoom,
        zoom_y,
        position_ease,
        zoom_ease: [horizontal, vertical],
        alpha_pair: [alpha_start, alpha_end],
        angle,
        angle_ease,
        clip,
        blur,
    })
}

fn point(r: &mut Reader) -> Result<[i32; 2]> {
    Ok([r.i32()?, r.i32()?])
}
fn f64le(r: &mut Reader) -> Result<f64> {
    Ok(f64::from_le_bytes(r.take(8)?.try_into()?))
}

pub fn parse(data: &[u8], dir: &str) -> Result<Cinema> {
    let mut r = Reader::new(data);
    // 0x154CB4 accepts either signature of the table at 0x1CD984.
    let signature = r.take(10)?;
    ensure!(signature == b"LiveCinema" || signature == b"LiveMotion", "LiveCinema/LiveMotion signature");
    let digits = r.take(3)?;
    let version: u32 = std::str::from_utf8(digits)?.parse()?;
    ensure!((100..=113).contains(&version), "LiveCinema version {version} is not a supported profile");
    let size = [r.i32()?, r.i32()?];
    let color = r.i32()?;
    if version >= 102 {
        r.u8()?;
    }
    if version >= 104 {
        r.take(8)?;
    }
    if version >= 106 {
        r.i32()?;
    }
    let count = r.count(4096)?;
    let mut tracks = Vec::with_capacity(count);
    let scale = if version <= 106 { 2 } else { 1 };
    for _ in 0..count {
        let ty = r.u8()? & 0x7F;
        let parent = r.i32()?;
        let duration = r.i32()?.checked_mul(scale).ok_or_else(|| anyhow::anyhow!("LiveCinema frame overflow"))?;
        let lane = r.i32()?;
        let start = r.i32()?.checked_mul(scale).ok_or_else(|| anyhow::anyhow!("LiveCinema frame overflow"))?;
        let _f20 = r.i32()?;
        let order = r.i32()?;
        let flags = r.take(3)?;
        let (flip, back) = ([flags[0] != 0, flags[1] != 0], flags[2] != 0);
        let name = if version >= 113 {
            let n = r.count(1 << 16)?;
            cp932(r.take(n)?)?
        } else {
            String::new()
        };
        let kind = match ty {
            0 => {
                let mut image = image_base(&mut r, version)?;
                let n = r.count(1 << 16)?;
                image.source = if n == 0 { String::new() } else { join(dir, &cp932(r.take(n)?)?) };
                TrackKind::Image(image)
            }
            1 => {
                let image = image_base(&mut r, version)?;
                let n = r.count(1 << 16)?;
                let text = cp932(r.take(n)?)?;
                let antialias = r.u8()? != 0;
                let n = r.count(1 << 16)?;
                let font = cp932(r.take(n)?)?;
                let height = r.i32()?;
                let space = if version >= 103 { r.i32()? } else { 0 };
                let b236 = r.u8()?;
                let color = r.i32()?;
                let b252 = if version >= 103 { r.u8()? } else { 0 };
                TrackKind::Label(LabelTrack { image, text, antialias, font, height, space, b236, color, b252 })
            }
            2 => {
                let start = point(&mut r)?;
                let end = point(&mut r)?;
                let ease = [r.u8()?, r.u8()?];
                let alpha = [r.i32()?, r.i32()?];
                let size = [point(&mut r)?, point(&mut r)?];
                let color = [r.i32()?, r.i32()?];
                let border_width = [r.i32()?, r.i32()?];
                let border_color = [r.i32()?, r.i32()?];
                let clip = if version >= 101 { Clip::read(&mut r)? } else { Clip::default() };
                let blur = if version >= 109 { let v = [r.i32()?, r.i32()?, r.i32()?, r.i32()?]; [v[0], v[2], v[1], v[3]] } else { [0; 4] };
                TrackKind::Box(BoxTrack { pos: [start, end], ease, size, alpha, color, border_width, border_color, clip, blur })
            }
            3 => {
                let wipe = r.u8()?;
                let (mut mask, mut params, mut reverse) = (String::new(), [0, 0], false);
                if version >= 101 {
                    let n = r.count(1 << 16)?;
                    mask = if n == 0 { String::new() } else { join(dir, &cp932(r.take(n)?)?) };
                    params = [r.i32()?, r.i32()?];
                    reverse = r.u8()? != 0;
                }
                let b101 = if version >= 111 { r.u8()? } else { 0 };
                TrackKind::Wipe(WipeTrack { wipe, mask, params, reverse, b101 })
            }
            5 => {
                let mut image = image_base(&mut r, version)?;
                let n = r.count(1 << 16)?;
                image.source = if n == 0 { String::new() } else { join(dir, &cp932(r.take(n)?)?) };
                let v: Vec<i32> = (0..8).map(|_| r.i32()).collect::<Result<_>>()?;
                let scroll_ease = [r.u8()?, r.u8()?];
                let distance = [r.i32()?, r.i32()?];
                if version >= 101 {
                    // The clip keys again (same fields as the image base).
                    image.clip = Clip::read(&mut r)?;
                }
                TrackKind::Tile(TileTrack {
                    image,
                    size: [[v[0], v[1]], [v[2], v[3]]],
                    scroll: [[v[4], v[5]], [v[6], v[7]]],
                    scroll_ease,
                    distance,
                })
            }
            6 => {
                let n = r.count(1 << 16)?;
                let source = if n == 0 { String::new() } else { join(dir, &cp932(r.take(n)?)?) };
                let mut t = ParticleTrack {
                    source: source.clone(),
                    motion: 0,
                    preroll: 0,
                    motion_source: source.to_ascii_lowercase().ends_with(".lmt"),
                    interval: [[0; 2]; 2],
                    appear: [[0; 2]; 2],
                    appear_ease: [0; 2],
                    spread: [[0; 2]; 2],
                    params: [[0.0; 2]; 3],
                    pos: [[0; 2]; 2],
                    ease: [0; 2],
                    size: [[0; 2]; 2],
                    clip: Clip::default(),
                    alpha: [0; 2],
                };
                if n != 0 {
                    t.motion = r.u8()?;
                    t.preroll = r.i32()?;
                    let v: Vec<i32> = (0..12).map(|_| r.i32()).collect::<Result<_>>()?;
                    // +156,+160,+164,+168,+172,+176,+180,+184,+188,+192,+196,+200
                    t.interval = [[v[0], v[1]], [v[2], v[3]]];
                    t.appear = [[v[4], v[6]], [v[5], v[7]]];
                    t.spread = [[v[8], v[10]], [v[9], v[11]]];
                    t.appear_ease = [r.u8()?, r.u8()?];
                    // +208, +224, +240, +216, +232, +248
                    let f: Vec<f64> = (0..6).map(|_| f64le(&mut r)).collect::<Result<_>>()?;
                    t.params = [[f[0], f[3]], [f[1], f[4]], [f[2], f[5]]];
                    let start = point(&mut r)?;
                    let end = point(&mut r)?;
                    t.pos = [start, end];
                    t.ease = [r.u8()?, r.u8()?];
                    t.size = [point(&mut r)?, point(&mut r)?];
                    t.clip = Clip::read(&mut r)?;
                    t.alpha = [r.i32()?, r.i32()?];
                    if version >= 112 {
                        t.motion_source = r.u8()? != 0;
                    }
                }
                TrackKind::Particle(Box::new(t))
            }
            7 => {
                let start = point(&mut r)?;
                let end = point(&mut r)?;
                let ease = [r.u8()?, r.u8()?];
                let size = [point(&mut r)?, point(&mut r)?];
                let clip = Clip::read(&mut r)?;
                // +136, +144, +152, +160
                let z: Vec<f64> = (0..4).map(|_| f64le(&mut r)).collect::<Result<_>>()?;
                let zoom = [[z[0], z[2]], [z[1], z[3]]];
                let zoom_ease = [r.u8()?, r.u8()?];
                let power = r.i32()?;
                TrackKind::Fire(FireTrack { pos: [start, end], ease, size, clip, zoom, zoom_ease, power })
            }
            4 => {
                let n = r.count(1 << 16)?;
                let source = if n == 0 { String::new() } else { join(dir, &cp932(r.take(n)?)?) };
                let volume = [r.i32()?, r.i32()?];
                r.i32()?;
                r.i32()?;
                let looping = r.u8()? != 0;
                r.u8()?;
                let volume = if version <= 107 { [volume[0] / 10 + 1000, volume[1] / 10 + 1000] } else { volume };
                TrackKind::Sound(SoundTrack { source, volume, looping })
            }
            other => bail!(
                "LiveCinema track type {other} ({}) is not implemented",
                ["Image", "Label", "Box", "Wipe", "Sound", "Tile", "Particle", "Fire"].get(other as usize).unwrap_or(&"?")
            ),
        };
        tracks.push(Track { parent, has_successor: false, start, duration, lane, order, name, flip, back, kind });
    }
    resolve_times(&mut tracks)?;
    Ok(Cinema { version, size, color, tracks })
}

/// Resolve 0x14c7b8 once. Parent references may point forward in the file.
fn resolve_times(tracks: &mut [Track]) -> Result<()> {
    let mut done = vec![false; tracks.len()];
    let mut visiting = vec![false; tracks.len()];
    let mut path = Vec::new();
    for index in 0..tracks.len() {
        let mut i = index;
        while !done[i] {
            ensure!(!visiting[i], "cyclic LiveCinema clip chain at {i}");
            visiting[i] = true;
            path.push(i);
            let Some(parent) = usize::try_from(tracks[i].parent).ok().filter(|&k| k < tracks.len()) else { break };
            tracks[parent].has_successor = true;
            i = parent;
        }
        while let Some(i) = path.pop() {
            if let Some(p) = usize::try_from(tracks[i].parent).ok().and_then(|k| tracks.get(k)) {
                tracks[i].start = p.start.checked_add(p.duration).ok_or_else(|| anyhow::anyhow!("LiveCinema relative frame overflow"))?;
            }
            done[i] = true;
            visiting[i] = false;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(parent: i32, start: i32, end: i32) -> Track {
        Track {
            name: String::new(), parent, has_successor: false, start, duration: 12, lane: 0, order: 0, flip: [false; 2], back: false,
            kind: TrackKind::Image(ImageTrack {
                source: String::new(), origin: [0,0], start_pos: [0,0], end_pos: [end,0],
                zoom: [1.,2.], zoom_y: [1.,2.], position_ease:[0;2], zoom_ease:[0;2], alpha_pair: [0,128],
                angle: [0.,0.], angle_ease: 0, clip: Clip::default(), blur: [0;4],
            })
        }
    }
    #[test]
    fn named_clip_edits_propagate_to_chained_clip_and_final_frame() -> Result<()> {
        let mut c = Cinema { version:113,size:[100,80],color:-1,tracks:vec![image(1,0,60),image(-1,5,30)] };
        resolve_times(&mut c.tracks)?;
        assert_eq!(c.tracks[0].start,17);
        assert!(c.tracks[1].has_successor);
        assert_eq!(c.length(),29);
        c.tracks[1].set(19,&Value::Int(40))?;
        assert_eq!(c.get(0,12)?,Value::Int(40));
        assert_eq!(int_at(40,60,11,12),60);
        assert_eq!(int_at(0,40,11,13),36);
        assert_eq!(float_at(1.,2.,3,6),1.5);
        assert_eq!(float_at(1.,2.,5,6),2.);
        assert_eq!(clip_alpha(0,128,0,12),255);
        assert_eq!(clip_alpha(0,128,11,12),128);
        c.tracks[0].set(65,&Value::Str("second.gal".into()))?;
        assert_eq!(c.get(0,65)?,Value::Str("second.gal".into()));
        assert!(c.get(0,999).is_err());
        assert!(resolve_times(&mut [image(1,0,0),image(0,0,0)]).is_err());
        Ok(())
    }

    #[test]
    fn native_easing_keeps_key_frames_and_independent_axis_curves() {
        assert_eq!(position_at(20,120,2,8,0),48);
        assert_eq!(position_at(20,120,2,8,1),37);
        assert_eq!(position_at(20,120,2,8,2),58);
        assert!((zoom_at(1.,3.,2,8,1)-1.337060775).abs()<0.000001);
        assert!((zoom_at(1.,3.,2,8,2)-1.765366865).abs()<0.000001);
        for mode in 0..3 {
            assert_eq!(position_at(20,-20,7,8,mode),-20);
            assert_eq!(zoom_at(3.,1.,0,8,mode),3.);
        }
    }
    #[test]
    fn joins_relative_sources() {
        assert_eq!(super::join("グラフィック\\スタッフロール\\", "..\\..\\サウンド\\a.ogg"), "サウンド\\a.ogg");
        assert_eq!(super::join("グラフィック\\スタッフロール\\", "b.gal"), "グラフィック\\スタッフロール\\b.gal");
    }

    #[test]
    fn parses_label_and_box_tracks() -> Result<()> {
        fn i(v: i32) -> Vec<u8> { v.to_le_bytes().to_vec() }
        fn f(v: f64) -> Vec<u8> { v.to_le_bytes().to_vec() }
        fn st(t: &[u8]) -> Vec<u8> { [i(t.len() as i32), t.to_vec()].concat() }
        let base = |ty: u8, order: i32| [vec![ty], i(-1), i(30), i(0), i(5), i(0), i(order), vec![0, 0, 0], st(b"")].concat();
        let image = [
            i(10), i(10), i(0), i(0), i(100), i(0), vec![2, 0], f(0.0), f(90.0), f(1.0), f(2.0), vec![0], i(0), i(128), vec![1],
            vec![0u8; 32], vec![0, 0], f(1.0), f(1.0), vec![0], vec![0u8; 16],
        ]
        .concat();
        let label = [base(1, 1), image, st(b"ab\r\ncd"), vec![1], st(b"font"), i(24), i(4), vec![3], i(0x00FF00), vec![0]].concat();
        let boxed = [
            base(2, 2), i(1), i(2), i(3), i(4), vec![0, 0], i(0), i(64), i(10), i(20), i(30), i(40), i(0x0000FF), i(0xFF0000),
            i(1), i(3), i(0), i(0xFFFFFF), vec![0u8; 32], vec![0, 0], vec![0u8; 16],
        ]
        .concat();
        let data = [b"LiveCinema113".to_vec(), i(320), i(240), i(0), vec![0], vec![0; 8], i(0), i(2), label, boxed].concat();
        let c = parse(&data, "")?;
        let TrackKind::Label(l) = &c.tracks[0].kind else { panic!("label") };
        assert_eq!((l.text.as_str(), l.height, l.space, l.color), ("ab\r\ncd", 24, 4, 0x00FF00));
        assert_eq!((l.image.angle, l.image.angle_ease, l.image.position_ease), ([0.0, 90.0], 1, [2, 0]));
        assert_eq!(l.image.start_pos, [0, 0]);
        assert_eq!(l.image.end_pos, [100, 0]);
        let TrackKind::Box(b) = &c.tracks[1].kind else { panic!("box") };
        assert_eq!((b.pos, b.size, b.alpha), ([[1, 2], [3, 4]], [[10, 20], [30, 40]], [0, 64]));
        assert_eq!((b.color, b.border_width, b.border_color), ([0x0000FF, 0xFF0000], [1, 3], [0, 0xFFFFFF]));
        let clip = Clip { origin: [[0, 0], [10, 10]], size: [[0, 0], [20, 20]], ease: [0, 0] };
        assert_eq!(clip.at(&clip.as_first(), 0, 10), None);
        assert_eq!(clip.at(&clip.as_first(), 9, 10), Some([10, 10, 20, 20]));
        Ok(())
    }

    #[test]
    fn parses_wipe_particle_and_fire_tracks_and_screen_rules() -> Result<()> {
        fn i(v: i32) -> Vec<u8> { v.to_le_bytes().to_vec() }
        fn f(v: f64) -> Vec<u8> { v.to_le_bytes().to_vec() }
        fn st(t: &[u8]) -> Vec<u8> { [i(t.len() as i32), t.to_vec()].concat() }
        let base = |ty: u8, start: i32, dur: i32, back: u8| [vec![ty], i(-1), i(dur), i(0), i(start), i(0), i(0), vec![0, 0, back], st(b"")].concat();
        let wipe = [base(3, 10, 20, 0), vec![36], st(b""), i(5), i(6), vec![1], vec![0]].concat();
        let particle = [
            base(6, 0, 60, 1), st(b"p.gal"), vec![2], i(100),
            (1..=12).flat_map(i).collect(), vec![1, 2],
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0].into_iter().flat_map(f).collect(),
            i(1), i(2), i(3), i(4), vec![0, 0], i(10), i(20), i(30), i(40), vec![0u8; 32], vec![0, 0], i(0), i(0), vec![0],
        ]
        .concat();
        let fire = [base(7, 0, 60, 0), i(5), i(6), i(7), i(8), vec![0, 0], i(64), i(32), i(64), i(32), vec![0u8; 32], vec![0, 0],
            f(1.0), f(1.5), f(2.0), f(2.5), vec![0, 0], i(100)].concat();
        let data = [b"LiveCinema113".to_vec(), i(320), i(240), i(-1), vec![0], vec![0; 8], i(0), i(3), wipe, particle, fire].concat();
        let c = parse(&data, "dir\\")?;
        let TrackKind::Wipe(w) = &c.tracks[0].kind else { panic!("wipe") };
        assert_eq!((w.wipe, w.params, w.reverse), (36, [5, 6], true));
        let TrackKind::Particle(p) = &c.tracks[1].kind else { panic!("particle") };
        assert_eq!((p.source.as_str(), p.motion, p.preroll), ("dir\\p.gal", 2, 100));
        assert_eq!((p.interval, p.appear, p.spread), ([[1, 2], [3, 4]], [[5, 7], [6, 8]], [[9, 11], [10, 12]]));
        assert_eq!(p.params, [[1.0, 4.0], [2.0, 5.0], [3.0, 6.0]]);
        assert_eq!((p.pos, p.size), ([[1, 2], [3, 4]], [[10, 20], [30, 40]]));
        assert!(c.tracks[1].back);
        let TrackKind::Fire(fr) = &c.tracks[2].kind else { panic!("fire") };
        assert_eq!((fr.pos, fr.zoom, fr.power), ([[5, 6], [7, 8]], [[1.0, 2.0], [1.5, 2.5]], 100));
        // A Wipe (or a back-screen track) makes it a whole-screen cinema; a
        // finished wipe toggles the screen.
        assert!(c.whole_screen());
        assert!(c.wipe_at(15).is_some() && c.wipe_at(29).is_none());
        assert!(!c.screen_at(28) && c.screen_at(29));
        // The back-screen particle track (start 0) draws on screen 1, the
        // front fire track on screen 0.
        assert!(c.on_screen(&c.tracks[1], true) && c.on_screen(&c.tracks[2], false));
        Ok(())
    }
}
