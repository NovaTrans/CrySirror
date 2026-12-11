// SPDX-License-Identifier: MPL-2.0
//! Runtime NavMesh construction (`NavMeshBuilder`): input triangles are
//! voxelized into a span heightfield as Recast does (walkable by slope,
//! merged within the climb height), spans without agent clearance and
//! low-hanging obstacles are filtered, walkable cells are connected within
//! the climb height and eroded by the agent radius, then merged into
//! rectangular polygons with portals between neighbors. Edges therefore
//! follow the voxel grid; Unity's contour simplification and polygon
//! triangulation are not reproduced.
use super::{Polygon, Surface};
use glam::Vec3;
use std::collections::HashMap;

/// Agent and voxel settings (`NavMeshBuildSettings`).
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub radius: f32,
    pub height: f32,
    pub slope_degrees: f32,
    pub climb: f32,
    /// Horizontal voxel size.
    pub cell: f32,
    /// Connected walkable regions smaller than this (m²) are dropped.
    pub min_region_area: f32,
}

/// Unwalkable span or cell area.
pub const NULL_AREA: u8 = u8::MAX;
/// Bounds on the voxel grid; a larger build uses proportionally larger voxels.
const MAX_CELLS: usize = 4 << 20;
/// Cells along a merged polygon side at most.
const MAX_RECT: usize = 64;

#[derive(Clone, Copy, Debug)]
struct Span {
    min: u16,
    max: u16,
    area: u8,
}

/// A box that marks the walkable cells inside it with an area.
#[derive(Clone, Copy, Debug)]
pub struct Modifier {
    /// Local-to-box transform and half extents in box space.
    pub to_box: glam::Mat4,
    pub half: Vec3,
    pub area: u8,
}

struct Grid {
    min: Vec3,
    cell: f32,
    ch: f32,
    width: usize,
    depth: usize,
    columns: Vec<Vec<Span>>,
}

impl Grid {
    fn add(&mut self, x: usize, z: usize, s: Span, merge: u16) {
        let column = &mut self.columns[z * self.width + x];
        let mut s = s;
        let mut i = 0;
        while i < column.len() {
            let c = column[i];
            if c.min > s.max {
                break;
            }
            if c.max < s.min {
                i += 1;
                continue;
            }
            // Overlap: merge, keeping the walkable area of a near-equal top.
            if c.min < s.min {
                s.min = c.min;
            }
            if c.max.abs_diff(s.max) <= merge {
                s.area = if s.area == NULL_AREA { c.area } else if c.area == NULL_AREA { s.area } else { s.area.max(c.area) };
            } else if c.max > s.max {
                s.area = c.area;
            }
            s.max = s.max.max(c.max);
            column.remove(i);
        }
        column.insert(i, s);
    }
}

/// Clip `poly` (x, y, z) to `axis` ∈ [lo, hi].
fn clip(poly: &[Vec3], axis: usize, lo: f32, hi: f32) -> Vec<Vec3> {
    let mut out = poly.to_vec();
    for (bound, keep_above) in [(lo, true), (hi, false)] {
        let input = std::mem::take(&mut out);
        if input.is_empty() {
            break;
        }
        let inside = |p: &Vec3| if keep_above { p[axis] >= bound } else { p[axis] <= bound };
        for (i, a) in input.iter().enumerate() {
            let b = input[(i + 1) % input.len()];
            let (ia, ib) = (inside(a), inside(&b));
            if ia {
                out.push(*a);
            }
            if ia != ib {
                let t = (bound - a[axis]) / (b[axis] - a[axis]);
                out.push(*a + (b - *a) * t);
            }
        }
    }
    out
}

fn rasterize(grid: &mut Grid, tri: [Vec3; 3], area: u8, merge: u16, top: f32) {
    let lo = tri[0].min(tri[1]).min(tri[2]);
    let hi = tri[0].max(tri[1]).max(tri[2]);
    let (gmin, cell) = (grid.min, grid.cell);
    let gmax_x = gmin.x + grid.width as f32 * cell;
    let gmax_z = gmin.z + grid.depth as f32 * cell;
    if hi.x < gmin.x || hi.z < gmin.z || lo.x > gmax_x || lo.z > gmax_z || hi.y < gmin.y || lo.y > top {
        return;
    }
    let z0 = (((lo.z - gmin.z) / cell).floor().max(0.) as usize).min(grid.depth - 1);
    let z1 = (((hi.z - gmin.z) / cell).floor().max(0.) as usize).min(grid.depth - 1);
    for z in z0..=z1 {
        let cz = gmin.z + z as f32 * cell;
        let row = clip(&tri, 2, cz, cz + cell);
        if row.len() < 3 {
            continue;
        }
        let (rx0, rx1) = row.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)));
        let x0 = (((rx0 - gmin.x) / cell).floor().max(0.) as usize).min(grid.width - 1);
        let x1 = (((rx1 - gmin.x) / cell).floor().max(0.) as usize).min(grid.width - 1);
        for x in x0..=x1 {
            let cx = gmin.x + x as f32 * cell;
            let piece = clip(&row, 0, cx, cx + cell);
            if piece.len() < 3 {
                continue;
            }
            let (ymin, ymax) = piece.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p.y), b.max(p.y)));
            if ymax < gmin.y || ymin > top {
                continue;
            }
            let smin = ((ymin - gmin.y).max(0.) / grid.ch).floor() as u32;
            let smax = (((ymax - gmin.y).max(0.) / grid.ch).ceil() as u32).max(smin + 1);
            grid.add(x, z, Span { min: smin.min(u16::MAX as u32 - 1) as u16, max: smax.min(u16::MAX as u32) as u16, area }, merge);
        }
    }
}

struct Cell {
    x: usize,
    z: usize,
    /// Floor height in voxels.
    y: u16,
    area: u8,
    /// Neighbor cell in -x, +z, +x, -z order.
    links: [u32; 4],
}

const NONE: u32 = u32::MAX;
const DIRS: [(isize, isize); 4] = [(-1, 0), (0, 1), (1, 0), (0, -1)];

/// Build a surface from triangles with walkable area indices (or
/// `NULL_AREA`) in the data's local space, within `bounds`.
pub fn build(triangles: &[([Vec3; 3], u8)], modifiers: &[Modifier], bounds: (Vec3, Vec3), s: &Settings) -> Surface {
    let (bmin, bmax) = bounds;
    let extent = (bmax - bmin).max(Vec3::splat(1e-3));
    let mut cell = s.cell.max(0.01);
    let cells = |c: f32| ((extent.x / c).ceil() as usize).max(1) * ((extent.z / c).ceil() as usize).max(1);
    while cells(cell) > MAX_CELLS {
        cell *= 1.25;
    }
    let ch = cell * 0.5;
    let mut grid = Grid {
        min: bmin,
        cell,
        ch,
        width: ((extent.x / cell).ceil() as usize).max(1),
        depth: ((extent.z / cell).ceil() as usize).max(1),
        columns: Vec::new(),
    };
    grid.columns.resize_with(grid.width * grid.depth, Vec::new);
    let climb = (s.climb / ch).floor().max(0.) as u16;
    let height = (s.height / ch).ceil().max(1.) as u16;
    let walkable = s.slope_degrees.clamp(0., 90.).to_radians().cos();
    for (tri, area) in triangles {
        let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize_or_zero();
        let area = if *area != NULL_AREA && n.y.abs() >= walkable && n.y > 0. { *area } else { NULL_AREA };
        rasterize(&mut grid, *tri, area, climb, bmax.y);
    }
    // Filters: obstacles low enough to step on become walkable; spans
    // without the agent's clearance above do not.
    for column in &mut grid.columns {
        let mut previous: Option<Span> = None;
        for span in column.iter_mut() {
            let walkable_before = previous.is_some_and(|p| p.area != NULL_AREA);
            if let Some(p) = previous
                && span.area == NULL_AREA
                && walkable_before
                && span.max.saturating_sub(p.max) <= climb
            {
                span.area = p.area;
            }
            previous = Some(*span);
        }
        for i in 0..column.len() {
            let ceiling = column.get(i + 1).map_or(u16::MAX, |n| n.min);
            if ceiling.saturating_sub(column[i].max) < height {
                column[i].area = NULL_AREA;
            }
        }
    }
    // Walkable cells and their links.
    let mut cells: Vec<Cell> = Vec::new();
    let mut index: Vec<(u32, u32)> = vec![(0, 0); grid.columns.len()];
    for z in 0..grid.depth {
        for x in 0..grid.width {
            let column = &grid.columns[z * grid.width + x];
            let first = cells.len() as u32;
            for (i, sp) in column.iter().enumerate() {
                if sp.area == NULL_AREA {
                    continue;
                }
                let ceiling = column.get(i + 1).map_or(u16::MAX, |n| n.min);
                let _ = ceiling;
                cells.push(Cell { x, z, y: sp.max, area: sp.area, links: [NONE; 4] });
            }
            index[z * grid.width + x] = (first, cells.len() as u32 - first);
        }
    }
    let ceiling_of = |grid: &Grid, x: usize, z: usize, y: u16| -> u16 {
        grid.columns[z * grid.width + x].iter().find(|sp| sp.min > y).map_or(u16::MAX, |sp| sp.min)
    };
    for c in 0..cells.len() {
        let (x, z, y) = (cells[c].x, cells[c].z, cells[c].y);
        let top = ceiling_of(&grid, x, z, y);
        for (d, (dx, dz)) in DIRS.iter().enumerate() {
            let (nx, nz) = (x as isize + dx, z as isize + dz);
            if nx < 0 || nz < 0 || nx as usize >= grid.width || nz as usize >= grid.depth {
                continue;
            }
            let (first, count) = index[nz as usize * grid.width + nx as usize];
            for n in first..first + count {
                let ny = cells[n as usize].y;
                let ntop = ceiling_of(&grid, nx as usize, nz as usize, ny);
                if ny.abs_diff(y) <= climb && top.min(ntop).saturating_sub(y.max(ny)) >= height {
                    cells[c].links[d] = n;
                    break;
                }
            }
        }
    }
    // Erode by the agent radius: distance in cells from the walkable border.
    let radius = (s.radius / cell).ceil() as u32;
    if radius > 0 {
        let mut dist = vec![u32::MAX; cells.len()];
        let mut queue = std::collections::VecDeque::new();
        for (i, c) in cells.iter().enumerate() {
            if c.links.contains(&NONE) {
                dist[i] = 0;
                queue.push_back(i);
            }
        }
        while let Some(i) = queue.pop_front() {
            for &n in &cells[i].links {
                if n != NONE && dist[n as usize] > dist[i] + 1 {
                    dist[n as usize] = dist[i] + 1;
                    queue.push_back(n as usize);
                }
            }
        }
        let removed: Vec<bool> = dist.iter().map(|&d| d < radius).collect();
        for c in cells.iter_mut() {
            for l in c.links.iter_mut() {
                if *l != NONE && removed[*l as usize] {
                    *l = NONE;
                }
            }
        }
        for (c, gone) in cells.iter_mut().zip(&removed) {
            if *gone {
                c.area = NULL_AREA;
                c.links = [NONE; 4];
            }
        }
    }
    // Drop small connected regions.
    let mut region = vec![u32::MAX; cells.len()];
    let mut next_region = 0u32;
    for start in 0..cells.len() {
        if region[start] != u32::MAX || cells[start].area == NULL_AREA {
            continue;
        }
        let mut members = vec![start];
        region[start] = next_region;
        let mut i = 0;
        while i < members.len() {
            for &n in &cells[members[i]].links {
                if n != NONE && region[n as usize] == u32::MAX && cells[n as usize].area != NULL_AREA {
                    region[n as usize] = next_region;
                    members.push(n as usize);
                }
            }
            i += 1;
        }
        if (members.len() as f32) * cell * cell < s.min_region_area {
            for &m in &members {
                cells[m].area = NULL_AREA;
                cells[m].links = [NONE; 4];
            }
        }
        next_region += 1;
    }
    for c in 0..cells.len() {
        for d in 0..4 {
            let n = cells[c].links[d];
            if n != NONE && cells[n as usize].area == NULL_AREA {
                cells[c].links[d] = NONE;
            }
        }
    }
    let world = |c: &Cell| Vec3::new(bmin.x + (c.x as f32 + 0.5) * cell, bmin.y + f32::from(c.y) * ch, bmin.z + (c.z as f32 + 0.5) * cell);
    for m in modifiers {
        for c in cells.iter_mut().filter(|c| c.area != NULL_AREA) {
            let p = m.to_box.transform_point3(Vec3::new(bmin.x + (c.x as f32 + 0.5) * cell, bmin.y + f32::from(c.y) * ch, bmin.z + (c.z as f32 + 0.5) * cell));
            if p.abs().cmple(m.half).all() {
                c.area = m.area;
            }
        }
    }
    // Rectangles of linked cells of one area within two voxels of height.
    let tolerance = 2u16;
    let mut owner = vec![u32::MAX; cells.len()];
    let mut rects: Vec<(Vec<u32>, usize, usize)> = Vec::new();
    for start in 0..cells.len() {
        if owner[start] != u32::MAX || cells[start].area == NULL_AREA {
            continue;
        }
        let (area, y0) = (cells[start].area, cells[start].y);
        let fits = |n: u32, owner: &[u32]| n != NONE && owner[n as usize] == u32::MAX && cells[n as usize].area == area && cells[n as usize].y.abs_diff(y0) <= tolerance;
        let mut row = vec![start as u32];
        while row.len() < MAX_RECT {
            let next = cells[*row.last().unwrap() as usize].links[2];
            if !fits(next, &owner) || row.contains(&next) {
                break;
            }
            row.push(next);
        }
        let mut rows = vec![row];
        while rows.len() < MAX_RECT {
            let last = rows.last().unwrap();
            let next: Vec<u32> = last.iter().map(|&c| cells[c as usize].links[1]).collect();
            // The next row must be complete, unclaimed and itself linked along +x.
            if next.iter().any(|&n| !fits(n, &owner)) || next.windows(2).any(|w| cells[w[0] as usize].links[2] != w[1]) {
                break;
            }
            rows.push(next);
        }
        let (w, d) = (rows[0].len(), rows.len());
        let id = rects.len() as u32;
        let flat: Vec<u32> = rows.into_iter().flatten().collect();
        for &c in &flat {
            owner[c as usize] = id;
        }
        rects.push((flat, w, d));
    }
    // Polygons with corner heights from their corner cells, then portals.
    let mut surface = Surface::default();
    for (flat, w, d) in &rects {
        let c = |i: usize, j: usize| &cells[flat[j * w + i] as usize];
        let corner = |cx: &Cell, ox: f32, oz: f32| {
            let p = world(cx);
            Vec3::new(p.x + ox * cell * 0.5, p.y, p.z + oz * cell * 0.5)
        };
        let outline = vec![
            corner(c(0, 0), -1., -1.),
            corner(c(w - 1, 0), 1., -1.),
            corner(c(w - 1, d - 1), 1., 1.),
            corner(c(0, d - 1), -1., 1.),
        ];
        let detail = vec![[outline[0], outline[1], outline[2]], [outline[0], outline[2], outline[3]]];
        let bounds = outline.iter().fold((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(a, b), &v| (a.min(v), b.max(v)));
        surface.polygons.push(Polygon { area_mask: 1u32 << u32::from(c(0, 0).area.min(31)), bounds, outline, detail, exits: Vec::new() });
    }
    // For each polygon side, contiguous runs of border cells linked to the
    // same neighbor polygon form one portal.
    for (p, (flat, w, d)) in rects.iter().enumerate() {
        let sides: [(usize, Vec<u32>); 4] = [
            (0, (0..*d).map(|j| flat[j * w]).collect()),
            (1, (0..*w).map(|i| flat[(d - 1) * w + i]).collect()),
            (2, (0..*d).map(|j| flat[j * w + w - 1]).collect()),
            (3, (0..*w).map(|i| flat[i]).collect()),
        ];
        let mut exits: HashMap<u32, Vec<(Vec3, Vec3)>> = HashMap::new();
        for (dir, border) in sides {
            let mut run: Option<(u32, Vec3, Vec3)> = None;
            let edge = |c: &Cell| {
                let p = world(c);
                let h = cell * 0.5;
                match dir {
                    0 => (Vec3::new(p.x - h, p.y, p.z - h), Vec3::new(p.x - h, p.y, p.z + h)),
                    1 => (Vec3::new(p.x - h, p.y, p.z + h), Vec3::new(p.x + h, p.y, p.z + h)),
                    2 => (Vec3::new(p.x + h, p.y, p.z - h), Vec3::new(p.x + h, p.y, p.z + h)),
                    _ => (Vec3::new(p.x - h, p.y, p.z - h), Vec3::new(p.x + h, p.y, p.z - h)),
                }
            };
            for &ci in &border {
                let link = cells[ci as usize].links[dir];
                let other = if link == NONE { u32::MAX } else { owner[link as usize] };
                let (a, b) = edge(&cells[ci as usize]);
                match &mut run {
                    Some((q, _, end)) if *q == other => *end = b,
                    _ => {
                        if let Some((q, s0, s1)) = run.take()
                            && q != u32::MAX
                            && q != p as u32
                        {
                            exits.entry(q).or_default().push((s0, s1));
                        }
                        run = Some((other, a, b));
                    }
                }
            }
            if let Some((q, s0, s1)) = run
                && q != u32::MAX
                && q != p as u32
            {
                exits.entry(q).or_default().push((s0, s1));
            }
        }
        for (q, segments) in exits {
            for (a, b) in segments {
                surface.polygons[p].exits.push((q as usize, a, b));
            }
        }
    }
    surface
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(min: Vec3, max: Vec3, y: f32) -> [([Vec3; 3], u8); 2] {
        let (a, b, c, d) = (Vec3::new(min.x, y, min.z), Vec3::new(max.x, y, min.z), Vec3::new(max.x, y, max.z), Vec3::new(min.x, y, max.z));
        // Counter-clockwise seen from above: normals point up.
        [([a, d, c], 0), ([a, c, b], 0)]
    }

    #[test]
    fn floor_with_a_wall_builds_a_connected_walkable_surface_around_it() {
        let settings = Settings { radius: 0.5, height: 2.0, slope_degrees: 45.0, climb: 0.4, cell: 0.25, min_region_area: 2.0 };
        let mut tris: Vec<([Vec3; 3], u8)> = quad(Vec3::new(0., 0., 0.), Vec3::new(10., 0., 10.), 0.).to_vec();
        // A 4 m tall wall across x = 5 for z in [0, 7]: two vertical faces.
        let (w0, w1) = (Vec3::new(4.9, 0., 0.), Vec3::new(5.1, 4., 7.));
        for x in [w0.x, w1.x] {
            tris.push(([Vec3::new(x, 0., 0.), Vec3::new(x, 4., 0.), Vec3::new(x, 4., 7.)], 0));
            tris.push(([Vec3::new(x, 0., 0.), Vec3::new(x, 4., 7.), Vec3::new(x, 0., 7.)], 0));
        }
        tris.extend(quad(Vec3::new(w0.x, 0., w0.z), Vec3::new(w1.x, 0., w1.z), 4.));
        let surface = build(&tris, &[], (Vec3::new(0., -1., 0.), Vec3::new(10., 5., 10.)), &settings);
        assert!(surface.polygon_count() > 0);
        // Points next to the wall top are not walkable; the floor is, and the
        // two sides connect around the wall's open end (z > 7).
        let left = surface.sample(Vec3::new(2., 0.1, 2.), 0.3, u32::MAX).expect("floor");
        assert!(left.point.y.abs() < 0.2);
        let path = surface.path(Vec3::new(2., 0., 2.), Vec3::new(8., 0., 2.), 0.5).expect("path around the wall");
        assert!(path.iter().any(|p| p.z > 7.), "{path:?}");
        let (corners, complete) = surface.corners(Vec3::new(2., 0., 2.), Vec3::new(8., 0., 2.), 0.5, u32::MAX).expect("corners");
        // The shortest path hugs the wall's end (z = 7 plus the radius).
        assert!(corners.iter().all(|c| c.z < 8.5), "{corners:?}");
        assert!(complete);
        // The agent radius keeps the surface 0.5 m from the outer border.
        assert!(surface.sample(Vec3::new(0.1, 0., 5.), 0.05, u32::MAX).is_none());
    }

    /// NavMeshQuery primitives on the walled floor: locating, polygon
    /// corridors, walking into the wall and across open floor.
    #[test]
    fn polygon_queries_find_corridors_and_walls() {
        let settings = Settings { radius: 0.5, height: 2.0, slope_degrees: 45.0, climb: 0.4, cell: 0.25, min_region_area: 2.0 };
        let mut tris: Vec<([Vec3; 3], u8)> = quad(Vec3::new(0., 0., 0.), Vec3::new(10., 0., 10.), 0.).to_vec();
        let (w0, w1) = (Vec3::new(4.9, 0., 0.), Vec3::new(5.1, 4., 7.));
        for x in [w0.x, w1.x] {
            tris.push(([Vec3::new(x, 0., 0.), Vec3::new(x, 4., 0.), Vec3::new(x, 4., 7.)], 0));
            tris.push(([Vec3::new(x, 0., 0.), Vec3::new(x, 4., 7.), Vec3::new(x, 0., 7.)], 0));
        }
        tris.extend(quad(Vec3::new(w0.x, 0., w0.z), Vec3::new(w1.x, 0., w1.z), 4.));
        let surface = build(&tris, &[], (Vec3::new(0., -1., 0.), Vec3::new(10., 5., 10.)), &settings);
        let (a, pa) = surface.locate(Vec3::new(2., 0.5, 2.), Vec3::splat(1.0), u32::MAX).expect("start polygon");
        let (b, _) = surface.locate(Vec3::new(8., 0.5, 2.), Vec3::splat(1.0), u32::MAX).expect("goal polygon");
        assert!(surface.inside_poly(a, pa));
        assert!(surface.locate(Vec3::new(5., 0.5, 2.), Vec3::splat(0.2), u32::MAX).is_none(), "inside the wall");
        let (corridor, complete) = surface.corridor(a, pa, b, Vec3::new(8., 0., 2.), u32::MAX, &[1.; 32]);
        assert!(complete && corridor.first() == Some(&a) && corridor.last() == Some(&b));
        // Consecutive corridor polygons share a portal.
        for w in corridor.windows(2) {
            assert!(surface.poly_exits(w[0]).unwrap().iter().any(|(n, _, _)| *n == w[1]));
        }
        // Straight into the wall stops at it with a wall normal facing back.
        let (_, end, wall) = surface.walk(a, pa, Vec3::new(8., 0., 2.), u32::MAX, 256);
        let normal = wall.expect("wall hit");
        assert!(end.x < 4.9 && normal.x < -0.9, "{end} {normal}");
        // Across the open part of the floor reaches the target.
        let (_, end, wall) = surface.walk(a, pa, Vec3::new(2., 0., 8.5), u32::MAX, 256);
        assert!(wall.is_none() && end.with_y(0.).distance(Vec3::new(2., 0., 8.5)) < 0.05, "{end}");
    }

    #[test]
    fn steep_slopes_and_low_ceilings_are_not_walkable() {
        let settings = Settings { radius: 0.0, height: 2.0, slope_degrees: 30.0, climb: 0.2, cell: 0.25, min_region_area: 0.0 };
        // A 60° ramp and a floor under a 1 m ceiling.
        let ramp = [([Vec3::new(0., 0., 0.), Vec3::new(0., 3.46, 2.), Vec3::new(2., 3.46, 2.)], 0u8), ([Vec3::new(0., 0., 0.), Vec3::new(2., 3.46, 2.), Vec3::new(2., 0., 0.)], 0)];
        let mut tris = ramp.to_vec();
        tris.extend(quad(Vec3::new(4., 0., 0.), Vec3::new(6., 0., 2.), 0.));
        // Ceiling faces down.
        tris.push(([Vec3::new(4., 1., 0.), Vec3::new(6., 1., 2.), Vec3::new(4., 1., 2.)], 0));
        tris.push(([Vec3::new(4., 1., 0.), Vec3::new(6., 1., 0.), Vec3::new(6., 1., 2.)], 0));
        let surface = build(&tris, &[], (Vec3::new(0., -1., 0.), Vec3::new(6., 5., 2.)), &settings);
        assert!(surface.sample(Vec3::new(1., 1.7, 1.), 0.3, u32::MAX).is_none());
        assert!(surface.sample(Vec3::new(5., 0., 1.), 0.3, u32::MAX).is_none());
    }
}
