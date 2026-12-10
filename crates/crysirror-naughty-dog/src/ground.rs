// SPDX-License-Identifier: MPL-2.0
//! Walkable surfaces and solids for the player and camera, and the climb
//! edges: upward-facing triangles bucketed in a horizontal grid, every
//! triangle in a ray hierarchy. Native collision ([`crate::collision`]) is
//! used where a package has it (its PAT flags decide what stands and
//! blocks); packages without it fall back to their render triangles. The
//! queries are the viewer's, not Havok's (SATD-nd-retail-runtime). Spawned
//! art groups are movable bodies tested at their current transform; their
//! edges move with them.
use crate::collision::{self, Edge, Triangle};
use crate::{mesh::Mesh, scene};
use glam::{Mat4, Vec3};
use std::collections::HashMap;

const CELL: f32 = 4.;
/// Triangles steeper than this (normal y below) are not walkable.
const MIN_UP: f32 = 0.5;
const MAX_TRIANGLES: usize = 6 << 20;

#[derive(Default)]
pub struct Ground {
    tris: Vec<[[f32; 3]; 3]>,
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// Every placed triangle, for camera rays, and its bounding-volume
    /// hierarchy (built by [`Ground::prepare`]).
    solid: Vec<[[f32; 3]; 3]>,
    /// The PAT word of each solid triangle (0, `void`, for render
    /// triangles).
    solid_pat: Vec<u32>,
    pub(crate) has_snow_receiver: bool,
    nodes: Vec<Node>,
    /// Level climb edges (world space).
    edges: Vec<Edge>,
    /// Spawned art groups, which scripts can move (`animate` root motion):
    /// tested at their current transform.
    bodies: HashMap<u32, Body>,
    prop_solver:Option<crate::prop_motion::Sim>,
    solver_level_triangles:std::collections::HashSet<[[u32;3];3]>,
    active_props:std::collections::BTreeSet<(u32,usize)>,
}

/// The collision group under the player's feet. Separate rigid bodies on
/// the same animated entity can move independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Support {
    pub entity: u32,
    group: usize,
}

/// A ray hit: fraction along the ray, PAT word and normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub t: f32,
    pub pat: u32,
    pub normal: [f32; 3],
}

/// A movable set of triangles (an entity's meshes).
struct Body {
    freeze_nonphysical: bool,
    local: Vec<[[f32; 3]; 3]>,
    world: Vec<[[f32; 3]; 3]>,
    /// Per triangle: whether it can be stood on (not `NoStand`), and its
    /// PAT word.
    stand: Vec<bool>,
    pat: Vec<u32>,
    groups: Vec<CollisionGroup>,
    edges_local: Vec<Edge>,
    edges: Vec<Edge>,
    lo: [f32; 3],
    hi: [f32; 3],
    enabled: bool,
    /// Its edges can be grabbed (`disable-object-features` clears it).
    features: bool,
    character_collision: bool,
    /// Column-major world transform.
    transform: [f32; 16],
}

/// Ranges from a single native hkpRigidBody and its own feature database.
struct CollisionGroup {
    attachments:Vec<crate::prop_motion::Attachment>,
    driven:Option<crate::prop_motion::DrivenJoint>,
    mass:Option<crate::prop_motion::MassFrame>, motion:crate::prop_motion::Motion,
    motion_type: Option<u8>,
    bound_world: Mat4,
    // Handle and inverse original center offset; render and collision consume the same solved frame.
    solved: Option<(crysirror_physics::BodyHandle, Mat4)>,
    joint: Option<usize>,
    triangles: std::ops::Range<usize>,
    edges: std::ops::Range<usize>,
    skin: Mat4,
}

impl Body {
    fn place(&mut self, m: [f32; 16]) {
        self.transform = m;
        self.world.resize(self.local.len(), [[0.; 3]; 3]);
        self.edges.clone_from(&self.edges_local);
        let entity = Mat4::from_cols_array(&m);
        for g in &mut self.groups {
            // In 0x3e6928 an unregistered Havok body, or motion type zero,
            // may leave the previous binding in place. With a live type-6
            // body the ordinary bind still runs regardless of the flag.
            if g.solved.is_none() && !(self.freeze_nonphysical && g.motion_type.is_some() && (!self.enabled || g.motion_type==Some(0))) {
                g.bound_world=entity*g.skin;
            }
            let matrix=g.bound_world;
            for i in g.triangles.clone() {
                self.world[i] = self.local[i].map(|v| matrix.transform_point3(Vec3::from_array(v)).to_array());
            }
            for i in g.edges.clone() {
                self.edges[i] = self.edges_local[i].transformed(matrix);
            }
        }
        self.lo = [f32::MAX; 3];
        self.hi = [f32::MIN; 3];
        for v in self.world.iter().flatten() {
            for k in 0..3 {
                self.lo[k] = self.lo[k].min(v[k]);
                self.hi[k] = self.hi[k].max(v[k]);
            }
        }
    }
}

const MAX_BODY_TRIANGLES: usize = 1 << 18;

const MAX_SOLID: usize = 8 << 20;
const LEAF: usize = 8;

/// A BVH node: bounds and either children (`count == 0`, left child at
/// `start`, right at `start + 1`) or `count` triangles from `start`.
struct Node {
    lo: [f32; 3],
    hi: [f32; 3],
    start: u32,
    count: u32,
}

fn cell(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl Ground {
    pub fn len(&self) -> usize {
        self.tris.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// Add the walkable triangles of placed meshes (metres).
    pub fn add(&mut self, meshes: &[Mesh]) {
        self.add_placed(meshes, None);
    }

    /// Add placed meshes moved by a column-major world matrix (an actor's
    /// spawner transform).
    pub fn add_placed(&mut self, meshes: &[Mesh], world: Option<[f32; 16]>) {
        for m in meshes {
            for i in 0..m.instances.len() {
                let local = scene::placement(m, i);
                let t = match world {
                    None => local,
                    Some(w) => std::array::from_fn(|k| {
                        let (c, r) = (k / 4, k % 4);
                        (0..4).map(|j| w[j * 4 + r] * local[c * 4 + j]).sum()
                    }),
                };
                for f in &m.fragments {
                    for tri in &f.triangles {
                        if self.tris.len() >= MAX_TRIANGLES {
                            return;
                        }
                        let p = tri.map(|v| {
                            let p = f.positions[v as usize];
                            std::array::from_fn(|c| p[0] * t[c] + p[1] * t[4 + c] + p[2] * t[8 + c] + t[12 + c])
                        });
                        self.add_triangle(p, true, 0);
                    }
                }
            }
        }
    }

    /// Add native collision triangles (level space). `PassThru` and water
    /// surfaces do not block; `NoStand` ones block but cannot be stood on.
    pub fn add_collision(&mut self, triangles: &[Triangle]) {
        for t in triangles {
            if self.tris.len() >= MAX_TRIANGLES {
                return;
            }
            if t.pat & (collision::PAT_PASS_THRU | collision::PAT_WATER) != 0 {
                continue;
            }
            self.add_triangle(t.vertices.map(|v| v.to_array()), t.pat & collision::PAT_NO_STAND == 0, t.pat);
        }
    }

    /// Add climb edges in world space.
    pub fn add_edges(&mut self, edges: &[Edge]) {
        collision::append_edges(&mut self.edges, edges);
    }

    fn add_triangle(&mut self, p: [[f32; 3]; 3], stand: bool, pat: u32) {
        self.add_solid(p, pat);
        if !stand || !walkable(&p) {
            return;
        }
        let id = self.tris.len() as u32;
        self.tris.push(p);
        let (x0, x1) = (cell(p.iter().map(|v| v[0]).fold(f32::MAX, f32::min)), cell(p.iter().map(|v| v[0]).fold(f32::MIN, f32::max)));
        let (z0, z1) = (cell(p.iter().map(|v| v[2]).fold(f32::MAX, f32::min)), cell(p.iter().map(|v| v[2]).fold(f32::MIN, f32::max)));
        if (x1 - x0) > 64 || (z1 - z0) > 64 {
            return;
        }
        for x in x0..=x1 {
            for z in z0..=z1 {
                self.cells.entry((x, z)).or_default().push(id);
            }
        }
    }

    fn add_solid(&mut self, p: [[f32; 3]; 3], pat: u32) {
        if self.solid.len() < MAX_SOLID {
            self.solid.push(p);
            self.solid_pat.push(pat);
            self.has_snow_receiver |= pat & collision::PAT_SNOW != 0;
            self.nodes.clear();
        }
    }

    /// Add an entity's meshes as a movable body at column-major `world`.
    pub fn add_body(&mut self, id: u32, meshes: &[Mesh], world: [f32; 16], enabled: bool) {
        let mut local = Vec::new();
        for m in meshes {
            for i in 0..m.instances.len() {
                let t = scene::placement(m, i);
                for f in &m.fragments {
                    for tri in &f.triangles {
                        if local.len() >= MAX_BODY_TRIANGLES {
                            break;
                        }
                        local.push(tri.map(|v| {
                            let p = f.positions[v as usize];
                            std::array::from_fn(|c| p[0] * t[c] + p[1] * t[4 + c] + p[2] * t[8 + c] + t[12 + c])
                        }));
                    }
                }
            }
        }
        let (stand, pat) = (vec![true; local.len()], vec![0; local.len()]);
        let groups = vec![CollisionGroup { attachments:vec![],driven:None,solved:None,mass:None,motion:Default::default(),motion_type:None, bound_world:Mat4::IDENTITY, joint: None, triangles: 0..local.len(), edges: 0..0, skin: Mat4::IDENTITY }];
        let mut body = Body { freeze_nonphysical:false, local, world: Vec::new(), stand, pat, groups, edges_local: Vec::new(), edges: Vec::new(), lo: [0.; 3], hi: [0.; 3], enabled, features: true, character_collision: true, transform: [0.; 16] };
        body.place(world);
        self.bodies.insert(id, body);
    }

    /// Add an entity's native collision (art-group frame) and climb edges
    /// as a movable body at column-major `world`.
    pub fn add_body_collision(&mut self, id: u32, triangles: &[Triangle], edges: &[Edge], world: [f32; 16], enabled: bool) {
        self.add_groups(id, std::iter::once((None, None, None, triangles, edges)), world, enabled);
    }

    pub(crate) fn add_art_collision(&mut self, id: u32, objects: &[collision::Object], world: [f32; 16], enabled: bool) {
        self.add_groups(id, objects.iter().map(|o| (o.joint, o.motion_type, o.mass_frame, o.triangles.as_slice(), o.features.edges.as_slice())), world, enabled);
        if let Some(b)=self.bodies.get_mut(&id) {for (g,o) in b.groups.iter_mut().zip(objects){
            g.attachments=o.attachments.clone();g.driven=o.render_joint.clone();
        }}
    }

    fn add_groups<'a>(&mut self, id: u32, objects: impl Iterator<Item = (Option<usize>, Option<u8>, Option<crate::prop_motion::MassFrame>, &'a [Triangle], &'a [Edge])>, world: [f32; 16], enabled: bool) {
        let (mut local, mut stand, mut pat, mut edges_local, mut groups) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (joint, motion_type, mass, triangles, edges) in objects {
            let (start, edge_start) = (local.len(), edges_local.len());
            for t in triangles.iter().filter(|t| t.pat & (collision::PAT_PASS_THRU | collision::PAT_WATER) == 0).take(MAX_BODY_TRIANGLES - start) {
                self.has_snow_receiver |= t.pat & collision::PAT_SNOW != 0;
                local.push(t.vertices.map(|v| v.to_array()));
                stand.push(t.pat & collision::PAT_NO_STAND == 0);
                pat.push(t.pat);
            }
            collision::append_edges(&mut edges_local, edges);
            groups.push(CollisionGroup { attachments:vec![],driven:None,solved:None,mass, motion:Default::default(),bound_world:Mat4::IDENTITY, motion_type, joint, triangles: start..local.len(), edges: edge_start..edges_local.len(), skin: Mat4::IDENTITY });
        }
        let mut body = Body { freeze_nonphysical:false, local, world: Vec::new(), stand, pat, groups, edges_local, edges: Vec::new(), lo: [0.; 3], hi: [0.; 3], enabled, features: true, character_collision: true, transform: [0.; 16] };
        body.place(world);
        self.bodies.insert(id, body);
    }

    /// Meshes and feature edges were decoded in bind space. Apply each
    /// rigid body's own joint palette entry using the same pose as its mesh.
    pub fn pose_body(&mut self, id: u32, palette: &[Mat4]) {
        let Some(b) = self.bodies.get_mut(&id) else { return };
        let mut changed = false;
        for group in &mut b.groups {
            if let Some(m) = group.joint.and_then(|j| palette.get(j)) && group.skin != *m {
                group.skin = *m;
                changed = true;
            }
        }
        if changed {
            b.place(b.transform);
        }
    }

    /// Climb edges within `radius` of `point` whose top face points up
    /// (the native query keeps `dot(up, n0) ≥ 0.707`, `sub_4F8318`), with
    /// the body carrying each (`None`: the level).
    pub fn edges_near(&self, point: Vec3, radius: f32) -> Vec<(usize, Edge, Option<u32>)> {
        self.feature_edges_near(point, radius, |e| e.n0.y >= 0.707)
    }

    /// Look up enabled feature edges in world space. The native hanging and
    /// dyno-jump probes use different feature and normal tests.
    pub(crate) fn feature_edges_near(&self, point: Vec3, radius: f32, accept: impl Fn(&Edge) -> bool) -> Vec<(usize, Edge, Option<u32>)> {
        let near = |e: &Edge| accept(e) && segment_distance(point, e.p0, e.p1) <= radius;
        let mut out: Vec<(usize, Edge, Option<u32>)> = self.edges.iter().enumerate().filter(|(_, e)| near(e)).map(|(i, e)| (i, *e, None)).collect();
        for (id, b) in self.bodies.iter().filter(|(_, b)| b.enabled && b.features) {
            out.extend(b.edges.iter().enumerate().filter(|(_, e)| near(e)).map(|(i, e)| (i, *e, Some(*id))));
        }
        out
    }

    /// Edge `index` of a body (`None`: the level), in world space.
    pub fn edge(&self, body: Option<u32>, index: usize) -> Option<Edge> {
        match body {
            Some(id) => self.bodies.get(&id).filter(|b| b.enabled).and_then(|b| b.edges.get(index)).copied(),
            None => self.edges.get(index).copied(),
        }
    }

    /// A body's current edges (world space).
    pub fn body_edges(&self, id: u32) -> &[Edge] {
        self.bodies.get(&id).map_or(&[], |b| b.edges.as_slice())
    }

    /// The level edges (world space).
    pub fn level_edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Move a body to column-major `world`.
    pub fn move_body(&mut self, id: u32, world: [f32; 16]) {
        if let Some(b) = self.bodies.get_mut(&id) && b.transform != world {
            b.place(world);
        }
    }

    /// Whether a body's edges are offered (`disable-object-features`).
    pub fn enable_features(&mut self, id: u32, enabled: bool) {
        if let Some(b) = self.bodies.get_mut(&id) {
            b.features = enabled;
        }
    }

    pub(crate) fn predict_bound_motion(&mut self,id:u32,on:bool) {
        if let Some(b)=self.bodies.get_mut(&id) {
            for g in &mut b.groups {
                if on && !g.motion.predict && let Some(m)=g.mass {g.motion.sample(g.bound_world*m.bind,0.);}
                g.motion.predict=on;
            }
        }
    }
    pub(crate) fn sample_bound_motion(&mut self,dt:f32) {
        for b in self.bodies.values_mut() {
            for g in &mut b.groups {
                if g.motion.predict && g.solved.is_none() && let Some(m)=g.mass {g.motion.sample(g.bound_world*m.bind,dt);}
            }
        }
    }
    /// Script wrapper 0x143ea8 explicitly passes falloff=false. Native
    /// support function chooses the extreme point toward the origin, not a
    /// bounding-box center. The direction from blast to that point supplies
    /// both translation and torque (0x3e55f8/0x3e130c).
    pub(crate) fn explosion_impulse(&mut self,id:u32,origin:Vec3,strength:f32)->anyhow::Result<usize> {
        anyhow::ensure!(origin.is_finite()&&strength.is_finite(),"invalid explosion");
        let Some(b)=self.bodies.get_mut(&id).filter(|b|b.enabled) else{return Ok(0)};
        let mut applied=0;
        for (i,g) in b.groups.iter_mut().enumerate() {
            let Some(m)=g.mass.filter(|m|m.convex && m.inverse_mass.is_finite()&&m.inverse_mass>0.&&m.inverse_inertia.is_finite()&&m.local_center.is_finite()) else{continue};
            let pose=g.bound_world*m.bind;
            let center=pose.transform_point3(m.local_center);
            let (_,rot,_)=pose.to_scale_rotation_translation();
            let to_source=origin-center;
            let tri:Vec<_>=b.world[g.triangles.clone()].iter().map(|t|t.map(Vec3::from_array)).collect();
            let Some(point)=tri.iter().flatten().copied().max_by(|a,b|a.dot(to_source).total_cmp(&b.dot(to_source))) else{continue};
            let Some(dir)=(point-origin).try_normalize() else{continue};
            let impulse=dir*strength;
            if self.prop_solver.is_none(){self.prop_solver=Some(crate::prop_motion::Sim::new()?);}
            let sim=self.prop_solver.as_mut().expect("prop world");
            let mut motion=g.motion;
            if let Some((h,_))=g.solved {let s=sim.world.state(h)?; motion.linear=s.linear_velocity;motion.angular=s.angular_velocity;}
            motion.impulse(pose,m,point,impulse);
            if let Some((h,_))=g.solved {sim.world.set_velocity(h,motion.linear,motion.angular,true)?;}
            else {
                let h=sim.dynamic(center,rot,m.inverse_mass.recip(),&tri,motion)?;
                let center_to_binding=Mat4::from_rotation_translation(rot,center).inverse()*g.bound_world;
                g.solved=Some((h,center_to_binding)); self.active_props.insert((id,i));
            }
            g.motion=motion; applied+=1;
        }
        Ok(applied)
    }

    /// Submit nearby original static triangle leaves once. The simulated
    /// props collide through the shared engine solver, not an invented
    /// height plane. Every new world-space pose also updates the ground BVH's
    /// movable groups (raycasts, cover edges and character contact).
    pub(crate) fn step_prop_motion(&mut self,dt:f32)->anyhow::Result<Vec<(u32,Option<String>,Mat4)>> {
        if self.active_props.is_empty() || dt<1e-5 {return Ok(Vec::new());}
        self.prepare();
        let sim=self.prop_solver.as_mut().expect("active prop solver");
        let mut terrain=Vec::new();
        for &(id,i) in &self.active_props {
            let Some(b)=self.bodies.get(&id).filter(|b|b.enabled) else{continue};
            let Some((h,_))=b.groups[i].solved else{continue};
            let s=sim.world.state(h)?;
            let radius=(Vec3::from_array(b.hi)-Vec3::from_array(b.lo)).length()+s.linear_velocity.length()*dt+2.;
            let c=s.pose.translation;let lo=c-Vec3::splat(radius);let hi=c+Vec3::splat(radius);
            let mut stack=if self.nodes.is_empty(){vec![]}else{vec![0usize]};
            while let Some(k)=stack.pop(){let n=&self.nodes[k];
                if Vec3::from_array(n.lo).cmpgt(hi).any()|| Vec3::from_array(n.hi).cmplt(lo).any(){continue;}
                if n.count==0 {stack.extend([n.start as usize,n.start as usize+1]);} else {
                    for ix in n.start..n.start+n.count {let j=ix as usize;let t=self.solid[j];
                        if self.solid_pat[j]&(collision::PAT_PASS_THRU|collision::PAT_WATER)==0 && self.solver_level_triangles.insert(t.map(|v|v.map(f32::to_bits))){
                            terrain.push(t.map(Vec3::from_array));
                        }
                    }
                }
            }
        }
        sim.fixed(&terrain)?;
        // Do not force game time to run at the display refresh; split long frames.
        let n=(dt/(1./60.)).ceil().max(1.) as u32;for _ in 0..n {
            sim.world.step_fixed(dt/n as f32)?;
            for &(id,i) in &self.active_props {
                let Some(b)=self.bodies.get(&id).filter(|b|b.enabled)else{continue};
                let g=&b.groups[i];
                if let (Some((h,_)),Some(m))=(g.solved,g.mass) {
                    sim.constrain(h,m,Mat4::from_cols_array(&b.transform),&g.attachments)?;
                }
            }
        }
        let mut changed=std::collections::BTreeSet::new();
        for &(id,i) in &self.active_props { let Some(b)=self.bodies.get_mut(&id) else{continue};
            let g=&mut b.groups[i];let Some((h,offset))=g.solved else{continue};let s=sim.world.state(h)?;
            g.bound_world=Mat4::from_rotation_translation(s.pose.rotation,s.pose.translation)*offset;
            g.motion.linear=s.linear_velocity; g.motion.angular=s.angular_velocity;changed.insert(id);
        }
        let mut roots=Vec::new();
        for id in changed{let b=self.bodies.get_mut(&id).expect("live prop");
            // One unskinned body owns the full art group. Do not arbitrarily
            // move a complete multi-body skeleton by its first fragment.
            if b.groups.len()==1 && b.groups[0].joint.is_none(){roots.push((id,None,b.groups[0].bound_world));}
            let model_inverse=Mat4::from_cols_array(&b.transform).inverse();
            for g in &b.groups{if let Some(j)=g.driven.as_ref().filter(|_|g.solved.is_some()){
                roots.push((id,Some(j.name.clone()),j.parent_bind_inverse*model_inverse*g.bound_world*j.joint_bind));
            }}
            b.place(b.transform);
        }
        Ok(roots)
    }

    pub(crate) fn freeze_nonphysical_binding(&mut self,id:u32,freeze:bool) {
        if let Some(b)=self.bodies.get_mut(&id) && b.freeze_nonphysical!=freeze {
            b.freeze_nonphysical=freeze;
            if !freeze {b.place(b.transform);}
        }
    }

    pub fn enable_body(&mut self, id: u32, enabled: bool) {
        if let Some(b) = self.bodies.get_mut(&id) && b.enabled!=enabled {
            if !enabled && let Some(sim)=self.prop_solver.as_mut() {
                for (i,g) in b.groups.iter_mut().enumerate(){
                    if let Some((h,_))=g.solved.take() {
                        if let Ok(k)=sim.world.key(h) {let _=sim.world.remove(k);}
                    }
                    self.active_props.remove(&(id,i));
                    g.motion.reset_binding_history();
                }
            }
            b.enabled=enabled;
            if enabled && b.freeze_nonphysical { b.place(b.transform); }
        }
    }

    pub(crate) fn enable_character_collision(&mut self, id: u32, enabled: bool) {
        if let Some(body) = self.bodies.get_mut(&id) { body.character_collision = enabled; }
    }

    fn live_bodies(&self) -> impl Iterator<Item = &Body> {
        self.bodies.values().filter(|b| b.enabled)
    }

    /// Build the ray hierarchy over the triangles added so far.
    pub fn prepare(&mut self) {
        if !self.nodes.is_empty() || self.solid.is_empty() {
            return;
        }
        let bounds = |t: &[[f32; 3]; 3]| -> ([f32; 3], [f32; 3]) {
            (std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k])), std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k])))
        };
        // Build over centroids, then reorder the triangles to match.
        let mut items: Vec<(u32, [f32; 3])> = self.solid.iter().enumerate().map(|(i, t)| (i as u32, std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.))).collect();
        let mut nodes = vec![Node { lo: [0.; 3], hi: [0.; 3], start: 0, count: 0 }];
        let mut stack = vec![(0usize, 0usize, items.len())];
        while let Some((node, start, end)) = stack.pop() {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for (i, _) in &items[start..end] {
                let (a, b) = bounds(&self.solid[*i as usize]);
                for k in 0..3 {
                    lo[k] = lo[k].min(a[k]);
                    hi[k] = hi[k].max(b[k]);
                }
            }
            nodes[node].lo = lo;
            nodes[node].hi = hi;
            if end - start <= LEAF {
                nodes[node].start = start as u32;
                nodes[node].count = (end - start) as u32;
                continue;
            }
            let axis = (0..3).max_by(|a, b| (hi[*a] - lo[*a]).total_cmp(&(hi[*b] - lo[*b]))).unwrap_or(0);
            let mid = (start + end) / 2;
            items[start..end].select_nth_unstable_by(mid - start, |a, b| a.1[axis].total_cmp(&b.1[axis]));
            let left = nodes.len();
            nodes.push(Node { lo: [0.; 3], hi: [0.; 3], start: 0, count: 0 });
            nodes.push(Node { lo: [0.; 3], hi: [0.; 3], start: 0, count: 0 });
            nodes[node].start = left as u32;
            stack.push((left, start, mid));
            stack.push((left + 1, mid, end));
        }
        self.solid = items.iter().map(|(i, _)| self.solid[*i as usize]).collect();
        self.solid_pat = items.iter().map(|(i, _)| self.solid_pat[*i as usize]).collect();
        self.nodes = nodes;
    }

    /// Fraction along `from → to` of the first triangle hit, if any
    /// (requires [`Ground::prepare`]).
    pub fn raycast(&self, from: [f32; 3], to: [f32; 3]) -> Option<f32> {
        self.raycast_hit(from, to).map(|h| h.t)
    }

    /// The first triangle hit along `from → to`: its fraction, PAT word and
    /// unit normal facing the ray's origin.
    pub fn raycast_hit(&self, from: [f32; 3], to: [f32; 3]) -> Option<RayHit> {
        self.raycast_filtered(from, to, false)
    }

    pub(crate) fn character_ray(&self, from: [f32; 3], to: [f32; 3]) -> Option<RayHit> {
        self.raycast_filtered(from, to, true)
    }

    /// Cast the character query sphere against the same retail PAT triangles
    /// used for ground contact. The BVH bounds the work to the cast volume.
    pub(crate) fn sphere_cast(&self, from: Vec3, offset: Vec3, radius: f32) -> anyhow::Result<Option<RayHit>> {
        use crysirror_physics::{Pose, Shape, ShapeQuery};
        let length = offset.length();
        if !from.is_finite() || !length.is_finite() || length <= 0. { return Ok(None); }
        let ball = ShapeQuery::new(&Shape::Ball { radius }, Pose::at(from))?;
        let lo = from.min(from + offset) - Vec3::splat(radius);
        let hi = from.max(from + offset) + Vec3::splat(radius);
        let overlaps = |a: Vec3, b: Vec3| lo.cmple(b).all() && hi.cmpge(a).all();
        let indices = std::sync::Arc::new(vec![[0, 1, 2]]);
        let mut nearest = None::<RayHit>;
        let mut test = |points: [[f32; 3]; 3], pat| -> anyhow::Result<()> {
            let [a, b, c] = points.map(Vec3::from_array);
            if !overlaps(a.min(b).min(c), a.max(b).max(c)) || (b-a).cross(c-a).length_squared() < 1e-18 { return Ok(()); }
            let tri = ShapeQuery::new(&Shape::TriMesh { vertices: std::sync::Arc::new(vec![a, b, c]), indices: indices.clone() }, Pose::default())?;
            let separation = from - tri.closest_point(from);
            let limit = nearest.map_or(length, |hit| hit.t * length);
            let hit = if separation.length_squared() <= radius * radius {
                let normal = separation.try_normalize().unwrap_or_else(|| (b-a).cross(c-a).normalize());
                (normal.dot(offset) <= 0.).then_some((0., normal))
            } else {
                ball.sweep(offset, limit, &tri)?.map(|hit| (hit.distance / length, hit.normal))
            };
            if let Some((t, normal)) = hit.filter(|(t, _)| nearest.is_none_or(|prev| *t < prev.t)) {
                nearest = Some(RayHit { t, normal: normal.to_array(), pat });
            }
            Ok(())
        };
        let mut stack = Vec::new();
        if !self.nodes.is_empty() { stack.push(0); }
        while let Some(i) = stack.pop() {
            let node = &self.nodes[i as usize];
            if !overlaps(node.lo.into(), node.hi.into()) { continue; }
            if node.count == 0 { stack.extend([node.start, node.start + 1]); }
            else {
                for k in node.start as usize..(node.start + node.count) as usize {
                    test(self.solid[k], self.solid_pat[k])?;
                }
            }
        }
        for body in self.live_bodies().filter(|b| b.character_collision && overlaps(b.lo.into(), b.hi.into())) {
            for (&tri, &pat) in body.world.iter().zip(&body.pat) { test(tri, pat)?; }
        }
        Ok(nearest)
    }

    fn raycast_filtered(&self, from: [f32; 3], to: [f32; 3], character: bool) -> Option<RayHit> {
        let d = sub(to, from);
        let mut nearest: Option<(f32, [[f32; 3]; 3], u32)> = None;
        for b in self.live_bodies().filter(|b| !character || b.character_collision) {
            let (mut t0, mut t1) = (0f32, 1f32);
            for k in 0..3 {
                let inv = 1. / d[k];
                let (a, c) = ((b.lo[k] - from[k]) * inv, (b.hi[k] - from[k]) * inv);
                t0 = t0.max(a.min(c));
                t1 = t1.min(a.max(c));
            }
            if t0 > t1 {
                continue;
            }
            for (i, t) in b.world.iter().enumerate() {
                if let Some(h) = ray_triangle(from, d, *t).filter(|h| *h <= 1.) {
                    if nearest.is_none_or(|n| h < n.0) {
                        nearest = Some((h, *t, b.pat.get(i).copied().unwrap_or(0)));
                    }
                }
            }
        }
        if let Some(fixed) = self.raycast_static(from, to) {
            if nearest.is_none_or(|n| fixed.0 < n.0) {
                nearest = Some(fixed);
            }
        }
        let (t, [a, b, c], pat) = nearest?;
        let n = Vec3::from_array(sub(b, a)).cross(Vec3::from_array(sub(c, a))).normalize_or_zero();
        let n = if n.dot(Vec3::from_array(d)) > 0. { -n } else { n };
        Some(RayHit { t, pat, normal: n.to_array() })
    }

    fn raycast_static(&self, from: [f32; 3], to: [f32; 3]) -> Option<(f32, [[f32; 3]; 3], u32)> {
        if self.nodes.is_empty() {
            return None;
        }
        let d = sub(to, from);
        let inv: [f32; 3] = std::array::from_fn(|k| 1. / d[k]);
        let mut best = 1f32;
        let mut hit = None;
        let mut stack = vec![0u32];
        while let Some(n) = stack.pop() {
            let node = &self.nodes[n as usize];
            let (mut t0, mut t1) = (0f32, best);
            for k in 0..3 {
                let (a, b) = ((node.lo[k] - from[k]) * inv[k], (node.hi[k] - from[k]) * inv[k]);
                t0 = t0.max(a.min(b));
                t1 = t1.min(a.max(b));
            }
            if t0 > t1 {
                continue;
            }
            if node.count == 0 {
                stack.push(node.start);
                stack.push(node.start + 1);
                continue;
            }
            let range = node.start as usize..(node.start + node.count) as usize;
            for (t, pat) in self.solid[range.clone()].iter().zip(&self.solid_pat[range]) {
                if let Some(h) = ray_triangle(from, d, *t) {
                    if h <= best {
                        best = h;
                        hit = Some((h, *t, *pat));
                    }
                }
            }
        }
        hit
    }

    /// Advance horizontal movement against the level, sliding along one
    /// unblocked axis and respecting the player's maximum step and drop.
    pub(crate) fn move_character(&self, position: &mut [f32; 3], travel: Vec3, grounded: bool, in_flight: bool) {
        let (dx, dz) = (travel.x, travel.z);
        // Walls stop the player (rays at knee and chest height,
        // 0.3 m ahead); blocked moves slide along one axis. Step up
        // at most 0.6 m; a missing surface ahead blocks.
        for (mx, mz) in [(dx, dz), (dx, 0.), (0., dz)] {
            if mx == 0. && mz == 0. {
                continue;
            }
            let next = [position[0] + mx, position[2] + mz];
            let len = (mx * mx + mz * mz).sqrt();
            let reach = (len + 0.3) / len;
            let wall = [0.4, 1.2].iter().any(|h| {
                let from = [position[0], position[1] + h, position[2]];
                self.character_ray(from, [from[0] + mx * reach, from[1], from[2] + mz * reach]).is_some()
            });
            let floor = self.height(next[0], next[1], position[1] + 0.6);
            if !wall && (floor.is_some_and(|h| h > position[1] - 3. || !grounded) || self.is_empty() || in_flight) {
                position[0] = next[0];
                position[2] = next[1];
                break;
            }
        }
    }

    /// The highest walkable surface at `(x, z)` not above `top`.
    pub fn height(&self, x: f32, z: f32, top: f32) -> Option<f32> {
        self.support(x, z, top).map(|(h, _)| h)
    }

    pub fn body_transform(&self, id: u32) -> Option<Mat4> {
        self.bodies.get(&id).map(|b| Mat4::from_cols_array(&b.transform))
    }

    pub(crate) fn support_transform(&self, contact: Support) -> Option<Mat4> {
        let body = self.bodies.get(&contact.entity).filter(|b| b.enabled && b.character_collision)?;
        Some(body.groups.get(contact.group)?.bound_world)
    }

    /// [`Ground::height`] with the body that surface belongs to (`None`:
    /// the level).
    pub fn support(&self, x: f32, z: f32, top: f32) -> Option<(f32, Option<u32>)> {
        self.contact_at(x, z, top).map(|(h, contact)| (h, contact.map(|c| c.entity)))
    }

    pub(crate) fn contact_at(&self, x: f32, z: f32, top: f32) -> Option<(f32, Option<Support>)> {
        let mut best: Option<(f32, Option<Support>)> = None;
        let bodies = self.bodies.iter()
            .filter(|(_, b)| b.enabled && b.character_collision && (b.lo[0]..=b.hi[0]).contains(&x) && (b.lo[2]..=b.hi[2]).contains(&z))
            .flat_map(|(&entity, b)| b.groups.iter().enumerate().flat_map(move |(group, g)| {
                g.triangles.clone().filter_map(move |i| {
                    let triangle = &b.world[i];
                    (b.stand[i] && walkable(triangle)).then_some((triangle, Some(Support { entity, group })))
                })
            }));
        let fixed = self.cells.get(&(cell(x), cell(z))).into_iter().flatten().map(|id| (&self.tris[*id as usize], None));
        for (&[a, b, c], owner) in fixed.chain(bodies) {
            let d = (b[2] - c[2]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[2] - c[2]);
            if d.abs() < 1e-9 {
                continue;
            }
            let l1 = ((b[2] - c[2]) * (x - c[0]) + (c[0] - b[0]) * (z - c[2])) / d;
            let l2 = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / d;
            let l3 = 1. - l1 - l2;
            if l1 < -1e-4 || l2 < -1e-4 || l3 < -1e-4 {
                continue;
            }
            let y = l1 * a[1] + l2 * b[1] + l3 * c[1];
            if y <= top && best.is_none_or(|(h, _)| y > h) {
                best = Some((y, owner));
            }
        }
        best
    }
}

fn walkable(p: &[[f32; 3]; 3]) -> bool {
    let (u, w) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    len > 1e-8 && (n[1] / len).abs() >= MIN_UP
}

/// Distance from `p` to the segment `a`–`b`.
pub fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let d = b - a;
    let t = if d.length_squared() > 1e-12 { ((p - a).dot(d) / d.length_squared()).clamp(0., 1.) } else { 0. };
    p.distance(a + d * t)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Möller–Trumbore: the ray parameter of the hit, both faces.
pub(crate) fn ray_triangle(o: [f32; 3], d: [f32; 3], [a, b, c]: [[f32; 3]; 3]) -> Option<f32> {
    let cross = |u: [f32; 3], v: [f32; 3]| [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let dot = |u: [f32; 3], v: [f32; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = sub(o, a);
    let u = dot(s, p) / det;
    if !(0. ..=1.).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) / det;
    if v < 0. || u + v > 1. {
        return None;
    }
    let t = dot(e2, q) / det;
    (t > 0.).then_some(t)
}
