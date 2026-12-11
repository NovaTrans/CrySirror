// SPDX-License-Identifier: MPL-2.0
//! Cubism 2 model files (`.moc`), read as the Cubism 2.1 core
//! (`live2d.min.js` 2.1.00_1, shipped with Visual Novel Maker) reads them:
//! `moc` + a format version byte (≤ 11), one serialized object graph, and
//! from version 8 a trailer of two 16-bit −30584 (0x8888) words. The stream
//! is big-endian; every object starts with a 7-bit varint tag: primitives
//! (1 string, 15 object list, 16/25 int arrays, 26 double, 27 float arrays,
//! rectangles/points/colours), id strings (50 deformer, 51 parameter, 60
//! part, 134 draw data), 33 a back-reference to an earlier object by
//! index, and the model classes ≥ 48 whose fields follow in class order
//! (65 warp deformer, 66 pivot manager, 67 parameter pivots, 68 rotation
//! deformer, 69 affine, 70 textured mesh, 131 parameter definition,
//! 133 parts, 136 model, 137 parameter definition set, 142 avatar parts).
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

pub const FORMAT_V2_10: u8 = 10;
pub const FORMAT_V2_11: u8 = 11;
/// Format version from which meshes carry option flags and the trailer exists.
const FORMAT_V8: u8 = 8;
const MAX_ITEMS: usize = 1 << 22;
const MAX_OBJECTS: usize = 1 << 22;

#[derive(Clone, Debug)]
pub struct ParamPivots {
    pub param: String,
    pub values: Vec<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct PivotManager {
    pub params: Vec<ParamPivots>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Affine {
    pub origin_x: f32,
    pub origin_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation_deg: f32,
    pub reflect_x: bool,
    pub reflect_y: bool,
}

#[derive(Clone, Debug)]
pub enum DeformerKind {
    /// Curved surface: `cols`×`rows` cells, one point set per pivot.
    Warp { rows: i32, cols: i32, points: Vec<Arc<[f32]>> },
    /// One affine per pivot.
    Rotation { affines: Vec<Affine> },
}

#[derive(Clone, Debug)]
pub struct Deformer {
    pub id: String,
    /// Parent deformer id (`DST_BASE` or none for the root).
    pub target: Option<String>,
    pub pivots: Arc<PivotManager>,
    /// Opacity per pivot (format 10+).
    pub opacities: Option<Vec<f32>>,
    pub kind: DeformerKind,
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub id: String,
    pub target: Option<String>,
    pub pivots: Arc<PivotManager>,
    pub draw_order: i32,
    pub draw_orders: Vec<i32>,
    pub opacities: Vec<f32>,
    /// Clipping mask draw data ids (format 11).
    pub clip_ids: Vec<String>,
    pub texture: i32,
    pub point_count: i32,
    pub polygon_count: i32,
    pub indices: Vec<i16>,
    pub points: Vec<Arc<[f32]>>,
    /// Texture coordinates as stored (v from the bottom; the core flips it).
    pub uvs: Vec<f32>,
    pub option_flags: i32,
    /// 0 normal, 1 additive, 2 multiplicative.
    pub blend: i32,
    pub culling: bool,
}

#[derive(Clone, Debug)]
pub struct Parts {
    pub id: String,
    pub locked: bool,
    pub visible: bool,
    pub deformers: Vec<Arc<Deformer>>,
    pub meshes: Vec<Arc<Mesh>>,
}

#[derive(Clone, Debug)]
pub struct ParamDef {
    pub id: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

#[derive(Clone, Debug)]
pub struct Moc2 {
    pub version: u8,
    pub params: Vec<ParamDef>,
    pub parts: Vec<Parts>,
    pub canvas_width: i32,
    pub canvas_height: i32,
}

#[derive(Clone, Debug)]
enum V {
    Null,
    Str(Arc<str>),
    Id(Arc<str>),
    Ints(Arc<[i32]>),
    Floats(Arc<[f32]>),
    List(Arc<[V]>),
    PivotManager(Arc<PivotManager>),
    Pivots(Arc<ParamPivots>),
    Affine(Affine),
    Deformer(Arc<Deformer>),
    Mesh(Arc<Mesh>),
    ParamDef(Arc<ParamDef>),
    ParamDefs(Arc<[ParamDef]>),
    Parts(Arc<Parts>),
    Model(Arc<Moc2>),
    Other,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    version: u8,
    bit: u32,
    byte: u8,
    objects: Vec<V>,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        self.bit = 0;
        let s = self.b.get(self.at..self.at + n).context("moc truncated")?;
        self.at += n;
        Ok(s)
    }
    fn i8(&mut self) -> Result<i8> {
        Ok(self.take(1)?[0] as i8)
    }
    fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_be_bytes(self.take(2)?.try_into()?))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into()?))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_be_bytes(self.take(4)?.try_into()?))
    }
    fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_be_bytes(self.take(8)?.try_into()?))
    }
    fn bool(&mut self) -> Result<bool> {
        Ok(self.i8()? != 0)
    }
    /// One bit, most significant first (`_$8L`); any other read restarts
    /// at a byte boundary.
    fn bit(&mut self) -> Result<bool> {
        if self.bit == 0 || self.bit == 8 {
            let b = self.take(1)?[0];
            self.byte = b;
            self.bit = 0;
        }
        let v = (self.byte >> (7 - self.bit)) & 1 == 1;
        self.bit += 1;
        Ok(v)
    }
    fn varint(&mut self) -> Result<usize> {
        let mut v = 0usize;
        for i in 0..4 {
            let b = self.i8()? as u8;
            if b & 128 == 0 {
                // The fourth byte keeps all 8 bits in the original
                // (`& 255`); a 7-bit value is the same for valid input.
                return Ok((v << 7) | usize::from(if i == 0 { b } else { b & 255 }));
            }
            v = (v << 7) | usize::from(b & 127);
        }
        bail!("moc varint longer than four bytes")
    }
    fn count(&mut self) -> Result<usize> {
        let n = self.varint()?;
        ensure!(n <= MAX_ITEMS, "moc array length {n}");
        Ok(n)
    }
    fn string(&mut self) -> Result<String> {
        let n = self.count()?;
        // Each byte is one character (Latin-1), as the core decodes it.
        Ok(self.take(n)?.iter().map(|&b| b as char).collect())
    }
    fn ints(&mut self) -> Result<Vec<i32>> {
        let n = self.count()?;
        (0..n).map(|_| self.i32()).collect()
    }
    fn floats(&mut self) -> Result<Vec<f32>> {
        let n = self.count()?;
        (0..n).map(|_| self.f32()).collect()
    }
    fn object(&mut self) -> Result<V> {
        self.bit = 0;
        let tag = self.varint()?;
        if tag == 33 {
            let i = self.i32()?;
            return usize::try_from(i).ok().and_then(|i| self.objects.get(i)).cloned().context("moc back-reference outside the read objects");
        }
        let v = self.value(tag)?;
        ensure!(self.objects.len() < MAX_OBJECTS, "moc object count");
        self.objects.push(v.clone());
        Ok(v)
    }
    fn value(&mut self, tag: usize) -> Result<V> {
        Ok(match tag {
            0 => V::Null,
            50 | 51 | 60 | 134 => V::Id(self.string()?.into()),
            1 => V::Str(self.string()?.into()),
            10 => {
                self.i32()?;
                V::Other
            }
            11 => {
                for _ in 0..4 {
                    self.f64()?;
                }
                V::Other
            }
            12 => {
                for _ in 0..4 {
                    self.f32()?;
                }
                V::Other
            }
            13 => {
                self.f64()?;
                self.f64()?;
                V::Other
            }
            14 => {
                self.f32()?;
                self.f32()?;
                V::Other
            }
            15 => {
                let n = self.count()?;
                let items = (0..n).map(|_| self.object()).collect::<Result<Vec<_>>>()?;
                V::List(items.into())
            }
            17 => {
                for _ in 0..6 {
                    self.f64()?;
                }
                V::Other
            }
            21 => {
                for _ in 0..4 {
                    self.i32()?;
                }
                V::Other
            }
            22 => {
                self.i32()?;
                self.i32()?;
                V::Other
            }
            16 | 25 => V::Ints(self.ints()?.into()),
            26 => {
                let n = self.count()?;
                for _ in 0..n {
                    self.f64()?;
                }
                V::Other
            }
            27 => V::Floats(self.floats()?.into()),
            65..=70 | 131 | 133 | 136 | 137 | 142 => self.class(tag)?,
            t => bail!("moc object type {t} is not readable by the 2.1 core"),
        })
    }
    fn class(&mut self, tag: usize) -> Result<V> {
        Ok(match tag {
            66 => {
                let params = list(self.object()?)?
                    .iter()
                    .map(|p| match p {
                        V::Pivots(p) => Ok((**p).clone()),
                        _ => bail!("moc pivot manager item"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                V::PivotManager(Arc::new(PivotManager { params }))
            }
            67 => {
                let param = id(self.object()?)?.context("moc parameter pivots id")?;
                let count = self.i32()?;
                let values = floats(self.object()?)?;
                ensure!(count >= 0 && count as usize == values.len(), "moc pivot count");
                V::Pivots(Arc::new(ParamPivots { param, values }))
            }
            69 => {
                let mut a = Affine { origin_x: self.f32()?, origin_y: self.f32()?, scale_x: self.f32()?, scale_y: self.f32()?, rotation_deg: self.f32()?, ..Default::default() };
                if self.version >= FORMAT_V2_10 {
                    a.reflect_x = self.bool()?;
                    a.reflect_y = self.bool()?;
                }
                V::Affine(a)
            }
            65 | 68 => {
                let did = id(self.object()?)?.context("moc deformer id")?;
                let target = id(self.object()?)?;
                let kind_rows_cols = if tag == 65 { Some((self.i32()?, self.i32()?)) } else { None };
                let pivots = pivot_manager(self.object()?)?;
                let kind = match kind_rows_cols {
                    Some((rows, cols)) => {
                        let points: Vec<Arc<[f32]>> = list(self.object()?)?.iter().map(|v| floats(v.clone()).map(Arc::from)).collect::<Result<_>>()?;
                        ensure!(rows > 0 && cols > 0 && points.iter().all(|p| p.len() == ((rows + 1) * (cols + 1) * 2) as usize), "moc warp grid");
                        DeformerKind::Warp { rows, cols, points }
                    }
                    None => {
                        let affines = list(self.object()?)?
                            .iter()
                            .map(|v| match v {
                                V::Affine(a) => Ok(*a),
                                _ => bail!("moc rotation affine"),
                            })
                            .collect::<Result<Vec<_>>>()?;
                        DeformerKind::Rotation { affines }
                    }
                };
                let opacities = if self.version >= FORMAT_V2_10 { Some(self.floats()?) } else { None };
                V::Deformer(Arc::new(Deformer { id: did, target, pivots, opacities, kind }))
            }
            70 => {
                let mid = id(self.object()?)?.context("moc mesh id")?;
                let target = id(self.object()?)?;
                let pivots = pivot_manager(self.object()?)?;
                let draw_order = self.i32()?;
                let draw_orders = self.ints()?;
                let opacities = self.floats()?;
                let clip_ids = if self.version >= FORMAT_V2_11 {
                    // A comma-separated draw data id list in one id.
                    match id(self.object()?)? {
                        Some(s) if !s.is_empty() => s.split(',').map(str::to_owned).collect(),
                        _ => Vec::new(),
                    }
                } else {
                    Vec::new()
                };
                let texture = self.i32()?;
                let point_count = self.i32()?;
                let polygon_count = self.i32()?;
                ensure!((0..=65536).contains(&point_count) && (0..=1 << 20).contains(&polygon_count), "moc mesh size");
                let raw = ints(self.object()?)?;
                ensure!(raw.len() >= polygon_count as usize * 3, "moc mesh indices");
                let indices: Vec<i16> = raw[..polygon_count as usize * 3].iter().map(|&v| v as i16).collect();
                ensure!(indices.iter().all(|&v| v >= 0 && i32::from(v) < point_count), "moc mesh index outside its points");
                let points: Vec<Arc<[f32]>> = list(self.object()?)?.iter().map(|v| floats(v.clone()).map(Arc::from)).collect::<Result<_>>()?;
                ensure!(points.iter().all(|p| p.len() == point_count as usize * 2), "moc mesh point set");
                let uvs = floats(self.object()?)?;
                ensure!(uvs.len() == point_count as usize * 2, "moc mesh uvs");
                let (mut option_flags, mut blend, mut culling) = (0, 0, true);
                if self.version >= FORMAT_V8 {
                    option_flags = self.i32()?;
                    if option_flags != 0 {
                        if option_flags & 1 != 0 {
                            self.i32()?;
                        }
                        blend = if option_flags & 30 != 0 { (option_flags & 30) >> 1 } else { 0 };
                        if option_flags & 32 != 0 {
                            culling = false;
                        }
                    }
                }
                V::Mesh(Arc::new(Mesh {
                    id: mid,
                    target,
                    pivots,
                    draw_order,
                    draw_orders,
                    opacities,
                    clip_ids,
                    texture,
                    point_count,
                    polygon_count,
                    indices,
                    points,
                    uvs,
                    option_flags,
                    blend,
                    culling,
                }))
            }
            131 => {
                let (min, max, default) = (self.f32()?, self.f32()?, self.f32()?);
                let pid = id(self.object()?)?.context("moc parameter id")?;
                V::ParamDef(Arc::new(ParamDef { id: pid, min, max, default }))
            }
            137 => {
                let defs = list(self.object()?)?
                    .iter()
                    .map(|v| match v {
                        V::ParamDef(p) => Ok((**p).clone()),
                        _ => bail!("moc parameter definition"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                V::ParamDefs(defs.into())
            }
            133 => {
                let locked = self.bit()?;
                let visible = self.bit()?;
                let pid = id(self.object()?)?.context("moc parts id")?;
                let deformers = list(self.object()?)?
                    .iter()
                    .map(|v| match v {
                        V::Deformer(d) => Ok(d.clone()),
                        _ => bail!("moc parts deformer"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                let meshes = list(self.object()?)?
                    .iter()
                    .map(|v| match v {
                        V::Mesh(m) => Ok(m.clone()),
                        _ => bail!("moc parts draw data (only textured meshes are drawable)"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                V::Parts(Arc::new(Parts { id: pid, locked, visible, deformers, meshes }))
            }
            136 => {
                let params = match self.object()? {
                    V::ParamDefs(p) => p.to_vec(),
                    V::Null => Vec::new(),
                    _ => bail!("moc parameter definition set"),
                };
                let parts = list(self.object()?)?
                    .iter()
                    .map(|v| match v {
                        V::Parts(p) => Ok((**p).clone()),
                        _ => bail!("moc parts"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                let canvas_width = self.i32()?;
                let canvas_height = self.i32()?;
                V::Model(Arc::new(Moc2 { version: self.version, params, parts, canvas_width, canvas_height }))
            }
            142 => {
                self.object()?;
                self.object()?;
                self.object()?;
                V::Other
            }
            _ => unreachable!(),
        })
    }
}

fn list(v: V) -> Result<Arc<[V]>> {
    match v {
        V::List(l) => Ok(l),
        V::Null => Ok(Arc::from(Vec::new())),
        _ => bail!("moc list expected"),
    }
}
fn floats(v: V) -> Result<Vec<f32>> {
    match v {
        V::Floats(f) => Ok(f.to_vec()),
        _ => bail!("moc float array expected"),
    }
}
fn ints(v: V) -> Result<Vec<i32>> {
    match v {
        V::Ints(f) => Ok(f.to_vec()),
        _ => bail!("moc int array expected"),
    }
}
fn id(v: V) -> Result<Option<String>> {
    match v {
        V::Id(s) | V::Str(s) => Ok(Some(s.to_string())),
        V::Null => Ok(None),
        _ => bail!("moc id expected"),
    }
}
fn pivot_manager(v: V) -> Result<Arc<PivotManager>> {
    match v {
        V::PivotManager(p) => Ok(p),
        _ => bail!("moc pivot manager expected"),
    }
}

impl Moc2 {
    pub fn parse(b: &[u8]) -> Result<Self> {
        ensure!(b.len() >= 4 && &b[..3] == b"moc", "not a Cubism 2 moc file");
        let version = b[3];
        ensure!(version <= FORMAT_V2_11, "moc format version {version} is newer than the 2.1 core reads (11)");
        let mut r = Reader { b, at: 4, version, bit: 0, byte: 0, objects: Vec::new() };
        let V::Model(model) = r.object()? else { bail!("moc root is not a model") };
        if version >= FORMAT_V8 {
            let (a, c) = (r.i16()?, r.i16()?);
            ensure!(a == -30584 && c == -30584, "moc trailer missing (corrupted file)");
        }
        let model = Arc::try_unwrap(model).unwrap_or_else(|m| (*m).clone());
        ensure!(model.canvas_width > 0 && model.canvas_height > 0, "moc canvas size");
        Ok(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local/reference/pixi-live2d-display (sample models are not distributed)"]
    fn shizuku_parses() {
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../local/reference/pixi-live2d-display/test/assets/shizuku/shizuku.moc")).unwrap();
        let m = Moc2::parse(&b).unwrap();
        let meshes: usize = m.parts.iter().map(|p| p.meshes.len()).sum();
        let deformers: usize = m.parts.iter().map(|p| p.deformers.len()).sum();
        eprintln!("v{} canvas {}x{} params {} parts {} deformers {} meshes {}", m.version, m.canvas_width, m.canvas_height, m.params.len(), m.parts.len(), deformers, meshes);
        assert_eq!(meshes, 131);
    }
}
