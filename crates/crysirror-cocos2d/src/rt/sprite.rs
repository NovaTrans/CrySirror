// SPDX-License-Identifier: MPL-2.0
//! Textures, sprite frames and sprites (3.x `CCTexture2D`, `CCSpriteFrame`,
//! `CCSpriteFrameCache`, `CCSprite`, `CCAnimation`; MIT).
//!
//! A texture is a game image file with its pixel size; its content size in
//! points divides by the content scale factor. Sprite frames keep the
//! plist's pixel rectangle, offset and source size and their point values
//! (`CC_*_PIXELS_TO_POINTS`). A sprite stores the upstream quad inputs:
//! the vertex rectangle (`_rect`), the rotated flag, the unflipped offset
//! from the centre and flips; `geometry` derives the quad exactly as
//! `setTextureRect`/`setTextureCoords` do.
use super::{Content, Obj, ObjId, Runtime};
use crate::math::{Rect, Size, Vec2};
use crate::node::NodeId;
use crate::plist::{self, Plist};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;

pub type TexId = usize;

#[derive(Clone, Debug)]
pub struct Texture {
    /// Game-relative image file, or a published image path.
    pub asset: String,
    pub pixels: [u32; 2],
    pub obj: ObjId,
    pub key: String,
}

#[derive(Default)]
pub struct Textures {
    pub list: Vec<Texture>,
    pub by_key: BTreeMap<String, TexId>,
}

impl Textures {
    /// Texture objects the cache holds.
    pub fn objects(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.by_key.values().map(|t| self.list[*t].obj)
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub texture: TexId,
    pub texture_obj: Option<ObjId>,
    pub rect_px: Rect,
    pub rect: Rect,
    pub rotated: bool,
    pub offset: Vec2,
    pub original: Size,
}

#[derive(Clone, Debug)]
pub struct Animation {
    pub frames: Vec<(ObjId, f32)>,
    pub delay_per_unit: f32,
    pub loops: u32,
    pub restore: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Sprite {
    pub texture: Option<TexId>,
    pub texture_obj: Option<ObjId>,
    /// `_rect` in points.
    pub rect: Rect,
    pub rotated: bool,
    /// `_unflippedOffsetPositionFromCenter`.
    pub offset: Vec2,
    pub flip_x: bool,
    pub flip_y: bool,
    /// `BlendFunc` is additive (`GL_SRC_ALPHA, GL_ONE` or `GL_ONE, GL_ONE`).
    pub additive: bool,
    /// `Scale9Sprite` insets (left, top, right, bottom) in points.
    pub nine: Option<[f32; 4]>,
    /// The insets while `setScale9Enabled(false)` stretches the whole frame.
    pub nine_disabled: Option<[f32; 4]>,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub sprite: Option<NodeId>,
    /// `ProgressTimer::Type`: 0 radial, 1 bar.
    pub kind: i64,
    pub percentage: f32,
    pub midpoint: Vec2,
    pub bar_rate: Vec2,
    pub reverse: bool,
}

/// One drawable quad: `rect` is the texture region (points, region
/// orientation); `uv` its texture coordinates; `matrix` maps region-local
/// y-down coordinates into node space (affine a, b, c, d, tx, ty).
#[derive(Clone, Copy, Debug)]
pub struct Quad {
    pub size: Size,
    pub uv: [f32; 4],
    pub matrix: [f32; 6],
}

impl Runtime {
    pub fn content_scale(&self) -> f32 {
        self.director.content_scale.max(1.0e-3)
    }

    /// `TextureCache::addImage`.
    pub fn add_image(&mut self, name: &str) -> Result<TexId> {
        let rel = self.files.resolve(name).with_context(|| format!("cocos2d image not found: {name}"))?;
        if let Some(t) = self.textures.by_key.get(&rel) {
            return Ok(*t);
        }
        let lower = rel.to_ascii_lowercase();
        if lower.ends_with(".pvr") || lower.ends_with(".pvr.gz") || lower.ends_with(".pvr.ccz") || lower.ends_with(".pkm") || lower.ends_with(".ccz") {
            return match self.load_gpu_texture(&rel) {
                Ok(id) => Ok(id),
                Err(error) => {
                    //A texture that cannot be acquired or decoded stays empty:
                    //the sprite keeps its place and the script continues.
                    log::warn!("cocos2d: texture '{rel}' unavailable, continuing without it: {error:#}");
                    Ok(self.add_texture(rel.clone(), String::new(), [0, 0]))
                }
            };
        }
        let pixels = self.images.size(&rel).map_err(|e| anyhow::anyhow!("{rel}: {e}"))?;
        Ok(self.add_texture(rel.clone(), rel, pixels))
    }

    /// PVR (plain, `.gz`, `.ccz`) and ETC1 `.pkm` textures: unwrapped as
    /// `ZipUtils` does, decoded by the shared image decoders and published
    /// as client images. Acquisition and decode failures are reported by
    /// `add_image`, which keeps an empty texture instead.
    fn load_gpu_texture(&mut self, rel: &str) -> Result<TexId> {
        use std::io::Read;
        let raw = self.files.read_rel(rel)?;
        let bytes = if raw.starts_with(b"CCZ!") {
            anyhow::ensure!(raw.len() >= 16 && u16::from_be_bytes([raw[4], raw[5]]) == 0, "{rel}: unsupported CCZ compression");
            let len = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
            anyhow::ensure!(len <= 256 << 20, "{rel}: CCZ length");
            let mut out = Vec::with_capacity(len);
            flate2::read::ZlibDecoder::new(&raw[16..]).take(len as u64).read_to_end(&mut out).with_context(|| format!("{rel}: CCZ inflate"))?;
            out
        } else if raw.starts_with(b"CCZp") {
            bail!("{rel}: encrypted CCZ textures need the game's ZipUtils key");
        } else if raw.starts_with(&[0x1f, 0x8b]) {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(&raw[..]).take(256 << 20).read_to_end(&mut out).with_context(|| format!("{rel}: gzip"))?;
            out
        } else {
            raw
        };
        let surface = if crysirror_image::pvr::is_pkm(&bytes) {
            crysirror_image::pvr::decode_pkm(&bytes)
        } else {
            crysirror_image::pvr::decode_pvr(&bytes, self.pvr_premultiplied)
        }
        .with_context(|| rel.to_owned())?;
        let mut bgra = surface.rgba;
        for p in bgra.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let spec = crysirror_core::image_processing::PackedImageSpec {
            size: [surface.width, surface.height],
            layout: crysirror_core::image_processing::PackedPixelLayout::Bgra8,
            bytes: bgra.into(),
        };
        let mut job = self.images.begin_packed_pixels(spec).map_err(|e| anyhow::anyhow!("{rel}: {e}"))?;
        let start = std::time::Instant::now();
        let resource = loop {
            match job.poll().map_err(|e| anyhow::anyhow!("{rel}: {e}"))? {
                crysirror_core::image_processing::ImageProcessState::Ready(r) => break r,
                crysirror_core::image_processing::ImageProcessState::Failed(e) => bail!("{rel}: {e}"),
                crysirror_core::image_processing::ImageProcessState::Pending => {
                    anyhow::ensure!(start.elapsed().as_secs() < 20, "{rel}: texture preparation timed out");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        };
        let id = self.add_texture(rel.to_owned(), String::new(), [surface.width, surface.height]);
        self.publish.push((id, resource));
        Ok(id)
    }

    pub fn add_texture(&mut self, key: String, asset: String, pixels: [u32; 2]) -> TexId {
        let id = self.textures.list.len();
        let obj = self.new_object("Texture2D", Obj::Texture(id));
        self.textures.list.push(Texture { asset, pixels, obj, key: key.clone() });
        self.textures.by_key.insert(key, id);
        id
    }

    pub fn texture(&self, t: TexId) -> Result<&Texture> {
        self.textures.list.get(t).context("cocos2d texture")
    }
    pub fn texture_of(&self, obj: ObjId) -> Result<TexId> {
        match self.object(obj)?.obj {
            Obj::Texture(t) => Ok(t),
            _ => bail!("{} is not a Texture2D", self.class_of(obj)),
        }
    }
    /// `Texture2D::getContentSize` (points).
    pub fn texture_size(&self, t: TexId) -> Result<Size> {
        let p = self.texture(t)?.pixels;
        let s = self.content_scale();
        Ok(Size::new(p[0] as f32 / s, p[1] as f32 / s))
    }

    pub fn frame(&self, obj: ObjId) -> Result<&Frame> {
        match &self.object(obj)?.obj {
            Obj::Frame(f) => Ok(f),
            _ => bail!("{} is not a SpriteFrame", self.class_of(obj)),
        }
    }

    /// `SpriteFrame::create(texture, rect in points[, rotated, offset, original])`.
    pub fn new_frame(&mut self, texture: TexId, rect: Rect, rotated: bool, offset: Vec2, original: Size, pixels: bool) -> ObjId {
        let s = self.content_scale();
        let (rect_px, rect, offset, original) = if pixels {
            (rect, scale_rect(rect, 1. / s), offset * (1. / s), Size::new(original.width / s, original.height / s))
        } else {
            (scale_rect(rect, s), rect, offset, original)
        };
        let texture_obj = self.textures.list.get(texture).map(|t| t.obj);
        self.new_object("SpriteFrame", Obj::Frame(Frame { texture, texture_obj, rect_px, rect, rotated, offset, original }))
    }

    /// `SpriteFrameCache::addSpriteFramesWithFile(plist[, texture])`.
    pub fn add_sprite_frames(&mut self, plist_name: &str, texture: Option<TexId>) -> Result<()> {
        let rel = self.files.resolve(plist_name).with_context(|| format!("cocos2d plist not found: {plist_name}"))?;
        let doc = plist::parse(&self.files.read_rel(&rel)?).with_context(|| rel.clone())?;
        let texture = match texture {
            Some(t) => t,
            None => {
                let meta = doc.get("metadata");
                let named = meta.map(|m| m.text("textureFileName")).filter(|n| !n.is_empty());
                let dir = rel.rsplit_once('/').map_or("", |(d, _)| d);
                let candidate = match named {
                    Some(n) => format!("{dir}/{n}"),
                    None => {
                        let stem = rel.rsplit_once('.').map_or(rel.as_str(), |(s, _)| s);
                        format!("{stem}.png")
                    }
                };
                let full = format!("/{}", crate::files::normalize(&candidate));
                self.add_image(&full).or_else(|_| self.add_image(named.unwrap_or(&candidate)))?
            }
        };
        let format = doc.get("metadata").map_or(0., |m| m.num("format")) as i64;
        let frames = doc.get("frames").and_then(Plist::dict).context("plist has no frames")?.clone();
        for (name, f) in frames {
            if self.frames.contains_key(&name) {
                continue;
            }
            let obj = match format {
                0 => {
                    let (ox, oy) = (f.num("offsetX") as f32, f.num("offsetY") as f32);
                    let r = Rect::new(f.num("x") as f32, f.num("y") as f32, f.num("width") as f32, f.num("height") as f32);
                    let o = Size::new((f.num("originalWidth") as i64).abs() as f32, (f.num("originalHeight") as i64).abs() as f32);
                    self.new_frame(texture, r, false, Vec2::new(ox, oy), o, true)
                }
                1 | 2 => {
                    let r = plist::rect(f.text("frame"));
                    let rotated = format == 2 && f.get("rotated").and_then(Plist::bool).unwrap_or(false);
                    self.new_frame(texture, r, rotated, plist::point(f.text("offset")), plist::size(f.text("sourceSize")), true)
                }
                3 => {
                    let size = plist::size(f.text("spriteSize"));
                    let tr = plist::rect(f.text("textureRect"));
                    let rotated = f.get("textureRotated").and_then(Plist::bool).unwrap_or(false);
                    if let Some(Plist::Array(aliases)) = f.get("aliases") {
                        for a in aliases.iter().filter_map(Plist::str) {
                            self.frame_aliases_insert(a, &name);
                        }
                    }
                    let r = Rect::new(tr.origin.x, tr.origin.y, size.width, size.height);
                    self.new_frame(texture, r, rotated, plist::point(f.text("spriteOffset")), plist::size(f.text("spriteSourceSize")), true)
                }
                other => bail!("{rel}: sprite frame plist format {other} is not supported"),
            };
            self.frames.insert(name, obj);
        }
        Ok(())
    }

    fn frame_aliases_insert(&mut self, alias: &str, name: &str) {
        self.frame_aliases.insert(alias.to_owned(), name.to_owned());
    }

    /// `SpriteFrameCache::getSpriteFrameByName` (aliases included).
    pub fn frame_by_name(&self, name: &str) -> Option<ObjId> {
        self.frames.get(name).copied().or_else(|| self.frame_aliases.get(name).and_then(|n| self.frames.get(n)).copied())
    }

    pub fn sprite(&self, node: NodeId) -> Result<&Sprite> {
        match &self.ext(node)?.content {
            Content::Sprite(s) => Ok(s),
            Content::MenuItem(_) | Content::Plain => bail!("the node is not a sprite"),
            _ => bail!("the node is not a sprite"),
        }
    }
    pub fn sprite_mut(&mut self, node: NodeId) -> Result<&mut Sprite> {
        match &mut self.ext_mut(node)?.content {
            Content::Sprite(s) => Ok(s),
            _ => bail!("the node is not a sprite"),
        }
    }

    /// `Sprite::setTexture` with a full-texture rect when `rect` is `None`.
    pub fn sprite_set_texture(&mut self, node: NodeId, texture: TexId, rect: Option<Rect>) -> Result<()> {
        let rect = match rect {
            Some(r) => r,
            None => {
                let s = self.texture_size(texture)?;
                Rect::new(0., 0., s.width, s.height)
            }
        };
        let obj = self.texture(texture)?.obj;
        let sp = self.sprite_mut(node)?;
        sp.texture = Some(texture);
        sp.texture_obj = Some(obj);
        sp.offset = Vec2::ZERO;
        sp.rotated = false;
        self.sprite_set_rect(node, rect, false, rect.size)
    }

    /// `Sprite::setTextureRect(rect, rotated, untrimmedSize)`.
    pub fn sprite_set_rect(&mut self, node: NodeId, rect: Rect, rotated: bool, untrimmed: Size) -> Result<()> {
        let sp = self.sprite_mut(node)?;
        sp.rect = rect;
        sp.rotated = rotated;
        self.graph.set_content_size(node, untrimmed)
    }
}

/// `Sprite::setSpriteFrame`.
pub fn set_frame(rt: &mut Runtime, node: NodeId, frame: ObjId) -> Result<()> {
    let f = rt.frame(frame)?.clone();
    let tex_obj = rt.texture(f.texture)?.obj;
    rt.graph.get_mut(node)?.frame = Some(frame);
    let sp = rt.sprite_mut(node)?;
    sp.offset = f.offset;
    sp.texture = Some(f.texture);
    sp.texture_obj = Some(tex_obj);
    rt.sprite_set_rect(node, f.rect, f.rotated, f.original)
}

fn scale_rect(r: Rect, s: f32) -> Rect {
    Rect::new(r.origin.x * s, r.origin.y * s, r.size.width * s, r.size.height * s)
}

/// The sprite's quad: `setTextureRect` vertices and `setTextureCoords`.
pub fn geometry(rt: &Runtime, node: NodeId) -> Result<Option<(TexId, Quad)>> {
    let sp = rt.sprite(node)?;
    let Some(tex) = sp.texture else { return Ok(None) };
    let content = rt.graph.get(node)?.content_size();
    let mut rel = sp.offset;
    if sp.flip_x {
        rel.x = -rel.x;
    }
    if sp.flip_y {
        rel.y = -rel.y;
    }
    let (w, h) = (sp.rect.size.width, sp.rect.size.height);
    if w <= 0. || h <= 0. {
        return Ok(None);
    }
    let x1 = rel.x + (content.width - w) / 2.;
    let y1 = rel.y + (content.height - h) / 2.;
    let px = sp.rect.origin.x * rt.content_scale();
    let py = sp.rect.origin.y * rt.content_scale();
    let t = rt.texture(tex)?;
    let (aw, ah) = (t.pixels[0].max(1) as f32, t.pixels[1].max(1) as f32);
    let s = rt.content_scale();
    // Region-local coordinates (a, b): texture x and y from the region's
    // top-left, in points.
    let (size, uv, mut m) = if sp.rotated {
        let uv = [px / aw, py / ah, (px + h * s) / aw, (py + w * s) / ah];
        (Size::new(h, w), uv, [0., 1., 1., 0., x1, y1])
    } else {
        let uv = [px / aw, py / ah, (px + w * s) / aw, (py + h * s) / ah];
        (Size::new(w, h), uv, [1., 0., 0., -1., x1, y1 + h])
    };
    // Flips mirror the vertex rectangle [x1, x1 + w] x [y1, y1 + h].
    if sp.flip_x {
        m = [-m[0], m[1], -m[2], m[3], 2. * x1 + w - m[4], m[5]];
    }
    if sp.flip_y {
        m = [m[0], -m[1], m[2], -m[3], m[4], 2. * y1 + h - m[5]];
    }
    Ok(Some((tex, Quad { size, uv, matrix: m })))
}

/// `Scale9Sprite` cap insets `(left, top, right, bottom)` from a cap rect
/// in the frame's points; a zero rect is the centred third
/// (`updateWithBatchNode`/`updateWithSprite`).
pub fn nine_insets(frame: Size, cap: Rect) -> [f32; 4] {
    let cap = if cap.size.width == 0. && cap.size.height == 0. && cap.origin.x == 0. && cap.origin.y == 0. {
        Rect::new(frame.width / 3., frame.height / 3., frame.width / 3., frame.height / 3.)
    } else {
        cap
    };
    [cap.origin.x, cap.origin.y, (frame.width - cap.origin.x - cap.size.width).max(0.), (frame.height - cap.origin.y - cap.size.height).max(0.)]
}

/// The nine quads of a `Scale9Sprite` (shared `nine_slice` partition of
/// the frame stretched to the content size).
pub fn nine_geometry(rt: &Runtime, node: NodeId) -> Result<Option<(TexId, Vec<Quad>)>> {
    let sp = rt.sprite(node)?;
    let (Some(tex), Some(insets)) = (sp.texture, sp.nine) else { return Ok(None) };
    let (w, h) = (sp.rect.size.width, sp.rect.size.height);
    if w <= 0. || h <= 0. {
        return Ok(None);
    }
    let content = rt.graph.get(node)?.content_size();
    let tx = rt.texture(tex)?;
    let (aw, ah) = (tx.pixels[0].max(1) as f32, tx.pixels[1].max(1) as f32);
    let s = rt.content_scale();
    let (px, py) = (sp.rect.origin.x * s, sp.rect.origin.y * s);
    let mut quads = Vec::new();
    for slice in crysirror_image::nine_slice::slices([w, h], insets, [content.width, content.height]) {
        let [sx, sy, sw, sh] = slice.src;
        // Destination in node space (y-up).
        let [dx, dy_down, dw, dh] = slice.dst;
        let dy = content.height - dy_down - dh;
        quads.push(if sp.rotated {
            // Texture x runs along node y, texture y along node x.
            let uv = [(px + (h - sy - sh) * s) / aw, (py + sx * s) / ah, (px + (h - sy) * s) / aw, (py + (sx + sw) * s) / ah];
            Quad { size: Size::new(sh, sw), uv, matrix: [0., dh / sh, dw / sw, 0., dx, dy] }
        } else {
            let uv = [(px + sx * s) / aw, (py + sy * s) / ah, (px + (sx + sw) * s) / aw, (py + (sy + sh) * s) / ah];
            Quad { size: Size::new(sw, sh), uv, matrix: [dw / sw, 0., 0., -dh / sh, dx, dy + dh] }
        });
    }
    Ok(Some((tex, quads)))
}
