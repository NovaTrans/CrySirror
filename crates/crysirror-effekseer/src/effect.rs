// SPDX-License-Identifier: MPL-2.0
//! Effect files: the `.efkefc` chunk container (IO/Effekseer.EfkEfcFactory.cpp)
//! and the `SKFE` body (`EffectImplemented::LoadBody`).
use crate::node::{Ctx, Node};
use crate::reader::Reader;
use crate::script::Script;
use crate::value::Color;
use crate::version::*;
use anyhow::{Result, bail, ensure};
use glam::Vec3;

const ELEMENT_COUNT_MAX: i32 = 1024;
const DYNAMIC_BINARY_MAX: i32 = 102_400;

/// The `BIN_` chunks of an `.efkefc` file in file order, or the data itself
/// when it is a bare `.efk` body. Editors write a 1.5 body after the
/// current one for older runtimes.
pub fn runtime_bodies(data: &[u8]) -> Result<Vec<&[u8]>> {
    if data.starts_with(b"SKFE") {
        return Ok(vec![data]);
    }
    ensure!(data.starts_with(b"EFKE") && data.len() >= 8, "not an Effekseer effect (no EFKE/SKFE header)");
    let mut r = Reader::new(data);
    r.skip(8)?;
    let mut bodies = Vec::new();
    while r.remaining() > 0 {
        let tag = r.bytes(4)?;
        let size = r.i32()?;
        ensure!(size >= 0, "efkefc chunk {:?} has size {size}", String::from_utf8_lossy(tag));
        if tag == b"BIN_" {
            bodies.push(r.bytes(size as usize)?);
        } else {
            r.skip(size as usize)?;
        }
    }
    ensure!(!bodies.is_empty(), "efkefc file has no BIN_ chunk");
    Ok(bodies)
}
/// The first `BIN_` chunk of an `.efkefc` file, or a bare `.efk` body.
pub fn runtime_data(data: &[u8]) -> Result<&[u8]> {
    Ok(runtime_bodies(data)?[0])
}

/// `ProceduralModelParameter`.
#[derive(Clone, Debug, PartialEq)]
pub struct ProceduralModel {
    pub shape: ProceduralShape,
    pub primitive: Primitive,
    /// 0 X, 1 Y, 2 Z.
    pub axis: i32,
    pub tilt_noise: [[f32; 2]; 3],
    pub wave_noise: [[f32; 3]; 3],
    pub curl_noise: [[f32; 3]; 3],
    /// Upper, middle and lower rows; left, centre, right.
    pub colors: [[Color; 3]; 3],
    pub color_center_position: [f32; 2],
    pub color_center_area: [f32; 2],
    pub vertex_color_noise: [[f32; 3]; 3],
    pub uv_position: [f32; 2],
    pub uv_size: [f32; 2],
}
#[derive(Clone, Debug, PartialEq)]
pub enum ProceduralShape {
    Mesh { angle_begin: f32, angle_end: f32, divisions: [i32; 2], rotate: f32 },
    /// Cross section 0 plane, 1 cross, 2 point.
    Ribbon { cross_section: i32, rotate: f32, vertices: i32, sizes: [f32; 2], angles: [f32; 2], noises: [f32; 2], count: i32 },
}
#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    Sphere { radius: f32, depth_min: f32, depth_max: f32 },
    Cone { radius: f32, depth: f32 },
    Cylinder { radius1: f32, radius2: f32, depth: f32 },
    Spline4([[f32; 2]; 4]),
}

impl ProceduralModel {
    fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let alpha9 = version >= VERSION_16_ALPHA9;
        let shape = match r.i32()? {
            0 => {
                let (angle_begin, angle_end, divisions) = (r.f32()?, r.f32()?, r.i32s()?);
                let rotate = if alpha9 { r.f32()? } else { 0. };
                ProceduralShape::Mesh { angle_begin, angle_end, divisions, rotate }
            }
            1 => ProceduralShape::Ribbon { cross_section: r.i32()?, rotate: r.f32()?, vertices: r.i32()?, sizes: r.f32s()?, angles: r.f32s()?, noises: r.f32s()?, count: r.i32()? },
            t => bail!("procedural model type {t} is not defined"),
        };
        let primitive = match r.i32()? {
            0 => Primitive::Sphere { radius: r.f32()?, depth_min: r.f32()?, depth_max: r.f32()? },
            1 => Primitive::Cone { radius: r.f32()?, depth: r.f32()? },
            2 => Primitive::Cylinder { radius1: r.f32()?, radius2: r.f32()?, depth: r.f32()? },
            3 => Primitive::Spline4([r.f32s()?, r.f32s()?, r.f32s()?, r.f32s()?]),
            t => bail!("procedural model primitive {t} is not defined"),
        };
        let axis = r.i32()?;
        let tilt_noise = [r.f32s()?, r.f32s()?, r.f32s()?];
        let wave_noise = [r.f32s()?, r.f32s()?, r.f32s()?];
        let curl_noise = [r.f32s()?, r.f32s()?, r.f32s()?];
        let upper = [Color::load(r)?, Color::load(r)?, Color::load(r)?];
        let middle = [Color::load(r)?, Color::load(r)?, Color::load(r)?];
        let lower = if alpha9 { [Color::load(r)?, Color::load(r)?, Color::load(r)?] } else { upper };
        let color_center_position = if alpha9 { r.f32s()? } else { [0.5, 0.5] };
        let color_center_area = r.f32s()?;
        let vertex_color_noise = if alpha9 { [r.f32s()?, r.f32s()?, r.f32s()?] } else { [[0.; 3]; 3] };
        let (uv_position, uv_size) = if alpha9 { (r.f32s()?, r.f32s()?) } else { ([0., 0.5], [1., 1.]) };
        Ok(Self {
            shape,
            primitive,
            axis,
            tilt_noise,
            wave_noise,
            curl_noise,
            colors: [upper, middle, lower],
            color_center_position,
            color_center_area,
            vertex_color_noise,
            uv_position,
            uv_size,
        })
    }
}

/// Resource paths the effect references, relative to the effect file.
#[derive(Clone, Debug, Default)]
pub struct Paths {
    pub images: Vec<String>,
    pub normal_images: Vec<String>,
    pub distortion_images: Vec<String>,
    pub sounds: Vec<String>,
    pub models: Vec<String>,
    pub materials: Vec<String>,
    pub curves: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Effect {
    pub version: i32,
    pub paths: Paths,
    pub procedural_models: Vec<ProceduralModel>,
    pub default_dynamic_inputs: [f32; 4],
    pub equations: Vec<Script>,
    pub rendering_nodes_count: i32,
    pub rendering_nodes_threshold: i32,
    /// Stored magnification times the external one.
    pub magnification: f32,
    pub external_magnification: f32,
    /// -1 picks the manager's seed.
    pub default_random_seed: i32,
    /// Sphere culling (radius, centre), scaled.
    pub culling: Option<(f32, Vec3)>,
    pub lod_distances: [f32; 3],
    /// The node tree in pre-order; index 0 is the root. `Node::children`
    /// is emptied in favour of `children`.
    pub nodes: Vec<Node>,
    pub children: Vec<Vec<usize>>,
}

fn flatten(mut node: Node, nodes: &mut Vec<Node>, children: &mut Vec<Vec<usize>>) -> usize {
    let id = nodes.len();
    let kids = std::mem::take(&mut node.children);
    nodes.push(node);
    children.push(Vec::new());
    for k in kids {
        let c = flatten(k, nodes, children);
        children[id].push(c);
    }
    id
}

fn paths(r: &mut Reader) -> Result<Vec<String>> {
    let n = r.count(ELEMENT_COUNT_MAX)?;
    (0..n)
        .map(|_| {
            let len = r.count(ELEMENT_COUNT_MAX)?;
            r.utf16(len)
        })
        .collect()
}

impl Effect {
    /// Loads an `.efkefc` or `.efk` file; `magnification` is the external
    /// scale passed to `Effect::Create`.
    pub fn load(data: &[u8], magnification: f32) -> Result<Effect> {
        Self::load_body(runtime_data(data)?, magnification)
    }
    /// Loads the first body whose version a runtime supporting at most
    /// `max_version` accepts (`EfkEfcFactory::OnLoading` tries each `BIN_`
    /// chunk in order; 1.52 accepts 1500 and earlier).
    pub fn load_up_to(data: &[u8], magnification: f32, max_version: i32) -> Result<Effect> {
        let mut newest = 0;
        for body in runtime_bodies(data)? {
            let version = body.get(4..8).map_or(i32::MAX, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            if version <= max_version {
                return Self::load_body(body, magnification);
            }
            newest = newest.max(version);
        }
        bail!("effect version {newest} is newer than the supported {max_version}")
    }

    pub fn load_body(data: &[u8], mag: f32) -> Result<Effect> {
        let mut r = Reader::new(data);
        ensure!(r.bytes(4)? == b"SKFE", "effect body has no SKFE header");
        let version = r.i32()?;
        ensure!(version <= SUPPORTED, "effect version {version} is newer than the supported {SUPPORTED}");
        let mut p = Paths { images: paths(&mut r)?, ..Default::default() };
        if version >= 9 {
            p.normal_images = paths(&mut r)?;
            p.distortion_images = paths(&mut r)?;
        }
        if version >= 1 {
            p.sounds = paths(&mut r)?;
        }
        if version >= 6 {
            p.models = paths(&mut r)?;
        }
        if version >= 15 {
            p.materials = paths(&mut r)?;
        }
        let mut procedural_models = Vec::new();
        let mut curves_and_procedural = |r: &mut Reader, p: &mut Paths| -> Result<()> {
            p.curves = paths(r)?;
            let n = r.count(ELEMENT_COUNT_MAX)?;
            procedural_models = (0..n).map(|_| ProceduralModel::load(r, version)).collect::<Result<_>>()?;
            Ok(())
        };
        if version >= VERSION_16_ALPHA8 {
            curves_and_procedural(&mut r, &mut p)?;
        }
        let mut default_dynamic_inputs = [0.; 4];
        let mut equations = Vec::new();
        if version >= 14 {
            let n = r.count(ELEMENT_COUNT_MAX)?;
            for i in 0..n {
                let v = r.f32()?;
                if i < 4 {
                    default_dynamic_inputs[i] = v;
                }
            }
            let n = r.count(ELEMENT_COUNT_MAX)?;
            for _ in 0..n {
                let size = r.count(DYNAMIC_BINARY_MAX)?;
                equations.push(Script::load(r.bytes(size)?));
            }
        }
        if (VERSION_16_ALPHA1..VERSION_16_ALPHA8).contains(&version) {
            curves_and_procedural(&mut r, &mut p)?;
        }
        let (mut rendering_nodes_count, mut rendering_nodes_threshold) = (0, 0);
        if version >= 13 {
            rendering_nodes_count = r.count(ELEMENT_COUNT_MAX)? as i32;
            rendering_nodes_threshold = r.count(ELEMENT_COUNT_MAX)? as i32;
        }
        let mut magnification = if version >= 2 { r.f32()? } else { 1. };
        magnification *= mag;
        let default_random_seed = if version >= 11 { r.i32()? } else { -1 };
        let mut culling = None;
        if version >= 9 && r.i32()? == 1 {
            let radius = r.f32()? * magnification;
            let center = Vec3::new(r.f32()?, r.f32()?, r.f32()?) * magnification;
            culling = Some((radius, center));
        }
        let mut lod_distances = [0.; 3];
        if version >= VERSION_17_ALPHA3 {
            lod_distances = r.f32s::<3>()?.map(|d| d * magnification);
        }
        let ctx = Ctx { version, magnification };
        let root = Node::load(&mut r, &ctx, 0)?;
        ensure!(r.remaining() == 0, "effect body has {} unread bytes after the node tree", r.remaining());
        let (mut nodes, mut children) = (Vec::new(), Vec::new());
        flatten(root, &mut nodes, &mut children);
        Ok(Effect {
            version,
            paths: p,
            procedural_models,
            default_dynamic_inputs,
            equations,
            rendering_nodes_count,
            rendering_nodes_threshold,
            magnification,
            external_magnification: mag,
            default_random_seed,
            culling,
            lod_distances,
            nodes,
            children,
        })
    }
}
