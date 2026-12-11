// SPDX-License-Identifier: MPL-2.0
//! Collision geometry, surface attributes (PAT) and climb-edge feature
//! databases of packages.
//!
//! - `COLLISION_DATA_FOREGROUND` (art groups, `mesh.collision.NAME`): `{0x1001,
//!   n, entry*[n]}`; an entry (0x30 bytes) holds a locator, the joint index
//!   at +0x20 (−1 none), the collision wrapper at +0x28 and an optional PAT
//!   override at +0x2c (unused in the data). Item login `sub_47928`; bodies
//!   are placed at their joint (`sub_3E76F4`), so shapes and feature
//!   databases are joint-local and the bind pose brings them to the
//!   art-group frame of the render meshes.
//! - Wrapper (`sub_3B7C10`): `{size, hasHeader, (rt) body, (rt) data,
//!   featureDb*, flags}`; the Havok 6.1 packfile follows at +0x20 with a
//!   header (+0x10 without). Its contents are an `hkpRigidBody`.
//! - `COLLISION_DATA_HAVOK_BG` (levels, login `sub_3B6EE0`): version at +0
//!   (≤ 1: an empty stub), `{matIndexBase* (u8 per triangle), PAT u64*,
//!   count}` records at +4, `TrianglesSubpart*` at +8 and their count at
//!   +0xc; vertices are float3 metres in the render meshes' space.
//! - Feature databases (`FEATURE_DB_2` of levels, wrapper +0x10 of props):
//!   `{edges*, count, corners*, count, info*, edge tree*, corner tree*}`;
//!   edges are 64 bytes `{p0, p1, n0 top-face normal, n1 wall normal, 0, 0,
//!   u16 prev, u16 next, u16 flags, u16 index}` (`sub_4F8A18`,
//!   `sub_4F8318`), corners 52 bytes `{p0, p1, n0, n1, u16 flags, u16
//!   index}`. Edges are built offline; the player query keeps an edge whose
//!   top normal is within 45° of up (`dot ≥ 0.707`).
//!
//! PAT low word: bits 0–5 surface type, flag bits 6 PlayerKill, 7 NoStand,
//! 8 SeeThru, 9 ShootThru, 10 PassThru, 11 Damageable, 12 Stairs, 13
//! CamPassThru, 14 Water, 15 NoWallJump, 16 HearThru, 17 Snow, 18
//! CameraBlockNear, 23 NoOcclude, 26 EdgeVault, 27 NoEdgeGrab, 28 NoCover,
//! 29 NoPlyrCover (flag name table EBOOT 0xd6c9e0, `sub_37907C`; debug
//! categories `sub_3EE7C4`).
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use std::collections::HashMap;

pub const PAT_NO_STAND: u32 = 1 << 7;
pub const PAT_PASS_THRU: u32 = 1 << 10;
pub const PAT_CAM_PASS_THRU: u32 = 1 << 13;
pub const PAT_WATER: u32 = 1 << 14;
pub const PAT_SNOW: u32 = 1 << 17;
pub const PAT_NO_EDGE_GRAB: u32 = 1 << 27;

/// Surface type names by PAT bits 0–5 (the EBOOT's name table at
/// 0xe12890). Bullet impact and decal tables (`bullet-settings`) key their
/// effects by these names.
pub const SURFACES: [&str; 41] = [
    "void", "stone", "stone-rough", "stone-mossy", "stone-rubble", "stone-no-explosion", "grass", "dirt", "clay", "gravel", "mud", "jungle-floor", "wood-thick", "wood-hollow", "heavy-plank", "wood-creaky", "metal-bright", "metal-car", "metal-deep", "metal-dense", "metal-diamond", "metal-hollow", "metal-sheet", "metal-stairs", "metal-thick-grate", "metal-thin-grate", "metal-woody", "snow-packed", "snow-deep", "snow-slush", "ice", "ice-cracked", "glass", "tile", "rubber-tire", "straw-mat", "train-seat", "bones", "water-surface", "metal-shield", "carpet",
];

/// The surface type name of a PAT word (`void` past the table).
pub fn surface_name(pat: u32) -> &'static str {
    SURFACES.get((pat & 0x3f) as usize).copied().unwrap_or("void")
}

/// A collision triangle with its PAT low word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub vertices: [Vec3; 3],
    pub pat: u32,
}

/// A climb edge (or a wall corner) in the frame of its collision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub p0: Vec3,
    pub p1: Vec3,
    /// Edge: top-face normal; corner: wall normal A.
    pub n0: Vec3,
    /// Edge: wall (front) normal; corner: wall normal B.
    pub n1: Vec3,
    pub prev: Option<usize>,
    pub next: Option<usize>,
    pub flags: u16,
}

/// Links in a native feature database start at zero. Preserve that namespace
/// when joining databases from multiple joints or level packages.
pub(crate) fn append_edges(destination: &mut Vec<Edge>, source: &[Edge]) {
    let base = destination.len();
    destination.extend(source.iter().map(|edge| Edge {
        prev: edge.prev.map(|index| base + index),
        next: edge.next.map(|index| base + index),
        ..*edge
    }));
}

/// Edge flags (`sub_62EC50` prints them): `EdgeNoSwing` 0x1,
/// `EdgeCanStand` 0x2, `EdgeCanHang` 0x4, `EdgeResistWalk` 0x8,
/// `EdgeCanUseLowCover` 0x10, `EdgeLadder` 0x20, `EdgeNoJumpAim` 0x40,
/// `EdgeForeground` 0x2000, `EdgeLoop` 0x4000, `EdgeDummy` 0x8000.
/// `EdgeNoSwing`: a hang without swinging (ledges against a wall). Hang
/// edges without it include bars but also wall holds (the prologue car's
/// floor beams), so bars are also tested for a wall below.
pub const EDGE_NO_SWING: u16 = 0x1;
pub const EDGE_CAN_STAND: u16 = 0x2;
pub const EDGE_CAN_HANG: u16 = 0x4;
pub const EDGE_LADDER: u16 = 0x20;

/// A necessary condition for the retail 0x587d08 pull-up off an unflagged
/// grip. 0x6c5f50 (and the alternate 0x6c56b0) submit that same grip to
/// 0x59aa48: candidate projection follows the original feature links
/// (0x5072e4 copies the owner and selects +0x38/+0x3a). Both paths test
/// bit 1 on the resulting feature. A nearby surface or *another* feature
/// database is never a substitute. Passing this gate alone is not a pull-up.
pub(crate) fn chain_has_standing_edge(edges: &[Edge], start: usize) -> bool {
    if start >= edges.len() { return false; }
    // Small prop DBs include the prologue's 12-edge handrail. Stay entirely
    // on the stack for those. Keep the general path bounded even on cycles.
    if edges.len() <= 64 {
        let mut todo = 1u64 << start;
        let mut seen = 0u64;
        while todo != 0 {
            let i = todo.trailing_zeros() as usize;
            seen |= 1u64 << i;
            let e = &edges[i];
            if e.flags & EDGE_CAN_STAND != 0 { return true; }
            for n in [e.prev, e.next].into_iter().flatten().filter(|&n| n < edges.len()) {
                todo |= 1u64 << n;
            }
            todo &= !seen;
        }
    } else {
        let mut todo = vec![start];
        let mut seen = std::collections::HashSet::new();
        while let Some(i) = todo.pop() {
            if !seen.insert(i) { continue; }
            let Some(e) = edges.get(i) else { continue };
            if e.flags & EDGE_CAN_STAND != 0 { return true; }
            todo.extend([e.prev, e.next].into_iter().flatten());
        }
    }
    false
}

#[derive(Clone, Debug, Default)]
pub struct FeatureDb {
    pub edges: Vec<Edge>,
    pub corners: Vec<Edge>,
    /// Per-edge native neighborhood membership. The unindexed path checks the
    /// moving top normal at query time; an indexed DB visits its actual leaves.
    pub(crate) query: Vec<EdgeQuery>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum EdgeQuery { #[default] Linear, TreeLeaf, NotInTree }
impl EdgeQuery {
    pub(crate) fn accepts(self, edge: &Edge) -> bool {
        match self { Self::Linear => edge.n0.y >= 0.707, Self::TreeLeaf => true, Self::NotInTree => false }
    }
}

impl Edge {
    pub(crate) fn transformed(self, m: Mat4) -> Self {
        Self { p0: m.transform_point3(self.p0), p1: m.transform_point3(self.p1),
            n0: m.transform_vector3(self.n0).normalize_or_zero(), n1: m.transform_vector3(self.n1).normalize_or_zero(), ..self }
    }
}

impl FeatureDb {
    pub fn transformed(&self, m: Mat4) -> Self {
        Self { query: self.query.clone(), edges: self.edges.iter().map(|e| e.transformed(m)).collect(), corners: self.corners.iter().map(|e| e.transformed(m)).collect() }
    }
}

/// One collision object: its triangles and feature database in the
/// art-group (prop) or world (level) frame.
#[derive(Clone, Debug, Default)]
pub struct Object {
    /// hkpRigidBody embedded motion discriminator (+0xe8); absent for level geometry.
    pub motion_type: Option<u8>,
    pub mass_frame: Option<crate::prop_motion::MassFrame>,
    /// For an articulated body: source-animation joint and fixed-body attachments.
    pub attachments: Vec<crate::prop_motion::Attachment>,
    pub render_joint: Option<crate::prop_motion::DrivenJoint>,
    pub joint: Option<usize>,
    pub triangles: Vec<Triangle>,
    pub features: FeatureDb,
}

const MAX_TRIANGLES: usize = 1 << 22;
const MAX_FEATURES: u32 = 1 << 18;

pub fn feature_db(p: &Loaded, at: usize) -> Result<FeatureDb> {
    let (edges, corners) = (p.u32(at + 4)?, p.u32(at + 12)?);
    ensure!(edges <= MAX_FEATURES && corners <= MAX_FEATURES, "ND feature count");
    let v = |o: usize| -> Result<Vec3> { Ok(Vec3::new(p.f32(o)?, p.f32(o + 4)?, p.f32(o + 8)?)) };
    let link = |index: u16| -> Result<Option<usize>> {
        ensure!(index == u16::MAX || u32::from(index) < edges, "ND edge link outside feature database");
        Ok((index != u16::MAX).then_some(usize::from(index)))
    };
    let edges = if edges == 0 {
        Vec::new()
    } else {
        let base = p.ptr(at)?;
        (0..edges as usize)
            .map(|i| {
                let e = base + 64 * i;
                Ok(Edge { p0: v(e)?, p1: v(e + 0xc)?, n0: v(e + 0x18)?, n1: v(e + 0x24)?, prev: link(p.u16(e + 0x38)?)?, next: link(p.u16(e + 0x3a)?)?, flags: p.u16(e + 0x3c)? })
            })
            .collect::<Result<_>>()?
    };
    let corners = if corners == 0 {
        Vec::new()
    } else {
        let base = p.ptr(at + 8)?;
        (0..corners as usize)
            .map(|i| {
                let c = base + 52 * i;
                Ok(Edge { p0: v(c)?, p1: v(c + 0xc)?, n0: v(c + 0x18)?, n1: v(c + 0x24)?, prev: None, next: None, flags: p.u16(c + 0x30)? })
            })
            .collect::<Result<_>>()?
    };
    // 0x4f8318 takes two distinct paths. In an authored sphere tree only
    // the leaf ids participate (0x4f5b38 child-pointer table +0x10).
    // Without one the scan checks dot(transform^-1 * up, n0) >= 0.707.
    let mut query = vec![EdgeQuery::Linear; edges.len()];
    if !edges.is_empty() && let Ok(root) = p.ptr(at + 20) {
        query.fill(EdgeQuery::NotInTree);
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if !seen.insert(node) { continue; }
            ensure!(seen.len() <= MAX_FEATURES as usize * 2, "ND edge tree node count");
            let count = usize::from(p.u16(node + 20)?);
            if count == 0 {
                let index = usize::from(p.u16(node + 22)?);
                *query.get_mut(index).context("ND edge tree leaf outside edge table")? = EdgeQuery::TreeLeaf;
            } else {
                let children = p.ptr(node + 16)?;
                for i in 0..count { stack.push(p.ptr(children + i*4)?); }
            }
        }
    }
    Ok(FeatureDb { edges, corners, query })
}

/// A Havok 6.1.0 binary packfile (big-endian, 4-byte pointers) inside
/// package data: pointer fix-ups and object classes.
struct Packfile<'a> {
    b: &'a [u8],
    pointers: HashMap<usize, usize>,
    classes: HashMap<usize, String>,
    root: usize,
}

fn be32(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(at..at + 4).context("ND Havok read outside package")?.try_into()?))
}

impl<'a> Packfile<'a> {
    fn read(b: &'a [u8], base: usize) -> Result<Self> {
        ensure!(b.get(base..base + 8) == Some(&[0x57, 0xe0, 0xe0, 0x57, 0x10, 0xc0, 0xc0, 0x10][..]), "ND Havok packfile magic");
        let i32_at = |o: usize| be32(b, o).map(|v| v as i32);
        let sections = i32_at(base + 20)?;
        ensure!((1..=16).contains(&sections), "ND Havok section count");
        let (contents_section, contents_offset) = (i32_at(base + 24)? as usize, i32_at(base + 28)? as usize);
        let mut starts = Vec::new();
        let mut headers = Vec::new();
        for i in 0..sections as usize {
            let o = base + 64 + 48 * i;
            let w: Vec<usize> = (0..7).map(|k| be32(b, o + 20 + 4 * k).map(|v| v as usize)).collect::<Result<_>>()?;
            starts.push(base + w[0]);
            headers.push(w);
        }
        let (mut pointers, mut classes) = (HashMap::new(), HashMap::new());
        for (i, w) in headers.iter().enumerate() {
            let d = starts[i];
            let (local, global, virt, exports) = (w[1], w[2], w[3], w[4]);
            ensure!(local <= global && global <= virt && virt <= exports && d + exports <= b.len(), "ND Havok fix-up tables");
            for o in (d + local..d + global).step_by(8) {
                let (src, dst) = (i32_at(o)?, i32_at(o + 4)?);
                if src >= 0 {
                    pointers.insert(d + src as usize, d + dst as usize);
                }
            }
            for o in (d + global..d + virt).step_by(12) {
                let (src, section, dst) = (i32_at(o)?, i32_at(o + 4)?, i32_at(o + 8)?);
                if src >= 0 {
                    pointers.insert(d + src as usize, starts.get(section as usize).context("ND Havok section")? + dst as usize);
                }
            }
            for o in (d + virt..d + exports).step_by(12) {
                let (object, section, name) = (i32_at(o)?, i32_at(o + 4)?, i32_at(o + 8)?);
                if object >= 0 {
                    let at = starts.get(section as usize).context("ND Havok section")? + name as usize;
                    let end = b.get(at..).and_then(|s| s.iter().take(64).position(|c| *c == 0)).context("ND Havok class name")?;
                    classes.insert(d + object as usize, String::from_utf8_lossy(&b[at..at + end]).into_owned());
                }
            }
        }
        let root = starts.get(contents_section).context("ND Havok contents section")? + contents_offset;
        Ok(Self { b, pointers, classes, root })
    }
    fn ptr(&self, at: usize) -> Result<usize> {
        self.pointers.get(&at).copied().with_context(|| format!("ND Havok pointer at {at:#x}"))
    }
    fn u32(&self, at: usize) -> Result<u32> {
        be32(self.b, at)
    }
    fn f32(&self, at: usize) -> Result<f32> {
        self.u32(at).map(f32::from_bits)
    }
    fn vec3(&self, at: usize) -> Result<Vec3> {
        Ok(Vec3::new(self.f32(at)?, self.f32(at + 4)?, self.f32(at + 8)?))
    }
    /// `hkArray {data*, size, capacity}`: data and size (no data when empty).
    fn array(&self, at: usize) -> Result<(usize, usize)> {
        let n = self.u32(at + 4)? as usize;
        ensure!(n <= MAX_TRIANGLES, "ND Havok array size");
        Ok((if n == 0 { 0 } else { self.ptr(at)? }, n))
    }

    fn is_convex(&self,at:usize,depth:usize)->bool {
        match self.classes.get(&at).map(String::as_str) {
            Some("hkpBoxShape"|"hkpConvexVerticesShape")=>true,
            Some("hkpConvexTranslateShape") if depth<16=>self.ptr(at+0x18).is_ok_and(|c|self.is_convex(c,depth+1)),
            _=>false,
        }
    }
    fn gadget(&self, s:&crate::skeleton::Skeleton)->Result<crate::gadget::Definition>{
        use crate::gadget::{Definition,Body,Cone};
        let class=|o:usize,n:&str| self.classes.get(&o).is_some_and(|v|v==n);
        let (&rag,_)=self.classes.iter().find(|(_,v)|v.as_str()=="hkaRagdollInstance").context("accessory ragdoll")?;
        let (list,n)=self.array(rag+8)?; ensure!(n>1 && n<=128,"accessory body count");
        let (ix,nj)=self.array(rag+32)?;let es=self.ptr(rag+44)?;
        let (&mapper,_)=self.classes.iter().find(|(o,n)|n.as_str()=="hkaSkeletonMapperData"&&self.pointers.get(o)==Some(&es)).context("accessory render mapper")?;
        let (maps,nm)=self.array(mapper+8)?;
        let matrix=|o:usize| -> Result<Mat4> { Ok(Mat4::from_cols(self.vec3(o)?.extend(0.),self.vec3(o+16)?.extend(0.),self.vec3(o+32)?.extend(0.),self.vec3(o+48)?.extend(1.))) };
        let body_ptrs=(0..n).map(|i|self.ptr(list+4*i)).collect::<Result<Vec<_>>>()?;
        let mut bodies=vec![];
        for (i,&r) in body_ptrs.iter().enumerate(){
            let shape=self.ptr(r+16)?;ensure!(class(r,"hkpRigidBody")&&class(shape,"hkpCapsuleShape"),"unsupported accessory shape");
            let j=(0..nj).find(|j|self.u32(ix+4*j).ok()==Some(i as u32)).context("accessory ragdoll bone")?;
            let e=(0..nm).map(|m|maps+64*m).find(|e|self.b.get(*e..*e+2)==Some(&(j as u16).to_be_bytes())).context("accessory mapped bone")?;
            let render=u16::from_be_bytes(self.b[e+2..e+4].try_into()?) as usize;
            ensure!(render<s.names.len(),"accessory mapper joint out of render rig");
            let inv=self.f32(r+428)?;let bind=matrix(r+0xf0)?;let radius=self.f32(shape+16)?;
            ensure!(inv.is_finite()&&inv>=0.&&radius>0.&&radius.is_finite()&&bind.is_finite(),"accessory body data");
            bodies.push(Body{joint:render,bind,mass:(inv>0.).then(||inv.recip()),ends:[self.vec3(shape+32)?,self.vec3(shape+48)?],radius});
        }
        let(c,nc)=self.array(rag+20)?;let mut cones=vec![];
        for i in 0..nc {
            let slot=c+4*i;
            let Some(&c)=self.pointers.get(&slot) else {ensure!(self.u32(slot)?==0,"invalid accessory constraint slot");continue};
            let d=self.ptr(c+12)?;
            ensure!(class(d,"hkpRagdollConstraintData")&&self.b[d+16..d+18]==[0,2],"unsupported accessory constraint");
            let indices=[self.ptr(c+20)?,self.ptr(c+24)?].map(|v|body_ptrs.iter().position(|b|*b==v));
            let [Some(a),Some(b)]=indices else {anyhow::bail!("accessory joint body reference")};
            let twist=[self.f32(d+0x104)?,self.f32(d+0x108)?];let swing=self.f32(d+0x11c)?;
            let plane=[self.f32(d+0x12c)?,self.f32(d+0x130)?];
            // These three hair constraints all have a plane range enclosing
            // their cone. A narrower independent plane needs a different solver.
            ensure!(plane[0]<=-swing&&swing<=plane[1]&&self.b[d+0xa2]==0,"unsupported independent plane or angular motor");
            cones.push(Cone{ab:[a,b],frames:[matrix(d+32)?,matrix(d+96)?],twist,swing});
        }
        Ok(Definition{bodies,cones,parents:s.parents.clone(),names:s.names.clone(),bind:s.inverse_bind.iter().map(|m|Mat4::from_cols_array(m).inverse()).collect()})
    }

    /// Read the fixed/dynamic pairs and their mapper, not every coincident
    /// rigid body in an HK stream. Unsupported constraint models are left
    /// alone, never launched as unconstrained debris.
    fn suspended_prop(&self,s:&crate::skeleton::Skeleton)->Result<Vec<Object>> {
        use crate::prop_motion::{MassFrame,Attachment,DrivenJoint};
        let Some((&rag,_))=self.classes.iter().find(|(_,c)|c.as_str()=="hkaRagdollInstance") else{return Ok(vec![])};
        let (bodies,n)=self.array(rag+8)?; if n!=2 {return Ok(vec![])}
        let body=[self.ptr(bodies)?,self.ptr(bodies+4)?];
        let frame=|r:usize|->Result<Mat4> {Ok(Mat4::from_cols(self.vec3(r+0xf0)?.extend(0.),self.vec3(r+0x100)?.extend(0.),
            self.vec3(r+0x110)?.extend(0.),self.vec3(r+0x120)?.extend(1.)))};
        let Some(i)=body.iter().position(|&r|self.f32(r+428).is_ok_and(|f|f>0.)) else{return Ok(vec![])};
        let (r,f)=(body[i],body[1-i]); if self.f32(f+428)?!=0. {return Ok(vec![])}
        let (constraints,nc)=self.array(rag+0x14)?; if nc==0||nc>64{return Ok(vec![])}
        let mut attachments=vec![];
        for ci in 0..nc {
            let c=self.ptr(constraints+4*ci)?;let d=self.ptr(c+0xc)?;
            if self.classes.get(&d).map(String::as_str)!=Some("hkpStiffSpringConstraintData")
                || self.b.get(d+0x10..d+0x12)!=Some(&[0,3]) || self.b.get(d+0x40..d+0x42)!=Some(&[0,6]) {return Ok(vec![])}
            let (a,b)=(self.ptr(c+0x14)?,self.ptr(c+0x18)?);
            let (pa,pb)=match (a,b){(a,b) if a==r&&b==f=>(0x20,0x30),(a,b) if a==f&&b==r=>(0x30,0x20),_=>return Ok(vec![])};
            let rest=self.f32(d+0x44)?; ensure!(rest.is_finite()&&rest>0.,"invalid stiff spring length");
            attachments.push(Attachment{at:self.vec3(d+pa)?,fixed:frame(f)?.transform_point3(self.vec3(d+pb)?),rest});
        }
        // ragdoll bones → rigid-body indices, then FromRagdollMapping
        // (skeleton A = embedded ragdoll, B = external animation skeleton).
        let (indices,nj)=self.array(rag+0x20)?;
        let Some(rag_joint)=(0..nj).find(|j|self.u32(indices+4*j).ok()==Some(i as u32)) else{return Ok(vec![])};
        let embedded=self.ptr(rag+0x2c)?;
        let Some((&mapper,_))=self.classes.iter().find(|(m,c)|c.as_str()=="hkaSkeletonMapperData"&&self.pointers.get(&(**m))==Some(&embedded)) else{return Ok(vec![])};
        let (maps,nmap)=self.array(mapper+8)?;
        let Some(entry)=(0..nmap).map(|k|maps+64*k).find(|e|self.b.get(*e..e+2)==Some(&(rag_joint as u16).to_be_bytes()))else{return Ok(vec![])};
        let j=u16::from_be_bytes(self.b[entry+2..entry+4].try_into()?) as usize;
        let Some(name)=s.names.get(j)else{return Ok(vec![])};
        let bind=frame(r)?;
        let mass=MassFrame{convex:self.is_convex(self.ptr(r+0x10)?,0),bind,local_center:self.vec3(r+368)?,inverse_inertia:self.vec3(r+416)?,inverse_mass:self.f32(r+428)?};
        let mut triangles=vec![];self.shape(self.ptr(r+0x10)?,bind,&mut triangles,0)?;
        let joint_bind=Mat4::from_cols_array(&s.inverse_bind[j]).inverse();
        let parent_bind_inverse=s.parents[j].map_or(Mat4::IDENTITY,|p|Mat4::from_cols_array(&s.inverse_bind[p]));
        let moving=Object{joint:Some(j),motion_type:self.b.get(r+0xe8).copied(),mass_frame:Some(mass),
            render_joint:Some(DrivenJoint{name:name.clone(),joint_bind,parent_bind_inverse}),attachments,triangles,..Default::default()};
        let mut fixed=vec![];self.shape(self.ptr(f+0x10)?,frame(f)?,&mut fixed,0)?;
        Ok(vec![Object{triangles:fixed,..Default::default()},moving])
    }
    /// Triangles of shape `at` under `m`.
    fn shape(&self, at: usize, m: Mat4, out: &mut Vec<Triangle>, depth: usize) -> Result<()> {
        ensure!(depth < 16, "ND Havok shape depth");
        match self.classes.get(&at).map(String::as_str) {
            Some("hkpConvexTranslateShape") => self.shape(self.ptr(at+0x18)?,
                m * Mat4::from_translation(self.vec3(at+0x20)?),out,depth+1)?,
            Some("hkpListShape") => {
                let (children, n) = self.array(at + 0x18)?;
                for i in 0..n {
                    self.shape(self.ptr(children + 16 * i)?, m, out, depth + 1)?;
                }
            }
            Some("hkpMoppBvTreeShape") => self.shape(self.ptr(at + 0x34)?, m, out, depth + 1)?,
            Some("hkpConvexVerticesShape") => {
                let (blocks, n) = self.array(at + 0x40)?;
                let count = self.u32(at + 0x4c)? as usize;
                let mut vertices = Vec::with_capacity(4 * n);
                for k in 0..n {
                    for j in 0..4 {
                        let b = blocks + 48 * k + 4 * j;
                        vertices.push(Vec3::new(self.f32(b)?, self.f32(b + 16)?, self.f32(b + 32)?));
                    }
                }
                vertices.truncate(count);
                let (planes, np) = self.array(at + 0x50)?;
                let planes = (0..np).map(|k| Ok((self.vec3(planes + 16 * k)?, self.f32(planes + 16 * k + 12)?))).collect::<Result<Vec<_>>>()?;
                let pat = self.u32(at + 8)?;
                for t in hull(&vertices, &planes, self.f32(at + 0x10)?) {
                    out.push(Triangle { vertices: t.map(|v| m.transform_point3(v)), pat });
                }
            }
            Some("hkpStorageExtendedMeshShape") => {
                let (subparts, n) = self.array(at + 0x94)?;
                let (storage, ns) = self.array(at + 0xc0)?;
                ensure!(ns >= n, "ND Havok mesh storage");
                for i in 0..n {
                    self.storage_subpart(subparts + 0x40 * i, self.ptr(storage + 4 * i)?, m, out)?;
                }
            }
            // `hkpBoxShape` half extents at +0x20 (no instance in the data).
            Some("hkpBoxShape") => {
                let h = self.vec3(at + 0x20)?;
                let vertices: Vec<Vec3> = (0..8).map(|i| Vec3::new(if i & 1 == 0 { -h.x } else { h.x }, if i & 2 == 0 { -h.y } else { h.y }, if i & 4 == 0 { -h.z } else { h.z })).collect();
                let planes = [(Vec3::X, -h.x), (-Vec3::X, -h.x), (Vec3::Y, -h.y), (-Vec3::Y, -h.y), (Vec3::Z, -h.z), (-Vec3::Z, -h.z)];
                let pat = self.u32(at + 8)?;
                for t in hull(&vertices, &planes, 0.) {
                    out.push(Triangle { vertices: t.map(|v| m.transform_point3(v)), pat });
                }
            }
            other => anyhow::bail!("ND Havok shape class {other:?}"),
        }
        ensure!(out.len() <= MAX_TRIANGLES, "ND collision triangle count");
        Ok(())
    }

    fn storage_subpart(&self, sub: usize, storage: usize, m: Mat4, out: &mut Vec<Triangle>) -> Result<()> {
        let triangles = self.u32(sub + 0x10)? as usize;
        let index_stride = self.u32(sub + 0x34)? as usize;
        let int16 = *self.b.get(sub + 0x38).context("ND Havok subpart")? == 1;
        let (vertices, nv) = self.array(storage + 0x08)?;
        let (i16s, _) = self.array(storage + 0x14)?;
        let (i32s, _) = self.array(storage + 0x20)?;
        let (indices8, n8) = self.array(storage + 0x2c)?;
        let (materials, nm) = self.array(storage + 0x38)?;
        let (indices16, n16) = self.array(storage + 0x44)?;
        let pats = (0..nm / 2).map(|k| self.u32(materials + 8 * k + 4)).collect::<Result<Vec<_>>>()?;
        let vertex = |k: usize| -> Result<Vec3> {
            ensure!(k < nv, "ND Havok vertex index");
            Ok(m.transform_point3(self.vec3(vertices + 16 * k)?))
        };
        for t in 0..triangles {
            let [a, b, c] = if int16 {
                let at = i16s + index_stride * t;
                [0, 2, 4].map(|o| u16::from_be_bytes([self.b.get(at + o).copied().unwrap_or(0), self.b.get(at + o + 1).copied().unwrap_or(0)]) as usize)
            } else {
                let at = i32s + index_stride * t;
                [0, 4, 8].map(|o| self.u32(at + o).unwrap_or(u32::MAX) as usize)
            };
            let k = if n8 > 0 {
                usize::from(*self.b.get(indices8 + t).context("ND Havok material index")?)
            } else if n16 > 0 {
                usize::from(u16::from_be_bytes([self.b[indices16 + 2 * t], self.b[indices16 + 2 * t + 1]]))
            } else {
                0
            };
            out.push(Triangle { vertices: [vertex(a)?, vertex(b)?, vertex(c)?], pat: pats.get(k).copied().unwrap_or(0) });
        }
        Ok(())
    }
}

/// Triangulate a convex hull. Havok stores the vertices shrunk by the
/// convex radius while the planes `n·v + d = 0` keep the surface: a vertex
/// lies on a face when `n·v + d = −radius`, and the face is pushed out by
/// the radius (rounded hull edges are not modelled).
fn hull(vertices: &[Vec3], planes: &[(Vec3, f32)], radius: f32) -> Vec<[Vec3; 3]> {
    let mut out = Vec::new();
    for &(n, d) in planes {
        let mut on: Vec<Vec3> = Vec::new();
        for v in vertices.iter().filter(|v| (n.dot(**v) + d + radius).abs() < 2e-3).map(|v| *v + n * radius) {
            if on.iter().all(|u| u.distance_squared(v) > 1e-10) {
                on.push(v);
            }
        }
        if on.len() < 3 {
            continue;
        }
        let c = on.iter().copied().sum::<Vec3>() / on.len() as f32;
        let u = n.cross(if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y }).normalize();
        let w = n.cross(u);
        on.sort_by(|a, b| (*a - c).dot(w).atan2((*a - c).dot(u)).total_cmp(&(*b - c).dot(w).atan2((*b - c).dot(u))));
        for k in 1..on.len() - 1 {
            out.push([on[0], on[k], on[k + 1]]);
        }
    }
    out
}

/// Prop collision objects of an art-group package in the art-group frame;
/// `bind` gives each joint's bind-pose transform.
pub fn prop_objects(p: &Loaded, bind: &dyn Fn(usize) -> Option<Mat4>) -> Result<Vec<Object>> {
    let mut out = Vec::new();
    for item in p.directory.items.iter().filter(|i| i.kind == "COLLISION_DATA_FOREGROUND") {
        let at = item.payload_offset as usize;
        ensure!(p.u32(at)? == 0x1001, "ND foreground collision marker");
        let n = p.u32(at + 4)?;
        ensure!(n <= 4096, "ND collision entry count");
        let entries = if n == 0 { 0 } else { p.ptr(at + 8)? };
        for i in 0..n as usize {
            let e = p.ptr(entries + 4 * i)?;
            let joint = usize::try_from(p.u32(e + 0x20)? as i32).ok();
            let m = joint.and_then(bind).unwrap_or(Mat4::IDENTITY);
            let wrapper = p.ptr(e + 0x28)?;
            let header = p.u32(wrapper + 4)? != 0;
            let havok = Packfile::read(&p.data, wrapper + if header { 0x20 } else { 0x10 })?;
            ensure!(havok.classes.get(&havok.root).map(String::as_str) == Some("hkpRigidBody"), "ND collision root is not a rigid body");
            // Rigid-body transform: rotation columns at +0xf0, translation +0x120.
            let r = havok.root;
            let col = |k: usize| havok.vec3(r + 0xf0 + 16 * k);
            let body = Mat4::from_cols(col(0)?.extend(0.), col(1)?.extend(0.), col(2)?.extend(0.), havok.vec3(r + 0x120)?.extend(1.));
            let mut triangles = Vec::new();
            havok.shape(havok.ptr(r + 0x10)?, m * body, &mut triangles, 0)?;
            let features = match header.then(|| p.ptr(wrapper + 0x10).ok()).flatten() {
                Some(db) => feature_db(p, db)?.transformed(m),
                None => FeatureDb::default(),
            };
            let mass=crate::prop_motion::MassFrame {
                convex:havok.is_convex(havok.ptr(r+0x10)?,0),bind:m*body, local_center:havok.vec3(r+368)?, inverse_inertia:havok.vec3(r+416)?, inverse_mass:havok.f32(r+428)?,
            };
            out.push(Object { attachments:vec![],render_joint:None,mass_frame: Some(mass), motion_type:Some(*havok.b.get(r+0xe8).context("Havok body motion type")?), joint, triangles, features });
        }
    }
    // Ragdoll-body props store their Havok pack in JOINT_HIERARCHY,
    // not COLLISION_DATA_FOREGROUND. Keep complex character articulation
    // separate from the fixed/dynamic prop path.
    if out.is_empty() {
        for sk in p.directory.items.iter().filter(|i| i.kind=="JOINT_HIERARCHY") {
            let at=sk.payload_offset as usize;
            let Ok(aux)=p.ptr(at+0x18) else{continue};
            let Ok(wrapper)=p.ptr(aux+0x4c) else{continue};
            if p.data.get(wrapper+16..wrapper+24)!=Some(&[0x57,0xe0,0xe0,0x57,0x10,0xc0,0xc0,0x10]) {continue}
            let hk=Packfile::read(&p.data,wrapper+16)?;
            let skeleton=crate::skeleton::read(p,at)?;
            out.extend(hk.suspended_prop(&skeleton)?);
        }
    }
    Ok(out)
}

/// Level collision triangles (`COLLISION_DATA_HAVOK_BG`) and the level's
/// feature database (`FEATURE_DB_2`), in level space.
pub fn level_object(p: &Loaded) -> Result<Object> {
    let mut triangles = Vec::new();
    for item in p.directory.items.iter().filter(|i| i.kind == "COLLISION_DATA_HAVOK_BG") {
        let at = item.payload_offset as usize;
        if p.u32(at)? <= 1 {
            continue;
        }
        let (records, subparts, n) = (p.ptr(at + 4)?, p.ptr(at + 8)?, p.u32(at + 0xc)? as usize);
        ensure!(n <= 4096, "ND level collision subparts");
        for i in 0..n {
            let sub = p.ptr(subparts + 4 * i)?;
            let record = records + 12 * i;
            let count = p.u32(record + 8)? as usize;
            let pats = if count == 0 { Vec::new() } else { (0..count).map(|k| p.u32(p.ptr(record + 4)? + 8 * k + 4)).collect::<Result<Vec<_>>>()? };
            let index_of = p.ptr(record).ok();
            let triangles_n = p.u32(sub + 0x10)? as usize;
            let (vertices, vstride) = (p.ptr(sub + 0x14)?, p.u32(sub + 0x18)? as usize);
            let (indices, istride) = (p.ptr(sub + 0x30)?, p.u32(sub + 0x34)? as usize);
            let int16 = *p.data.get(sub + 0x38).context("ND level subpart")? == 1;
            ensure!(triangles.len() + triangles_n <= MAX_TRIANGLES, "ND level collision triangle count");
            let vertex = |k: usize| -> Result<Vec3> { Ok(Vec3::new(p.f32(vertices + vstride * k)?, p.f32(vertices + vstride * k + 4)?, p.f32(vertices + vstride * k + 8)?)) };
            for t in 0..triangles_n {
                let at = indices + istride * t;
                let index = |k: usize| -> Result<usize> { if int16 { p.u16(at + 2 * k).map(usize::from) } else { p.u32(at + 4 * k).map(|v| v as usize) } };
                let (a, b, c) = (index(0)?, index(1)?, index(2)?);
                let k = match index_of {
                    Some(m) => usize::from(*p.data.get(m + t).context("ND level material index")?),
                    None => 0,
                };
                triangles.push(Triangle { vertices: [vertex(a)?, vertex(b)?, vertex(c)?], pat: pats.get(k).copied().unwrap_or(0) });
            }
        }
    }
    let mut features = FeatureDb::default();
    for item in p.directory.items.iter().filter(|i| i.kind == "FEATURE_DB_2") {
        let db = feature_db(p, item.payload_offset as usize)?;
        append_edges(&mut features.edges, &db.edges);
        features.corners.extend(db.corners);
        features.query.extend(db.query);
    }
    Ok(Object { attachments:vec![],render_joint:None,mass_frame:None, motion_type:None, joint: None, triangles, features })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standing_requires_a_link_from_the_original_grip_even_on_coincident_geometry() {
        let e = |prev, next, flags| Edge { p0: Vec3::ZERO, p1: Vec3::X,
            n0: Vec3::Y, n1: Vec3::Z, prev, next, flags };
        for n in [4, 66] {
            let mut db = vec![e(None, None, 0xa005); n];
            db[0].next = Some(1); db[1].next = Some(0); // Closed non-standing rail.
            db[2].flags |= EDGE_CAN_STAND; // Coincident, but unrelated.
            assert!(!chain_has_standing_edge(&db, 0));
            db[1].prev = Some(2);
            assert!(chain_has_standing_edge(&db, 0)); // Linked, including second hop.
            db[1].prev = Some(n + 1);
            assert!(!chain_has_standing_edge(&db, 0));
        }
    }

    #[test]
    fn hull_of_a_cube_has_twelve_outward_triangles() {
        let r = 0.1;
        // Vertices shrunk by the radius; planes at the unit cube's faces.
        let s = 0.5 - r;
        let vertices: Vec<Vec3> = (0..8).map(|i| Vec3::new(if i & 1 == 0 { -s } else { s }, if i & 2 == 0 { -s } else { s }, if i & 4 == 0 { -s } else { s })).collect();
        let planes = [(Vec3::X, -0.5), (-Vec3::X, -0.5), (Vec3::Y, -0.5), (-Vec3::Y, -0.5), (Vec3::Z, -0.5), (-Vec3::Z, -0.5)];
        let tris = hull(&vertices, &planes, r);
        assert_eq!(tris.len(), 12);
        for t in &tris {
            let n = (t[1] - t[0]).cross(t[2] - t[0]);
            let c = (t[0] + t[1] + t[2]) / 3.;
            assert!(n.dot(c) > 0., "outward winding");
            assert!(t.iter().all(|v| v.abs().max_element() > 0.499), "faces on the planes");
        }
    }
}


/// Separate actor accessory pack (not the owner's main body). The embedded
/// skeleton's body order is not interchangeable with the render palette.
pub(crate) fn jointed_accessory(p:&Loaded,s:&crate::skeleton::Skeleton)->Result<crate::gadget::Definition>{
    let item=p.directory.items.iter().find(|i|i.kind=="COLLISION_HAVOK_JOINTED").context("jointed accessory item")?;
    let at=item.payload_offset as usize;let size=p.u32(at+16)? as usize;
    let end=(at+32).checked_add(size).context("accessory size")?;
    let b=p.data.get(..end).context("truncated accessory")?;
    Packfile::read(b,at+32)?.gadget(s)
}
