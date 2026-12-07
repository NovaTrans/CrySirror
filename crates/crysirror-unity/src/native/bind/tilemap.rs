// SPDX-License-Identifier: MPL-2.0
//! Grid, GridLayout and Tilemap.
//!
//! Grid properties are serialized component state. Coordinate conversion
//! covers the Rectangle layout: a cell's local position is its index times
//! (cell size + gap), mapped through the cell swizzle. Hexagon and isometric
//! layouts fail visibly.
//!
//! A Tilemap keeps its cells (tile, sprite, colour, matrix, object to
//! instantiate, flags, collider type) here, initialised from the serialized
//! `m_Tiles` map and its shared arrays. Setting or refreshing a tile asks the
//! managed tile for its data through `TileBase.GetTileDataNoRef` with the
//! player's `ITilemap` instance, as the native player does; flags lock the
//! colour and matrix against later per-cell writes. Instantiating tile
//! objects and drawing tilemaps are not implemented: both warn.
use super::{on, props};
use crate::managed;
use crate::native::{Engine, R, Shared, host, math::boolean};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{IVec3, Mat4, Vec3};
use std::collections::{BTreeMap, HashMap};

const G: &str = "UnityEngine.Grid";
const GL: &str = "UnityEngine.GridLayout";
const TM: &str = "UnityEngine.Tilemaps.Tilemap";
const TR: &str = "UnityEngine.Tilemaps.TilemapRenderer";

// ---------------------------------------------------------------- grid math

/// Output component `i` takes input component `PERM[swizzle][i]`
/// (CellSwizzle XYZ, XZY, YXZ, YZX, ZXY, ZYX).
const PERM: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

fn swizzle(s: i32, v: Vec3) -> Vec3 {
    let p = PERM[s.clamp(0, 5) as usize];
    Vec3::new(v[p[0]], v[p[1]], v[p[2]])
}

fn inverse_swizzle(s: i32, v: Vec3) -> Vec3 {
    let p = PERM[s.clamp(0, 5) as usize];
    let mut out = Vec3::ZERO;
    for i in 0..3 {
        out[p[i]] = v[i];
    }
    out
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    size: Vec3,
    gap: Vec3,
    layout: i32,
    swizzle: i32,
}

impl Layout {
    fn rectangle(&self) -> R<()> {
        match self.layout {
            0 => Ok(()),
            1 => Err(host("GridLayout: Hexagon cell conversion is not implemented")),
            _ => Err(host("GridLayout: Isometric cell conversion is not implemented")),
        }
    }
    fn pitch(&self) -> Vec3 {
        self.size + self.gap
    }
    fn cell_to_local(&self, cell: Vec3) -> R<Vec3> {
        self.rectangle()?;
        Ok(swizzle(self.swizzle, cell * self.pitch()))
    }
    fn local_to_cell(&self, local: Vec3) -> R<Vec3> {
        self.rectangle()?;
        let p = self.pitch();
        let v = inverse_swizzle(self.swizzle, local);
        Ok(Vec3::new(
            if p.x != 0.0 { v.x / p.x } else { 0.0 },
            if p.y != 0.0 { v.y / p.y } else { 0.0 },
            if p.z != 0.0 { v.z / p.z } else { 0.0 },
        ))
    }
    fn center(&self) -> Vec3 {
        Vec3::new(0.5, 0.5, 0.0)
    }
}

/// The Grid component governing `id` (itself if it is a Grid, otherwise
/// the nearest Grid on an ancestor).
fn grid_of(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<i32>> {
    let mut go = Some(e.world()?.owner(id)?);
    for _ in 0..4096 {
        let Some(g) = go else { return Ok(None) };
        let comps: Vec<(i32, crysirror_dotnet::clr::TypeHandle)> = {
            let w = e.world()?;
            w.go(g)?.components.iter().filter_map(|&c| w.obj(c).ok().map(|o| (c, o.ty.clone()))).collect()
        };
        for (c, ty) in comps {
            if vm.type_name(&ty)? == G {
                return Ok(Some(c));
            }
        }
        go = {
            let w = e.world()?;
            let tr = w.transform_of(g)?;
            w.tr(tr)?.parent.and_then(|p| w.owner(p).ok())
        };
    }
    Err(host("cyclic transform hierarchy"))
}

fn layout(e: &Engine, vm: &mut Runtime, id: i32) -> R<Layout> {
    let Some(grid) = grid_of(e, vm, id)? else {
        return Ok(Layout { size: Vec3::new(1.0, 1.0, 0.0), gap: Vec3::ZERO, layout: 0, swizzle: 0 });
    };
    let v = |p: &str, d: [f32; 3]| -> R<Vec3> { let f = props::get_floats(e, grid, p, &d)?; Ok(Vec3::new(f[0], f[1], f[2])) };
    Ok(Layout {
        size: v("m_CellSize", [1.0, 1.0, 0.0])?,
        gap: v("m_CellGap", [0.0; 3])?,
        layout: props::get_num(e, grid, "m_CellLayout", 0.0)? as i32,
        swizzle: props::get_num(e, grid, "m_CellSwizzle", 0.0)? as i32,
    })
}

fn world_matrix(e: &Engine, id: i32) -> R<Mat4> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(id)?)?;
    w.world_matrix(tr)
}

fn ivec(e: &Engine, vm: &mut Runtime, v: &Value) -> R<IVec3> {
    let c = e.layouts.read(vm, "UnityEngine.Vector3Int", v)?;
    Ok(IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32))
}

fn put_ivec(e: &Engine, vm: &mut Runtime, out: &Value, v: IVec3) -> R<()> {
    e.layouts.write(vm, "UnityEngine.Vector3Int", out, &[v.x as f32, v.y as f32, v.z as f32])
}

fn put_bounds(e: &Engine, vm: &mut Runtime, out: &Value, center: Vec3, size: Vec3) -> R<()> {
    let h = size.abs() * 0.5;
    e.layouts.write(vm, "UnityEngine.Bounds", out, &[center.x, center.y, center.z, h.x, h.y, h.z])
}

// ------------------------------------------------------------- tilemap data

#[derive(Clone, Debug)]
struct Cell {
    tile: Option<i32>,
    sprite: Option<i32>,
    color: [f32; 4],
    matrix: Mat4,
    object: Option<i32>,
    flags: i32,
    collider: i32,
}

impl Default for Cell {
    fn default() -> Self {
        Self { tile: None, sprite: None, color: [1.0; 4], matrix: Mat4::IDENTITY, object: None, flags: 0, collider: 0 }
    }
}

const LOCK_COLOR: i32 = 1;
const LOCK_TRANSFORM: i32 = 2;

#[derive(Clone, Debug)]
struct Map {
    cells: BTreeMap<(i32, i32, i32), Cell>,
    origin: IVec3,
    size: IVec3,
}

fn maps() -> R<std::sync::MutexGuard<'static, HashMap<i32, Map>>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<i32, Map>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default).lock().map_err(|_| host("tilemap lock"))
}

fn key(p: IVec3) -> (i32, i32, i32) {
    (p.x, p.y, p.z)
}

fn pptr_id(e: &Engine, vm: &mut Runtime, file: Option<usize>, v: Option<&managed::Value>) -> R<Option<i32>> {
    match v {
        Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => Ok(Some(p.path_id as i32)),
        Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file {
            Some(file) => {
                let v = crate::native::loader::load_pptr(e, vm, file, *p)?;
                Ok(e.world()?.try_id(&v))
            }
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

fn ref_array<'a>(f: &'a managed::Fields, name: &str) -> &'a [managed::Value] {
    match props::field(f, name) {
        Some(managed::Value::Array(v)) => v,
        _ => &[],
    }
}

fn ivec_field(f: &managed::Fields, name: &str, default: IVec3) -> IVec3 {
    match props::floats(props::field(f, name), 3) {
        Some(c) => IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32),
        None => default,
    }
}

/// Cells of the serialized `m_Tiles` map, indexing the shared arrays.
fn load_map(e: &Engine, vm: &mut Runtime, id: i32) -> R<Map> {
    let (f, file) = props::component_fields(e, id)?;
    let data = |entry: &managed::Value| match entry {
        managed::Value::Struct(s) => props::field(s, "m_Data").cloned(),
        _ => None,
    };
    let assets: Vec<Option<managed::Value>> = ref_array(&f, "m_TileAssetArray").iter().map(data).collect();
    let sprites: Vec<Option<managed::Value>> = ref_array(&f, "m_TileSpriteArray").iter().map(data).collect();
    let objects: Vec<Option<managed::Value>> = ref_array(&f, "m_TileObjectToInstantiateArray").iter().map(data).collect();
    let colors: Vec<[f32; 4]> = ref_array(&f, "m_TileColorArray").iter().map(|x| data(x).and_then(|d| props::floats(Some(&d), 4)).map_or([1.0; 4], |c| [c[0], c[1], c[2], c[3]])).collect();
    let matrices: Vec<Mat4> = ref_array(&f, "m_TileMatrixArray").iter().map(|x| data(x).and_then(|d| props::floats(Some(&d), 16)).map_or(Mat4::IDENTITY, |m| {
        // e00 e01 e02 e03 e10 … is row-major.
        let mut a = [0f32; 16];
        a.copy_from_slice(&m[..16]);
        Mat4::from_cols_array(&a).transpose()
    })).collect();
    let mut map = Map { cells: BTreeMap::new(), origin: ivec_field(&f, "m_Origin", IVec3::ZERO), size: ivec_field(&f, "m_Size", IVec3::ZERO) };
    for entry in ref_array(&f, "m_Tiles").to_vec() {
        let managed::Value::Struct(pair) = entry else { continue };
        let pos = ivec_field(&pair, "first", IVec3::ZERO);
        let Some(managed::Value::Struct(t)) = props::field(&pair, "second").cloned() else { continue };
        let index = |n: &str| props::num(props::field(&t, n)).map(|v| v as i64).filter(|v| *v >= 0 && *v < 65535).map(|v| v as usize);
        let mut cell = Cell::default();
        if let Some(i) = index("m_TileIndex") {
            cell.tile = pptr_id(e, vm, file, assets.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileSpriteIndex") {
            cell.sprite = pptr_id(e, vm, file, sprites.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileObjectToInstantiateIndex") {
            cell.object = pptr_id(e, vm, file, objects.get(i).and_then(Option::as_ref))?;
        }
        if let Some(i) = index("m_TileColorIndex") {
            cell.color = colors.get(i).copied().unwrap_or([1.0; 4]);
        }
        if let Some(i) = index("m_TileMatrixIndex") {
            cell.matrix = matrices.get(i).copied().unwrap_or(Mat4::IDENTITY);
        }
        cell.flags = props::num(props::field(&t, "m_AllTileFlags")).unwrap_or(0.0) as i32 & 7;
        map.cells.insert(key(pos), cell);
    }
    Ok(map)
}

fn with_map<T>(e: &Engine, vm: &mut Runtime, id: i32, f: impl FnOnce(&mut Map) -> T) -> R<T> {
    if !maps()?.contains_key(&id) {
        let map = load_map(e, vm, id)?;
        maps()?.entry(id).or_insert(map);
    }
    let mut maps = maps()?;
    Ok(f(maps.get_mut(&id).ok_or_else(|| host("tilemap state"))?))
}

fn cell(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<Option<Cell>> {
    with_map(e, vm, id, |m| m.cells.get(&key(p)).cloned())
}

/// Grow the bounds to include `p`.
fn include(m: &mut Map, p: IVec3) {
    if m.size.x <= 0 || m.size.y <= 0 || m.size.z <= 0 {
        m.origin = p;
        m.size = IVec3::ONE;
        return;
    }
    let lo = m.origin.min(p);
    let hi = (m.origin + m.size).max(p + IVec3::ONE);
    m.origin = lo;
    m.size = hi - lo;
}

fn used_bounds(m: &Map) -> Option<(IVec3, IVec3)> {
    let mut it = m.cells.iter().filter(|(_, c)| c.tile.is_some()).map(|(k, _)| IVec3::new(k.0, k.1, k.2));
    let first = it.next()?;
    let (lo, hi) = it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
    Some((lo, hi + IVec3::ONE - lo))
}

// ------------------------------------------------------- managed callbacks

/// The player's shared `ITilemap`, bound to `tilemap`.
fn itilemap(e: &Engine, vm: &mut Runtime, tilemap: i32) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Tilemaps.ITilemap")?;
    let create = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.ITilemap", "CreateInstance", 0)?;
    let instance = vm.invoke(create, &[])?.ok_or_else(|| host("ITilemap.CreateInstance returned nothing"))?;
    let set = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.ITilemap", "SetTilemapInstance", 1)?;
    let wrapper = e.world()?.wrapper(tilemap)?;
    vm.invoke(set, &[instance.clone(), wrapper])?;
    Ok(instance)
}

fn call_tile(e: &Engine, vm: &mut Runtime, tile: i32, name: &str, args: &[Value]) -> R<Option<Value>> {
    let ty = e.managed_type(vm, "UnityEngine.Tilemaps.TileBase")?;
    let m = vm.find_method(ty.assembly, "UnityEngine.Tilemaps.TileBase", name, args.len())?;
    let receiver = e.world()?.wrapper(tile)?;
    let m = vm.virtual_method(m, &receiver)?;
    let mut all = vec![receiver];
    all.extend_from_slice(args);
    let what = format!("TileBase.{name}");
    crate::native::lifecycle::guarded(e, vm, &what, |vm| vm.invoke(m, &all))
}

fn new_ivec(e: &Engine, vm: &mut Runtime, p: IVec3) -> R<Value> {
    e.layouts.make(vm, "UnityEngine.Vector3Int", &[p.x as f32, p.y as f32, p.z as f32])
}

/// Re-read the tile data of `p` from its tile.
fn refresh(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3) -> R<()> {
    let Some(tile) = cell(e, vm, id, p)?.and_then(|c| c.tile) else { return Ok(()) };
    let it = itilemap(e, vm, id)?;
    let pos = new_ivec(e, vm, p)?;
    let Some(data) = call_tile(e, vm, tile, "GetTileDataNoRef", &[pos, it])? else { return Ok(()) };
    let get = |vm: &Runtime, n: &str| super::extras::get_field(vm, &data, n);
    let sprite = { let v = get(vm, "m_Sprite")?; e.world()?.try_id(&v) };
    let color = { let v = get(vm, "m_Color")?; e.layouts.color(vm, &v)? };
    let matrix = { let v = get(vm, "m_Transform")?; e.layouts.mat4(vm, &v)? };
    let object = { let v = get(vm, "m_GameObject")?; e.world()?.try_id(&v) };
    let flags = get(vm, "m_Flags")?.as_i32()?;
    let collider = get(vm, "m_ColliderType")?.as_i32()?;
    if object.is_some() && flags & 4 == 0 {
        e.warn("Tilemap: instantiating tile GameObjects is not implemented");
    }
    with_map(e, vm, id, |m| {
        if let Some(c) = m.cells.get_mut(&key(p)) {
            *c = Cell { tile: Some(tile), sprite, color, matrix, object, flags, collider };
        }
    })
}

/// `tile.RefreshTile(p, ITilemap)`; the default implementation refreshes
/// the cell itself through `ITilemap.RefreshTile`.
fn tile_refresh(e: &Engine, vm: &mut Runtime, id: i32, tile: i32, p: IVec3) -> R<()> {
    let it = itilemap(e, vm, id)?;
    let pos = new_ivec(e, vm, p)?;
    call_tile(e, vm, tile, "RefreshTile", &[pos, it])?;
    Ok(())
}

fn set_tile(e: &Engine, vm: &mut Runtime, id: i32, p: IVec3, tile: Option<i32>) -> R<()> {
    let old = cell(e, vm, id, p)?.and_then(|c| c.tile);
    with_map(e, vm, id, |m| match tile {
        Some(t) => {
            m.cells.insert(key(p), Cell { tile: Some(t), ..Cell::default() });
            include(m, p);
        }
        None => {
            m.cells.remove(&key(p));
        }
    })?;
    match (tile, old) {
        (Some(t), _) => tile_refresh(e, vm, id, t, p),
        // Clearing refreshes the neighbourhood through the old tile.
        (None, Some(t)) => tile_refresh(e, vm, id, t, p),
        (None, None) => Ok(()),
    }
}

fn tile_value(e: &Engine, id: Option<i32>) -> R<Value> {
    Ok(e.world()?.wrapper_opt(id))
}

// -------------------------------------------------------------- bindings

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    fn me(e: &Engine, a: &[Value]) -> R<i32> {
        e.world()?.id(&a[0])
    }
    use props::P;
    props::table(vm, e, G, &[
        ("cellSize", "m_CellSize", P::Vec3([1.0, 1.0, 0.0])),
        ("cellGap", "m_CellGap", P::Vec3([0.0; 3])),
        ("cellLayout", "m_CellLayout", P::Int(0)),
        ("cellSwizzle", "m_CellSwizzle", P::Int(0)),
    ]);
    on(vm, e, G, &["Swizzle_Injected"], 3, true, |e, vm, a| {
        let v = e.layouts.vec3(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], swizzle(a[0].as_i32()?, v))?;
        Ok(None)
    });
    on(vm, e, G, &["InverseSwizzle_Injected"], 3, true, |e, vm, a| {
        let v = e.layouts.vec3(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], inverse_swizzle(a[0].as_i32()?, v))?;
        Ok(None)
    });

    // GridLayout reads its governing Grid (a Tilemap reads its parent's).
    on(vm, e, GL, &["get_cellSize_Injected"], 1, false, |e, vm, a| { let l = layout(e, vm, me(e, a)?)?; e.layouts.put_vec3(vm, &a[1], l.size)?; Ok(None) });
    on(vm, e, GL, &["get_cellGap_Injected"], 1, false, |e, vm, a| { let l = layout(e, vm, me(e, a)?)?; e.layouts.put_vec3(vm, &a[1], l.gap)?; Ok(None) });
    on(vm, e, GL, &["get_cellLayout"], 0, false, |e, vm, a| Ok(Some(Value::I32(layout(e, vm, me(e, a)?)?.layout))));
    on(vm, e, GL, &["get_cellSwizzle"], 0, false, |e, vm, a| Ok(Some(Value::I32(layout(e, vm, me(e, a)?)?.swizzle))));
    on(vm, e, GL, &["GetLayoutCellCenter_Injected"], 1, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        l.rectangle()?;
        e.layouts.put_vec3(vm, &a[1], l.center())?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToLocal_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let v = l.cell_to_local(c)?;
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToLocalInterpolated_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let c = e.layouts.vec3(vm, &a[1])?;
        let v = l.cell_to_local(c)?;
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["CellToWorld_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, vm, id)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let v = world_matrix(e, id)?.transform_point3(l.cell_to_local(c)?);
        e.layouts.put_vec3(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToCell_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let c = l.local_to_cell(v)?.floor().as_ivec3();
        put_ivec(e, vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToCellInterpolated_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let c = l.local_to_cell(v)?;
        e.layouts.put_vec3(vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, GL, &["WorldToCell_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, vm, id)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let local = world_matrix(e, id)?.inverse().transform_point3(v);
        put_ivec(e, vm, &a[2], l.local_to_cell(local)?.floor().as_ivec3())?;
        Ok(None)
    });
    on(vm, e, GL, &["LocalToWorld_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let w = world_matrix(e, id)?.transform_point3(v);
        e.layouts.put_vec3(vm, &a[2], w)?;
        Ok(None)
    });
    on(vm, e, GL, &["WorldToLocal_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = e.layouts.vec3(vm, &a[1])?;
        let l = world_matrix(e, id)?.inverse().transform_point3(v);
        e.layouts.put_vec3(vm, &a[2], l)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetBoundsLocal_Injected"], 2, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let c = ivec(e, vm, &a[1])?.as_vec3();
        let center = l.cell_to_local(c + l.center())?;
        put_bounds(e, vm, &a[2], center, swizzle(l.swizzle, l.size))?;
        Ok(None)
    });
    on(vm, e, GL, &["GetBoundsLocalOriginSize_Injected"], 3, false, |e, vm, a| {
        let l = layout(e, vm, me(e, a)?)?;
        let (origin, size) = (e.layouts.vec3(vm, &a[1])?, e.layouts.vec3(vm, &a[2])?);
        let (lo, hi) = (l.cell_to_local(origin)?, l.cell_to_local(origin + size)?);
        put_bounds(e, vm, &a[3], (lo + hi) * 0.5, hi - lo)?;
        Ok(None)
    });

    // ---- Tilemap properties ----
    props::table(vm, e, TM, &[
        ("animationFrameRate", "m_AnimationFrameRate", P::Float(1.0)),
        ("color", "m_Color", P::Color([1.0; 4])),
        ("tileAnchor", "m_TileAnchor", P::Vec3([0.5, 0.5, 0.0])),
        ("orientation", "m_TileOrientation", P::Int(0)),
    ]);
    on(vm, e, TM, &["get_orientationMatrix_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let m = props::get_floats(e, id, "m_TileOrientationMatrix", &Mat4::IDENTITY.transpose().to_cols_array())?;
        let mut c = [0f32; 16];
        c.copy_from_slice(&m[..16]);
        e.layouts.put_mat4(vm, &a[1], Mat4::from_cols_array(&c).transpose())?;
        Ok(None)
    });
    on(vm, e, TM, &["set_orientationMatrix_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let m = e.layouts.mat4(vm, &a[1])?.transpose().to_cols_array();
        props::update_fields(e, id, |f| props::set_field(f, "m_TileOrientationMatrix", managed::Value::Floats(m.iter().map(|v| f64::from(*v) as f32).collect())))?;
        Ok(None)
    });
    on(vm, e, TM, &["get_layoutGrid"], 0, false, |e, vm, a| {
        let g = grid_of(e, vm, me(e, a)?)?;
        tile_value(e, g).map(Some)
    });
    on(vm, e, TM, &["get_origin_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let o = with_map(e, vm, id, |m| m.origin)?; put_ivec(e, vm, &a[1], o)?; Ok(None) });
    on(vm, e, TM, &["get_size_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let s = with_map(e, vm, id, |m| m.size)?; put_ivec(e, vm, &a[1], s)?; Ok(None) });
    on(vm, e, TM, &["set_origin_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let o = ivec(e, vm, &a[1])?; with_map(e, vm, id, |m| m.origin = o)?; Ok(None) });
    on(vm, e, TM, &["set_size_Injected"], 1, false, |e, vm, a| { let id = me(e, a)?; let s = ivec(e, vm, &a[1])?; with_map(e, vm, id, |m| m.size = s)?; Ok(None) });
    on(vm, e, TM, &["ResizeBounds"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        with_map(e, vm, id, |m| {
            let cells: Vec<IVec3> = m.cells.keys().map(|k| IVec3::new(k.0, k.1, k.2)).collect();
            for p in cells {
                include(m, p);
            }
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["CompressBounds"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        with_map(e, vm, id, |m| {
            let (o, s) = used_bounds(m).unwrap_or((IVec3::ZERO, IVec3::ZERO));
            m.origin = o;
            m.size = s;
        })?;
        Ok(None)
    });
    for (name, frame) in [("get_localBounds_Injected", false), ("get_localFrameBounds_Injected", true)] {
        on(vm, e, TM, &[name], 1, false, move |e, vm, a| {
            let id = me(e, a)?;
            let l = layout(e, vm, id)?;
            let (o, s) = with_map(e, vm, id, |m| if frame { used_bounds(m).unwrap_or((IVec3::ZERO, IVec3::ZERO)) } else { (m.origin, m.size) })?;
            let (lo, hi) = (l.cell_to_local(o.as_vec3())?, l.cell_to_local((o + s).as_vec3())?);
            put_bounds(e, vm, &a[1], (lo + hi) * 0.5, hi - lo)?;
            Ok(None)
        });
    }

    // ---- Tiles ----
    on(vm, e, TM, &["GetTileAsset_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = cell(e, vm, id, p)?.and_then(|c| c.tile);
        tile_value(e, t).map(Some)
    });
    on(vm, e, TM, &["SetTileAsset_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        set_tile(e, vm, id, p, t)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetTileAssets"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let positions = vm.array_values(&a[1])?;
        let tiles = vm.array_values(&a[2])?;
        for (p, t) in positions.iter().zip(&tiles) {
            let p = ivec(e, vm, p)?;
            let t = e.world()?.try_id(t);
            set_tile(e, vm, id, p, t)?;
        }
        Ok(None)
    });
    // Blocks iterate x fastest, then y, then z.
    on(vm, e, TM, &["GetTileAssetsBlock_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
        let mut out = Vec::with_capacity((d.x * d.y * d.z) as usize);
        for z in 0..d.z {
            for y in 0..d.y {
                for x in 0..d.x {
                    let t = cell(e, vm, id, o + IVec3::new(x, y, z))?.and_then(|c| c.tile);
                    out.push(tile_value(e, t)?);
                }
            }
        }
        let ty = e.managed_type(vm, "UnityEngine.Tilemaps.TileBase")?;
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    on(vm, e, TM, &["INTERNAL_CALL_SetTileAssetsBlock_Injected", "SetTileAssetsBlock_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let (o, d) = (ivec(e, vm, &a[1])?, ivec(e, vm, &a[2])?.max(IVec3::ZERO));
        let tiles = vm.array_values(&a[3])?;
        let mut i = 0;
        for z in 0..d.z {
            for y in 0..d.y {
                for x in 0..d.x {
                    let t = tiles.get(i).and_then(|v| e.world().ok().and_then(|w| w.try_id(v)));
                    set_tile(e, vm, id, o + IVec3::new(x, y, z), t)?;
                    i += 1;
                }
            }
        }
        Ok(None)
    });
    on(vm, e, TM, &["BoxFillTileAsset_Injected"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        let (sx, sy, ex, ey) = (a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()?);
        for y in sy.min(ey)..=sy.max(ey) {
            for x in sx.min(ex)..=sx.max(ex) {
                set_tile(e, vm, id, IVec3::new(x, y, p.z), t)?;
            }
        }
        Ok(None)
    });
    // Replace the 4-connected region of the start cell's tile.
    on(vm, e, TM, &["FloodFillTileAsset_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let start = ivec(e, vm, &a[1])?;
        let t = e.world()?.try_id(&a[2]);
        let (target, origin, size) = with_map(e, vm, id, |m| (m.cells.get(&key(start)).and_then(|c| c.tile), m.origin, m.size))?;
        if target == t {
            return Ok(None);
        }
        // Empty regions are bounded by the tilemap bounds.
        let inside = |p: IVec3| p.cmpge(origin).all() && p.cmplt(origin + size).all();
        let mut stack = vec![start];
        let mut seen = std::collections::HashSet::new();
        while let Some(p) = stack.pop() {
            if !seen.insert(key(p)) || (target.is_none() && !inside(p)) {
                continue;
            }
            if cell(e, vm, id, p)?.and_then(|c| c.tile) != target {
                continue;
            }
            set_tile(e, vm, id, p, t)?;
            for d in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y] {
                stack.push(p + d);
            }
            if seen.len() > 1 << 20 {
                return Err(host("Tilemap.FloodFill region exceeds 1048576 cells"));
            }
        }
        Ok(None)
    });
    on(vm, e, TM, &["SwapTileAsset"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let (from, to) = { let w = e.world()?; (w.try_id(&a[1]), w.try_id(&a[2])) };
        let hits: Vec<IVec3> = with_map(e, vm, id, |m| m.cells.iter().filter(|(_, c)| c.tile == from).map(|(k, _)| IVec3::new(k.0, k.1, k.2)).collect())?;
        for p in hits {
            set_tile(e, vm, id, p, to)?;
        }
        Ok(None)
    });
    on(vm, e, TM, &["ContainsTileAsset"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let t = e.world()?.try_id(&a[1]);
        Ok(boolean(t.is_some() && with_map(e, vm, id, |m| m.cells.values().any(|c| c.tile == t))?))
    });
    on(vm, e, TM, &["ClearAllTiles"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        with_map(e, vm, id, |m| {
            m.cells.clear();
            m.origin = IVec3::ZERO;
            m.size = IVec3::ZERO;
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["GetUsedTilesCount"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let n = with_map(e, vm, id, |m| m.cells.values().filter_map(|c| c.tile).collect::<std::collections::BTreeSet<_>>().len())?;
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, TM, &["Internal_GetUsedTilesNonAlloc"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let mut used: Vec<i32> = Vec::new();
        with_map(e, vm, id, |m| for c in m.cells.values() {
            if let Some(t) = c.tile && !used.contains(&t) {
                used.push(t);
            }
        })?;
        let array = a[1].as_object()?;
        let cap = vm.array_values(&a[1])?.len();
        let n = used.len().min(cap);
        for (index, t) in used.into_iter().take(n).enumerate() {
            let v = tile_value(e, Some(t))?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
        }
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, TM, &["RefreshTile_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        refresh(e, vm, id, p)?;
        Ok(None)
    });
    on(vm, e, TM, &["RefreshAllTiles"], 0, false, |e, vm, a| {
        let id = me(e, a)?;
        let cells: Vec<(IVec3, i32)> = with_map(e, vm, id, |m| m.cells.iter().filter_map(|(k, c)| c.tile.map(|t| (IVec3::new(k.0, k.1, k.2), t))).collect())?;
        for (p, t) in cells {
            tile_refresh(e, vm, id, t, p)?;
        }
        Ok(None)
    });

    // ---- Per-cell data ----
    on(vm, e, TM, &["GetSprite_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let s = cell(e, vm, id, p)?.and_then(|c| c.sprite);
        tile_value(e, s).map(Some)
    });
    on(vm, e, TM, &["GetObjectToInstantiate_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let o = cell(e, vm, id, p)?.and_then(|c| c.object);
        tile_value(e, o).map(Some)
    });
    // Tile objects are not instantiated (see the module notes).
    on(vm, e, TM, &["GetInstantiatedObject_Injected"], 1, false, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, TM, &["GetColor_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let c = cell(e, vm, id, p)?.map_or([0.0; 4], |c| c.color);
        e.layouts.put_color(vm, &a[2], c)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetColor_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let c = e.layouts.color(vm, &a[2])?;
        with_map(e, vm, id, |m| if let Some(cell) = m.cells.get_mut(&key(p)) && cell.flags & LOCK_COLOR == 0 {
            cell.color = c;
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["GetTransformMatrix_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let m = cell(e, vm, id, p)?.map_or(Mat4::IDENTITY, |c| c.matrix);
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    on(vm, e, TM, &["SetTransformMatrix_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let mat = e.layouts.mat4(vm, &a[2])?;
        with_map(e, vm, id, |m| if let Some(cell) = m.cells.get_mut(&key(p)) && cell.flags & LOCK_TRANSFORM == 0 {
            cell.matrix = mat;
        })?;
        Ok(None)
    });
    on(vm, e, TM, &["GetTileFlags_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        Ok(Some(Value::I32(cell(e, vm, id, p)?.map_or(0, |c| c.flags))))
    });
    for (name, op) in [("SetTileFlags_Injected", 0), ("AddTileFlags_Injected", 1), ("RemoveTileFlags_Injected", 2)] {
        on(vm, e, TM, &[name], 2, false, move |e, vm, a| {
            let id = me(e, a)?;
            let p = ivec(e, vm, &a[1])?;
            let f = a[2].as_i32()?;
            with_map(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) {
                c.flags = match op { 0 => f, 1 => c.flags | f, _ => c.flags & !f };
            })?;
            Ok(None)
        });
    }
    on(vm, e, TM, &["GetColliderType_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        Ok(Some(Value::I32(cell(e, vm, id, p)?.map_or(0, |c| c.collider))))
    });
    on(vm, e, TM, &["SetColliderType_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let p = ivec(e, vm, &a[1])?;
        let t = a[2].as_i32()?;
        with_map(e, vm, id, |m| if let Some(c) = m.cells.get_mut(&key(p)) { c.collider = t })?;
        Ok(None)
    });

    // ---- TilemapRenderer: settings only; tilemaps are not drawn ----
    props::table(vm, e, TR, &[
        ("chunkCullingBounds", "m_ChunkCullingBounds", P::Vec3([0.0; 3])),
        ("detectChunkCullingBounds", "m_DetectChunkCullingBounds", P::Int(0)),
        ("maskInteraction", "m_MaskInteraction", P::Int(0)),
        ("maxChunkCount", "m_MaxChunkCount", P::Int(16)),
        ("maxFrameAge", "m_MaxFrameAge", P::Int(16)),
        ("mode", "m_Mode", P::Int(0)),
        ("sortOrder", "m_SortOrder", P::Int(0)),
    ]);
    on(vm, e, TR, &["get_chunkSize_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let c = props::get_floats(e, id, "m_ChunkSize", &[32.0, 32.0, 32.0])?;
        put_ivec(e, vm, &a[1], IVec3::new(c[0] as i32, c[1] as i32, c[2] as i32))?;
        Ok(None)
    });
    on(vm, e, TR, &["set_chunkSize_Injected"], 1, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = ivec(e, vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_ChunkSize", managed::Value::Floats(vec![v.x as f32, v.y as f32, v.z as f32])))?;
        Ok(None)
    });
    on(vm, e, TR, &["OnSpriteAtlasRegistered"], 1, false, |e, _, _| {
        e.warn("TilemapRenderer: tilemaps are not drawn");
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swizzles_invert() {
        let v = Vec3::new(1.0, 2.0, 3.0);
        for s in 0..6 {
            assert_eq!(inverse_swizzle(s, swizzle(s, v)), v);
        }
        assert_eq!(swizzle(1, v), Vec3::new(1.0, 3.0, 2.0));
    }

    #[test]
    fn rectangle_cells_round_trip() {
        let l = Layout { size: Vec3::new(2.0, 1.0, 0.0), gap: Vec3::new(0.5, 0.0, 0.0), layout: 0, swizzle: 1 };
        let local = l.cell_to_local(Vec3::new(3.0, -2.0, 0.0)).unwrap();
        assert_eq!(local, Vec3::new(7.5, 0.0, -2.0));
        assert_eq!(l.local_to_cell(local + Vec3::new(0.1, 0.0, 0.1)).unwrap().floor(), Vec3::new(3.0, -2.0, 0.0));
        assert!(Layout { layout: 1, ..l }.cell_to_local(Vec3::ZERO).is_err());
    }

    #[test]
    fn bounds_grow_to_include_cells() {
        let mut m = Map { cells: BTreeMap::new(), origin: IVec3::ZERO, size: IVec3::ZERO };
        include(&mut m, IVec3::new(2, 3, 0));
        include(&mut m, IVec3::new(-1, 5, 0));
        assert_eq!((m.origin, m.size), (IVec3::new(-1, 3, 0), IVec3::new(4, 3, 1)));
    }
}
