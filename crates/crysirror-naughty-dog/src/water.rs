// SPDX-License-Identifier: MPL-2.0
//! Water bodies of level packages (`WATER_DATA`): +0x4 count, +0x8 the
//! records (0x70 bytes each): +0x1c surface plane normal, +0x28 plane
//! constant (not necessarily the world surface), +0x2c/+0x38 bounding box,
//! +0x44/+0x48 vertex/triangle counts, +0x4c/+0x50 vertex/index streams.
//! `dig-02-ship-water` holds six bodies, the first level at y = −103.5.
use crate::mesh::Loaded;
use anyhow::{Result, ensure};
use glam::Vec3;

const RECORD: usize = 0x70;

/// Native WaterDisp's base stream, before optional simulation displacement.
/// The 40-byte disk record is not ten floats: positions are f32, while
/// normals, current, detail UV and blend controls use three distinct scales.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(crate) struct SurfaceVertex {
    pub position: [f32;3],
    pub normal: [f32;3],
    pub tangent: [f32;3],
    pub bitangent: [f32;3],
    /// XY is signed flow times authored per-vertex magnitude. ZW are
    /// unsigned mask factors with a denominator of 128 (not 255).
    pub flow_mask: [f32;4],
    pub primary_uv: [f32;2],
    pub detail_uv: [f32;2],
}
impl SurfaceVertex {
    pub fn unpack(bytes:&[u8;40], offset:[f32;3], uv_scale:f32)->Self {
        let s=|i:usize|i16::from_be_bytes([bytes[i],bytes[i+1]]) as f32;
        let pos:[f32;3]=std::array::from_fn(|j|f32::from_be_bytes(bytes[4*j..4*j+4].try_into().unwrap())+offset[j]);
        let mag=u16::from_be_bytes([bytes[16],bytes[17]]) as f32/4096.;
        Self {
            position:pos, normal:[s(34)/16384.,s(36)/16384.,s(38)/16384.],
            tangent:[1.,0.,0.], bitangent:[0.,0.,1.],
            flow_mask:[s(12)/16384.*mag,s(14)/16384.*mag,bytes[26] as f32/128.,bytes[28] as f32/128.],
            primary_uv:[pos[0]*uv_scale,pos[2]*uv_scale],
            detail_uv:[s(30)/4096.,s(32)/4096.],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Water {
    /// WATER_DATA +0x0c, not the scene mesh or spawner id (+0x04).
    pub id: u32,
    pub kind: u32,
    pub normal: Vec3,
    pub d: f32,
    pub min: Vec3,
    pub max: Vec3,
    triangles: Vec<[Vec3; 3]>,
}

impl Water {
    /// Use authored triangles inside the broad-phase footprint. In some
    /// packages the plane is defined at local zero far above the world mesh.
    pub fn surface(&self, x: f32, z: f32) -> Option<f32> {
        if x < self.min.x || x > self.max.x || z < self.min.z || z > self.max.z {
            return None;
        }
        if !self.triangles.is_empty() {
            return self
                .triangles
                .iter()
                .filter_map(|&[a, b, c]| {
                    let ab = b - a;
                    let ac = c - a;
                    let det = ab.x * ac.z - ab.z * ac.x;
                    if det.abs() < 1e-8 {
                        return None;
                    }
                    let u = ((x - a.x) * ac.z - (z - a.z) * ac.x) / det;
                    let v = (ab.x * (z - a.z) - ab.z * (x - a.x)) / det;
                    (u >= -1e-5 && v >= -1e-5 && u + v <= 1.00001)
                        .then_some(a.y + u * ab.y + v * ac.y)
                })
                .max_by(f32::total_cmp);
        }
        // Legacy plane-only bodies must still intersect their authored bounds.
        if self.normal.y.abs() < 1e-3 {
            return None;
        }
        let h = (self.d - self.normal.x * x - self.normal.z * z) / self.normal.y;
        (h >= self.min.y - 0.02 && h <= self.max.y + 0.02).then_some(h)
    }
}

/// Resident type-6 precipitation units initialized by WaterMgr at startup.
/// Unit 1 has independent ownership; set-rain-state only addresses unit 0.
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct Precipitation {
    pub enabled: [bool; 2],
    pub override_values: Option<RainValues>,
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct RainValues {
    /// WaterMgr +5552..5572; the vector is the fifth *script* argument.
    pub scalars: [f32;6],
    pub direction: Vec3,
}

/// 32 connected cubic Bezier spans initialized by the retail water manager.
/// The control points are not redistributed: read them from the owner's
/// matching 01.00 PPU executable. If absent, do not invent a modulation.
#[derive(Debug)]
pub struct RainCurve([Vec3;96]);

impl RainCurve {
    pub(crate) fn job_points(&self)->[[f32;3];96]{self.0.map(|v|v.to_array())}

    pub fn from_elf(src:&dyn crysirror_core::service::AssetReader)->Result<Self> {
        use crysirror_resource::read_exact_at;
        let mut header=[0u8;64]; read_exact_at(src,0,&mut header)?;
        ensure!(&header[..7]==b"\x7fELF\x02\x02\x01" && header[18..20]==[0,21],"not PPC64 big-endian ELF");
        let word=|b:&[u8]|u64::from_be_bytes(b.try_into().expect("eight-byte field"));
        let ph=word(&header[32..40]);
        let size=u16::from_be_bytes(header[54..56].try_into()?) as usize;
        let count=u16::from_be_bytes(header[56..58].try_into()?) as usize;
        ensure!(size==56 && count<=128,"invalid ELF program table");
        let mut headers=vec![0;size*count]; read_exact_at(src,ph,&mut headers)?;
        let offset=|va:u64,n:u64|->Result<u64>{
            headers.chunks_exact(size).filter(|h|h[..4]==[0,0,0,1]).find_map(|h|{
                let start=word(&h[16..24]); let rel=va.checked_sub(start)?;
                (rel.checked_add(n)?<=word(&h[32..40])).then(||word(&h[8..16]).checked_add(rel)).flatten()
            }).ok_or_else(||anyhow::anyhow!("BCAS20097 retail data outside mapped segment"))
        };
        let mut signature=[0;8];read_exact_at(src,offset(0x851820,8)?,&mut signature)?;
        ensure!(signature==[0xfc,0,8,0x90,0xfb,0xc1,0xff,0xe8],"unsupported water runtime revision");
        let mut bytes=[0u8;96*3*8];
        read_exact_at(src,offset(0xdcd0e0,bytes.len() as u64)?,&mut bytes)?;
        let mut points=[Vec3::ZERO;96];
        for (i,v) in points.iter_mut().enumerate(){
            *v=Vec3::from_array(std::array::from_fn(|j|{
                let o=(i*3+j)*8; f32::from_be_bytes(bytes[o..o+4].try_into().unwrap())
            }));
            ensure!(v.is_finite(),"nonfinite rain spline");
        }
        Ok(Self(points))
    }

    /// WaterMgr +188 is the 300 Hz clock converted to seconds. 0x851a10
    /// evaluates a repeating 32-segment vector spline (0x851820) and uses
    /// its length, not an independent sine on each coordinate.
    pub fn intensity(&self,values:RainValues,seconds:f32)->f32 {
        let [amount,rate,span,spacing,wave,stride]=values.scalars;
        let phase=rate*span*(0.1/(spacing*3.+0.1))*(stride*(seconds%30000.));
        let i=(phase.floor() as usize & 31)*3;
        let t=phase.fract(); let u=1.-t;
        let v=self.0[i]*(u*u*u)+self.0[i+1]*(3.*u*u*t)+self.0[i+2]*(3.*u*t*t)+self.0[(i+3)%96]*(t*t*t);
        rate*(amount*0.1)+amount*0.5*wave*v.length()
    }
    /// Scream sub_2f0450 sends this continuous water intensity to global
    /// register 61; register 64 remains the independent area-level selector.
    pub fn sound_register(&self,values:RainValues,seconds:f32)->u8 {
        (self.intensity(values,seconds).clamp(0.,2.)*63.5) as u8
    }
}

/// WeatherMgr +24836..24880. This is not the WaterMgr rain direction.
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct WindValues {
    pub scalars: [f32;9],
    pub direction: Vec3,
}

impl WindValues {
    /// WeatherMgr 0x385314: a signed vector field at a world position, with a
    /// traveling coherent wave, three coupled noise axes and a biased direction.
    /// The listener (0x37ad80) samples it with [0.9;3] and exposure 1.
    pub fn vector(self, p:Vec3, local:Vec3, seconds:f32, exposure:f32)->Vec3 {
        let [floor,amplitude,offset,speed,period,frequency,exponent,bias,strength]=self.scalars;
        let weight=local.length_squared()*(1.-floor)+floor;
        if !(0.<weight && weight<3.) || period==0. {return Vec3::ZERO;}
        let mag=weight.sqrt()*exposure;
        let axis=self.direction.normalize_or_zero();
        let at=p + offset*local.normalize_or_zero() - speed*(seconds+mag*0.1)*axis;
        let q=at/period;
        let a=(q.x*0.56).sin();
        let b=(q.y*0.24+q.z*0.39999998).sin();
        let c=(q.x*0.16+q.y*(-0.39999998)+q.z*(-0.71999997)).sin();
        let noise=0.5*Vec3::new(a*b+c,b*c+a,a*c+b);
        let wave=((frequency*at.dot(axis)).sin()*0.5+0.5).powf(exponent);
        (noise+axis*strength)*(amplitude*mag*(bias+wave))
    }
    pub fn listener_gain(self,p:Vec3,seconds:f32)->u8 {
        (self.vector(p,Vec3::splat(0.9),seconds,1.).length().clamp(0.,2.)*63.5) as u8
    }
}

/// Scripted WaterMgr reflection modes 3/4. A false request does not clear the
/// previously active mode (0x84f86c, 0x84f890).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ReflectionChoice { #[default] Unset, Unit(u32), Between(u32,u32,f32) }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReflectionVolume {
    /// Hessian plane: n·x + w = 0 in world space.
    pub plane: glam::Vec4,
    pub min: Vec3,
    pub max: Vec3,
}

impl ReflectionChoice {
    /// Resolve the installed units every time: script commands may precede
    /// streaming, and an unloaded unit must not keep a dangling old plane.
    /// 0x853bbc returns the true unit plane and world extents, not a
    /// guessed horizontal surface at the average height of the triangles.
    pub fn resolve(self, units: &[Water], offset: impl Fn(u32) -> Vec3) -> Option<ReflectionVolume> {
        let get = |id| {
            let u=units.iter().find(|u| u.id==id && u.kind!=0 && u.kind!=6)?;
            let t=offset(id);
            Some(ReflectionVolume {plane:u.normal.extend(-u.d-u.normal.dot(t)), min:u.min+t, max:u.max+t})
        };
        match self {
            Self::Unset => None,
            Self::Unit(id) => get(id),
            Self::Between(a,b,t) => {
                let (a,b)=(get(a)?, get(b)?);
                Some(ReflectionVolume {plane:a.plane.lerp(b.plane,t), min:a.min.lerp(b.min,t), max:a.max.lerp(b.max,t)})
            }
        }
    }
}

impl ReflectionVolume {
    /// Mirror camera eye and look target as points, and up as a vector;
    /// interpolated planes are not necessarily unit length.
    pub fn reflected_view(self, eye: Vec3, target: Vec3, up: Vec3) -> Option<[Vec3;3]> {
        let n=self.plane.truncate();
        let n2=n.length_squared();
        if !n2.is_finite() || n2 <= 1e-10 { return None; }
        let reflect=|p:Vec3, w:f32|p - n*(2.*(n.dot(p)+w)/n2);
        Some([reflect(eye,self.plane.w), reflect(target,self.plane.w), reflect(up,0.)])
    }
}

fn vec3(p: &Loaded, at: usize) -> Result<Vec3> {
    Ok(Vec3::new(p.f32(at)?, p.f32(at + 4)?, p.f32(at + 8)?))
}

pub fn read(p: &Loaded, payload: usize) -> Result<Vec<Water>> {
    let count = p.u32(payload + 4)? as usize;
    ensure!(count <= 1024, "water body count");
    let base = p.ptr(payload + 8)?;
    (0..count)
        .map(|i| {
            let r = base + RECORD * i;
            let (a, b) = (vec3(p, r + 0x2c)?, vec3(p, r + 0x38)?);
            let (nv, nt) = (p.u32(r + 0x44)? as usize, p.u32(r + 0x48)? as usize);
            ensure!(nv <= 65536 && nt <= 262144, "water geometry counts");
            let mut triangles = Vec::new();
            if nv > 0 && nt > 0 {
                let (vertices, indices) = (p.ptr(r + 0x4c)?, p.ptr(r + 0x50)?);
                let v = (0..nv)
                    .map(|j| vec3(p, vertices + 40 * j))
                    .collect::<Result<Vec<_>>>()?;
                for j in 0..nt {
                    let vertex = |k: usize| -> Result<Vec3> {
                        let i = p.u16(indices + 6 * j + 2 * k)? as usize;
                        v.get(i)
                            .copied()
                            .ok_or_else(|| anyhow::anyhow!("water vertex index"))
                    };
                    triangles.push([vertex(0)?, vertex(1)?, vertex(2)?]);
                }
            }
            Ok(Water {
                id: p.u32(r + 12)?, kind: p.u32(r + 16)?,
                triangles,
                normal: vec3(p, r + 0x1c)?,
                d: p.f32(r + 0x28)?,
                min: a.min(b),
                max: a.max(b),
            })
        })
        .collect()
}

/// Bind the separate WATER_DATA vertex/index stream to its *own* native
/// material. WATER_DATA +4 matches the material record's +0x14 key,
/// not the human-readable material-name CRC at +0x18. Only the color
/// program sampling the real ReflectionBufferSampler is a planar receiver.
pub(crate) fn reflection_receivers(p:&Loaded, directory:&crate::package::Directory)->Result<Vec<crate::mesh::Mesh>> {
    use crate::mesh::{Mesh,Group,Fragment};
    let Some(t)=directory.items.iter().find(|i|i.kind=="MATERIAL_TABLE_1") else{return Ok(Vec::new())};
    let t=t.payload_offset as usize;
    let wc=directory.items.iter().filter(|i|i.kind=="WATER_DATA").collect::<Vec<_>>();
    if wc.is_empty(){return Ok(Vec::new());}
    let n=p.u32(t+12)? as usize;ensure!(n<=65536,"material table size");
    let mt=p.ptr(t+32)?;
    let mut matched=std::collections::HashMap::new();
    for j in 0..n {
        let m=p.ptr(mt+4*j)?;
        matched.insert(p.u32(m+20)?,m);
    }
    let mut out=Vec::new();
    for w in wc {
        let h=w.payload_offset as usize;let count=p.u32(h+4)? as usize;
        ensure!(count<=1024,"water count");if count==0{continue;}
        let base=p.ptr(h+8)?;
        for i in 0..count{
            let r=base+RECORD*i;
            if p.u32(r+16)?!=4 || p.u32(r+24)?==0 {continue;}
            let Some(&m)=matched.get(&p.u32(r+4)?) else{continue;};
            let first=p.ptr(p.ptr(m+16)?)?; let data=p.ptr(first+16)?;
            let cnt=usize::from(p.u16(data+10)?);ensure!(cnt<=256,"water sampler binding count");
            let tab=p.ptr(data+20)?;
            let has_reflect=(0..cnt).any(|k|{let at=tab+16*k;
                p.u16(at+6).ok()==Some(0x201) && p.ptr(at+8).ok().and_then(|p0|p.data.get(p0..p0+24))==Some(b"ReflectionBufferSampler\0")
            });
            if !has_reflect {continue;}
            let mut mat=crate::mesh::material(p,m)?;
            // Limit this transfer to the original no-jitter configuration.
            // Never feed unrelated waterfalls or a guessed UV projection.
            if mat.parameter("g_fReflectionJitterBlend").is_none_or(|v|v[0]!=0.) {continue;}
            mat.planar_water=true;
            let (nv,nt)=(p.u32(r+68)? as usize,p.u32(r+72)? as usize);
            if nv==0 || nt==0{continue;}ensure!(nv<=65536 && nt<=262144,"water geometry bounds");
            let (v,ind)=(p.ptr(r+76)?,p.ptr(r+80)?);
            let positions=(0..nv).map(|j|vec3(p,v+40*j).map(|p|p.to_array())).collect::<Result<Vec<_>>>()?;
            let mut triangles=Vec::with_capacity(nt);
            for j in 0..nt{
                let a=ind+6*j;let tri=[p.u16(a)?,p.u16(a+2)?,p.u16(a+4)?];
                ensure!(tri.iter().all(|x|usize::from(*x)<nv),"water index");triangles.push(tri);
            }
            let normal=vec3(p,r+28)?.normalize_or_zero();
            if normal.length_squared()<0.99{continue;}
            let f=Fragment {positions,normals:vec![normal.to_array();nv],triangles,..Default::default()};
            out.push(Mesh{fragments:vec![f],groups:vec![Group{draw_flags:0,material:mat,fragments:0..1}],instances:vec![glam::Mat4::IDENTITY.to_cols_array()],spheres:vec![],skinned:false,placed_poses:Default::default(),light_ids:vec![],light_palettes:vec![],distance_lod:None});
        }
    }
    Ok(out)
}

pub fn bodies(p: &Loaded, directory: &crate::package::Directory) -> Result<Vec<Water>> {
    let mut out = Vec::new();
    for item in directory.items.iter().filter(|i| i.kind == "WATER_DATA") {
        out.extend(read(p, item.payload_offset as usize)?);
    }
    Ok(out)
}

/// The water surface above a point, if any body holds it.
pub fn surface_at(bodies: &[Water], point: Vec3) -> Option<f32> {
    bodies
        .iter()
        .filter_map(|w| w.surface(point.x, point.z))
        .filter(|h| *h > point.y - 0.5)
        .min_by(|a, b| a.total_cmp(b))
}

/// The distance along a unit `dir` from `from` at which the ray crosses a
/// water surface within `max`, if any.
pub fn ray_hit(bodies: &[Water], from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
    bodies
        .iter()
        .filter_map(|w| {
            if !w.triangles.is_empty() {
                let end = from + dir * max;
                if from.min(end).cmpgt(w.max + Vec3::splat(0.01)).any()
                    || from.max(end).cmplt(w.min - Vec3::splat(0.01)).any()
                {
                    return None;
                }
                return w
                    .triangles
                    .iter()
                    .filter_map(|&[a, b, c]| {
                        let ab = b - a;
                        let ac = c - a;
                        let h = dir.cross(ac);
                        let det = ab.dot(h);
                        if det.abs() < 1e-8 {
                            return None;
                        }
                        let o = from - a;
                        let u = o.dot(h) / det;
                        let q = o.cross(ab);
                        let v = dir.dot(q) / det;
                        let t = ac.dot(q) / det;
                        (u >= -1e-5 && v >= -1e-5 && u + v <= 1.00001 && t > 0. && t <= max)
                            .then_some(t)
                    })
                    .min_by(f32::total_cmp);
            }
            let denom = w.normal.dot(dir);
            if denom.abs() < 1e-6 {
                return None;
            }
            let t = (w.d - w.normal.dot(from)) / denom;
            let p = from + dir * t;
            (t > 0. && t <= max && w.surface(p.x, p.z).is_some()).then_some(t)
        })
        .min_by(|a, b| a.total_cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_triangles_reject_empty_corners_and_do_not_use_zero_reflection_plane() {
        let w = Water {
            id: 0, kind: 1,
            normal: Vec3::Y,
            d: 0.,
            min: Vec3::new(0., -30., 0.),
            max: Vec3::new(2., -26., 2.),
            triangles: vec![[
                Vec3::new(0., -30., 0.),
                Vec3::new(2., -26., 0.),
                Vec3::new(0., -28., 2.),
            ]],
        };
        let bodies = std::slice::from_ref(&w);
        assert_eq!(w.surface(0.5, 0.5), Some(-28.5));
        assert_eq!(w.surface(1.5, 1.5), None);
        assert_eq!(surface_at(bodies, Vec3::new(0.5, -5., 0.5)), None);
        assert_eq!(
            ray_hit(bodies, Vec3::new(0.5, -20., 0.5), Vec3::NEG_Y, 20.),
            Some(8.5)
        );
        assert_eq!(
            ray_hit(bodies, Vec3::new(1.5, -20., 1.5), Vec3::NEG_Y, 20.),
            None
        );
    }

    #[test]
    fn tilted_surface_height() {
        let w = Water {
            id: 0, kind: 1,
            triangles: vec![],
            normal: Vec3::Y,
            d: -103.5,
            min: Vec3::new(-3., -104., -226.),
            max: Vec3::new(78., -103., -170.),
        };
        assert_eq!(w.surface(0., -200.), Some(-103.5));
        assert_eq!(w.surface(100., -200.), None);
        assert_eq!(
            surface_at(std::slice::from_ref(&w), Vec3::new(0., -106., -200.)),
            Some(-103.5)
        );
        assert_eq!(
            surface_at(std::slice::from_ref(&w), Vec3::new(0., -90., -200.)),
            None
        );
        assert_eq!(
            ray_hit(
                std::slice::from_ref(&w),
                Vec3::new(0., -100.5, -200.),
                Vec3::NEG_Y,
                10.
            ),
            Some(3.)
        );
        assert_eq!(
            ray_hit(
                std::slice::from_ref(&w),
                Vec3::new(0., -100.5, -200.),
                Vec3::Y,
                10.
            ),
            None
        );
    }
}
